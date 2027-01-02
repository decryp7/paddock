//! Dyno's updates over a network that is in memory. No address is ever asked, and what installs only notes that it was called.

use super::super::menus;
use super::super::tests::{ended, plans, Stage};
use super::*;
use crate::quit;
use crate::testrig::InProcess;
use crate::{HOMEPAGE, UPDATE_FEED, VERSION};
use dyno_core::names;
use dyno_core::power::idle::IdleAction;
use dyno_core::power::timed::TimedEnd;
use futures::FutureExt as _;
use gpui::test_support::Page;
use gpui::{Action, AppContext as _, OwnedMenuItem, TestAppContext};
use paddock_desktop::settings;
use paddock_desktop::updates::{Error, Installer, Installs, Product, UpdateKey, UpdaterConfig};
use paddock_desktop::windows::{Ended, LastWork};
use paddock_download::{Config as Fetching, Get, Response, Transport, TransportError};
use paddock_updater::signing::{self, SigningKey};
use paddock_updater::{release, Package, Target};
use std::path::PathBuf;
use std::sync::Mutex;

/// What `paddock-updater` signed with a throw-away key for its own tests.
fn fixture(name: &str) -> PathBuf {
    let own = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    own.join("../../../../crates/paddock-updater/tests/fixtures").join(name)
}

fn text(name: &str) -> String {
    std::fs::read_to_string(fixture(name)).unwrap().trim().to_owned()
}

/// A shelf with one release, which notes every address that it is asked for.
#[derive(Clone, Default)]
struct Shelf {
    asked: Arc<Mutex<Vec<String>>>,
    /// The end of each address and what lies there, instead of the fixtures.
    holds: Arc<Vec<(String, Vec<u8>)>>,
}

impl Transport for Shelf {
    fn get(&self, asked: &Get<'_>) -> Result<Response, TransportError> {
        self.asked.lock().unwrap().push(asked.url.to_owned());
        let held = self.holds.iter().find(|(end, _)| asked.url.ends_with(end));
        let body = if let Some((_, body)) = held {
            body.clone()
        } else if asked.url.ends_with("latest.json") {
            let target = Target::current(None).keys().pop().unwrap();
            let package = serde_json::json!({ "url": "https://updates.test/package", "signature": text("update.bin.sig") });
            serde_json::json!({ "version": "9.9.9", "notes": "Faster.", "platforms": { target: package } })
                .to_string()
                .into_bytes()
        } else {
            std::fs::read(fixture("update.bin")).unwrap()
        };
        let mut answer = Response {
            status: 200,
            headers: Default::default(),
            body: Box::new(std::io::Cursor::new(body.clone())),
        };
        answer.headers.content_length = Some(body.len().to_string());
        Ok(answer)
    }
}

impl Shelf {
    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }

    fn downloader(&self) -> Arc<Downloader> {
        Arc::new(Downloader::new(Arc::new(self.clone())).with_config(Fetching {
            attempts: 1,
            disk_reserve: 0,
            ..Fetching::default()
        }))
    }
}

/// Dyno as a release is built, with `key` as its public key, but with this shelf in the place of the network.
fn dyno(key: Option<&'static str>, folder: &Path, shelf: &Shelf) -> NewVersions {
    let new = NewVersions::of(&spec_with(key), folder).unwrap();
    NewVersions {
        downloader: shelf.downloader(),
        ..new
    }
}

fn in_the_menu(stage: &Stage, label: &str) -> Option<Box<dyn Action>> {
    let menus = stage.cx.read(|cx| cx.get_menus()).unwrap();
    menus.into_iter().flat_map(|m| m.items).find_map(|item| match item {
        OwnedMenuItem::Action { name, action, .. } if name == label => Some(action),
        _ => None,
    })
}

fn choose(stage: &Stage, label: &str) {
    let action = in_the_menu(stage, label).expect("the menu has it");
    stage.cx.clone().update(|cx| cx.dispatch_action(&*action));
}

fn choose_check(stage: &Stage) -> Page {
    choose(stage, "Check for updates...");
    stage.window("settings")
}

/// With a key it asks the address of the release and shows what is there. Without one it never asks, and says so.
#[gpui::test]
fn only_a_build_with_the_key_asks_and_it_asks_the_release(cx: &mut TestAppContext) {
    let key: &'static str = Box::leak(text("key.pub").into_boxed_str());
    for (key, shows) in [
        (Some(key), "Version 9.9.9 is available."),
        (None, "This copy can't look for new versions."),
        (Some(""), "This copy can't look for new versions."),
    ] {
        let (folder, shelf) = (paddock_testkit::tempdir(), Shelf::default());
        let stage = Stage::that_updates(cx, dyno(key, folder.path(), &shelf));
        let page = choose_check(&stage);
        stage.until("the page says how it stands", || page.shows(shows));
        let wanted = if key.is_some_and(|k| !k.is_empty()) {
            vec![UPDATE_FEED.to_owned()]
        } else {
            vec![]
        };
        assert_eq!(shelf.asked(), wanted, "{shows}");
        let looks = stage.cx.read(|cx| settings::get(cx)?.values(updates::SECTION)?.bool("autoCheck"));
        assert_eq!(looks, (!wanted.is_empty()).then_some(true), "on until the person turns it off");
        stage.cx.quit();
    }
}

