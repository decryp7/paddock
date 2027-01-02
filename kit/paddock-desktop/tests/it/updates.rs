//! The page "Updates" against a server that stands on this computer. No address of a real one is ever asked: every request goes to the server
//! of the test, whatever it names.

use crate::Page;
use crate::app::{DARK, SPEC, begin};
use gpui::test_support::start;
use gpui::theme::{Accent, Look};
use gpui::{AppContext, Context, IntoElement, Render, TestAppContext, VisualTestContext, Window};
use paddock_desktop::about::{About, RecordStore};
use paddock_desktop::menus::{self, Entry, Menu};
use paddock_desktop::notices::{self, FakeToaster, SharedOsSettings, SystemClock};
use paddock_desktop::settings::store::{FieldKind, SectionOwner, SettingField, Settings, SettingsSection};
use paddock_desktop::updates::{self, Channel, Installer, Installs, Product, UpdateKey, UpdaterConfig};
use paddock_desktop::windows::{Ended, Follows, LastWork, Out};
use paddock_desktop::{about, app, browser, dialogs, save, settings, system, windows};
use paddock_download::{Config, Downloader, Get, HttpConfig, HttpTransport, ProxyMode, Response, Transport, TransportError};
use paddock_updater::packaging::Packaging;
use paddock_updater::record::FailedInstall;
use paddock_updater::refusal::Refusal;
use paddock_updater::{Package, UpdateError};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The package that `paddock-updater` signed for its own tests.
fn fixture(name: &str) -> PathBuf {
    let own = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    own.join("../../crates/paddock-updater/tests/fixtures").join(name)
}

fn text(name: &str) -> String {
    std::fs::read_to_string(fixture(name)).unwrap().trim().to_owned()
}

/// Between two looks at something that another thread does. The loops around it end only when it has happened.
fn a_moment() {
    // clock: data — how often to look; no verdict hangs on it
    std::thread::park_timeout(Duration::from_millis(5));
}

#[derive(Default)]
struct Shelf {
    /// What `latest.json` says; without it there is no release.
    release: Mutex<Option<String>>,
    /// The package is not sent as long as this holds.
    holds: AtomicBool,
}

/// Serves the shelf on this computer.
fn serve(shelf: Arc<Shelf>) -> SocketAddr {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let place = server.local_addr().unwrap();
    std::thread::spawn(move || {
        for caller in server.incoming() {
            let (mut caller, shelf) = (caller.unwrap(), shelf.clone());
            std::thread::spawn(move || {
                let mut asked = String::new();
                let mut lines = BufReader::new(caller.try_clone().unwrap());
                lines.read_line(&mut asked).unwrap();
                let mut line = String::new();
                while lines.read_line(&mut line).unwrap() > 2 {
                    line.clear();
                }
                let body = if asked.contains("latest.json") {
                    shelf.release.lock().unwrap().clone().map(String::into_bytes)
                } else {
                    while shelf.holds.load(Ordering::SeqCst) {
                        a_moment();
                    }
                    Some(std::fs::read(fixture("update.bin")).unwrap())
                };
                let state = if body.is_some() { "200 OK" } else { "404 Not Found" };
                let body = body.unwrap_or_default();
                let head = format!("HTTP/1.1 {state}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                // A caller that has cancelled is gone.
                let _ = caller.write_all(head.as_bytes()).and_then(|()| caller.write_all(&body));
            });
        }
    });
    place
}

/// Asks the server of the test for everything.
struct OnlyHere(HttpTransport, SocketAddr);

impl Transport for OnlyHere {
    fn get(&self, asked: &Get<'_>) -> Result<Response, TransportError> {
        let path = asked.url.split_once("://").and_then(|(_, rest)| rest.split_once('/')).unwrap().1;
        let url = format!("http://{}/{path}", self.1);
        self.0.get(&Get {
            url: &url,
            range: asked.range,
            if_range: asked.if_range,
            body_timeout: asked.body_timeout,
            headers: asked.headers,
        })
    }
}

/// An installer that only notes what it was given.
#[derive(Default)]
struct Notes {
    installed: Mutex<Vec<(String, bool)>>,
    /// The mark that a program runs, and whether it was there when the installer began.
    mark: Mutex<Option<(PathBuf, bool)>>,
    fails: AtomicBool,
    /// The new version is started by the installer.
    starts: AtomicBool,
}

impl Installer for Notes {
    fn install(&self, package: &Package<'_>, relaunch: bool) -> Result<(), UpdateError> {
        assert_eq!(std::fs::read(package.file).unwrap(), std::fs::read(fixture("update.bin")).unwrap());
        self.installed.lock().unwrap().push((package.version.to_owned(), relaunch));
        if let Some((mark, seen)) = &mut *self.mark.lock().unwrap() {
            *seen = mark.exists();
        }
        if self.fails.load(Ordering::SeqCst) {
            return Err(UpdateError::Refused {
                refusal: Refusal::Declined,
                way: Packaging::Deb,
                detail: String::new(),
            });
        }
        Ok(())
    }

    fn starts_the_new_version(&self) -> bool {
        self.starts.load(Ordering::SeqCst)
    }
}

struct Main;

impl Render for Main {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        paddock_desktop::frame::Frame::new("Main")
    }
}

