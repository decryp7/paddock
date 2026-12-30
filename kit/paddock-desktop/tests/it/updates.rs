//! The page "Updates" against a server that stands on this computer. No address of a real one is ever asked: every request goes to the server
//! of the test, whatever it names.

use crate::Page;
use gpui::test_support::start;
use gpui::theme::{Accent, Look};
use gpui::{AppContext, Context, IntoElement, Render, TestAppContext, Window};
use paddock_desktop::about::{About, RecordStore};
use paddock_desktop::settings::store::Settings;
use paddock_desktop::updates::{self, Channel, Installer, Installs, Product, UpdateKey, UpdaterConfig};
use paddock_desktop::{about, settings, windows};
use paddock_download::{Config, Downloader, Get, HttpConfig, HttpTransport, ProxyMode, Response, Transport, TransportError};
use paddock_updater::{Package, UpdateError};
use std::cell::Cell;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The package that `paddock-updater` signed for its own tests.
fn fixture(name: &str) -> PathBuf {
    let own = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    own.join("../../crates/paddock-updater/tests/fixtures").join(name)
}

fn text(name: &str) -> String {
    std::fs::read_to_string(fixture(name)).unwrap().trim().to_owned()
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
                        std::thread::park_timeout(Duration::from_millis(5));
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
    fails: AtomicBool,
}

impl Installer for Notes {
    fn install(&self, package: &Package<'_>, relaunch: bool) -> Result<(), UpdateError> {
        assert_eq!(std::fs::read(package.file).unwrap(), std::fs::read(fixture("update.bin")).unwrap());
        self.installed.lock().unwrap().push((package.version.to_owned(), relaunch));
        if self.fails.load(Ordering::SeqCst) {
            return Err(UpdateError::InstallFailed { detail: "no right".into() });
        }
        Ok(())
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

struct App {
    cx: TestAppContext,
    shelf: Arc<Shelf>,
    installer: Arc<Notes>,
    page: Page,
    restarted: Rc<Cell<bool>>,
    folder: Folder,
}

impl App {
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
        let channel = |id, label| Channel::new(id, label, &format!("https://updates.test/{id}/latest.json"));
        let channels = vec![channel("stable", "Stable"), channel("beta", "Beta")];
        let key = UpdateKey::parse(&text("key.pub")).unwrap();
        let section = updates::section(&channels);
        let mut config = UpdaterConfig::new(
            Product::new("Demo").unwrap(),
            "1.0.0",
            Some(key),
            channels,
            (*folder).as_ref().join("cache"),
        );
        config.releases_page = Some("https://releases.test/".into());
        let how = if installs {
            Installs::With(installer.clone())
        } else {
            Installs::OnlyTells
        };
        let records = Arc::new(RecordStore::new(Some((*folder).as_ref())));
        let cx = start(cx, Look::new(Accent::GRAPHITE), move |cx| {
            let all = Settings::in_memory();
            all.register(Arc::new(section)).unwrap();
            settings::start(Arc::new(all), |_| {}, cx);
            let about = About::new("Demo", "1.0.0", records.clone());
            updates::start(config, how, downloader, records, about, cx).unwrap();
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

    /// Waits until the page shows this. The work is on threads of its own.
    fn until(&self, name: &str) {
        let began = Instant::now();
        while !self.page.shows(name) {
            assert!(began.elapsed() < Duration::from_secs(60), "the page never shows {name:?}");
            std::thread::park_timeout(Duration::from_millis(5));
        }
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
        let began = Instant::now();
        loop {
            self.cx.run_until_parked();
            let all = self.installer.installed.lock().unwrap().clone();
            if !all.is_empty() || began.elapsed() > Duration::from_secs(60) {
                return all;
            }
            std::thread::park_timeout(Duration::from_millis(5));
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
        let began = Instant::now();
        while !app.restarted.get() && began.elapsed() < Duration::from_secs(60) {
            app.cx.run_until_parked();
            std::thread::park_timeout(Duration::from_millis(5));
        }
        assert!(app.restarted.get());
        assert_eq!(app.installer.installed.lock().unwrap().len(), usize::from(wants));
        app.cx.quit();
    }
}

#[gpui::test]
fn why_it_could_not_be_installed_stands_there_at_the_next_start(cx: &mut TestAppContext) {
    let app = App::new(cx, true);
    app.ready();
    app.installer.fails.store(true, Ordering::SeqCst);
    app.page.click("updates-restart");
    assert_eq!(app.installed().len(), 1);
    app.cx.run_until_parked();
    app.cx.quit();
    let app = App::in_folder(cx, true, app.folder);
    app.until("updates-why");
    assert!(app.page.shows("updates-check"));
}

#[gpui::test]
fn a_copy_that_cannot_install_leads_to_the_releases(cx: &mut TestAppContext) {
    let app = App::new(cx, false);
    app.release("9.9.9", "update.bin.sig");
    app.page.click("updates-check");
    app.until("updates-releases");
    assert!(!app.page.shows("updates-download"));
}

#[gpui::test]
fn no_release_and_the_newest_version_are_said_apart(cx: &mut TestAppContext) {
    let app = App::new(cx, true);
    app.page.click("updates-check");
    app.until("updates-why");
    app.release("1.0.0", "update.bin.sig");
    app.page.click("updates-check");
    app.until("This is the newest version.");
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
