use super::*;
use crate::front::Push;
use crate::pages::PLACES;
use crate::shell::Shell;
use crate::testrig::{FakeLogin, InProcess};
use dyno_core::edition::RELEASE;
use dyno_core::widgets::popover_values::{Navigate, Page as To};
use gpui::test_support::{self, Page};
use gpui::TestAppContext;
use paddock_desktop::notices::FakeToaster;
use paddock_testkit::wait::wait_until;
use std::sync::Mutex;

/// The front of the windows, with a door for the agent's readings.
struct Door {
    front: Arc<dyn Front>,
    open: Arc<Mutex<bool>>,
}

impl Front for Door {
    fn window_open(&self) -> bool {
        self.front.window_open()
    }
    fn popover_open(&self) -> bool {
        self.front.popover_open()
    }
    fn tell(&self, push: Push) {
        // Held while it goes through, so nothing comes after the door is shut.
        let open = self.open.lock().unwrap();
        if *open || !matches!(push, Push::Live(_)) {
            self.front.tell(push);
        }
    }
    fn post(&self, notice: NewNotice) {
        self.front.post(notice);
    }
    fn notify(&self, title: &str, body: &str) -> Result<(), String> {
        self.front.notify(title, body)
    }
}

/// A whole Dyno whose windows are in memory. Its agent runs in this process and measures a computer that isn't there.
pub(crate) struct Stage {
    pub cx: TestAppContext,
    pub agent: InProcess,
    pub toaster: Arc<FakeToaster>,
    /// Whether the agent's own readings reach the windows.
    pub readings: Arc<Mutex<bool>>,
    _tmp: paddock_testkit::PrivateTemp,
}

impl Stage {
    pub fn new(cx: &TestAppContext) -> Self {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let login = FakeLogin::new(tmp.path());
        let dirs = Dirs::at(tmp.path().join("data"));
        let agent = InProcess::new(dirs.clone(), login.log.clone());
        let toaster = Arc::new(FakeToaster::default());
        let cx = test_support::start(cx, Look::new(Accent::MAGENTA), |_| {});
        // The agent, the link and the questions run on threads of their own.
        cx.executor().allow_parking();
        let readings = Arc::new(Mutex::new(true));
        let open = readings.clone();
        let parts = |front, hub, jobs| Parts {
            dirs,
            launcher: Box::new(agent.clone()),
            wanted: Arc::new(|| VERSION.to_string()),
            login: Arc::new(login),
            front: Arc::new(Door { front, open }),
            pixels: Arc::new(NoPixels),
            hub,
            jobs,
            clock: Arc::new(paddock_jobs::SystemClock),
            paces: agent_start::Paces::default(),
            #[cfg(windows)]
            setup_dir: None,
        };
        let shows = toaster.clone();
        drop(cx.update(|cx| start(&RELEASE, parts, shows, cx)).unwrap());
        let stage = Self {
            cx,
            agent,
            toaster,
            readings,
            _tmp: tmp,
        };
        stage.until("the agent answers", || stage.link().connected());
        stage
    }

    pub fn window(&self, name: &'static str) -> Page {
        self.cx.run_until_parked();
        let window = self.cx.read(|cx| windows::get(name, cx));
        Page::new(name, window.unwrap_or_else(|| panic!("the window {name:?} is open")), &self.cx)
    }

    pub fn main(&self) -> Page {
        self.window("main")
    }

    /// Lets the windows work until this holds.
    pub fn until(&self, what: &str, holds: impl Fn() -> bool) {
        wait_until(what, || {
            self.cx.run_until_parked();
            holds()
        });
    }

    pub fn link(&self) -> Arc<crate::link::AgentLink> {
        self.cx.read(|cx| data::link(cx).read(cx).started().link.clone())
    }

    pub fn shell(&self) -> Arc<Shell> {
        self.cx.read(|cx| data::link(cx).read(cx).started().shell.clone())
    }

    fn show(&self) -> Page {
        drop(self.cx.update(show));
        self.main()
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        self.link().quit();
    }
}

