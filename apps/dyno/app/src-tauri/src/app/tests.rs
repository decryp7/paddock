use super::*;
use crate::front::Push;
use crate::link::ports::Launcher;
use crate::pages::PLACES;
use crate::shell::Shell;
use crate::testrig::{FakeLogin, InProcess};
use dyno_core::edition::RELEASE;
use dyno_core::widgets::popover_values::{Navigate, Page as To};
use gpui::test_support::{self, Page};
use gpui::{div, Context, IntoElement, ParentElement, Render, Styled, TestAppContext, Window, WindowOptions};
use paddock_desktop::notices::FakeToaster;
use paddock_testkit::wait::wait_until;
use std::cell::RefCell;
use std::rc::Rc;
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

/// Those that are opened from another page and have no line in the sidebar.
#[gpui::test]
fn every_place_without_a_line_opens(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    stage.main().vanish();
    let made = Rc::<RefCell<Option<Entity<Main>>>>::default();
    let keeps = made.clone();
    let seen = stage
        .cx
        .update(|cx| cx.observe_new(move |_: &mut Main, _, cx| *keeps.borrow_mut() = Some(cx.entity())));
    let page = stage.show();
    let main = made.take().unwrap();
    drop(seen);
    let mut opened = Vec::new();
    for place in PLACES.iter().filter(|p| p.inside.is_some()) {
        let go = |window: &mut Window, cx: &mut App| main.update(cx, |main, cx| main.go(place.id, window, cx));
        page.window().update(&mut stage.cx.clone(), |_, window, cx| go(window, cx)).unwrap();
        stage.cx.run_until_parked();
        assert!(page.shows(&format!("page-{}", place.id)), "{}", place.name);
        opened.push(place.id);
    }
    assert_eq!(opened, ["cpu"]);
}

struct Work(Entity<jobs::List>);

impl Render for Work {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.0.clone())
    }
}

/// The jobs of an agent that was only away for a moment go on. Those of one that is gone have ended with it.
#[gpui::test]
fn only_another_agent_has_forgotten_its_jobs(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let work = stage.cx.update(start_jobs);
    let list = work.clone();
    drop(stage.cx.update(|cx| {
        windows::show("work", WindowOptions::default(), cx, move |_, cx| {
            cx.new(|cx| Work(cx.new(|cx| jobs::List::new(&list, cx))))
        })
    }));
    let page = stage.window("work");
    // The agent doesn't know this one, so whoever only asks it again is told that.
    let begins = |id| {
        let job = JobSnapshot {
            id: jobs::JobId(id),
            kind: paddock_jobs::JobKind("copy".into()),
            title: "Copy".into(),
            subject: None,
            state: paddock_jobs::JobState::Queued,
            seq: 1,
            elapsed_ms: 0,
            eta_ms: None,
            cancellable: true,
            not_cancellable_reason: None,
        };
        stage.cx.update(|cx| work.update(cx, |jobs, cx| jobs.hear([job], cx)));
        stage.cx.run_until_parked();
    };
    let forgotten = "The part of the program that did this work answers, and doesn't know the job any more.";
    let anew = "The part of the program that did this work was started again meanwhile.";
    begins(998);
    let first = stage.link().agent_run();
    stage.link().reconnect();
    stage.until("the same agent was asked again", || page.shows(forgotten));
    assert!(!page.shows(anew));
    assert_eq!(stage.link().agent_run(), first);
    stage.until("the link is back", || stage.link().connected());
    begins(999);
    stage.agent.finish(Duration::ZERO);
    stage.until("another agent answers", || page.shows(anew));
    assert_ne!(stage.link().agent_run(), first);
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

#[test]
fn a_program_that_stays_says_whether_something_still_measures() {
    let title = |worked, left| stays(&worked, left).0;
    let not_known = "It is not known whether Dyno still measures";
    assert_eq!(title(Worked::Done, Some(Left::Nothing)), "Dyno no longer measures");
    assert_eq!(title(Worked::Done, Some(Left::TheService)), "Dyno shows nothing new");
    assert_eq!(title(Worked::TooLate, None), not_known);
    let (failed, text) = stays(&Worked::Failed("The agent still answers.".into()), None);
    assert_eq!(failed, not_known);
    assert_eq!(text, "The agent still answers. Quit Dyno and open it again.");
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