/// A folder of the test's own, gone with its last holder.
type Folder = Rc<dyn AsRef<Path>>;

/// What a program says of itself.
fn demo() -> app::Spec {
    let list = "https://updates.test/we/ours/releases/download/paddock-demo-latest/latest.json";
    app::Spec {
        id: "demo",
        name: "Demo",
        version: "1.0.0",
        accent: Accent::GRAPHITE,
        schemes: &[],
        updates: updates::Published::new("test.demo", Some(text("key.pub").leak()), list),
    }
}

struct App {
    cx: TestAppContext,
    shelf: Arc<Shelf>,
    installer: Arc<Notes>,
    page: Page,
    restarted: Rc<Cell<bool>>,
    folder: Folder,
    /// What the system would show.
    toaster: Arc<FakeToaster>,
}

/// Waits until this page shows it. The work is on threads of its own, and one window can be ahead of another.
fn until(page: &Page, name: &str) {
    while !page.shows(name) {
        a_moment();
    }
}

impl App {
    /// Without `installs` it is what every program does with its [`app::Spec`]. No package of ours holds a test, so that copy only tells.
    fn new(cx: &TestAppContext, installs: bool) -> Self {
        Self::in_folder(cx, installs, Rc::new(paddock_testkit::tempdir()))
    }

    fn in_folder(cx: &TestAppContext, installs: bool, folder: Folder) -> Self {
        let (shelf, installer) = (Arc::<Shelf>::default(), Arc::<Notes>::default());
        let http = HttpConfig {
            proxy: ProxyMode::Direct,
            ..HttpConfig::default()
        };
        let transport = OnlyHere(HttpTransport::new(http).unwrap(), serve(shelf.clone()));
        let downloader = Arc::new(Downloader::new(Arc::new(transport)).with_config(Config {
            attempts: 1,
            disk_reserve: 0,
            ..Config::default()
        }));
        let real = (!installs).then(|| updates::config(&demo(), (*folder).as_ref().join("cache")).unwrap());
        let channel = |id, label| Channel::new(id, label, &format!("https://updates.test/{id}/latest.json"));
        let channels = if installs {
            vec![channel("stable", "Stable"), channel("beta", "Beta")]
        } else {
            updates::channels(&demo())
        };
        let key = UpdateKey::parse(&text("key.pub")).unwrap();
        let section = updates::section(&channels);
        let config = UpdaterConfig::new(
            Product::new("Demo").unwrap(),
            "1.0.0",
            Some(key),
            channels,
            (*folder).as_ref().join("cache"),
        );
        let config = real.unwrap_or_else(|| updates::Config::of_test(config, Installs::With(installer.clone())));
        let records = Arc::new(RecordStore::new(Some((*folder).as_ref())));
        let toaster = Arc::<FakeToaster>::default();
        let system = toaster.clone();
        let cx = start(cx, Look::new(Accent::GRAPHITE), move |cx| {
            let all = Settings::in_memory();
            all.register(Arc::new(section)).unwrap();
            let threads = FieldKind::Int {
                min: 1,
                max: 8,
                step: 1,
                unit: None,
            };
            let threads = SettingField::new("threads", "Threads", threads, 4).needs_restart();
            all.register(Arc::new(SettingsSection::new("work", "Work", SectionOwner::Shell).field(threads)))
                .unwrap();
            settings::start(Arc::new(all), |_| {}, cx);
            let program = notices::Program {
                show: Box::new(|_| {}),
                actions: vec![updates::action()],
                settings: SharedOsSettings::default(),
                list: None,
                file: None,
                clock: Arc::new(SystemClock),
            };
            notices::start(program, system, cx);
            let about = About::new("Demo", "1.0.0");
            updates::start(config, downloader, records, about, cx).unwrap();
            drop(windows::show("main", paddock_desktop::frame::window_options(), cx, |_, cx| {
                cx.new(|_| Main)
            }));
        });
        cx.executor().allow_parking();
        let restarted = Rc::<Cell<bool>>::default();
        cx.update(|cx| drop(settings::show(cx)));
        cx.run_until_parked();
        let page = Page::new("settings", cx.read(|cx| windows::get("settings", cx)).unwrap(), &cx);
        Self {
            cx,
            shelf,
            installer,
            page,
            restarted,
            folder,
            toaster,
        }
    }