/// As long as the names are those of today's Dyno, the program only says so.
#[test]
fn it_does_not_start_under_a_name_of_todays_dyno() {
    use dyno_core::edition::{LoginNames, LOGIN};
    const APART: Edition = Edition {
        name: "Another",
        id: "example.another",
        short: "another",
        agent_job: "example.another.agent.ondemand",
        login: None,
        ..RELEASE
    };
    const AT_LOGIN: LoginNames = LoginNames { unit: "another", ..LOGIN };
    assert!(stands_apart(&RELEASE).is_err_and(|why| why.contains("can't start yet")));
    assert_eq!(stands_apart(&APART), Ok(()));
    for shares_one in [
        Edition { name: "Dyno", ..APART },
        Edition { id: RELEASE.id, ..APART },
        Edition { short: "dyno", ..APART },
        Edition {
            agent_job: RELEASE.agent_job,
            ..APART
        },
        Edition {
            login: Some(&AT_LOGIN),
            ..APART
        },
    ] {
        assert!(stands_apart(&shares_one).is_err(), "{shares_one:?}");
    }
}

/// For a refused folder nothing runs that would read or write in it.
#[cfg(unix)]
#[test]
fn the_folder_is_checked_before_anything_is_read() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let open = tmp.path().join("open");
    std::fs::create_dir(&open).unwrap();
    std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o777)).unwrap();
    let did = std::cell::RefCell::new(Vec::new());
    let start = |folder: &std::path::Path| {
        let windows = || {
            did.borrow_mut().push("windows".to_string());
            ExitCode::SUCCESS
        };
        let code = begin(&Dirs::at(folder), windows, |why| {
            did.borrow_mut().push(why);
            ExitCode::FAILURE
        });
        (format!("{code:?}"), did.take())
    };
    let (code, did_refused) = start(&open);
    assert_eq!(code, format!("{:?}", ExitCode::FAILURE));
    assert!(matches!(&did_refused[..], [why] if why.contains("chmod go-w")), "{did_refused:?}");
    let (code, did_own) = start(&tmp.path().join("own"));
    assert_eq!((code, did_own), (format!("{:?}", ExitCode::SUCCESS), vec!["windows".to_string()]));
}

#[gpui::test]
fn the_first_page_shows_what_the_agent_measures(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    stage.until("the readings are there", || stage.main().shows("Processor: 5 %"));
    assert!(stage.main().shows("Memory: 50 %"));
}

#[gpui::test]
fn every_place_opens(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = stage.main();
    for place in PLACES.iter().filter(|p| p.inside.is_none()) {
        main.click(place.id);
        stage.cx.run_until_parked();
        assert!(main.shows(&format!("page-{}", place.id)), "{}", place.name);
    }
}

#[gpui::test]
fn whoever_is_sent_to_a_page_gets_there(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let shell = stage.shell();
    shell.navigate(Navigate::Page(To::Alarms));
    assert!(stage.main().shows("page-alarms"));
    // The way was gone once: the next window begins at the first page.
    stage.main().vanish();
    assert!(stage.show().shows("page-dashboard"));
    // Without a window it waits for the next one.
    stage.main().vanish();
    shell.navigate(Navigate::Page(To::Disk));
    stage.cx.run_until_parked();
    assert!(stage.show().shows("page-disk-map"));
}

#[gpui::test]
fn quit_ends_the_agent_and_closing_the_window_does_not(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    stage.main().vanish();
    stage.cx.run_until_parked();
    assert!(stage.agent.runs());
    stage.cx.update(windows::quit);
    stage.until("the agent has ended", || !stage.agent.runs());
}

/// The shell decided already that the system shows it, so the window doesn't decide again.
#[gpui::test]
fn what_the_shell_tells_the_system_is_shown_at_once(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let front = stage.cx.read(|cx| data::link(cx).read(cx).front());
    front.notify("Disk full", "The drive has 2 GB left.").unwrap();
    let shown: Vec<_> = stage.toaster.shown().iter().map(|t| t.title.shown().to_string()).collect();
    assert_eq!(shown, ["Disk full"]);
}

/// A page that was left is gone, with what it watched.
#[cfg(feature = "leak-detection")]
#[gpui::test]
fn twenty_rounds_through_all_places_leave_nothing_behind(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    // Readings that come between two counts would be counted as well.
    let _hold = stage.agent.fake.hold_samples();
    stage.main().vanish();
    // The window goes too: the page it shows last is a new one each time.
    test_support::leaks::assert_nothing_stays(&stage.cx, 20, || {
        let main = stage.show();
        for place in PLACES.iter().filter(|p| p.inside.is_none()).rev() {
            main.click(place.id);
            stage.cx.run_until_parked();
        }
        main.vanish();
        stage.cx.run_until_parked();
    });
}
