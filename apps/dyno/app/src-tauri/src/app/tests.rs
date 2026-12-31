use super::*;
use crate::front::Push;
use crate::link::ports::Launcher;
use crate::pages::{self, PLACES};
use crate::shell::Shell;
use crate::testrig::{FakeLogin, InProcess};
use dyno_core::protocol::{Reply, Request};
use dyno_core::widgets::popover_values::{Navigate, Page as To};
use gpui::test_support::{self, Page};
use gpui::{div, Context, IntoElement, ParentElement, Render, Styled, Task, TestAppContext, Window, WindowOptions};
use paddock_desktop::jobs::JobSnapshot;
use paddock_desktop::notices::FakeToaster;
use paddock_testkit::wait::wait_until;
use std::sync::atomic::Ordering;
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

/// A made-up path as this system writes a whole one: `path("made/up")` is `C:\\made\\up` on Windows and `/made/up` elsewhere. The agent
/// refuses one of another system.
pub(crate) fn path(below: &str) -> String {
    if cfg!(windows) {
        format!("C:\\{}", below.replace('/', "\\"))
    } else {
        format!("/{below}")
    }
}

/// A whole Dyno whose windows are in memory. Its agent runs in this process and measures a computer that isn't there.
pub(crate) struct Stage {
    pub cx: TestAppContext,
    pub agent: InProcess,
    pub toaster: Arc<FakeToaster>,
    /// Whether the agent's own readings reach the windows.
    pub readings: Arc<Mutex<bool>>,
    pub login: FakeLogin,
    tmp: paddock_testkit::PrivateTemp,
}

impl Stage {
    pub fn new(cx: &TestAppContext) -> Self {
        Self::with_settings(cx, &serde_json::json!({}))
    }

    /// These settings are there from an earlier run.
    pub fn with_settings(cx: &TestAppContext, settings: &serde_json::Value) -> Self {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let earlier = Dirs::at(tmp.path().join("data"));
        paddock_env::create_private_dir_all(earlier.root()).unwrap();
        std::fs::write(earlier.settings(), settings.to_string()).unwrap();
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
            login: Arc::new(login.clone()),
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
        drop(cx.update(|cx| start(parts, shows, cx)).unwrap());
        let stage = Self {
            cx,
            agent,
            toaster,
            readings,
            login,
            tmp,
        };
        stage.until("the agent answers", || stage.link().connected());
        // It answers before it has measured anything. A page that asks then asks again later, on a clock that stands still in a test.
        stage.has_measured();
        stage
    }

    /// Waits for the agent's first measurement. The windows stand still meanwhile, so no page asks too early.
    pub fn has_measured(&self) {
        use dyno_core::metrics::Reading;
        use dyno_core::protocol::{Reply, Request};
        wait_until("the agent has a sample", || {
            matches!(self.link().call(Request::WhySlow), Ok(Reply::Diagnosis(Reading::Available(_))))
        });
    }