    fn release(&self, version: &str, signature: &str) {
        let target = paddock_updater::Target::current(None).keys().pop().unwrap();
        let release = format!(
            r#"{{"version":"{version}","notes":"Faster.","pub_date":"2026-10-24T08:00:00Z","platforms":{{"{target}":
               {{"url":"https://updates.test/r/Demo.bin","signature":"{}"}}}}}}"#,
            text(signature)
        );
        *self.shelf.release.lock().unwrap() = Some(release);
    }

    fn until(&self, name: &str) {
        until(&self.page, name);
    }

    /// The main window, in front of the settings. It has the messages.
    fn main(&self) -> Page {
        let main = self.cx.read(|cx| windows::get("main", cx)).unwrap();
        let main = Page::new("main", main, &self.cx);
        main.resize(900.0, 700.0);
        self.cx.clone().update(|cx| windows::to_front("main", cx));
        self.cx.run_until_parked();
        main
    }

    fn ready(&self) {
        self.release("9.9.9", "update.bin.sig");
        self.page.click("updates-check");
        self.until("updates-download");
        self.page.click("updates-download");
        self.until("updates-restart");
    }

    /// Waits until the installer has been given the update.
    fn installed(&self) -> Vec<(String, bool)> {
        loop {
            self.cx.run_until_parked();
            let all = self.installer.installed.lock().unwrap().clone();
            if !all.is_empty() {
                return all;
            }
            a_moment();
        }
    }
}

#[gpui::test]
fn an_update_is_found_fetched_and_installed_last(cx: &mut TestAppContext) {
    let app = App::new(cx, true);
    app.ready();
    assert!(app.page.shows("Version 9.9.9 is ready."));
    assert!(
        app.installer.installed.lock().unwrap().is_empty(),
        "nothing is installed while the program runs"
    );
    app.page.click("updates-restart");
    assert_eq!(app.installed(), [("9.9.9".to_owned(), true)]);
}

/// On every system: the installer says whether it starts the new version. Two would run otherwise, or none.
#[gpui::test]
fn the_new_version_is_started_once(cx: &mut TestAppContext) {
    for by_the_installer in [false, true] {
        let app = App::new(cx, true);
        app.installer.starts.store(by_the_installer, Ordering::SeqCst);
        app.ready();
        let mut again = app.cx.expect_restart();
        app.page.click("updates-restart");
        let wanted = [("9.9.9".to_owned(), true)];
        assert_eq!(app.installed(), wanted);
        // It has ended once an end can begin again.
        let ended = Rc::<Cell<bool>>::default();
        while !ended.get() {
            app.cx.run_until_parked();
            let ended = ended.clone();
            app.cx.clone().update(|cx| windows::end(cx, move |_| ended.set(true)));
            a_moment();
        }
        let restarts = again.try_recv().is_ok_and(|asked| asked.is_some());
        assert_eq!(restarts, !by_the_installer);
        app.cx.quit();
    }
}

#[gpui::test]
fn a_package_that_another_key_signed_is_refused(cx: &mut TestAppContext) {
    let app = App::new(cx, true);
    app.release("9.9.9", "other-key.sig");
    app.page.click("updates-check");
    app.until("updates-download");
    app.page.click("updates-download");
    app.until("updates-why");
    assert!(!app.page.shows("updates-restart"));
}

#[gpui::test]
fn a_download_shows_how_far_it_is_and_can_be_cancelled(cx: &mut TestAppContext) {
    let app = App::new(cx, true);
    app.release("9.9.9", "update.bin.sig");
    app.shelf.holds.store(true, Ordering::SeqCst);
    app.page.click("updates-check");
    app.until("updates-download");
    app.page.click("updates-download");
    app.until("updates-progress");
    app.page.click("updates-cancel");
    app.until("updates-download");
    app.shelf.holds.store(false, Ordering::SeqCst);
    assert!(!app.page.shows("updates-progress"));
}

#[gpui::test]
fn it_is_installed_at_the_next_quit_when_the_person_wants_that(cx: &mut TestAppContext) {
    for wants in [false, true] {
        let app = App::new(cx, true);
        app.ready();
        if wants {
            app.page.click("updates-on-quit");
        }
        let ended = app.restarted.clone();
        app.cx.update(|cx| windows::end(cx, move |_| ended.set(true)));
        while !app.restarted.get() {
            app.cx.run_until_parked();
            a_moment();
        }
        assert_eq!(app.installer.installed.lock().unwrap().len(), usize::from(wants));
        app.cx.quit();
    }
}

/// The person cancelled the question for the password, and the old version started again.
fn cancelled(cx: &TestAppContext) -> App {
    let app = App::new(cx, true);
    app.ready();
    app.installer.fails.store(true, Ordering::SeqCst);
    app.page.click("updates-restart");
    assert_eq!(app.installed().len(), 1);
    app.cx.run_until_parked();
    app.cx.quit();
    App::in_folder(cx, true, app.folder)
}

#[gpui::test]
fn an_install_that_failed_is_told_once_and_is_tried_again_without_a_new_download(cx: &mut TestAppContext) {
    let app = cancelled(cx);
    app.until("updates-why");
    assert!(app.page.shows("Version 9.9.9 could not be installed."));
    assert!(!app.page.shows("The check for a new version failed."));
    assert!(
        app.page.shows(
            "Not installed: No password was given, so nothing was changed. Click \"Try again\", and give an administrator's password."
        )
    );
    // It can be copied, for somebody who can help.
    let why = "Not installed: No password was given, so nothing was changed. Click \"Try again\", and give an administrator's password.";
    app.page.drag(why, -60.0, 0.0).press("secondary-c");
    let copied = app.cx.read_from_clipboard().and_then(|c| c.text()).unwrap();
    assert!(!copied.is_empty() && why.contains(copied.trim()), "{copied}");
    app.release("9.9.9", "update.bin.sig");
    // A package that has to be fetched would never come.
    app.shelf.holds.store(true, Ordering::SeqCst);
    app.page.click("updates-again");
    assert_eq!(app.installed(), [("9.9.9".to_owned(), true)]);
    app.cx.quit();
    let app = App::in_folder(cx, true, app.folder);
    assert!(!app.page.shows("updates-why"), "it is told once");
}

