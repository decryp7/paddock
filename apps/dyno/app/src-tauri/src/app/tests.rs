use super::*;
use crate::background::in_test::under_way;
use crate::front::Push;
use crate::link::ports::Launcher;
use crate::link::Sink;
use crate::pages::{self, PLACES};
use crate::shell::Shell;
use crate::testrig::{FakeLogin, InProcess};
use crate::tray_hint;
use dyno_core::protocol::{Reply, Request};
use dyno_core::time::Timestamp;
use dyno_core::widgets::popover_values::{Navigate, Page as To};
use gpui::test_support::{self, news, only_looks, Page};
use gpui::{div, Context, IntoElement, ParentElement, Render, Styled, Task, TestAppContext, Window, WindowOptions};
use paddock_desktop::jobs::JobSnapshot;
use paddock_desktop::notices::{self, FakeToaster};
use paddock_desktop::tray::Memory;
use paddock_desktop::windows::Ended;
use paddock_testkit::wait::{wait_for_seen, wait_until};
use std::sync::atomic::Ordering;
use std::sync::Mutex;

/// The front of the windows. It notes the moment of the newest reading.
struct Door {
    front: Arc<dyn Front>,
    newest: Arc<Mutex<Option<Timestamp>>>,
}

impl Front for Door {
    fn window_open(&self) -> bool {
        self.front.window_open()
    }
    fn tell(&self, push: Push) {
        let at = match &push {
            Push::Live(update) => Some(update.system.at),
            _ => None,
        };
        self.front.tell(push);
        if at.is_some() {
            *self.newest.lock().unwrap() = at;
        }
    }
    fn post(&self, notice: NewNotice) {
        self.front.post(notice);
    }
    fn over(&self, cause: String) {
        self.front.over(cause);
    }
}

/// A part of the report that asks the agent. The real parts ask this computer's system.
struct AgentSays(Arc<dyn crate::report::AgentPort>);

impl paddock_diag::Section for AgentSays {
    fn id(&self) -> &str {
        "agent-says"
    }
    fn collect(&self, _: &paddock_diag::Context<'_>) -> paddock_diag::SectionOutput {
        let says = if self.0.files().is_ok() { "It answers." } else { "It is silent." };
        let text = paddock_diag::Content::Text(says.into());
        paddock_diag::SectionOutput::one(paddock_diag::SectionFile::app("agent.txt", says, text))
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

/// Says where everything stood when a wait gave up: what the app and its agent logged, and on Linux what each thread waits for. A start
/// that hangs now and then is seen once in a thousand runs, and then this is all there is (671).
struct Tells<'a>(&'a InProcess);

impl Drop for Tells<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("{}", where_it_stands(self.0));
        }
    }
}

/// The first 100 lines and the last 100: the agent logs each second, and after minutes of waiting its start is long gone from the end.
fn both_ends(log: &[(std::time::Duration, String)]) -> String {
    let line = |(at, line): &(std::time::Duration, String)| format!("  +{:.3} {line}\n", at.as_secs_f64());
    let (start, rest) = log.split_at(log.len().min(100));
    let (between, end) = rest.split_at(rest.len().saturating_sub(100));
    let left_out = (!between.is_empty()).then(|| format!("  ({} lines are left out)\n", between.len()));
    start.iter().map(line).chain(left_out).chain(end.iter().map(line)).collect()
}

fn where_it_stands(agent: &InProcess) -> String {
    let mut says = format!("where it stands: the agent runs: {}. The log:\n", agent.running_now());
    says.push_str(&both_ends(&crate::logging::testlog::timed()));
    #[cfg(target_os = "linux")]
    {
        use std::fmt::Write as _;
        // A thread in state D waits for a disk; what it waits in stands beside it, when the system tells.
        says.push_str("The threads (name, state, waits in):\n");
        for thread in std::fs::read_dir("/proc/self/task").into_iter().flatten().flatten() {
            let of = |what: &str| std::fs::read_to_string(thread.path().join(what)).unwrap_or_else(|e| e.to_string());
            let status = of("status");
            let state = status.lines().find(|l| l.starts_with("State:")).unwrap_or("State: not known");
            writeln!(
                says,
                "  {} | {state} | {} | {}",
                of("comm").trim(),
                of("wchan"),
                of("syscall").trim()
            )
            .unwrap();
        }
        for file in ["loadavg", "pressure/io", "pressure/cpu", "pressure/memory"] {
            let read = std::fs::read_to_string(format!("/proc/{file}"));
            writeln!(says, "{file}: {}", read.unwrap_or_else(|e| e.to_string()).trim()).unwrap();
        }
    }
    says
}

/// The clock of the windows, which stands still until the test moves it: the shell and the pages see the same time.
struct StageClock(gpui::BackgroundExecutor, std::time::Instant);

impl paddock_jobs::Clock for StageClock {
    fn monotonic(&self) -> Duration {
        // clock: data — the clock of the windows; it moves only with the test
        self.0.now().saturating_duration_since(self.1)
    }
    fn wall(&self) -> std::time::SystemTime {
        paddock_jobs::SystemClock.wall()
    }
    fn wait(&self, d: Duration, cancel: &paddock_jobs::CancelToken) -> Result<(), paddock_jobs::Cancelled> {
        paddock_jobs::SystemClock.wait(d, cancel)
    }
}

/// One part of a page in a window of its own. As in Dyno's windows it hears the mouse button, so nothing moves away under a press.
struct Alone<V>(Entity<V>);

impl<V: Render> Render for Alone<V> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(gpui::focus::base(window, cx)).child(self.0.clone())
    }
}

/// A whole Dyno whose windows are in memory. Its agent runs in this process and measures a computer that isn't there.
pub(crate) struct Stage {
    pub cx: TestAppContext,
    pub agent: InProcess,
    toaster: Arc<FakeToaster>,
    /// What the menu bar or the taskbar shows of it.
    pub icon: Rc<Memory>,
    /// So many messages the system showed before the test began: a slow start says that it is slow.
    earlier: usize,
    /// The moment of the last one that came as far as the windows.
    pub newest: Arc<Mutex<Option<Timestamp>>>,
    pub login: FakeLogin,
    tmp: paddock_testkit::PrivateTemp,
    /// Each web address that went to the browser, which is made up.
    browser: Arc<Mutex<Vec<String>>>,
}

impl Stage {
    pub fn new(cx: &TestAppContext) -> Self {
        Self::made(cx, true, &serde_json::json!({}), |_, _| {}, None)
    }