/// Notes whether Dyno's agent still ran when the installer was called.
struct Notes {
    agent: Mutex<Option<InProcess>>,
    ran: Arc<Mutex<Vec<bool>>>,
}

impl Installer for Notes {
    fn install(&self, _: &Package<'_>, _: bool) -> Result<(), Error> {
        let runs = self.agent.lock().unwrap().as_ref().unwrap().runs();
        self.ran.lock().unwrap().push(runs);
        Ok(())
    }
}

/// An update that is ready, for a program that installs with [`Notes`].
fn ready(cx: &TestAppContext, folder: &Path) -> (Stage, Page, Arc<Mutex<Vec<bool>>>) {
    ready_in(cx, folder, Stage::that_updates)
}

fn ready_in(cx: &TestAppContext, folder: &Path, make: fn(&TestAppContext, NewVersions) -> Stage) -> (Stage, Page, Arc<Mutex<Vec<bool>>>) {
    // The package is signed for a program of this name.
    ready_from(cx, folder, make, &Shelf::default(), "Demo", &text("key.pub"), Target::current(None))
}

/// Why the updater refused. The reason is copied as a person does it, from its middle to both ends.
fn why(page: &Page, cx: &TestAppContext) -> String {
    let half = |to: f32| {
        page.drag("updates-why", to * 900.0, to * 90.0).press("secondary-c");
        cx.read_from_clipboard().and_then(|copied| copied.text()).unwrap_or_default()
    };
    half(-1.0) + &half(1.0)
}

fn ready_from(
    cx: &TestAppContext,
    folder: &Path,
    make: fn(&TestAppContext, NewVersions) -> Stage,
    shelf: &Shelf,
    product: &str,
    key: &str,
    target: Target,
) -> (Stage, Page, Arc<Mutex<Vec<bool>>>) {
    let channels = vec![Channel::new("stable", "Stable", UPDATE_FEED)];
    let key = UpdateKey::parse(key).unwrap();
    let product = Product::new(product).unwrap();
    let mut config = UpdaterConfig::new(product, VERSION, Some(key), channels.clone(), folder.join("updates"));
    config.target = target;
    let ran = Arc::<Mutex<Vec<bool>>>::default();
    let notes = Arc::new(Notes {
        agent: Mutex::default(),
        ran: ran.clone(),
    });
    let new = NewVersions {
        channels,
        config: Config::of_test(config, Installs::With(notes.clone())),
        downloader: shelf.downloader(),
        records: Arc::new(RecordStore::new(Some(folder))),
    };
    let stage = make(cx, new);
    *notes.agent.lock().unwrap() = Some(stage.agent.clone());
    let page = choose_check(&stage);
    for button in ["updates-download", "updates-restart"] {
        stage.until(button, || page.shows(button) || page.shows("updates-why"));
        assert!(!page.shows("updates-why"), "the updater refused it: {}", why(&page, &stage.cx));
        if button == "updates-download" {
            page.click(button);
        }
    }
    (stage, page, ran)
}

/// The release's workflow writes `latest.json`. Each installed copy finds its own package there, under Dyno's name, and may install it.
#[gpui::test]
fn each_installed_copy_reads_the_list_that_a_release_writes(cx: &mut TestAppContext) {
    let version = "9.9.9".parse().unwrap();
    let key = SigningKey::generate().unwrap();
    let files = release::UPDATES.map(|(_, kind)| (kind, kind.file_name(names::NAME, &version)));
    let packages = files.clone().map(|(kind, file)| {
        let signature = key.sign(file.as_bytes(), &signing::comment(&file, "9.9.9"));
        release::Package {
            kind,
            size: file.len() as u64,
            signature,
        }
    });
    let from = "https://updates.test/dyno-v9.9.9";
    let list = release::latest(names::NAME, &version, "- Faster.", "2027-01-31T12:00:00Z", from, &packages).unwrap();
    let mut holds = vec![("latest.json".to_owned(), list.into_bytes())];
    holds.extend(files.into_iter().map(|(_, file)| (file.replace(' ', "%20"), file.into_bytes())));
    let shelf = Shelf {
        holds: Arc::new(holds),
        ..Shelf::default()
    };
    let own = [
        ("darwin-aarch64-app", "Dyno.app.tar.gz"),
        ("linux-x86_64-appimage", "Dyno_9.9.9_amd64.AppImage"),
        ("linux-x86_64-deb", "Dyno_9.9.9_amd64.deb"),
        ("windows-x86_64-nsis", "Dyno_9.9.9_x64-setup.exe"),
    ];
    assert_eq!(own.map(|(name, _)| name), release::UPDATES.map(|(name, _)| name));
    for (at, (name, package)) in own.into_iter().enumerate() {
        let [os, arch, installer] = name.split('-').collect::<Vec<_>>()[..] else {
            panic!("{name}")
        };
        let target = Target {
            os: os.into(),
            arch: arch.into(),
            installer: Some(installer.into()),
        };
        let folder = paddock_testkit::tempdir();
        let public = key.public_text();
        let (stage, page, ran) = ready_from(cx, folder.path(), Stage::that_updates, &shelf, names::NAME, &public, target);
        assert!(
            page.shows("updates-restart") && ran.lock().unwrap().is_empty(),
            "{name}: ready, and it waits"
        );
        assert_eq!(
            shelf.asked()[2 * at..],
            [UPDATE_FEED.to_owned(), format!("{from}/{package}")],
            "{name}: the list and its own package"
        );
        stage.cx.quit();
    }
}