/// What the check finds takes the message away. Somebody who comes back after an hour must still see that the install failed.
#[gpui::test]
fn no_automatic_check_runs_before_the_failed_install_was_read(cx: &mut TestAppContext) {
    let app = cancelled(cx);
    let main = app.main();
    assert!(main.shows("Version 9.9.9 could not be installed."));
    assert!(app.cx.read(updates::waits_for_reader));
    main.click("notice-dismiss-1");
    app.cx.run_until_parked();
    assert!(!main.shows("Version 9.9.9 could not be installed."));
    assert!(
        !app.cx.read(updates::waits_for_reader),
        "a program that stays open for weeks goes on checking"
    );
}

/// The list of the messages is kept in a file.
#[gpui::test]
fn news_takes_the_news_of_an_earlier_run_away(cx: &mut TestAppContext) {
    use notices::{NewNotice, NoticeScope, NoticeSeverity};
    let app = App::new(cx, true);
    let main = app.main();
    let old = |cause: &str, title: &str| NewNotice::new(cause, "updates", NoticeSeverity::Error, title, NoticeScope::App);
    app.cx.clone().update(|cx| {
        notices::post(old("pd.update.install.2.0.0.refused", "Version 2.0.0 could not be installed."), cx);
        notices::post(old("pd.updates-of-another-kind", "Something else"), cx);
    });
    app.cx.run_until_parked();
    assert!(main.shows("Version 2.0.0 could not be installed."));
    app.release("9.9.9", "update.bin.sig");
    app.page.click("updates-check");
    until(&main, "Version 9.9.9 is available.");
    assert!(!main.shows("Version 2.0.0 could not be installed."));
    assert!(main.shows("Something else"));
}

/// Nothing restarts the program for a version that nobody asked for.
#[gpui::test]
fn trying_again_only_offers_a_newer_version_than_the_one_that_failed(cx: &mut TestAppContext) {
    let app = cancelled(cx);
    app.release("9.9.10", "update.bin.sig");
    app.page.click("updates-again");
    while !app.page.shows("updates-download") {
        assert!(!app.page.shows("updates-why"), "it went on with the newer version by itself");
        assert_eq!(*app.installer.installed.lock().unwrap(), []);
        a_moment();
    }
    app.cx.run_until_parked();
    assert!(app.page.shows("Version 9.9.10 is available."));
    assert_eq!(*app.installer.installed.lock().unwrap(), []);
    // A click on what is offered installs nothing by itself either.
    app.page.click("updates-download");
    app.until("updates-why");
    assert_eq!(*app.installer.installed.lock().unwrap(), []);
}

/// Does what each sentence says: the buttons that it names are there, and those after "start the app again" are there after a new start.
#[gpui::test]
fn every_refusal_names_buttons_that_are_there_when_the_person_gets_to_them(cx: &mut TestAppContext) {
    let named = |text: &str| -> Vec<String> { text.split('"').skip(1).step_by(2).map(Into::into).collect() };
    let mut seen = HashSet::new();
    let mut started_again = 0;
    for way in Packaging::ALL {
        for refusal in Refusal::ALL {
            let error = UpdateError::Refused {
                refusal,
                way,
                detail: String::new(),
            };
            let next = error.next_step();
            if !seen.insert(next.clone()) {
                continue;
            }
            let folder = Rc::new(paddock_testkit::tempdir());
            let records = RecordStore::new(Some((*folder).as_ref()));
            let ((), kept) = records.update(|record| record.failed_install = Some(FailedInstall::of("9.9.9", &error)));
            kept.unwrap();
            let app = App::in_folder(cx, true, folder);
            assert!(app.page.shows(&format!("{} {next}", error.message())), "{next}");
            let (now, then) = next.split_once("start the app again").unwrap_or((&next, ""));
            for button in named(now) {
                assert!(app.page.shows(&button), "{button} at once: {next}");
            }
            app.cx.quit();
            if !named(then).is_empty() {
                let app = App::in_folder(cx, true, app.folder);
                started_again += 1;
                for button in named(then) {
                    assert!(app.page.shows(&button), "{button} after the start: {next}");
                }
                app.cx.quit();
            }
        }
    }
    assert!(seen.len() > 10 && started_again > 2, "{seen:?}");
}

/// The main window has the message, because nobody has the settings open at a start.
#[gpui::test]
fn the_next_start_tells_of_the_failed_install_before_anybody_asks(cx: &mut TestAppContext) {
    let app = cancelled(cx);
    until(&app.main(), "Version 9.9.9 could not be installed.");
}