    /// On a desktop that has no place for icons.
    pub(super) fn without_icons(cx: &TestAppContext) -> Self {
        Self::made(cx, false, &serde_json::json!({}), |_, _| {}, None)
    }

    /// A start with what an earlier run left in the data folder and with the system.
    fn after(cx: &TestAppContext, earlier: impl FnOnce(&std::path::Path, &FakeLogin)) -> Self {
        Self::made(cx, true, &serde_json::json!({}), earlier, None)
    }

    /// These settings are there from an earlier run.
    pub fn with_settings(cx: &TestAppContext, settings: &serde_json::Value) -> Self {
        Self::made(cx, true, settings, |_, _| {}, None)
    }

    /// A Dyno that gets newer versions this way.
    pub(super) fn that_updates(cx: &TestAppContext, new: NewVersions) -> Self {
        Self::made(cx, true, &serde_json::json!({}), |_, _| {}, Some(new))
    }

    /// The same, and a service runs the agent, so it isn't the window's own.
    pub(super) fn that_updates_beside_a_service(cx: &TestAppContext, new: NewVersions) -> Self {
        let serves = |_: &std::path::Path, login: &FakeLogin| *login.state.lock().unwrap() = Ok(SUPERVISED);
        Self::made(cx, true, &serde_json::json!({}), serves, Some(new))
    }

    /// Without `new` it never looks for another version, also in a build with the real key.
    fn made(
        cx: &TestAppContext,
        has_icons: bool,
        settings: &serde_json::Value,
        left: impl FnOnce(&std::path::Path, &FakeLogin),
        new: Option<NewVersions>,
    ) -> Self {
        // From here on the log is kept, for a wait that gives up.
        drop(crate::logging::testlog::timed());
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let earlier = Dirs::at(tmp.path().join("data"));
        paddock_env::create_private_dir_all(earlier.root()).unwrap();
        std::fs::write(earlier.settings(), settings.to_string()).unwrap();
        let login = FakeLogin::new(tmp.path());
        left(&tmp.path().join("data"), &login);
        let dirs = Dirs::at(tmp.path().join("data"));
        let agent = InProcess::new(dirs.clone(), login.log.clone());
        if login.supervises() {
            login.runs(agent.clone());
        }
        let toaster = Arc::new(FakeToaster::default());
        let cx = test_support::start(cx, Look::new(Accent::MAGENTA), |cx| cx.set_global(news::Gate::default()));
        // The agent, the link and the questions run on threads of their own.
        cx.executor().allow_parking();
        let newest: Arc<Mutex<Option<Timestamp>>> = Arc::default();
        let sees = newest.clone();
        let time = cx.executor();
        let clock = Arc::new(StageClock(time.clone(), time.now()));
        let parts = |front, pixels, hub, jobs| Parts {
            dirs,
            launcher: Box::new(agent.clone()),
            wanted: Arc::new(|| VERSION.to_string()),
            login: Arc::new(login.clone()),
            front: Arc::new(Door { front, newest: sees }),
            pixels,
            hub,
            jobs,
            clock,
            // A test that wants the status told again asks for it. By itself it would change a page in the middle of a test.
            paces: agent_start::Paces {
                // clock: data — so long that no look of its own comes into a test; the test asks for each
                status: Duration::from_secs(60 * 60),
                ..agent_start::Paces::default()
            },
            report: |_, agent| vec![Arc::new(AgentSays(agent))],
            mcp_program: || Ok(crate::ai_access::Program::at("/made/up/Dyno/dyno")),
            #[cfg(windows)]
            setup_dir: None,
        };
        let shows = toaster.clone();
        let icon = Rc::new(Memory::default());
        icon.refused.set(!has_icons);
        let browser = cx.update(|cx| paddock_desktop::browser::pretend(None, cx));
        cx.update(|cx| {
            let new = new.unwrap_or_else(|| NewVersions::none().unwrap());
            start(new, parts, shows, icon.give(), cx).unwrap();
            drop(show(cx));
        });
        let mut stage = Self {
            cx,
            agent,
            toaster,
            icon,
            earlier: 0,
            newest,
            login,
            tmp,
            browser,
        };
        // The shell's first questions are answered: later, a real answer would take the place of what a test makes up.
        let shell = stage.shell();
        stage.until("the shell heard the agent's first answers", || shell.knows_the_agent());
        // The windows hear of the agent on a way of their own, and later still.
        stage.until("the windows know the agent", || {
            stage.cx.read(|cx| data::link(cx).read(cx).knows_the_agent())
        });
        stage.until("the agent answers", || stage.link().connected());
        // It answers before it has measured anything. A page that asks then asks again later, on a clock that stands still in a test.
        stage.has_measured();
        // The readings come on a way of their own too. The icons and the popup show only what came there.
        wait_until("the first reading came", || shell.newest_live().is_ok());
        if cfg!(windows) && has_icons {
            // The first start says where the icons are, and that would cover a corner. The person has read it.
            stage.until("the hint about the icons came", || {
                stage.cx.read(|cx| !tray_hint::told_of(cx).is_empty())
            });
            stage.cx.update(|cx| notices::resolve(tray_hint::CAUSE, cx));
        }
        stage.earlier = stage.toaster.shown().len();
        stage
    }

    /// No change of the settings can be saved until the answer is called: a folder with something in it stands where the file belongs, and no
    /// system writes a file over that.
    pub fn settings_cannot_be_written(&self) -> impl FnOnce() {
        let file = Dirs::at(self.tmp.path().join("data")).settings();
        // The agent may not have written it yet.
        drop(std::fs::remove_file(&file));
        std::fs::create_dir(&file).unwrap();
        std::fs::write(file.join("in the way"), "").unwrap();
        move || std::fs::remove_dir_all(&file).unwrap()
    }

    /// The titles of what the system has shown since the test began.
    pub fn toasts(&self) -> Vec<String> {
        let shown = self.toaster.shown();
        shown.iter().skip(self.earlier).map(|t| t.title.shown().to_string()).collect()
    }

    /// The last web address that went to the browser.
    pub fn opened(&self) -> Option<String> {
        self.browser.lock().unwrap().last().cloned()
    }

    /// Waits for the agent's first measurement. The windows stand still meanwhile, so no page asks too early.
    pub fn has_measured(&self) {
        use dyno_core::metrics::Reading;
        use dyno_core::protocol::{Reply, Request};
        let _tells = Tells(&self.agent);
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
        let page = Page::new(name, window.unwrap_or_else(|| panic!("the window {name:?} is open")), &self.cx);
        // Every window that a test looks at, so every dialog too, at the size that it has there.
        assert_eq!(page.cut_off(), Vec::<String>::new(), "of the window {name:?}");
        page
    }