/// On Windows no file of a program that runs can be replaced, and an old agent beside a new window would measure for nobody.
#[gpui::test]
fn the_agent_has_ended_before_an_update_is_installed(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let (stage, page, ran) = ready(cx, folder.path());
    assert!(
        stage.agent.runs() && ran.lock().unwrap().is_empty(),
        "nothing is installed while Dyno runs"
    );
    page.click("updates-restart");
    stage.until("it is installed", || !ran.lock().unwrap().is_empty());
    assert_eq!(*ran.lock().unwrap(), [false]);
}

/// The service would keep the agent, and with it the warning of a planned shutdown that nobody could stop any more. It is called off and
/// told, and the service is noted for the start of the new version.
#[gpui::test]
fn the_agent_of_the_service_ends_too_before_an_update(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let (stage, page, ran) = ready_in(cx, folder.path(), Stage::that_updates_beside_a_service);
    let shared = plans(&stage, IdleAction::ShutDown);
    stage.until("the warning stands there", || stage.main().shows("Dyno is about to shut down"));
    let again = std::cell::RefCell::new(stage.cx.expect_restart());
    page.click("updates-restart");
    stage.until("it is installed", || !ran.lock().unwrap().is_empty());
    assert_eq!(*ran.lock().unwrap(), [false], "no agent runs");
    // On Windows the installer starts the new version, so no restart is asked for.
    if cfg!(not(windows)) {
        stage.until("the new version starts", || matches!(again.borrow_mut().try_recv(), Ok(Some(_))));
        assert!(
            !stage.agent.runs() && !stage.login.supervises(),
            "this Dyno left the service to the new one"
        );
    }
    assert_eq!(ended(&shared), Some(TimedEnd::Missed));
    let root = stage.link().dirs.root().to_path_buf();
    assert!(quit::peek_marker(&root).is_some(), "the next start brings the service back");
}

/// Quit promises to go on measuring, and no new version starts after it. So the service comes back by itself, after the install.
#[gpui::test]
fn the_service_goes_on_after_an_install_at_quit(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let (stage, page, ran) = ready_in(cx, folder.path(), Stage::that_updates_beside_a_service);
    page.click("updates-on-quit");
    stage.cx.update(paddock_desktop::windows::quit);
    stage.until("the service measures again", || {
        !ran.lock().unwrap().is_empty() && stage.agent.runs() && stage.login.supervises()
    });
    assert_eq!(*ran.lock().unwrap(), [false], "it had ended before");
    assert!(
        crate::testrig::noted(&stage.login.log).iter().any(|l| l.contains("replaced files")),
        "macOS has to hear of the new files"
    );
    let root = stage.link().dirs.root().to_path_buf();
    stage.until("nothing is left to do for the next start", || quit::peek_marker(&root).is_none());
}

/// The system may refuse the new files until the new Dyno registers them. Then its next start brings the service back.
#[gpui::test]
fn a_service_that_the_system_refuses_after_an_install_at_quit_waits_for_the_next_start(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let (stage, page, ran) = ready_in(cx, folder.path(), Stage::that_updates_beside_a_service);
    *stage.login.fails.lock().unwrap() = Some("spawn failed".into());
    page.click("updates-on-quit");
    stage.cx.update(paddock_desktop::windows::quit);
    stage.until("the system was asked", || stage.login.fails.lock().unwrap().is_none());
    assert_eq!(*ran.lock().unwrap(), [false], "it is installed");
    assert!(!stage.agent.runs());
    assert!(quit::peek_marker(stage.link().dirs.root()).is_some());
}