#[gpui::test]
fn a_copy_that_cannot_install_leads_to_the_page_of_the_new_version(cx: &mut TestAppContext) {
    let app = App::new(cx, false);
    app.release("9.9.9", "update.bin.sig");
    app.page.click("updates-check");
    app.until("Version 9.9.9 is available.");
    assert!(!app.page.shows("updates-download"));
    assert!(app.page.shows("Open the page of 9.9.9"));
    let opened = app.cx.clone().update(|cx| browser::pretend(None, cx));
    app.page.click("updates-page");
    app.cx.run_until_parked();
    assert_eq!(*opened.lock().unwrap(), ["https://updates.test/we/ours/releases/tag/demo-v9.9.9"]);
}

#[gpui::test]
fn no_release_and_the_newest_version_are_said_apart(cx: &mut TestAppContext) {
    let app = App::new(cx, true);
    app.page.click("updates-check");
    app.until("updates-why");
    app.release("1.0.0", "update.bin.sig");
    app.page.click("updates-again");
    app.until("This is the newest version.");
}

/// The person removed the messages, and the news is over since. Undo doesn't bring it back.
#[gpui::test]
fn undo_brings_no_news_back_that_is_over(cx: &mut TestAppContext) {
    let app = App::new(cx, true);
    app.cx.clone().update(|cx| {
        drop(windows::show("list", paddock_desktop::frame::window_options(), cx, |_, cx| {
            cx.new(notices::List::new)
        }));
    });
    app.cx.run_until_parked();
    let list = Page::new("list", app.cx.read(|cx| windows::get("list", cx)).unwrap(), &app.cx);
    let news = |version: &str| {
        let info = updates::Info {
            version: version.into(),
            current_version: "1.0.0".into(),
            notes: String::new(),
            pub_date: None,
            size: None,
        };
        app.cx
            .clone()
            .update(|cx| updates::pretend_news(updates::Phase::Available { info }, cx));
        app.cx.run_until_parked();
    };
    news("2.0.0");
    assert!(list.shows("Version 2.0.0 is available."));
    list.click("list-clear");
    news("3.0.0");
    list.click("list-undo");
    assert!(list.shows("Version 3.0.0 is available."));
    assert!(!list.shows("Version 2.0.0 is available."), "it is over");
}

#[gpui::test]
fn another_channel_forgets_what_was_found(cx: &mut TestAppContext) {
    let app = App::new(cx, true);
    app.release("9.9.9", "update.bin.sig");
    app.page.click("updates-check");
    app.until("updates-download");
    app.cx
        .update(|cx| settings::change(updates::SECTION, serde_json::json!({ "channel": "beta" }), cx))
        .detach();
    app.until("updates-check");
    assert!(!app.page.shows("updates-download"));
}

#[gpui::test]
fn about_says_whether_the_program_updates_itself(cx: &mut TestAppContext) {
    let app = App::new(cx, true);
    app.cx.update(|cx| drop(about::show(cx)));
    app.cx.run_until_parked();
    let about = Page::new("about", app.cx.read(|cx| windows::get("about", cx)).unwrap(), &app.cx);
    assert!(about.shows("The program updates itself"));
}

fn with_menu(app: &App) {
    let menus = vec![Menu::new("app", "Demo", [Entry::from(updates::command())])];
    app.cx.clone().update(|cx| menus::set("Demo", menus, cx)).unwrap();
}

fn choose_check(app: &App) {
    let menus = app.cx.read(|cx| cx.get_menus()).unwrap();
    let action = menus.into_iter().flat_map(|m| m.items).find_map(|item| match item {
        gpui::OwnedMenuItem::Action { name, action, .. } if name == "Check for updates..." => Some(action),
        _ => None,
    });
    app.cx.clone().update(|cx| cx.dispatch_action(&*action.unwrap()));
    app.cx.run_until_parked();
}

/// The Dock's "Quit", or the end of the session: nobody goes through `windows::quit`. macOS waits for that, the others don't. Work that takes
/// longer than storing may, and ends within its own limit, keeps no update away. An agent that said it can't end does.
#[gpui::test]
fn an_update_for_the_next_quit_is_installed_when_the_system_quits(cx: &mut TestAppContext) {
    for (fails, takes) in [(false, 0), (false, 3), (false, 6), (true, 0)] {
        let app = App::new(cx, true);
        app.ready();
        app.page.click("updates-on-quit");
        app.cx.update(|cx| {
            windows::before_end("the agent", cx, move |_, cx| LastWork {
                limit: Duration::from_secs(5),
                task: cx.background_spawn({
                    let time = cx.background_executor().timer(Duration::from_secs(takes));
                    async move {
                        time.await;
                        if fails {
                            Err(std::io::Error::other("it is busy").into())
                        } else {
                            Ok(Ended::Everything)
                        }
                    }
                }),
                must_end: true,
                if_stays: None,
                if_ends: None,
            });
        });
        app.cx.quit();
        let installed = app.installer.installed.lock().unwrap().len();
        assert_eq!(
            installed,
            usize::from(cfg!(target_os = "macos") && !fails && takes < 5),
            "fails: {fails}, takes {takes} s"
        );
    }
}