    /// A part of a page in a window of its own, so that a test can reach into it.
    pub fn alone<V: Render>(
        &self,
        name: &'static str,
        make: impl FnOnce(&mut Window, &mut Context<V>) -> V + 'static,
    ) -> (Page, Entity<V>) {
        let made = Rc::new(std::cell::RefCell::new(None));
        let keeps = made.clone();
        // One of this name that a test made before goes.
        self.cx.update(|cx| windows::close(name, cx));
        drop(self.cx.update(|cx| {
            windows::show(name, WindowOptions::default(), cx, move |window, cx| {
                let view = cx.new(|cx| make(window, cx));
                keeps.replace(Some(view.clone()));
                cx.new(|_| Alone(view))
            })
        }));
        let page = self.window(name);
        let view = made.take().expect("the window was built");
        (page, view)
    }

    pub fn main(&self) -> Page {
        self.window("main")
    }

    /// Lets the windows work until this holds.
    pub fn until(&self, what: &str, holds: impl Fn() -> bool) {
        let _tells = Tells(&self.agent);
        wait_until(what, || {
            self.cx.run_until_parked();
            // Only what lay there before this look goes in after it: what the look sees at the agent may be older than its answer.
            let lay_there = news::at_the_gate(&self.cx);
            let is_so = only_looks(&holds);
            if !is_so {
                news::lets_in(lay_there, &self.cx);
            }
            is_so
        });
    }

    /// Lets time pass for the windows and the shell.
    pub fn later(&self, time: Duration) {
        self.cx.executor().advance_clock(time);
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

    pub(super) fn show(&self) -> Page {
        drop(self.cx.update(show));
        self.main()
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        self.link().quit();
        // Of two things with one id a click could go to the wrong one when a list moves. This looks at all that the test has drawn.
        if !std::thread::panicking() {
            let same = self.cx.update(gpui::press::twins);
            assert_eq!(same, Vec::<String>::new(), "things to click with one id");
            // An answer that comes when the program is gone would end the test. The end closes what a thread may still wait for.
            news::opens(&self.cx);
            self.cx.quit();
            wait_for_seen("the end of what the test began on other threads", || {
                let runs = under_way();
                self.cx.run_until_parked();
                (runs.is_empty() && under_way().is_empty()).then_some(()).ok_or(runs)
            });
        }
    }
}

/// The last press of a test may still be under way when the test is over.
#[gpui::test]
fn a_test_ends_after_the_work_that_it_began(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let (lets_go, holds) = std::sync::mpsc::channel::<()>();
    let went_on = Rc::new(std::cell::Cell::new(false));
    let notes = went_on.clone();
    stage.until("nothing is under way", || under_way().is_empty());
    let from = stage.cx.update(|cx| {
        // It lets go only when the program ends, as an open dialog does.
        let mut lets_go = Some(lets_go);
        cx.on_app_quit(move |_| {
            drop(lets_go.take());
            std::future::ready(())
        })
        .detach();
        let (from, asked) = (line!(), data::beside(cx, move || Ok(holds.recv().is_err())));
        cx.spawn(async move |cx| {
            let ended = asked.await.unwrap();
            cx.update(|_| notes.set(ended));
        })
        .detach();
        from
    });
    let runs = under_way();
    assert!(runs.len() == 1 && runs[0].contains(&format!("tests.rs:{from}:")), "{runs:?}");
    drop(stage);
    assert!(went_on.get());
}

/// The wait at the end of a test hides nothing that stays for ever.
#[gpui::test]
fn a_handle_that_nobody_drops_still_ends_a_test(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    std::mem::forget(stage.cx.update(|cx| cx.new(|_| ())));
    let ends = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(stage)));
    let why = ends.unwrap_err().downcast::<String>().unwrap();
    assert!(why.contains("leaked handles"), "{why}");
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

// clock: data — the moments are made up; nothing here waits
/// A wait gives up after minutes, and the start still stands in what it says.
#[test]
fn a_long_log_keeps_its_start_and_its_end() {
    let log = |n: u64| -> Vec<_> { (0..n).map(|i| (std::time::Duration::from_secs(i), format!("line {i}"))).collect() };
    let said = both_ends(&log(1000));
    let lines: Vec<&str> = said.lines().collect();
    assert_eq!(lines.len(), 201);
    assert_eq!((lines[0], lines[99]), ("  +0.000 line 0", "  +99.000 line 99"));
    assert_eq!((lines[100], lines[101]), ("  (800 lines are left out)", "  +900.000 line 900"));
    assert_eq!(lines[200], "  +999.000 line 999");
    assert_eq!(both_ends(&log(200)).lines().count(), 200, "nothing is left out");
    assert_eq!(both_ends(&[]), "");
}