    pub fn settings_file(&self) -> std::path::PathBuf {
        Dirs::at(self.tmp.path().join("data")).settings()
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

    /// Ends the agent, and no other one starts until [`Stage::next_agent`].
    pub fn agent_goes(&self) {
        self.agent.refuses.store(true, Ordering::SeqCst);
        self.agent.finish(Duration::ZERO);
        self.until("the windows know that nobody answers", || {
            self.cx.read(|cx| data::standing(cx).away().is_some())
        });
    }

    /// Another agent starts. It has measured when the windows hear of it.
    pub fn next_agent(&self) {
        self.agent.refuses.store(false, Ordering::SeqCst);
        self.link().reconnect();
        self.has_measured();
        self.windows_know();
    }

    /// Another agent starts that has measured nothing yet, for a test that holds the samples back.
    pub fn next_agent_without_a_sample(&self) {
        self.agent.refuses.store(false, Ordering::SeqCst);
        self.link().reconnect();
        self.windows_know();
    }

    fn windows_know(&self) {
        self.until("the next agent answers", || self.cx.read(|cx| data::standing(cx).away().is_none()));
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
    stage.until("the readings are there", || stage.main().shows("CPU: 5 %"));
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

/// Also the one that has no line in the sidebar.
#[gpui::test]
fn a_page_leads_to_every_place(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = stage.main();
    for place in PLACES.iter().rev() {
        stage.cx.update(|cx| pages::go(place.id, cx));
        stage.cx.run_until_parked();
        assert!(main.shows(&format!("page-{}", place.id)), "{}", place.name);
    }
}

struct Work(Entity<jobs::List>);

impl Render for Work {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.0.clone())
    }
}

const FORGOTTEN: &str = "The part of the program that did this work answers, and doesn't know the job any more.";
const ANEW: &str = "The part of the program that did this work was started again meanwhile.";

/// The program's jobs with a window that lists them, and one of them that the agent doesn't know.
fn jobs_page(stage: &Stage) -> (Entity<jobs::Jobs>, Page) {
    let work = stage.cx.update(data::job::start);
    let list = work.clone();
    drop(stage.cx.update(|cx| {
        windows::show("work", WindowOptions::default(), cx, move |_, cx| {
            cx.new(|cx| Work(cx.new(|cx| jobs::List::new(&list, cx))))
        })
    }));
    begins(stage, &work, 998);
    (work, stage.window("work"))
}

fn begins(stage: &Stage, work: &Entity<jobs::Jobs>, id: u64) {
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
}

/// The jobs of an agent that was only away for a moment go on. Those of one that is gone have ended with it.
#[gpui::test]
fn only_another_agent_has_forgotten_its_jobs(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let (work, page) = jobs_page(&stage);
    let connection = || stage.link().connection().unwrap();
    let first = connection();
    stage.link().reconnect();
    stage.until("the same agent was asked again", || page.shows(FORGOTTEN));
    assert!(!page.shows(ANEW));
    let second = connection();
    assert_eq!((second.agent, second.number), (first.agent.clone(), first.number + 1));
    begins(&stage, &work, 999);
    stage.agent.finish(Duration::ZERO);
    stage.until("another agent answers", || page.shows(ANEW));
    assert_ne!(connection().agent, first.agent);
}

/// The window was too slow for the news of a job. Perhaps its end was among them.
#[gpui::test]
fn after_lost_news_the_jobs_are_asked_for(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let (_work, page) = jobs_page(&stage);
    assert!(!page.shows(FORGOTTEN));
    stage.cx.update(|cx| data::link(cx).clone().update(cx, |link, cx| link.misses(cx)));
    stage.until("the agent was asked", || page.shows(FORGOTTEN));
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

/// Counts how often Dyno begins to end.
fn ends(stage: &Stage) -> Arc<Mutex<u32>> {
    let ends = Arc::new(Mutex::new(0));
    let count = ends.clone();
    stage.cx.update(|cx| {
        windows::before_end("the count", cx, move |_| {
            *count.lock().unwrap() += 1;
            LastWork {
                limit: END,
                task: Task::ready(Ok(())),
                must_end: false,
                if_stays: None,
            }
        });
    });
    ends
}

/// The marker is what brings the service back at the next start.
#[gpui::test]
fn quit_and_stop_ends_the_agent_and_notes_it_for_the_next_start(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let (root, ends) = (stage.link().dirs.root().to_path_buf(), ends(&stage));
    stage.cx.update(quit_and_stop);
    stage.until("Dyno quits", || *ends.lock().unwrap() == 1);
    assert!(!stage.agent.runs() && quit::peek_marker(&root).is_some());
}

/// The system doesn't answer, so a service could start the agent again. Dyno stays and says so, and the next click works.
#[gpui::test]
fn a_stop_that_is_not_proven_is_said(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let ends = ends(&stage);
    let known = stage.login.state.lock().unwrap().clone();
    *stage.login.state.lock().unwrap() = Err("The system did not answer.".into());
    stage.cx.update(quit_and_stop);
    stage.until("it is said", || stage.main().shows("Dyno may still measure"));
    assert_eq!(*ends.lock().unwrap(), 0, "Dyno stays");
    *stage.login.state.lock().unwrap() = known;
    // The second click comes too early and starts no second stop.
    stage.cx.update(quit_and_stop);
    stage.cx.update(quit_and_stop);
    stage.until("Dyno quits", || *ends.lock().unwrap() == 1);
}

#[test]
fn a_stop_that_is_not_proven_gives_the_reason_and_the_next_step() {
    let (_, text) = not_stopped("Dyno could not confirm that the agent stopped. The system did not answer.");
    assert_eq!(
        text,
        "Dyno could not confirm that the agent stopped. The system did not answer. This window shows nothing new until you quit Dyno and open it again."
    );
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

/// The settings at "start at login". The shell has heard Dyno's settings before, else a click would meet the first run.
fn at_login_settings(stage: &Stage) -> Page {
    stage.until("the settings were heard", || changes(stage).contains(&"app item false".into()));
    drop(stage.cx.update(settings::show));
    let page = stage.window("settings");
    page.click(paddock_desktop::login::SECTION);
    stage.cx.run_until_parked();
    page
}

fn says_it_starts_at_login(stage: &Stage) -> bool {
    match stage.link().call(Request::Settings).unwrap() {
        Reply::Settings(s) => s.launch_at_login,
        other => panic!("{other:?}"),
    }
}

/// Everything that was registered or removed.
fn changes(stage: &Stage) -> Vec<String> {
    let mut all = crate::testrig::noted(&stage.login.log);
    all.retain(|l| ["service install", "service uninstall", "app item true", "app item false"].contains(&l.as_str()));
    all
}

/// Nothing is on until the person turns it on, and then the setting, the service and the login item say the same.
#[gpui::test]
fn start_at_login_is_the_persons_switch(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = at_login_settings(&stage);
    assert!(!says_it_starts_at_login(&stage));
    let before = changes(&stage).len();
    assert_eq!(changes(&stage), ["app item false"], "only a leftover is taken away");
    page.click("login-switch");
    stage.until("it is on", || stage.login.item.now().state == Ok(paddock_desktop::login::State::On));
    stage.cx.run_until_parked();
    assert!(says_it_starts_at_login(&stage));
    assert_eq!(changes(&stage)[before..], ["service install", "app item true"]);
    page.click("login-switch");
    stage.until("it is off", || {
        stage.login.item.now().state == Ok(paddock_desktop::login::State::Off)
    });
    assert!(!says_it_starts_at_login(&stage));
    assert_eq!(changes(&stage)[before + 2..], ["service uninstall", "app item false"]);
}

/// The person switched it off in the system's own settings. Dyno shows that, leaves it so, and the switch still works although Dyno's
/// setting says "on" already.
#[gpui::test]
fn start_at_login_switched_off_stays_off(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = at_login_settings(&stage);
    page.click("login-switch");
    stage.until("it is on", || stage.login.item.now().state == Ok(paddock_desktop::login::State::On));
    stage.cx.run_until_parked();
    stage.login.item.now().state = Ok(paddock_desktop::login::State::Off);
    let before = changes(&stage).len();
    // Any answer with the settings is a chance to register it again.
    assert!(says_it_starts_at_login(&stage));
    let commands = stage.cx.read(|cx| data::link(cx).read(cx).commands().clone());
    commands.ask(Request::Settings).unwrap();
    stage.shell().replay_status();
    assert_eq!(changes(&stage).len(), before, "nobody asked for it");
    page.vanish();
    let page = at_login_settings(&stage);
    page.click("login-switch");
    stage.until("it is on again", || {
        stage.login.item.now().state == Ok(paddock_desktop::login::State::On)
    });
    assert_eq!(changes(&stage)[before..], ["service install", "app item true"]);
}

/// What stands at the switch when the system refuses the login item.
const REFUSED: &str = "Your settings are saved, but Paddock Dyno could not be added to the login items: the system said no.";

/// Why it did not work stands at the switch. The next click tries it again, although Dyno's setting says "on" already.
#[gpui::test]
fn a_refused_start_at_login_says_why(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = at_login_settings(&stage);
    stage.login.item.now().refused = Some("the system said no".into());
    page.click("login-switch");
    stage.until("the reason is there", || page.shows(REFUSED));
    assert!(says_it_starts_at_login(&stage));
    stage.login.item.now().refused = None;
    page.click("login-switch");
    stage.until("it is on", || !page.shows(REFUSED));
    assert_eq!(stage.login.item.now().state, Ok(paddock_desktop::login::State::On));
}