/// An installer may end the program itself. The next start would ask how to go on after a crash.
#[gpui::test]
fn an_install_is_no_crash(cx: &mut TestAppContext) {
    let home = paddock_testkit::tempdir();
    let app = App::new(cx, true);
    app.ready();
    let program = begin(&[], home.path()).unwrap().unwrap();
    let mark = program.dirs.data().join("running.json");
    app.cx.update(|cx| {
        let system = system::pretended(DARK, cx);
        cx.spawn(async move |cx| drop(app::go_on(Ok(program), SPEC, system, |_| Ok(None), |_, _| {}, cx).await))
            .detach();
    });
    app.cx.run_until_parked();
    assert!(mark.exists());
    *app.installer.mark.lock().unwrap() = Some((mark, true));
    app.page.click("updates-restart");
    app.installed();
    assert!(!app.installer.mark.lock().unwrap().as_ref().unwrap().1, "the mark is there still");
}

/// The disk doesn't let the mark go, and the system ends the program while the install waits for that. It isn't held up for an installer that
/// never began, and where there is time for the install, it is made.
#[gpui::test]
fn the_system_ends_a_program_whose_install_has_not_begun(cx: &mut TestAppContext) {
    let home = paddock_testkit::tempdir();
    let app = App::new(cx, true);
    app.ready();
    let program = begin(&[], home.path()).unwrap().unwrap();
    app.cx.update(|cx| {
        let system = system::pretended(DARK, cx);
        cx.spawn(async move |cx| drop(app::go_on(Ok(program), SPEC, system, |_| Ok(None), |_, _| {}, cx).await))
            .detach();
    });
    app.cx.run_until_parked();
    app.cx.clone().update(|cx| windows::pretend_stuck("running mark", cx));
    app.page.click("updates-restart");
    app.cx.run_until_parked();
    assert!(app.installer.installed.lock().unwrap().is_empty(), "it waits for the mark");
    // Whoever waits for ever is red at once.
    app.cx.executor().forbid_parking();
    app.cx.quit();
    let times = app.installer.installed.lock().unwrap().len();
    assert_eq!(
        times,
        usize::from(cfg!(target_os = "macos")),
        "Windows ends a program after five seconds"
    );
}

/// An agent of the program that doesn't end still uses the files that the update would replace.
#[gpui::test]
fn no_update_while_something_of_the_program_still_runs(cx: &mut TestAppContext) {
    for way in ["quit", "restart"] {
        let app = App::new(cx, true);
        app.ready();
        app.page.click("updates-on-quit");
        app.cx.clone().update(|cx| {
            windows::before_end("the agent", cx, |_, cx| LastWork {
                limit: Duration::from_secs(5),
                task: cx.background_spawn(std::future::pending()),
                must_end: false,
                if_stays: None,
                if_ends: None,
            });
        });
        let ended = app.restarted.clone();
        if way == "quit" {
            app.cx.clone().update(|cx| windows::end(cx, move |_| ended.set(true)));
        } else {
            app.page.click("updates-restart");
        }
        app.cx.run_until_parked();
        app.cx.executor().advance_clock(Duration::from_secs(5));
        app.cx.run_until_parked();
        assert!(app.installer.installed.lock().unwrap().is_empty(), "{way}");
        assert_eq!(app.restarted.get(), way == "quit");
        // "Restart to update" can't be done, so the program stays and says so.
        assert!(app.page.shows("updates-restart"));
        assert_eq!(app.page.shows(IN_USE), way == "restart");
        app.cx.quit();
    }
}

/// The windows work while the installer does. A file from before is there whole before the installer begins; one from meanwhile is waited for
/// afterwards, and the person hears why the program is still there.
#[gpui::test(iterations = 5)]
fn a_file_saved_before_or_during_the_install_is_waited_for(cx: &mut TestAppContext) {
    let app = App::new(cx, true);
    app.ready();
    app.page.click("updates-on-quit");
    let before = app.cx.clone().update(save::pretend);
    let ended = app.restarted.clone();
    app.cx.clone().update(|cx| windows::end(cx, move |_| ended.set(true)));
    app.cx.run_until_parked();
    let installed = || app.installer.installed.lock().unwrap().len();
    assert_eq!(installed(), 0);
    drop(before);
    while installed() == 0 {
        app.cx.executor().tick();
    }
    let meanwhile = app.cx.clone().update(save::pretend);
    app.cx.run_until_parked();
    app.cx.executor().advance_clock(Duration::from_secs(3));
    app.cx.run_until_parked();
    assert!(!app.restarted.get());
    let asked = app
        .cx
        .read(|cx| cx.windows().into_iter().find_map(|w| dialogs::blocking(w.window_id(), cx)));
    let question = Page::new("question", asked.expect("the person is asked"), &app.cx);
    assert!(question.shows("quit"));
    drop(meanwhile);
    question.press("escape");
    app.cx.run_until_parked();
    assert!(app.restarted.get());
}