/// Something else of Dyno's may still run, so nothing is installed and Dyno stays. The service comes back at once, and the message says so.
#[gpui::test]
fn the_service_comes_back_when_the_update_is_refused(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let (stage, page, ran) = ready_in(cx, folder.path(), Stage::that_updates_beside_a_service);
    stage.cx.update(|cx| {
        paddock_desktop::windows::before_end("another part", cx, |_, _| LastWork {
            // clock: data — the work is over at once, so nothing waits for this limit
            limit: std::time::Duration::from_secs(1),
            task: gpui::Task::ready(Ok(Ended::SomethingRunsOn)),
            must_end: false,
            if_stays: None,
            if_ends: None,
        });
    });
    page.click("updates-restart");
    stage.until("it is said", || stage.main().shows("Dyno shows nothing new"));
    assert!(stage.agent.runs() && stage.login.supervises());
    assert!(ran.lock().unwrap().is_empty());
}

/// An update that is refused after the agent has ended. `goes_wrong` comes before the service is to run again; what is said about it.
fn refused_when(cx: &mut TestAppContext, goes_wrong: impl FnOnce(&Stage)) -> &'static str {
    let folder = paddock_testkit::tempdir();
    let (stage, page, ran) = ready_in(cx, folder.path(), Stage::that_updates_beside_a_service);
    let (refuse, refused) = futures::channel::oneshot::channel::<()>();
    stage.cx.update(|cx| {
        // The end of the test ends the program, and that asks once more.
        let refused = refused.shared();
        paddock_desktop::windows::before_end("another part", cx, move |_, cx| {
            let refused = refused.clone();
            LastWork {
                // clock: data — the windows' clock stands still, so this never ends
                limit: std::time::Duration::from_secs(1),
                task: cx.background_spawn(async move {
                    refused.await.expect("the test refuses it");
                    Ok(Ended::SomethingRunsOn)
                }),
                must_end: false,
                if_stays: None,
                if_ends: None,
            }
        });
    });
    page.click("updates-restart");
    stage.until("the agent has ended", || !stage.agent.runs());
    goes_wrong(&stage);
    refuse.send(()).unwrap();
    let main = stage.main();
    let said = || {
        ["Dyno no longer measures", "It is not known whether Dyno still measures"]
            .into_iter()
            .find(|title| main.shows(title))
    };
    stage.until("it is said", || said().is_some());
    assert!(ran.lock().unwrap().is_empty());
    said().unwrap()
}

/// The service may measure again, so the message doesn't say that Dyno no longer does.
#[gpui::test]
fn a_service_that_can_not_be_asked_after_a_refused_update_is_not_called_stopped(cx: &mut TestAppContext) {
    let said = refused_when(cx, |stage| {
        *stage.login.state.lock().unwrap() = Err("The system did not answer.".into());
    });
    assert_eq!(said, "It is not known whether Dyno still measures");
}

/// It may have started the service before that.
#[gpui::test]
fn work_for_the_service_that_breaks_off_leaves_open_whether_it_measures(cx: &mut TestAppContext) {
    let said = refused_when(cx, |stage| {
        // Whoever asks for the state after this ends with a panic too.
        let state = stage.login.state.clone();
        let broken = std::thread::spawn(move || {
            let _held = state.lock().unwrap();
            panic!("a test panic");
        });
        assert!(broken.join().is_err());
    });
    assert_eq!(said, "It is not known whether Dyno still measures");
}

/// Whether a service keeps the agent is not known, so it may still run. Nothing is replaced under it, and the page says why.
#[gpui::test]
fn an_agent_that_may_still_run_keeps_the_update_away(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let (stage, page, ran) = ready(cx, folder.path());
    *stage.login.state.lock().unwrap() = Err("The system did not answer.".into());
    page.click("updates-restart");
    let says = "Something that the program started didn't end, and the update would replace it. Wait for the current step to finish.";
    stage.until("it is said", || page.shows(says));
    assert!(ran.lock().unwrap().is_empty());
}

/// A release's menu leads to its own page, where its changes stand. A build without the key belongs to no release, and its menu has no such line.
#[gpui::test]
fn what_is_new_opens_the_page_of_this_release(cx: &mut TestAppContext) {
    let key: &'static str = Box::leak(text("key.pub").into_boxed_str());
    let stage = Stage::new(cx);
    let has_news = || in_the_menu(&stage, "What's new").is_some();
    assert!(!has_news(), "this build has no key");
    stage.cx.clone().update(|cx| menus(&spec_with(Some(key)), cx)).unwrap();
    assert!(has_news());
    choose(&stage, "What's new");
    stage.cx.run_until_parked();
    assert_eq!(stage.opened(), Some(format!("{HOMEPAGE}/releases/tag/dyno-v{VERSION}")));
}