/// A wait that gives up says how far the start came.
#[gpui::test]
fn the_report_of_a_wait_names_each_step_of_the_start(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let says = where_it_stands(&stage.agent);
    for step in [
        "the agent runs: yes",
        "starting the agent",
        "Agent lock taken",
        "Agent store open",
        "Agent file read for its build id",
        "Agent endpoint bound",
        "connected to the agent",
    ] {
        assert!(says.contains(step), "{step}: {says}");
    }
    assert_eq!(says.contains("The threads"), cfg!(target_os = "linux"), "{says}");
    stage.agent_goes();
    assert!(where_it_stands(&stage.agent).contains("the agent runs: no, it has ended"));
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
fn quit_ends_the_agent(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    stage.cx.update(windows::quit);
    stage.until("the agent has ended", || !stage.agent.runs());
}

/// Dyno goes on without a window where somebody can find it again: by its icon, and on a Mac also in the Dock.
#[gpui::test]
fn with_an_icon_the_last_window_leaves_dyno_running(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let ends = ends(&stage);
    stage.main().vanish();
    assert_eq!(*ends.lock().unwrap(), 0);
    assert!(stage.agent.runs());
    stage.icon.choose("Open Dyno");
    stage.main();
}

/// Without an icon nobody could find it, so the last window ends it, with the agent that it started.
#[gpui::test]
fn without_an_icon_the_last_window_ends_dyno(cx: &mut TestAppContext) {
    let stage = Stage::without_icons(cx);
    stage.main().vanish();
    stage.until("the agent has ended", || !stage.agent.runs());
}

const SUPERVISED: crate::link::ServiceState = crate::link::ServiceState {
    installed: true,
    supervises: true,
    pending: false,
};

/// Counts how often Dyno begins to end.
pub(super) fn ends(stage: &Stage) -> Arc<Mutex<u32>> {
    let ends = Arc::new(Mutex::new(0));
    let count = ends.clone();
    stage.cx.update(|cx| {
        windows::before_end("the count", cx, move |_, _| {
            *count.lock().unwrap() += 1;
            LastWork {
                limit: END,
                task: gpui::Task::ready(Ok(Ended::Everything)),
                must_end: false,
                if_stays: None,
                if_ends: None,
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
    // The second click comes too early and starts no second stop.
    stage.cx.update(quit_and_stop);
    stage.cx.update(quit_and_stop);
    stage.until("it is said", || stage.main().shows("Dyno may still measure"));
    assert_eq!(*ends.lock().unwrap(), 0, "Dyno stays");
    *stage.login.state.lock().unwrap() = known;
    stage.cx.update(quit_and_stop);
    stage.until("Dyno quits", || *ends.lock().unwrap() == 1);
    let log = crate::testrig::noted(&stage.login.log);
    assert_eq!(log.iter().filter(|l| l.contains("asked how to stop it")).count(), 2, "{log:?}");
}

/// A plain Quit would find the service still at work, leave the agent alone and end Dyno in the middle of the stop.
#[gpui::test]
fn a_plain_quit_waits_for_the_stop_that_runs(cx: &mut TestAppContext) {
    const RUNS: &str = "Dyno stops measuring...";
    let stage = Stage::new(cx);
    let ends = ends(&stage);
    // A message goes only while the person looks.
    let main = stage.main().window();
    stage.cx.update(|cx| main.update(cx, |_, w, _| w.activate_window())).unwrap();
    let system = stage.login.state.clone();
    let known = system.lock().unwrap().clone();
    // The kit tells this only when the program stays after a quit.
    let stayed = Arc::new(Mutex::new(false));
    let note = stayed.clone();
    stage.cx.update(|cx| {
        windows::before_end("whether it stays", cx, move |_, _| {
            let note = note.clone();
            LastWork {
                limit: END,
                task: Task::ready(Ok(Ended::Everything)),
                must_end: false,
                if_stays: Some(Box::new(move |_, _| *note.lock().unwrap() = true)),
                if_ends: None,
            }
        });
    });
    // The system takes its time with the answer.
    let mut answer = system.lock().unwrap();
    stage.cx.update(quit_and_stop);
    stage.until("it is said", || stage.main().shows(RUNS));
    stage.cx.executor().advance_clock(Duration::from_secs(20));
    stage.cx.run_until_parked();
    assert!(stage.main().shows(RUNS), "as long as it runs");
    stage.cx.update(windows::quit);
    stage.cx.run_until_parked();
    *answer = Err("The system did not answer.".into());
    drop(answer);
    // Dyno stays, as after the stop alone, and the next click works.
    stage.until("the stop says it", || stage.main().shows("Dyno may still measure"));
    assert!(!stage.main().shows(RUNS));
    // A quit of its own asks this, and then Dyno ends. The quit after the second stop asks it too, so look before that.
    let asked = || {
        crate::testrig::noted(&stage.login.log)
            .iter()
            .any(|l| l.contains("asked whether it runs"))
    };
    stage.until("the quit is over", || *stayed.lock().unwrap() || asked());
    assert!(!asked(), "a quit of its own");
    assert_eq!(*ends.lock().unwrap(), 1);
    *system.lock().unwrap() = known;
    stage.cx.update(quit_and_stop);
    stage.until("Dyno quits", || *ends.lock().unwrap() == 2);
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
    assert_eq!(
        title(Worked::Done(Ended::Everything), Some(Left::Nothing(quit::AllGone::MADE_UP))),
        "Dyno no longer measures"
    );
    assert_eq!(
        title(Worked::Done(Ended::SomethingRunsOn), Some(Left::TheService)),
        "Dyno shows nothing new"
    );
    assert_eq!(title(Worked::TooLate, None), not_known);
    assert_eq!(title(Worked::Done(Ended::SomethingRunsOn), Some(Left::Perhaps)), not_known);
    let (failed, text) = stays(&Worked::Failed("The agent still answers.".into()), None);
    assert_eq!(failed, not_known);
    assert_eq!(text, "The agent still answers. Quit Dyno and open it again.");
}

/// What the service did after the stop for an update decides over what was true at the stop.
#[test]
fn how_the_service_came_back_decides_what_is_said() {
    let gone = || Some(Left::Nothing(quit::AllGone::MADE_UP));
    let done = || Worked::Done(Ended::Everything);
    let title = |worked, left, back| {
        let (worked, left) = stands(worked, left, back);
        stays(&worked, left).0
    };
    let not_known = "It is not known whether Dyno still measures";
    let no_answer = || Err("dyno.plist cannot be read".to_string());
    for (worked, left, back, says) in [
        (done(), gone(), Ok(true), "Dyno shows nothing new"),
        (done(), gone(), Ok(false), "Dyno no longer measures"),
        (done(), gone(), no_answer(), not_known),
        (Worked::TooLate, None, Ok(true), "Dyno shows nothing new"),
        (Worked::TooLate, None, Ok(false), not_known),
        (Worked::TooLate, gone(), no_answer(), not_known),
        (Worked::Failed("The agent still answers.".into()), None, no_answer(), not_known),
    ] {
        assert_eq!(title(worked, left, back), says);
    }
    let (worked, left) = stands(done(), gone(), no_answer());
    let text = "Dyno stopped measuring for the update, and whether its service measures again is not known. Dyno.plist cannot be read. \
                Quit Dyno and open it again.";
    assert_eq!(stays(&worked, left).1, text);
    // The first reason stays.
    let (worked, left) = stands(Worked::Failed("The agent still answers.".into()), None, no_answer());
    assert!(stays(&worked, left).1.starts_with("The agent still answers."));
}

/// It is opened by its command in the Help menu. The person sees what is in it before it is saved, and the running agent has its part.
#[gpui::test]
fn a_problem_report_holds_what_the_agent_says(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = stage.main();
    pages::commands::tests::runs(&stage, &main, "report a problem");
    stage.until("it is put together", || stage.window("report").shows("agent.txt"));
    assert!(stage.window("report").shows("It answers."));
}

/// Where no window opens, a report can still be written. Another word than that starts Dyno.
#[test]
fn a_report_without_a_window_is_no_start() {
    let of = |word: &str| without_a_window(&[word.to_string()]).map(|code| format!("{code:?}"));
    // Without a name for the file nothing is written.
    assert_eq!(of("--export-diagnostics="), Some(format!("{:?}", ExitCode::FAILURE)));
    assert_eq!(of("--hidden"), None);
}

fn counts() -> dyno_core::power::PowerView {
    counts_until(i64::MAX / 2)
}

fn counts_until(ms: i64) -> dyno_core::power::PowerView {
    use dyno_core::power::idle::{Cause, IdleAction, IdleView};
    dyno_core::power::PowerView {
        idle: IdleView::Countdown {
            action: IdleAction::Sleep,
            deadline: dyno_core::time::Timestamp(ms),
            cause: Cause::Idle,
        },
        ..Default::default()
    }
}

/// The system shows it too, although the window is in front: it may be on another screen.
#[gpui::test]
fn a_countdown_stands_in_the_window_until_it_is_over(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let title = "Dyno is about to sleep";
    stage.shell().power_changed(counts());
    stage.until("it is said", || stage.main().shows(title));
    let shown = stage.toasts();
    assert_eq!(shown, [title]);
    stage.shell().power_changed(Default::default());
    stage.until("it is over", || !stage.main().shows(title));
}

/// The agent plans `action`, and its time comes. Nothing of this computer is asked: the agent's power is a stand-in.
pub(crate) fn plans(stage: &Stage, action: dyno_core::power::idle::IdleAction) -> Arc<dyno_agent::agent::Shared> {
    use dyno_core::power::timed::{Repeat, TimedAction};
    let shared = stage.agent.shared();
    {
        let mut core = shared.core.lock().unwrap();
        core.settings.power.timed.enabled = true;
        core.settings.power.timed.entries = vec![TimedAction::new(7, action, 12 * 60, Repeat::Daily)];
    }
    shared.power.configure_idle(&shared);
    let next = shared.power.view().timed.entries[0].next_at.unwrap();
    shared.power.skew_clock(next.since(dyno_agent::agent::now()));
    shared.power.idle_tick(&shared);
    shared
}

/// Lets a minute pass for the agent.
fn a_minute_passes(shared: &Arc<dyno_agent::agent::Shared>) {
    for _ in 0..13 {
        shared.power.skew_clock(5_000);
        shared.power.idle_tick(shared);
    }
}

pub(crate) fn ended(shared: &dyno_agent::agent::Shared) -> Option<dyno_core::power::timed::TimedEnd> {
    shared.power.view().timed.entries[0].last_run.as_ref().map(|run| run.end)
}

/// With every window closed a window opens for the warning of a shutdown. Only then the agent goes on.
#[gpui::test]
fn a_window_opens_for_the_warning_of_a_shutdown(cx: &mut TestAppContext) {
    use dyno_core::power::idle::IdleAction;
    use dyno_core::power::timed::TimedEnd;
    let stage = Stage::new(cx);
    stage.main().vanish();
    let shared = plans(&stage, IdleAction::ShutDown);
    stage.until("a window shows the warning", || {
        stage.cx.read(|cx| windows::get("main", cx).is_some()) && stage.main().shows("Dyno is about to shut down")
    });
    stage.until("the agent knows that it stands there", || {
        stage.cx.executor().advance_clock(Duration::from_millis(500));
        shared.power.countdown_is_shown()
    });
    a_minute_passes(&shared);
    assert_eq!(ended(&shared), Some(TimedEnd::Asked));
}

/// A window that is open behind another program's comes to the front with it.
#[gpui::test]
fn the_window_comes_to_the_front_for_the_warning_of_a_shutdown(cx: &mut TestAppContext) {
    use dyno_core::power::idle::IdleAction;
    let stage = Stage::new(cx);
    let main = stage.main();
    let is_in_front = || stage.cx.read(|cx| cx.active_window()) == Some(main.window());
    gpui::VisualTestContext::from_window(main.window(), &stage.cx).deactivate_window();
    stage.cx.run_until_parked();
    assert!(!is_in_front());
    plans(&stage, IdleAction::ShutDown);
    stage.until("it is in front", is_in_front);
}

/// Without a window nobody could be warned, and the agent doesn't shut down. The other window has no room for messages, and keeps Dyno going.
#[gpui::test]
fn without_a_window_there_is_no_shutdown(cx: &mut TestAppContext) {
    use dyno_core::power::idle::IdleAction;
    use dyno_core::power::timed::TimedEnd;
    let stage = Stage::new(cx);
    drop(
        stage
            .cx
            .update(|cx| windows::show("bare", WindowOptions::default(), cx, |_, cx| cx.new(|_| Bare))),
    );
    stage.cx.run_until_parked();
    stage.main().vanish();
    stage.cx.update(warning::no_window_opens);
    let shared = plans(&stage, IdleAction::ShutDown);
    stage.until("the system shows it", || stage.toasts() == ["Dyno is about to shut down"]);
    stage.cx.executor().advance_clock(Duration::from_secs(5));
    stage.cx.run_until_parked();
    assert_eq!(stage.cx.read(warning::said), 0, "the agent is not told");
    a_minute_passes(&shared);
    assert_eq!(ended(&shared), Some(TimedEnd::NotShown));
}

struct Bare;

impl Render for Bare {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// The screen is off or locked, or another window covers Dyno: the countdown stands there all the same.
#[gpui::test]
fn a_window_that_the_system_calls_hidden_is_enough_for_a_shutdown(cx: &mut TestAppContext) {
    use dyno_core::power::idle::IdleAction;
    use dyno_core::power::timed::TimedEnd;
    let stage = Stage::new(cx);
    gpui::VisualTestContext::from_window(stage.main().window(), &stage.cx).simulate_visibility_change(gpui::WindowVisibility::Hidden);
    let shared = plans(&stage, IdleAction::ShutDown);
    stage.until("the agent knows that it stands there", || {
        stage.cx.executor().advance_clock(Duration::from_millis(500));
        shared.power.countdown_is_shown()
    });
    assert!(stage.cx.read(warning::said) > 0);
    a_minute_passes(&shared);
    assert_eq!(ended(&shared), Some(TimedEnd::Asked));
}

/// Sleep keeps the open work: the system's message is enough, and no window jumps up.
#[gpui::test]
fn no_window_opens_for_the_warning_of_sleep(cx: &mut TestAppContext) {
    use dyno_core::power::idle::IdleAction;
    use dyno_core::power::timed::TimedEnd;
    let stage = Stage::new(cx);
    stage.main().vanish();
    let shared = plans(&stage, IdleAction::Sleep);
    stage.until("the system shows it", || stage.toasts() == ["Dyno is about to sleep"]);
    stage.cx.executor().advance_clock(Duration::from_secs(1));
    stage.cx.run_until_parked();
    assert!(stage.cx.read(|cx| windows::get("main", cx).is_none()));
    assert!(!shared.power.countdown_is_shown());
    a_minute_passes(&shared);
    assert_eq!(ended(&shared), Some(TimedEnd::Asked));
}

/// A service goes on measuring after Quit, but nobody could cancel the countdown any more. So it ends, and is told as not carried out.
#[gpui::test]
fn a_quit_calls_off_the_countdown_that_a_service_would_carry_out(cx: &mut TestAppContext) {
    use dyno_core::power::idle::IdleAction;
    use dyno_core::power::timed::TimedEnd;
    for action in [IdleAction::Sleep, IdleAction::ShutDown] {
        let serves = |_: &std::path::Path, login: &FakeLogin| *login.state.lock().unwrap() = Ok(SUPERVISED);
        let stage = Stage::made(cx, true, &serde_json::json!({}), serves, None);
        let shared = plans(&stage, action);
        stage.until("the countdown runs", || ended(&shared) == Some(TimedEnd::Began));
        stage.cx.update(windows::quit);
        stage.until("it is called off", || ended(&shared) == Some(TimedEnd::Missed));
        assert!(stage.agent.runs(), "the service goes on");
    }
}

/// The button of the message ends the countdown in the agent, not only on the screen.
#[gpui::test]
fn the_button_of_the_warning_stops_the_shutdown(cx: &mut TestAppContext) {
    use dyno_core::power::idle::IdleAction;
    use dyno_core::power::timed::TimedEnd;
    let stage = Stage::new(cx);
    let main = stage.main();
    let shared = plans(&stage, IdleAction::ShutDown);
    stage.until("it is said", || main.shows("Dyno is about to shut down"));
    main.click("Don't do it");
    stage.until("the agent has stopped it", || ended(&shared) == Some(TimedEnd::Cancelled));
}

/// Nobody may believe that the computer stays on when it doesn't.
#[gpui::test]
fn a_countdown_that_could_not_be_stopped_is_said(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    stage.shell().power_changed(counts());
    stage.until("it is said", || stage.main().shows("Dyno is about to sleep"));
    stage.link().quit();
    stage.main().click("Don't do it");
    stage.until("it may go on", || {
        ["The countdown may go on", "The countdown may go on (×2)"]
            .iter()
            .any(|t| stage.main().shows(t))
    });
    let shown = stage.toasts();
    let last = shown.last().unwrap();
    assert_eq!(last, "The countdown may go on", "the click may have come from the system's message");
}

/// Two actions can be due at the same time. When the person stops the first after a few seconds, the other one counts, and with Dyno only in
/// the tray the system's message is all there is to see.
#[gpui::test]
fn the_system_shows_every_countdown(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    for ends in [1_000_000, 2_000_000] {
        let shown = stage.toasts().len();
        stage.shell().power_changed(counts_until(ends));
        stage.until("the system shows it", || stage.toasts().len() > shown);
        stage.shell().power_changed(Default::default());
    }
}

/// There is one way to the person, and it knows whether the system shows a message too: not while Dyno's window is in front, unless it is
/// critical, and as an alarm's switch says.
#[gpui::test]
fn the_system_shows_what_the_person_does_not_see(cx: &mut TestAppContext) {
    use paddock_health::notify::os::OsLevel::{All, Off};
    use NoticeSeverity::{Critical, Info, Warning};
    let stage = Stage::new(cx);
    let front = stage.cx.read(|cx| data::link(cx).read(cx).front());
    let post = |cause: &'static str, severity, system| {
        let mut notice = NewNotice::new(cause, "x", severity, cause, NoticeScope::App);
        notice.system = system;
        front.post(notice);
        stage.cx.run_until_parked();
    };
    let main = stage.main().window();
    stage.cx.update(|cx| main.update(cx, |_, w, _| w.activate_window())).unwrap();
    stage.cx.run_until_parked();
    post("seen", Warning, None);
    post("critical", Critical, None);
    post("a critical alarm, switched off", Critical, Some(Off));
    stage.main().vanish();
    post("a job is done", Info, None);
    post("an alarm", Info, Some(All));
    post("an alarm, switched off", Warning, Some(Off));
    let shown = stage.toasts();
    assert_eq!(shown, ["critical", "an alarm"]);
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

/// A person learns here what goes on after Quit: a planned sleep comes only while something of Dyno runs.
#[gpui::test]
fn the_settings_say_what_ends_when_dyno_quits(cx: &mut TestAppContext) {
    for os in ["macos", "linux"] {
        let says = super::what_quitting_ends(os, false);
        assert!(
            says.contains("goes on measuring after you quit it, and planned sleep still comes"),
            "{says}"
        );
        assert!(says.contains("Without it, both stop"), "{says}");
    }
    let says = super::what_quitting_ends("windows", false);
    let image = super::what_quitting_ends("linux", true);
    for says in [says, image] {
        assert!(
            says.contains("planned sleep doesn't come until you open it again") && !says.contains("goes on"),
            "{says}"
        );
    }
    let stage = Stage::new(cx);
    let page = at_login_settings(&stage);
    let says = super::what_quitting_ends(std::env::consts::OS, false);
    assert!(page.shows(&format!("{} {says}", gpui::text::t("login-about"))));
}

/// The next start, with Dyno's setting on. What the Task Manager switched off stays off, and the page says so. An entry that is gone comes back
/// on Windows, where cleaners take it; elsewhere it stays away.
#[gpui::test]
fn the_next_start_respects_what_the_system_switched_off(cx: &mut TestAppContext) {
    use crate::login::LoginSystem;
    use paddock_desktop::login::State;
    let comes_back = if cfg!(windows) { State::On } else { State::Off };
    for (found, made, then) in [
        (State::SwitchedOff, State::SwitchedOff, State::SwitchedOff),
        (State::Off, State::On, comes_back),
    ] {
        let stage = Stage::after(cx, |data, login| {
            crate::testrig::at_login(data);
            // The first run was long ago.
            let marker = login.first_run_marker().unwrap();
            login.system(None).write(&marker, "done").unwrap();
            let mut item = login.item.now();
            (item.state, item.made) = (Ok(found), made);
        });
        stage.until("the entry is as it should be", || stage.login.item.now().state == Ok(then));
        assert!(says_it_starts_at_login(&stage));
        assert!(!changes(&stage).iter().any(|c| c.starts_with("service")), "nobody asked for it");
        drop(stage.cx.update(settings::show));
        let page = stage.window("settings");
        page.click(paddock_desktop::login::SECTION);
        stage.cx.run_until_parked();
        assert_eq!(page.shows(&gpui::text::t("login-switched-off")), then == State::SwitchedOff);
        page.vanish();
        stage.main().vanish();
    }
}

/// The person switched it off in the system's own settings while Dyno runs. Dyno shows that, leaves it so, and the switch still works although
/// Dyno's setting says "on" already.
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
const REFUSED: &str = "Your settings are saved, but Dyno could not be added to the login items: the system said no.";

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

/// The page is there with the tools that ask this Dyno's own agent, and everything is off.
#[gpui::test]
fn ai_access_offers_dynos_tools_and_is_off(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    drop(stage.cx.update(|cx| settings::show_at(ai_access::SECTION, cx)));
    let page = stage.window("settings");
    page.resize(1000.0, 3000.0);
    stage.until("it is read", || page.shows("AI access is off"));
    assert!(page.shows("tool-power_state") && page.shows("action-wake_device"));
    assert!(page.shows("Nothing listens, because AI access is off."));
}

/// The menu bar of macOS names the whole app; the title bar elsewhere and the icon's menu say it with one text.
#[test]
fn quit_in_the_menu_is_named_as_each_system_does_it() {
    assert_eq!(quit_in_the_menu(true), "Quit Dyno");
    assert_eq!(quit_in_the_menu(false), "Quit Dyno");
}

/// Updates, past messages and "Prepare removal" were each missed once: the kit had them, the sample used them, and Dyno didn't.
#[test]
fn dyno_uses_all_of_the_kit_that_the_sample_uses() {
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let left_out = [
        ("dock", "Dyno has pages, and no panels to move"),
        ("frame::Activity", "one list of pages at the side, and no places above it"),
        ("health::List", "the bar at the bottom shows the faults"),
        ("jobs::List", "the bar at the bottom shows the work that runs"),
        ("jobs::Kind", "the agent says what each work is"),
        ("app::Open", "Dyno opens no files"),
        ("dialogs::form", "Dyno's own dialogs bring their fields"),
        (
            "save::save",
            "the agent writes the file, so only the place is asked: save::ask_where",
        ),
        ("settings::change_look", "the look is chosen in the settings"),
        ("tray::MAX_ITEMS", "the agent keeps the list of items, with its own limit"),
        ("health::Cause", "taken from paddock-health"),
        ("health::RepairAction", "taken from paddock-health"),
        ("health::ServiceSpec", "taken from paddock-health"),
        ("jobs::JobRegistry", "taken from paddock-jobs"),
        ("report::AppInfo", "taken from paddock-diag"),
    ];
    paddock_desktop::same_as_sample::check(&source, &left_out).unwrap_or_else(|faults| panic!("{faults}"));
}

/// Dyno's messages in a run of the program with this folder, and the page that shows them.
fn a_run(cx: &TestAppContext, home: &std::path::Path, args: &[&str]) -> (TestAppContext, Page) {
    use paddock_env::{AppDirs, AppId, MapVars, Os};
    let app = AppId::new(names::SHORT, names::NAME).unwrap();
    let vars = MapVars::new().with("DYNO_HOME", home);
    let dirs = AppDirs::resolve(&app, Os::current(), &vars, None, true).unwrap();
    let asked = paddock_desktop::instance::Asked {
        args: args.iter().map(ToString::to_string).collect(),
        folder: None,
    };
    let program = Program::begin(&spec(), dirs, &asked, Duration::ZERO, || None).unwrap().unwrap();
    let cx = test_support::start(cx, Look::new(Accent::MAGENTA), |cx| {
        cx.set_global(program);
        let (watched, _) = health::watched(vec![]).unwrap();
        let faults = cx.new(|cx| health::Health::new(watched, health::Program::default(), cx));
        start_notices(&faults, Arc::<FakeToaster>::default(), cx);
        drop(windows::show("messages", WindowOptions::default(), cx, |_, cx| {
            let page = cx.new(pages::messages::Messages::new);
            cx.new(|_| Alone(page))
        }));
    });
    cx.run_until_parked();
    let window = cx.read(|cx| windows::get("messages", cx)).unwrap();
    let page = Page::new("messages", window, &cx);
    (cx, page)
}

fn told(cause: &str, title: &'static str) -> NewNotice {
    NewNotice::new(cause, "test", NoticeSeverity::Info, title, NoticeScope::App)
}

/// Dyno 1.1.0 kept its own settings in a file of the same name and place, and its uninstaller may leave them there.
#[test]
fn a_settings_file_of_dyno_1_1_0_is_kept_aside_and_the_defaults_hold() {
    let home = paddock_testkit::private_tempdir().unwrap();
    let file = home.path().join("settings.json");
    let theirs = r#"{"version":1,"launchAtLogin":true,"sampling":{"foregroundMs":1000},"retention":{"rawHours":24}}"#;
    std::fs::write(&file, theirs).unwrap();
    let settings = paddock_desktop::settings::store::Settings::open(file.clone());
    let problem = settings.overview().problem.expect("the person is told");
    let kept = problem.kept_as.expect("nothing is deleted");
    assert_eq!(std::fs::read_to_string(home.path().join(&kept)).unwrap(), theirs);
    assert!(!file.exists(), "the next save writes a new one");
}

/// What a person removed stays gone. A message about something that was under way ends with the program that did it.
#[gpui::test]
fn the_messages_come_back_after_a_restart_and_never_in_safe_mode(cx: &mut TestAppContext) {
    let home = paddock_testkit::private_tempdir().unwrap();
    let (first, page) = a_run(cx, home.path(), &[]);
    first.update(|cx| {
        notices::post(told("a", "The first"), cx);
        notices::post(told("b", "The second"), cx);
        notices::post(told(&format!("{}.5", crate::shell::COUNTDOWNS[0]), "Dyno will sleep"), cx);
        notices::post(told(STOPS, "Dyno stops measuring..."), cx);
        notices::post(told(STAYED, "Dyno no longer measures"), cx);
    });
    first.run_until_parked();
    assert!(page.shows("The first") && page.shows("Dyno will sleep"));
    page.click("list-remove-1");
    first.quit();
    first.run_until_parked();
    // The place of the running program is free again.
    drop((page, first));
    let shows = |args: &[&str]| {
        let (cx, page) = a_run(cx, home.path(), args);
        let all = [
            "The first",
            "The second",
            "Dyno will sleep",
            "Dyno stops measuring...",
            "Dyno no longer measures",
        ];
        let shown = all.map(|title| page.shows(title));
        cx.quit();
        cx.run_until_parked();
        shown
    };
    assert_eq!(shows(&["--safe-mode"]), [false; 5]);
    assert_eq!(shows(&[]), [false, true, false, false, false]);
}

// clock: data — the windows' clock stands still until the test moves it
/// A message goes from its corner after a few seconds. The person can read it later, also when no window was open.
#[gpui::test]
fn a_message_that_went_can_be_read_again(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = stage.main();
    stage.cx.update(|cx| notices::post(told("a", "Saved the report"), cx));
    stage.cx.run_until_parked();
    assert!(main.shows("mark-messages"), "a message waits for somebody who sees it");
    stage.cx.update(|cx| windows::to_front("main", cx));
    stage.cx.run_until_parked();
    assert!(main.shows("Saved the report"));
    stage.later(Duration::from_secs(60));
    stage.cx.run_until_parked();
    assert!(!main.shows("Saved the report") && !main.shows("mark-messages"), "it was seen");
    main.click("messages");
    assert!(main.shows("page-messages") && main.shows("Saved the report"));
    main.vanish();
    let faults = stage.cx.read(|cx| cx.global::<Dyno>().health.clone());
    let list = stage.cx.read(|cx| messages(&faults, cx)).list.expect("a place with the list");
    stage.cx.update(|cx| list(cx));
    stage.cx.run_until_parked();
    assert!(stage.main().shows("page-messages"));
}

/// Whoever is in safe mode finds the way out where the way in was.
#[gpui::test]
fn the_menu_leads_into_safe_mode_and_back(cx: &mut TestAppContext) {
    let home = paddock_testkit::private_tempdir().unwrap();
    for (args, label) in [(&[][..], "Restart in safe mode"), (&["--safe-mode"], "Restart as usual")] {
        let (cx, _) = a_run(cx, home.path(), args);
        cx.update(|cx| {
            menus(cx).unwrap();
            let menus = cx.get_menus().unwrap();
            let here = |item: &gpui::OwnedMenuItem| matches!(item, gpui::OwnedMenuItem::Action { name, .. } if name == label);
            assert!(menus[0].items.iter().any(here), "{label}");
        });
        cx.quit();
        cx.run_until_parked();
    }
}

#[gpui::test]
fn the_settings_have_the_log(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    drop(stage.cx.update(|cx| settings::show_at(logging::SECTION, cx)));
    let window = stage.window("settings");
    for field in ["level", "maxFileMb", "keepFiles"] {
        assert!(window.shows(&format!("{}.{field}", logging::SECTION)), "{field}");
    }
}

/// The agent finds what was chosen in the window's settings.
#[gpui::test]
fn the_agent_takes_over_how_much_is_logged(cx: &mut TestAppContext) {
    let home = paddock_testkit::private_tempdir().unwrap();
    let (cx, _page) = a_run(cx, home.path(), &[]);
    let config = cx.update(|cx| {
        start_settings(NewVersions::none().unwrap().section(), cx).unwrap();
        drop(settings::change(logging::SECTION, serde_json::json!({"level": "debug"}), cx));
        cx.global::<Program>().dirs.config().to_owned()
    });
    cx.run_until_parked();
    let level = |folder: &str| dyno_agent::logging::chosen(&config.join(folder)).level;
    assert_eq!(level(names::AGENT_FOLDER), paddock_log::LogLevel::Debug);
    assert_eq!(level("elsewhere"), paddock_log::LogLevel::Info, "a folder that a variable names");
}

/// "Prepare removal", up to its end.
fn prepares_removal(stage: &Stage, page: &Page) {
    stage.until("it can be pressed", || page.shows("removal-prepare"));
    page.click("removal-prepare");
    stage.cx.run_until_parked();
    let asks = stage
        .cx
        .read(|cx| paddock_desktop::dialogs::blocking(page.window().window_id(), cx));
    Page::new("dialog", asks.expect("a question"), &stage.cx).click("prepare");
    stage.cx.run_until_parked();
}

/// Whoever puts Dyno in the Trash finds nothing of it that still starts or runs. The helper goes first, because only the agent can remove it.
#[gpui::test]
fn before_dyno_goes_it_takes_away_what_it_set_up(cx: &mut TestAppContext) {
    use crate::testrig::{Is, MadeUpHelper};
    let stage = Stage::new(cx);
    let (helper, answer) = MadeUpHelper::new(Is::On);
    stage.agent_goes();
    stage.agent.helper_is(helper.clone());
    stage.next_agent();
    let page = at_login_settings(&stage);
    page.click("login-switch");
    stage.until("it is on", || stage.login.item.now().state == Ok(paddock_desktop::login::State::On));
    let before = changes(&stage).len();
    page.click(paddock_desktop::removal::SECTION);
    // The system ends the agent with its service.
    let (agent, running) = (stage.agent.refuses.clone(), stage.agent.clone());
    *stage.login.ends.lock().unwrap() = Some(Box::new(move || {
        agent.store(true, Ordering::SeqCst);
        running.finish(Duration::ZERO);
    }));
    // What the person will say to the system. A test's background work runs on its own thread, so it can't answer in between.
    answer.send(Err("You chose Cancel, so the helper is still there.".into())).unwrap();
    prepares_removal(&stage, &page);
    assert_eq!(changes(&stage)[before..], ["service uninstall", "app item false"]);
    let agent_waits = format!("The agent: {}", gpui::text::t("removal-waits"));
    let said = format!("The helper: You chose Cancel, so the helper is still there.\n{agent_waits}");
    assert!(
        page.shows(&said) && !page.shows("removal-quit"),
        "the helper was asked before the agent ended"
    );
    stage.next_agent();
    answer.send(Ok(())).unwrap();
    prepares_removal(&stage, &page);
    assert!(page.shows("removal-quit") && !stage.agent.runs());
    assert_eq!(helper.prompts.load(Ordering::SeqCst), 2);
}

/// As in an AppImage, which has no helper.
#[gpui::test]
fn where_there_is_no_helper_the_removal_ends_too(cx: &mut TestAppContext) {
    use dyno_core::helper_wire::HelperState;
    let stage = Stage::new(cx);
    let helper = stage.link().call(Request::HelperStatus).unwrap();
    assert!(matches!(helper, Reply::HelperStatus(s) if s.state == HelperState::NotIncluded));
    let page = at_login_settings(&stage);
    page.click(paddock_desktop::removal::SECTION);
    prepares_removal(&stage, &page);
    assert!(page.shows("removal-quit") && !stage.agent.runs());
}

/// Two builds of one version, a rehearsal and the release, look different in the About window.
#[test]
fn about_names_the_commit_of_the_build() {
    let facts = about(Some("0123abcd"), Arc::new(RecordStore::new(None))).unwrap();
    assert_eq!(facts.info().commit.as_deref(), Some("0123abcd"));
}