/// Quit and "Restart to update" in one moment: the program's own work runs once, and before the install.
#[gpui::test]
fn the_program_ends_its_own_work_before_the_install(cx: &mut TestAppContext) {
    let app = App::new(cx, true);
    app.ready();
    let seen = Rc::<RefCell<Vec<usize>>>::default();
    let (tell, installer) = (seen.clone(), app.installer.clone());
    app.cx.clone().update(|cx| {
        windows::before_end("the agent", cx, move |_, cx| {
            tell.borrow_mut().push(installer.installed.lock().unwrap().len());
            LastWork {
                limit: Duration::from_secs(5),
                task: cx.background_spawn({
                    let second = cx.background_executor().timer(Duration::from_secs(1));
                    async move {
                        second.await;
                        Ok(Ended::Everything)
                    }
                }),
                must_end: false,
                if_stays: None,
                if_ends: None,
            }
        });
    });
    app.page.click("updates-restart");
    app.cx.clone().update(windows::quit);
    app.cx.executor().advance_clock(Duration::from_secs(1));
    assert_eq!(app.installed(), [("9.9.9".to_owned(), true)]);
    assert_eq!(*seen.borrow(), [0]);
}

const IN_USE: &str = "Something that the program started didn't end, and the update would replace it. Wait for the current step to finish.";

/// A service goes on with the program's files. Nothing is replaced under it: the wish to update is refused, and a quit goes on without the
/// install. The work has heard that an update follows.
#[gpui::test]
fn no_update_is_installed_while_something_runs_on(cx: &mut TestAppContext) {
    for (left, installed) in [(Ended::SomethingRunsOn, 0), (Ended::Everything, 1)] {
        for quits in [false, true] {
            let app = App::new(cx, true);
            app.ready();
            let seen = Rc::<RefCell<Vec<Follows>>>::default();
            let hears = seen.clone();
            app.cx.clone().update(|cx| {
                windows::before_end("the service", cx, move |follows, _| {
                    hears.borrow_mut().push(follows);
                    LastWork {
                        // clock: data — the limit runs on GPUI's clock, which only the test moves on
                        limit: Duration::from_secs(5),
                        task: gpui::Task::ready(Ok(left)),
                        must_end: false,
                        if_stays: None,
                        if_ends: None,
                    }
                });
            });
            let ended = app.restarted.clone();
            if quits {
                app.page.click("updates-on-quit");
                app.cx.clone().update(|cx| windows::end(cx, move |_| ended.set(true)));
                app.cx.run_until_parked();
                assert!(app.restarted.get(), "a quit goes on");
            } else {
                app.page.click("updates-restart");
            }
            // A refused wish says so, and an install goes on a thread of its own.
            let is_over = || app.restarted.get() || app.page.shows(IN_USE) || !app.installer.installed.lock().unwrap().is_empty();
            while !is_over() {
                app.cx.run_until_parked();
                a_moment();
            }
            assert_eq!(
                app.installer.installed.lock().unwrap().len(),
                installed,
                "{left:?}, a quit: {quits}"
            );
            assert_eq!(*seen.borrow(), [Follows::AnUpdate]);
            app.cx.quit();
        }
    }
}

/// Only after the install nobody can stay any more. Whatever comes then, the program's own last work runs and hears what it is.
#[gpui::test]
fn after_an_install_each_way_out_ends_what_it_has_to(cx: &mut TestAppContext) {
    for (way, wanted) in [
        ("quit", Out::Quit),
        ("the system", Out::SystemEnds),
        ("update", Out::RestartToUpdate),
    ] {
        let app = App::new(cx, true);
        app.ready();
        let (heard, installer) = (Rc::new(Cell::new(None)), app.installer.clone());
        let hears = heard.clone();
        app.cx.clone().update(|cx| {
            windows::before_end("the service", cx, move |_, _| {
                let (hears, installer) = (hears.clone(), installer.clone());
                LastWork {
                    // clock: data — the limit runs on GPUI's clock, which only the test moves on
                    limit: Duration::from_secs(5),
                    task: gpui::Task::ready(Ok(Ended::Everything)),
                    must_end: false,
                    if_stays: None,
                    if_ends: Some(Box::new(move |out, _| {
                        assert_eq!(installer.installed.lock().unwrap().len(), 1, "after the install");
                        assert_eq!(hears.replace(Some(out)), None, "once");
                        gpui::Task::ready(())
                    })),
                }
            });
        });
        if way != "update" {
            app.page.click("updates-on-quit");
        }
        match way {
            "quit" => app.cx.clone().update(windows::quit),
            "the system" if cfg!(target_os = "macos") => app.cx.clone().quit(),
            "the system" => continue,
            _ => drop(app.page.click("updates-restart")),
        }
        assert_eq!(app.installed().len(), 1);
        app.cx.run_until_parked();
        assert_eq!(heard.get(), Some(wanted), "{way}");
    }
}

#[gpui::test]
fn the_menu_looks_again_after_a_check_that_failed(cx: &mut TestAppContext) {
    let app = App::new(cx, true);
    with_menu(&app);
    app.page.click("updates-check");
    app.until("updates-why");
    app.release("1.0.0", "update.bin.sig");
    choose_check(&app);
    assert!(!app.page.shows("updates-why"), "the menu doesn't look again");
    app.until("This is the newest version.");
}

#[gpui::test]
fn the_menu_shows_the_page_while_the_person_searches(cx: &mut TestAppContext) {
    let app = App::new(cx, true);
    with_menu(&app);
    app.page.click("search").type_text("zzz");
    app.cx.run_until_parked();
    assert!(!app.page.shows("updates-check"));
    choose_check(&app);
    // It looks already, or has found nothing.
    let page = ["updates-cancel", "updates-again"].map(|id| app.page.shows(id));
    assert!(page.contains(&true), "what the search found stands in its place");
}

/// "Restart now" of a setting, while an update waits for the next quit.
#[gpui::test]
fn a_restart_starts_the_new_version(cx: &mut TestAppContext) {
    let app = App::new(cx, true);
    app.ready();
    app.page.click("updates-on-quit");
    app.cx
        .update(|cx| settings::change("work", serde_json::json!({ "threads": 5 }), cx))
        .detach();
    app.cx.run_until_parked();
    app.page.click("restart");
    app.cx.run_until_parked();
    assert_eq!(*app.installer.installed.lock().unwrap(), [("9.9.9".to_owned(), true)]);
}

/// The states change on another thread, so the window can hear of one and not of those between it and the last. The person hears of each: in
/// the main window, and from the system while they work with another program.
#[gpui::test]
fn every_news_is_told_right_after_every_other(cx: &mut TestAppContext) {
    use updates::{Error, Failed, Phase};
    let info = |version: &str| updates::Info {
        version: version.into(),
        current_version: "1.0.0".into(),
        notes: String::new(),
        pub_date: None,
        size: None,
    };
    let declined = Error::Refused {
        refusal: Refusal::Declined,
        way: Packaging::Deb,
        detail: String::new(),
    };
    let foreign = Error::SignatureInvalid { detail: String::new() };
    let download = |error| Phase::Failed {
        work: Failed::Download { version: "2.0.0".into() },
        error,
        info: Some(info("2.0.0")),
    };
    let install = Phase::Failed {
        work: Failed::Install { version: "2.0.0".into() },
        error: declined,
        info: None,
    };
    let all = [
        (Phase::Available { info: info("2.0.0") }, "Version 2.0.0 is available.", ""),
        (Phase::Available { info: info("3.0.0") }, "Version 3.0.0 is available.", ""),
        (download(Error::Offline), "Version 2.0.0 could not be downloaded.", "network"),
        (download(foreign), "Version 2.0.0 could not be downloaded.", "signature"),
        (install, "Version 2.0.0 could not be installed.", "No password"),
    ];
    for (first, was, about) in &all {
        for (second, is, why) in &all {
            let app = App::new(cx, true);
            let main = app.main();
            VisualTestContext::from_window(main.window(), &app.cx).deactivate_window();
            for phase in [first, second] {
                app.cx.clone().update(|cx| updates::pretend_news(phase.clone(), cx));
                app.cx.run_until_parked();
            }
            assert!(main.shows(is), "{is} after {was}");
            assert!(is == was || !main.shows(was), "{was} is over: {is}");
            // The system says only what went wrong, and the same news isn't told twice.
            let mut wanted: Vec<_> = [(was, about), (is, why)].into_iter().filter(|(_, why)| !why.is_empty()).collect();
            wanted.dedup();
            let heard = app.toaster.shown();
            assert_eq!(heard.len(), wanted.len(), "{is} after {was}: {heard:?}");
            for (toast, (title, why)) in heard.iter().zip(wanted) {
                assert!(
                    toast.title.shown().contains(title) && toast.body.shown().contains(why),
                    "{is} after {was}: {toast:?}"
                );
            }
        }
    }
}

#[gpui::test]
fn a_download_that_fails_behind_another_window_is_told(cx: &mut TestAppContext) {
    let app = App::new(cx, true);
    let main = app.main();
    app.release("9.9.9", "other-key.sig");
    app.page.click("updates-check");
    app.until("updates-download");
    // The page asks the updater itself, so it can be ahead of the messages.
    until(&main, "Version 9.9.9 is available.");
    app.page.click("updates-download");
    until(&main, "Version 9.9.9 could not be downloaded.");
}

/// A program hands over its [`app::Spec`] and nothing more, and the About window leads to the page of its own release. The list is asked for by
/// nobody: the automatic check is off until the settings say otherwise.
#[gpui::test]
fn about_leads_to_the_release_of_the_running_version(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let fetched = folder.path().join("updates");
    let spec = demo();
    let cx = start(cx, Look::new(Accent::GRAPHITE), move |cx| {
        let (config, about) = (updates::config(&spec, fetched).unwrap(), About::new(spec.name, spec.version));
        updates::start(config, updates::downloader().unwrap(), Arc::new(RecordStore::new(None)), about, cx).unwrap();
        drop(paddock_desktop::about::show(cx));
    });
    cx.run_until_parked();
    let opened = cx.clone().update(|cx| browser::pretend(None, cx));
    let page = Page::new("about", cx.read(|cx| windows::get("about", cx)).unwrap(), &cx);
    page.click("news");
    cx.run_until_parked();
    assert_eq!(*opened.lock().unwrap(), ["https://updates.test/we/ours/releases/tag/demo-v1.0.0"]);
}
