//! The link's tests. The unit tests of the pure parts and of the process launcher are the old ones; the integration tests
//! (the old 28 link tests are the specification of behaviour, ADR 0025 section 6) drive an `AgentLink` over the fake platform
//! and wait on the transitions it publishes, never on a flag and never on a sleep.

use super::machine::Phase;
use super::*;
use dyno_agent::Running;
use dyno_platform::fake::{process, Fake};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::Condvar;
use std::time::Instant;

#[test]
fn only_saving_the_inventory_waits_minutes_and_every_job_request_is_quick() {
    use dyno_core::issues::IssuesQuery;
    use dyno_core::jobs::JobSpec;
    for job in [
        Request::StartJob {
            spec: JobSpec::RescanIssues {
                query: IssuesQuery::default(),
            },
        },
        Request::Jobs,
        Request::CancelJob { id: 1 },
        Request::JobResult { id: 1 },
    ] {
        assert_eq!(timeout_for(&job), REQUEST_TIMEOUT, "{job:?}");
    }
    assert_eq!(timeout_for(&Request::Settings), REQUEST_TIMEOUT);
    assert_eq!(
        timeout_for(&Request::SaveInventoryReport {
            path: "/x.md".into(),
            format: dyno_core::extras::software::InventoryFormat::Markdown
        }),
        EXTRAS_TIMEOUT
    );
}

/// An answer of another kind is an error that names both, never silence.
#[test]
fn an_answer_of_another_kind_names_what_was_asked_and_what_came() {
    let agent = crate::testrig::Scripted::new(|_| Some(Reply::Ok));
    let settings = |reply| match reply {
        Reply::Settings(settings) => Some(settings),
        _ => None,
    };
    let e = ask_for(&*agent, Request::Settings, settings).unwrap_err();
    assert!(e.message.contains("(Ok for Settings). Restart Dyno."), "{}", e.message);
    assert!(ask_for(&*agent, Request::Settings, |reply| matches!(reply, Reply::Ok).then_some(())).is_ok());
}

fn disc(version: &str, protocol: u32) -> Discovery {
    Discovery {
        endpoint: "e".into(),
        token: "00".into(),
        pid: 1,
        started: 0,
        version: version.into(),
        protocol,
        build: String::new(),
    }
}

/// [`disc`] of another build of the same version.
fn disc_built(version: &str, build: &str) -> Discovery {
    Discovery {
        build: build.into(),
        ..disc(version, 1)
    }
}

#[test]
fn the_discovery_file_names_the_build_not_only_the_version() {
    use dyno_agent::build_id::build_key;
    let key = build_key("1.1.0", "aaaa");
    assert_eq!(plan(Some(&disc_built("1.1.0", "aaaa")), &key, 1), Plan::Connect);
    assert_eq!(
        plan(Some(&disc_built("1.1.0", "bbbb")), &key, 1),
        Plan::Replace,
        "same version, another build"
    );
    assert_eq!(
        plan(Some(&disc("1.1.0", 1)), &key, 1),
        Plan::Replace,
        "an older agent wrote no build id"
    );
    assert_eq!(
        plan(Some(&disc_built("1.0.0", "aaaa")), &key, 1),
        Plan::Connect,
        "the build is the file on disk: another version of that file is still the agent the app would start"
    );
    assert_eq!(plan(Some(&disc_built("1.1.0", "aaaa")), &key, 2), Plan::Replace, "another protocol");
    assert_eq!(
        plan(Some(&disc_built("1.1.0", "bbbb")), "1.1.0", 1),
        Plan::Connect,
        "an app that could not read its agent file judges by version alone"
    );
}

#[test]
fn the_discovery_file_decides_what_to_do() {
    assert_eq!(plan(None, "0.1.0", 1), Plan::Spawn);
    assert_eq!(plan(Some(&disc("0.1.0", 1)), "0.1.0", 1), Plan::Connect);
    assert_eq!(
        plan(Some(&disc("0.0.9", 1)), "0.1.0", 1),
        Plan::Replace,
        "an older agent is replaced"
    );
    assert_eq!(plan(Some(&disc("0.1.0", 2)), "0.1.0", 1), Plan::Replace, "another protocol too");
}

#[test]
fn backoff_grows_then_caps() {
    let secs: Vec<u64> = (0..7).map(|n| backoff(n).as_secs()).collect();
    assert_eq!(secs, [1, 2, 4, 8, 15, 15, 15]);
    assert_eq!(state_after_failures(1), AgentState::Restarting);
    assert_eq!(state_after_failures(FAILED_AFTER), AgentState::Failed);
}

/// The [`Launcher`] contract (ports.rs), the same for every launcher: nothing before a launch, one agent at a time with its pid,
/// a quit ends it and nothing starts after `close`. `starts` counts the agents started.
fn contract_one_agent_then_quit(l: &dyn Launcher, starts: &dyn Fn() -> usize) {
    assert_eq!(l.child(), Child::None, "nothing before a launch");
    l.launch().unwrap();
    let Child::Running { pid } = l.child() else {
        panic!("not running after a launch: {:?}", l.child())
    };
    l.launch().unwrap();
    assert_eq!(starts(), 1, "a second agent was started while the first runs");
    assert_eq!(l.child(), Child::Running { pid });
    l.close();
    l.finish(Duration::from_millis(200));
    assert!(matches!(l.child(), Child::Exited { .. }), "ended by the quit: {:?}", l.child());
    assert!(l.launch().is_err(), "a closed launcher starts nothing");
    assert_eq!(starts(), 1);
}

/// The contract's exit: an agent that exits with a code (3: another agent holds the data folder) is reported with it, also when
/// asked again. `exits` makes the agent exit (a script that exits by itself needs nothing).
fn contract_exit_code_is_reported(l: &dyn Launcher, exits: &dyn Fn(i32)) {
    let code = dyno_agent::cli::EXIT_ALREADY_RUNNING;
    l.launch().unwrap();
    exits(code);
    let mut state = l.child();
    // A real child exits on its own; its exit is what is waited on (a condition, not a time). The guard only turns a hang into
    // a failure with a message (a script that never exits); it is not a timing assertion.
    let guard = Instant::now() + Duration::from_secs(60);
    while matches!(state, Child::Running { .. } | Child::None) {
        assert!(Instant::now() < guard, "hang guard: the agent never exited ({state:?})");
        std::thread::sleep(Duration::from_millis(10));
        state = l.child();
    }
    assert_eq!(state, Child::Exited { code: Some(code) });
    assert_eq!(l.child(), Child::Exited { code: Some(code) }, "the exit is remembered");
}

/// A stand-in agent program (the testkit's) that ignores `run` and does what the test says.
#[cfg(unix)]
fn agent(dir: &std::path::Path, name: &str, actions: paddock_testkit::Actions) -> std::path::PathBuf {
    paddock_testkit::StandIn::new(dir, name)
        .answers(actions)
        .install()
        .unwrap()
        .program()
        .to_path_buf()
}

#[cfg(unix)]
#[test]
fn the_process_launcher_keeps_the_launcher_contract() {
    let dir = paddock_testkit::private_tempdir().unwrap();
    let exe = agent(
        dir.path(),
        "slow-agent",
        paddock_testkit::Actions::new().sleeps(std::time::Duration::from_secs(120)),
    );
    let starts = Arc::new(AtomicUsize::new(0));
    let counted = starts.clone();
    let l = ProcessLauncher::new(move || {
        counted.fetch_add(1, Ordering::SeqCst);
        Ok(exe.clone())
    });
    contract_one_agent_then_quit(&l, &|| starts.load(Ordering::SeqCst));
    let code = dyno_agent::cli::EXIT_ALREADY_RUNNING;
    let exe = agent(dir.path(), "refused-agent", paddock_testkit::Actions::new().exit(code));
    contract_exit_code_is_reported(&ProcessLauncher::new(move || Ok(exe.clone())), &|_| {});
    assert_eq!(ProcessLauncher::new(|| Err("x".into())).via(), "child");
}

/// The agent lives on after the app: it gets the session's variables and no credential. A stand-in is started, with Windows' real creation
/// flags there.
#[test]
fn the_process_launcher_gives_the_agent_the_session_and_no_credential() {
    let dir = paddock_testkit::private_tempdir().unwrap();
    let agent = paddock_testkit::StandIn::new(dir.path(), "env-agent")
        .records_env(&["DYNO_TEST_PLANTED_TOKEN", "DYNO_TEST_SETTING"])
        .install()
        .unwrap();
    let mut env = paddock_testkit::env_lock();
    env.set("DYNO_TEST_PLANTED_TOKEN", "planted-dummy");
    env.set("DYNO_TEST_SETTING", "1");
    let exe = agent.program().to_path_buf();
    let l = ProcessLauncher::new(move || Ok(exe.clone()));
    l.launch().unwrap();
    let call = paddock_testkit::wait::wait_for("the stand-in agent's record", || agent.invocations().ok()?.into_iter().next());
    l.finish(std::time::Duration::from_secs(30));
    assert_eq!(call.args, ["run"]);
    let seen: Vec<_> = call.env.iter().map(|(k, v)| (k.as_str(), v.as_deref())).collect();
    assert_eq!(seen, [("DYNO_TEST_PLANTED_TOKEN", None), ("DYNO_TEST_SETTING", Some("1"))]);
}

#[test]
fn the_launchd_launcher_keeps_the_launcher_contract() {
    // conformance: abs-path — a path of another system as text; nothing here asks this system about it
    let exe = std::path::PathBuf::from("/Applications/Dyno.app/Contents/MacOS/paddock-dyno-agent");
    let fake = launchd::fake::Launchd::new();
    contract_one_agent_then_quit(&fake.launcher(exe.clone()), &|| fake.bootstraps() as usize);
    let fake = launchd::fake::Launchd::new();
    contract_exit_code_is_reported(&fake.launcher(exe), &|code| fake.exit(Some(code)));
}

/// Dyno 1.0.0 on macOS 27.2: the app's fallback agent was its child and the kernel showed it only its own sockets (ADR 0026
/// amendment). On macOS the app starts its agent through launchd; Linux and Windows keep the child process.
#[test]
fn macos_starts_the_apps_agent_through_launchd_and_the_others_as_a_child() {
    assert_eq!(launch_route("macos"), LaunchRoute::Launchd);
    assert_eq!(launch_route("linux"), LaunchRoute::Child);
    assert_eq!(launch_route("windows"), LaunchRoute::Child);
}

#[test]
fn quitting_stops_only_an_agent_this_app_started_without_a_service() {
    assert!(stop_agent_on_quit(true, false));
    assert!(!stop_agent_on_quit(true, true), "a service keeps its agent");
    assert!(!stop_agent_on_quit(false, false), "an agent somebody else started stays");
    assert!(!stop_agent_on_quit(false, true));
}

#[test]
fn the_connection_asks_for_the_most_any_window_wants() {
    let mut v = DetailVotes::default();
    // With no window open the app used to ask for the summary, so the agent read the process table every 2 s for the menu
    // bar icons alone (docs/benchmarks.md 2026-11-03); the tray level keeps their numbers without the table.
    assert_eq!(
        v.effective(),
        LiveDetail::Tray,
        "the tray needs the system numbers, not the process table"
    );
    v.set("main", LiveDetail::Processes);
    v.set("tray", LiveDetail::Summary);
    assert_eq!(v.effective(), LiveDetail::Processes);
    v.remove("main");
    assert_eq!(v.effective(), LiveDetail::Summary);
    v.remove("tray");
    assert_eq!(v.effective(), LiveDetail::Tray);
}

// An agent older than the tray level cannot read `Subscribe { tray }` and answers "could not read that request": the link
// then asks for the summary that agent understood, instead of keeping whatever it had before (the processes, perhaps).
#[test]
fn an_older_agent_that_cannot_read_the_tray_level_gets_the_summary() {
    let unreadable = CommandError::new(ErrorCode::BadRequest, "Dyno could not read that request.");
    assert_eq!(older_agent_fallback(LiveDetail::Tray, &unreadable), Some(LiveDetail::Summary));
    assert_eq!(older_agent_fallback(LiveDetail::Summary, &unreadable), None);
    let down = CommandError::new(ErrorCode::Timeout, "The agent did not answer in time.");
    assert_eq!(older_agent_fallback(LiveDetail::Tray, &down), None);
}

#[test]
fn the_agent_program_is_next_to_the_app_or_overridden() {
    let dir = paddock_testkit::private_tempdir().unwrap();
    let app = dir.path().join("paddock-dyno");
    let name = if cfg!(windows) {
        "paddock-dyno-agent.exe"
    } else {
        "paddock-dyno-agent"
    };
    assert!(agent_exe(&app, None).unwrap_err().contains("missing"));
    std::fs::write(dir.path().join(name), b"").unwrap();
    assert!(agent_exe(&app, None).is_err(), "the build's empty placeholder is not a program");
    std::fs::write(dir.path().join(name), b"x").unwrap();
    assert_eq!(agent_exe(&app, None).unwrap(), dir.path().join(name));
    let other = dir.path().join("other");
    std::fs::write(&other, b"x").unwrap();
    assert_eq!(agent_exe(&app, Some(other.as_os_str())).unwrap(), other);
    assert!(agent_exe(&app, Some(dir.path().join("nope").as_os_str()))
        .unwrap_err()
        .contains("DYNO_AGENT_BIN"));
}

struct Recorder {
    live: AtomicUsize,
    statuses: Sender<AgentStatus>,
    stalls: Mutex<Vec<Option<Stall>>>,
    lost: Mutex<Vec<dyno_core::protocol::LostEvents>>,
    updated: Mutex<Vec<bool>>,
}

impl Recorder {
    fn new(statuses: Sender<AgentStatus>) -> Arc<Recorder> {
        Arc::new(Recorder {
            live: AtomicUsize::new(0),
            statuses,
            stalls: Mutex::new(Vec::new()),
            lost: Mutex::new(Vec::new()),
            updated: Mutex::new(Vec::new()),
        })
    }

    fn stalled_with(&self, stall: Stall) -> bool {
        lock(&self.stalls).contains(&Some(stall))
    }
}

impl Sink for Recorder {
    fn events_lost(&self, lost: dyno_core::protocol::LostEvents) {
        lock(&self.lost).push(lost);
    }

    fn live(&self, _: LiveUpdate) {
        self.live.fetch_add(1, Ordering::SeqCst);
    }
    fn alert(&self, _: Alert) {}
    fn activity(&self, _: ActivityEntry) {}
    fn agent(&self, s: AgentStatus) {
        let _ = self.statuses.send(s);
    }
    fn stalled(&self, stall: Option<Stall>) {
        lock(&self.stalls).push(stall);
    }
    fn app_updated(&self, updated: bool) {
        lock(&self.updated).push(updated);
    }
}

#[test]
fn a_lost_events_notice_from_the_agent_reaches_the_sink() {
    let (tx, _rx) = std::sync::mpsc::channel();
    let r = Recorder::new(tx);
    let lost = dyno_core::protocol::LostEvents {
        activity: 2,
        alerts: 1,
        alarms: 0,
    };
    super::ports::deliver(&*r, dyno_core::protocol::Message::EventsLost(lost));
    assert_eq!(*lock(&r.lost), [lost]);
}

/// How fast the tests' links look at the world (the thresholds are counted in ticks, so only the speed changes).
const FAST: Duration = Duration::from_millis(1);

/// A hang guard for the waits below: well over the slowest wait measured under load and under CI's 60 s test kill
/// (family hang guard, 40 s). It bounds the harness only; nothing the link does depends on it.
const HANG_GUARD: Duration = Duration::from_secs(40);

/// Waits on the link's published transitions until `cond` holds.
fn wait_state(link: &AgentLink, what: &str, cond: impl Fn(&Snapshot) -> bool) -> Snapshot {
    link.transitions()
        .wait_until_for(HANG_GUARD, cond)
        .unwrap_or_else(|| panic!("never reached: {what}; the link is at {:?}", link.transitions().current()))
}

/// How many looks a test waits for while an agent holds the lock: each such look takes about 0.4 s (the paced re-check of a held
/// lock, `paddock_proc::HELD_CHECKS` x `HELD_TICK`), so a test counts few of them instead of timing them.
const LOOKS_WHILE_HELD: u64 = 3;

/// Waits until `more` further looks at the world have been answered (the link's published counter): a wait that lets the
/// link keep looking, counted instead of timed.
fn let_it_look(link: &AgentLink, more: u64) {
    let target = link.transitions().current().looks + more;
    wait_state(link, "more looks", |s| s.looks >= target);
}

/// `refresh_service` and wait for the look it asked for to be answered (and so for what it decided to be done).
fn refresh_and_wait(link: &AgentLink) {
    let seen = link.transitions().current().changes_answered;
    link.refresh_service();
    wait_state(link, "the look after the service changed", |s| s.changes_answered > seen);
}

/// Waits until a fake's own state (a counter, a thread's progress) satisfies `cond`. Only for state the link cannot publish.
fn until(bound: Duration, cond: impl Fn() -> bool) -> bool {
    let end = Instant::now() + bound;
    while !cond() {
        if Instant::now() >= end {
            return false;
        }
        // pace: how often the fake's state is looked at; the bound is the harness's hang guard.
        std::thread::sleep(Duration::from_millis(5));
    }
    true
}

/// Starts an in-process agent over the fake platform when asked (what the real launcher does with a process).
/// Its "process" is this test process: the agent's discovery file names `std::process::id()`.
struct InProcessLauncher {
    dirs: Dirs,
    started: Mutex<Option<Running>>,
    launches: AtomicUsize,
    exited: std::sync::atomic::AtomicBool,
    fail: bool,
    /// Why each launch that did not start an agent failed (for a failing assertion's message).
    refused: Mutex<Vec<String>>,
}

impl Launcher for InProcessLauncher {
    fn launch(&self) -> Result<(), String> {
        if matches!(self.child(), Child::Running { .. }) {
            return Ok(());
        }
        self.launches.fetch_add(1, Ordering::SeqCst);
        if self.fail {
            return Err("no agent program".into());
        }
        let fake = Fake::new();
        fake.add_process(process(100, "busy", 60.0));
        let running = Running::start(self.dirs.clone(), fake.platform(), Box::new(fake.clone()), Box::new(|_| Ok(())))
            .inspect_err(|e| lock(&self.refused).push(e.to_string()))?;
        *lock(&self.started) = Some(running);
        self.exited.store(false, Ordering::SeqCst);
        Ok(())
    }
    fn child(&self) -> Child {
        match lock(&self.started).as_ref() {
            Some(r) if !r.stopped() => Child::Running { pid: std::process::id() },
            _ if self.exited.load(Ordering::SeqCst) => Child::Exited { code: Some(0) },
            _ => Child::None,
        }
    }
    fn finish(&self, _: Duration) {
        if let Some(r) = lock(&self.started).take() {
            r.stop();
            self.exited.store(true, Ordering::SeqCst);
        }
    }
}

struct Rig {
    link: Arc<AgentLink>,
    sink: Arc<Recorder>,
    statuses: Receiver<AgentStatus>,
    launcher: Arc<InProcessLauncher>,
    _tmp: paddock_testkit::PrivateTemp,
}

struct Shared(Arc<InProcessLauncher>);
impl Launcher for Shared {
    fn launch(&self) -> Result<(), String> {
        self.0.launch()
    }
    fn child(&self) -> Child {
        self.0.child()
    }
    fn finish(&self, w: Duration) {
        self.0.finish(w)
    }
}

/// Counts that never show a stall within a test: the pace is 1 ms, so the production note (50 ticks) would be 50 ms of wall
/// time, which a loaded machine easily exceeds, and a request that waits "for the connection or a stall" would then fail by
/// design. The same holds for the wait of a start that can't be observed: its 300 s are over after 3000 looks, which are a few
/// seconds here. Tests about a stall use the production counts.
fn patient() -> super::machine::Tuning {
    super::machine::Tuning {
        note_after: u32::MAX,
        start_guard: Duration::MAX,
        ..super::machine::Tuning::default()
    }
}

fn rig(fail: bool) -> Rig {
    rig_with(fail, patient())
}

fn rig_with(fail: bool, tuning: super::machine::Tuning) -> Rig {
    rig_keyed(fail, tuning, env!("CARGO_PKG_VERSION"))
}

/// A rig whose app asks for the build `key` (see `dyno_agent::build_id::build_key`).
fn rig_keyed(fail: bool, tuning: super::machine::Tuning, key: &str) -> Rig {
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let dirs = Dirs::at(tmp.path().join("data"));
    let (tx, rx) = channel();
    let sink = Recorder::new(tx);
    let launcher = Arc::new(InProcessLauncher {
        dirs: dirs.clone(),
        started: Mutex::new(None),
        launches: AtomicUsize::new(0),
        exited: std::sync::atomic::AtomicBool::new(false),
        fail,
        refused: Mutex::new(Vec::new()),
    });
    let link = AgentLink::tuned(dirs, key, sink.clone(), Box::new(Shared(launcher.clone())), FAST, tuning);
    Rig {
        link,
        sink,
        statuses: rx,
        launcher,
        _tmp: tmp,
    }
}

fn wait_for(rx: &Receiver<AgentStatus>, state: AgentState) -> AgentStatus {
    let end = Instant::now() + HANG_GUARD;
    while Instant::now() < end {
        if let Ok(s) = rx.recv_timeout(Duration::from_millis(200)) {
            if s.state == state {
                return s;
            }
        }
    }
    panic!("never reached {state:?}");
}

/// Waits for the Running status and for the link to publish that it is connected (the status goes out through the
/// notifier thread, the snapshot after the step's commands).
fn running(link: &AgentLink, rx: &Receiver<AgentStatus>) {
    wait_state(link, "connected", |s| s.connected());
    wait_for(rx, AgentState::Running);
}

#[test]
fn it_starts_an_agent_when_none_runs_forwards_requests_and_stops_what_it_started() {
    let r = rig(false);
    let handle = r.link.spawn().unwrap();
    running(&r.link, &r.statuses);
    assert!(r.link.started_by_this_app(), "{:?}", r.link.transitions().current());
    assert_eq!(
        r.launcher.launches.load(Ordering::SeqCst),
        1,
        "launches refused: {:?}; the link is at {:?}",
        lock(&r.launcher.refused),
        r.link.transitions().current()
    );
    // A request round-trips.
    match r.link.call(Request::Settings).unwrap() {
        Reply::Settings(_) => {}
        other => panic!("{other:?}"),
    }
    // Live updates arrive as pushes without any window asking (the tray needs them).
    assert!(
        until(HANG_GUARD, || r.sink.live.load(Ordering::SeqCst) > 0),
        "no live update arrived"
    );
    // The agent's own errors keep their code.
    let err = r
        .link
        .call(Request::DiskChildren {
            scan: 99,
            node: None,
            offset: 0,
            limit: 1,
            min_fraction: 0.0,
        })
        .unwrap_err();
    assert_ne!(err.code, ErrorCode::AgentUnavailable);
    // Quit: the agent this app started is asked to exit.
    assert!(r.link.quit());
    handle.join().unwrap();
    assert!(!r.link.dirs.discovery().exists(), "the agent removed its discovery file");
    assert_eq!(r.link.call(Request::Settings).unwrap_err().code, ErrorCode::AgentUnavailable);
}

/// Pages come and go faster than the agent answers.
#[test]
fn many_wishes_wait_on_one_thread_and_the_newest_counts() {
    let r = rig(false);
    let handle = r.link.spawn().unwrap();
    running(&r.link, &r.statuses);
    let sent = || *lock(&r.link.sent);
    assert!(until(HANG_GUARD, || sent() == Some(LiveDetail::Tray)), "{:?}", sent());
    let idle = Arc::strong_count(&r.link);
    // The thread looks at this first, so it stands still.
    let still = lock(&r.link.sent);
    for _ in 0..20 {
        r.link.wish("page", Some(LiveDetail::Summary));
        r.link.wish("page", None);
    }
    r.link.wish("page", Some(LiveDetail::Processes));
    // Each thread holds the link once.
    assert!(
        Arc::strong_count(&r.link) <= idle + 1,
        "{} threads",
        Arc::strong_count(&r.link) - idle
    );
    drop(still);
    assert!(until(HANG_GUARD, || sent() == Some(LiveDetail::Processes)), "{:?}", sent());
    assert!(
        until(HANG_GUARD, || !lock(&r.link.detail).runs),
        "the thread ends when nothing is due"
    );
    r.link.quit();
    handle.join().unwrap();
}

/// The connection stays open, so nothing else would ask again.
#[test]
fn a_subscription_that_failed_on_an_open_connection_is_tried_again() {
    let r = rig(false);
    let handle = r.link.spawn().unwrap();
    running(&r.link, &r.statuses);
    let sent = || *lock(&r.link.sent);
    assert!(until(HANG_GUARD, || sent() == Some(LiveDetail::Tray)), "{:?}", sent());
    let peer = lock(&r.link.peer).take();
    r.link.wish("page", Some(LiveDetail::Processes));
    assert!(until(HANG_GUARD, || lock(&r.link.detail).failures > 0), "the request failed");
    assert!(r.link.connected());
    *lock(&r.link.peer) = peer;
    assert!(until(HANG_GUARD, || sent() == Some(LiveDetail::Processes)), "{:?}", sent());
    assert!(until(HANG_GUARD, || !lock(&r.link.detail).runs), "nothing is due");
    // The first request of a new connection fails.
    let peer = lock(&r.link.peer).take();
    r.link.on_connected();
    assert!(until(HANG_GUARD, || lock(&r.link.detail).failures > 0), "the request failed");
    assert_eq!(sent(), None);
    *lock(&r.link.peer) = peer;
    assert!(until(HANG_GUARD, || sent() == Some(LiveDetail::Processes)), "{:?}", sent());
    r.link.quit();
    handle.join().unwrap();
}

/// Without a connection each request shows as a failure.
#[test]
fn only_somebody_who_tries_again_asks_twice_for_the_same() {
    let r = rig(false);
    let handle = r.link.spawn().unwrap();
    running(&r.link, &r.statuses);
    r.link.wish("page", Some(LiveDetail::Processes));
    assert!(until(HANG_GUARD, || *lock(&r.link.sent) == Some(LiveDetail::Processes)));
    assert!(until(HANG_GUARD, || !lock(&r.link.detail).runs), "nothing is due");
    let peer = lock(&r.link.peer).take();
    r.link.wish("another page", Some(LiveDetail::Processes));
    assert!(
        until(HANG_GUARD, || !lock(&r.link.detail).runs),
        "a wish that the agent knows is no request"
    );
    r.link.try_again();
    assert!(until(HANG_GUARD, || lock(&r.link.detail).failures > 0), "the request failed");
    *lock(&r.link.peer) = peer;
    assert!(until(HANG_GUARD, || *lock(&r.link.sent) == Some(LiveDetail::Processes)));
    r.link.quit();
    handle.join().unwrap();
}

/// The pause is longer than any test, so only Quit can end it.
#[test]
fn quit_ends_the_pause_before_the_next_try() {
    let mut r = rig(false);
    Arc::get_mut(&mut r.link).expect("nobody else has the link yet").retry = Duration::from_secs(3600);
    let handle = r.link.spawn().unwrap();
    running(&r.link, &r.statuses);
    assert!(until(HANG_GUARD, || *lock(&r.link.sent) == Some(LiveDetail::Tray)));
    assert!(until(HANG_GUARD, || !lock(&r.link.detail).runs), "nothing is due");
    lock(&r.link.peer).take();
    r.link.wish("page", Some(LiveDetail::Processes));
    assert!(until(HANG_GUARD, || lock(&r.link.detail).failures > 0), "the request failed");
    r.link.quit();
    assert!(until(HANG_GUARD, || !lock(&r.link.detail).runs), "the thread ended");
    handle.join().unwrap();
}

#[test]
fn a_request_made_before_the_first_connection_waits_for_it() {
    let r = rig(false);
    let handle = r.link.spawn().unwrap();
    // No waiting for the Running status: the window's first requests arrive while the agent is still starting. The request
    // waits on the state (connected, or a shown stall), not on a clock.
    let result = r.link.call(Request::Settings);
    assert!(
        matches!(result, Ok(Reply::Settings(_))),
        "{result:?}; the link is at {:?}; statuses so far: {:?}",
        r.link.transitions().current(),
        r.statuses.try_iter().collect::<Vec<_>>()
    );
    r.link.quit();
    handle.join().unwrap();
}

#[test]
fn it_connects_to_a_running_agent_and_leaves_it_running_on_quit() {
    let r = rig(false);
    // Somebody else's agent (the login service's): not started through this app's launcher.
    let fake = Fake::new();
    let other = Running::start(r.link.dirs.clone(), fake.platform(), Box::new(fake.clone()), Box::new(|_| Ok(()))).unwrap();
    let handle = r.link.spawn().unwrap();
    running(&r.link, &r.statuses);
    assert_eq!(r.launcher.launches.load(Ordering::SeqCst), 0, "no second agent");
    assert!(!r.link.started_by_this_app());
    assert!(!r.link.quit(), "somebody else's agent stays");
    handle.join().unwrap();
    assert!(r.link.dirs.discovery().exists(), "it is still there");
    assert!(!other.stopped());
    other.stop();
}

#[test]
fn a_service_installed_agent_survives_quit_even_if_this_app_started_it() {
    let r = rig(false);
    r.link.set_service_installed(true);
    let handle = r.link.spawn().unwrap();
    running(&r.link, &r.statuses);
    assert!(r.link.started_by_this_app());
    assert!(!r.link.quit());
    handle.join().unwrap();
    assert!(r.link.dirs.discovery().exists());
    r.launcher.finish(Duration::ZERO);
}

#[test]
fn it_reconnects_after_the_agent_goes_away() {
    let r = rig(false);
    let handle = r.link.spawn().unwrap();
    running(&r.link, &r.statuses);
    r.launcher.finish(Duration::ZERO);
    let s = wait_for(&r.statuses, AgentState::Restarting);
    assert!(s.message.is_some() || s.state == AgentState::Restarting);
    running(&r.link, &r.statuses);
    assert!(r.link.call(Request::Settings).is_ok());
    r.link.quit();
    handle.join().unwrap();
}

/// An agent whose start blocks until the test opens the gate: what a cold, slow disk does to the real one (the Dyno 1.0
/// test VM took 50 s to read a 32 MB binary). Each launch is one "process" (a thread) that starts its agent once the gate
/// opens.
struct SlowLauncher {
    dirs: Dirs,
    gate: Arc<(Mutex<bool>, Condvar)>,
    /// Open by default. Closed, a started agent is not yet recorded in `agents`: the window between `Running::start`
    /// (which writes the discovery file the link connects through) and the push, made deterministic.
    registration: Arc<(Mutex<bool>, Condvar)>,
    launches: AtomicUsize,
    ended: AtomicUsize,
    /// Nothing of the process can be read yet, as while [`InProcessLauncher`] is still launching.
    unseen: AtomicBool,
    agents: Arc<Mutex<Vec<Running>>>,
    threads: Mutex<Vec<std::thread::JoinHandle<()>>>,
}

impl SlowLauncher {
    fn new(dirs: Dirs) -> Arc<SlowLauncher> {
        Arc::new(SlowLauncher {
            dirs,
            gate: Arc::new((Mutex::new(false), Condvar::new())),
            registration: Arc::new((Mutex::new(true), Condvar::new())),
            launches: AtomicUsize::new(0),
            ended: AtomicUsize::new(0),
            unseen: AtomicBool::new(false),
            agents: Arc::new(Mutex::new(Vec::new())),
            threads: Mutex::new(Vec::new()),
        })
    }

    fn open(&self) {
        *lock(&self.gate.0) = true;
        self.gate.1.notify_all();
    }

    fn hold_registration(&self) {
        *lock(&self.registration.0) = false;
    }

    fn release_registration(&self) {
        *lock(&self.registration.0) = true;
        self.registration.1.notify_all();
    }

    fn running_agents(&self) -> usize {
        lock(&self.agents).iter().filter(|r| !r.stopped()).count()
    }

    fn stop_all(&self) {
        self.release_registration();
        self.open();
        for t in std::mem::take(&mut *lock(&self.threads)) {
            let _ = t.join();
        }
        for r in std::mem::take(&mut *lock(&self.agents)) {
            r.stop();
        }
    }
}

struct SlowShared(Arc<SlowLauncher>);

impl Launcher for SlowShared {
    fn launch(&self) -> Result<(), String> {
        let me = &self.0;
        me.launches.fetch_add(1, Ordering::SeqCst);
        let (gate, dirs, agents) = (me.gate.clone(), me.dirs.clone(), me.agents.clone());
        let registration = me.registration.clone();
        let t = std::thread::spawn(move || {
            let open = lock(&gate.0);
            drop(gate.1.wait_while(open, |o| !*o).unwrap_or_else(|e| e.into_inner()));
            let fake = Fake::new();
            if let Ok(r) = Running::start(dirs, fake.platform(), Box::new(fake.clone()), Box::new(|_| Ok(()))) {
                let held = lock(&registration.0);
                drop(registration.1.wait_while(held, |open| !*open).unwrap_or_else(|e| e.into_inner()));
                lock(&agents).push(r);
            }
        });
        lock(&me.threads).push(t);
        Ok(())
    }
    fn child(&self) -> Child {
        if self.0.ended.load(Ordering::SeqCst) > 0 {
            Child::Exited { code: Some(0) }
        } else if self.0.unseen.load(Ordering::SeqCst) {
            Child::None
        } else if self.0.launches.load(Ordering::SeqCst) > 0 {
            Child::Running { pid: std::process::id() }
        } else {
            Child::None
        }
    }
    fn finish(&self, _: Duration) {
        self.0.ended.fetch_add(1, Ordering::SeqCst);
        for r in lock(&self.0.agents).iter() {
            r.shared.request_stop();
        }
    }
}

type SlowRig = (
    Arc<AgentLink>,
    Arc<SlowLauncher>,
    Receiver<AgentStatus>,
    paddock_testkit::PrivateTemp,
);

fn slow_rig() -> SlowRig {
    slow_rig_with(super::machine::Tuning::default())
}

fn slow_rig_with(tuning: super::machine::Tuning) -> SlowRig {
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let dirs = Dirs::at(tmp.path().join("data"));
    let (tx, rx) = channel();
    let sink = Recorder::new(tx);
    let launcher = SlowLauncher::new(dirs.clone());
    let to = Box::new(SlowShared(launcher.clone()));
    let link = AgentLink::tuned(dirs, env!("CARGO_PKG_VERSION"), sink, to, FAST, tuning);
    (link, launcher, rx, tmp)
}

#[test]
fn a_slow_agent_start_is_waited_for_and_never_doubled() {
    // No wall clock decides anything here: the link counts observations of the process and the discovery file.
    let (link, launcher, statuses, _tmp) = slow_rig();
    // `Running::start` writes the discovery file the link connects through before the launcher records the agent, so the
    // link can be running while `running_agents()` is still 0: hold that window open to show the count does not decide.
    launcher.hold_registration();
    let handle = link.spawn().unwrap();
    // The wait is measured in observations, not in seconds (ER-12): the old link gave up after 50 looks and started a
    // second agent, so well over twice that many observations with the gate shut must still show exactly one launch.
    wait_state(&link, "the slow start is noted", |s| {
        s.stall.is_some_and(|(_, k)| k == Stall::AgentNotAnswering)
    });
    let_it_look(&link, 100);
    assert_eq!(
        launcher.launches.load(Ordering::SeqCst),
        1,
        "a second agent was started while the first was still starting"
    );
    launcher.open();
    running(&link, &statuses);
    assert_eq!(launcher.launches.load(Ordering::SeqCst), 1);
    // The link is connected while the launcher has not recorded the agent yet (held above): that is not a second agent.
    launcher.release_registration();
    assert!(
        until(Duration::from_secs(10), || launcher.running_agents() == 1),
        "exactly one agent runs"
    );
    assert!(link.started_by_this_app());
    assert!(link.quit(), "the agent this app started is stopped on quit");
    handle.join().unwrap();
    assert!(
        until(Duration::from_secs(10), || launcher.running_agents() == 0),
        "an agent outlived the quit"
    );
    launcher.stop_all();
}

/// On a loaded machine an agent needs longer than the looks that count as 300 s at the pace of a test.
#[test]
fn a_request_waits_also_for_an_agent_that_starts_late() {
    let (link, launcher, _statuses, _tmp) = slow_rig_with(patient());
    launcher.unseen.store(true, Ordering::SeqCst);
    let handle = link.spawn().unwrap();
    wait_state(&link, "the agent is launched", |s| s.child.is_some());
    let asks = {
        let link = link.clone();
        std::thread::spawn(move || link.call(Request::Settings))
    };
    let_it_look(&link, 3_100);
    launcher.open();
    let result = asks.join().unwrap();
    assert!(matches!(result, Ok(Reply::Settings(_))), "{result:?}");
    link.quit();
    handle.join().unwrap();
    launcher.stop_all();
}

#[test]
fn quitting_while_the_agent_is_still_starting_ends_it() {
    let (link, launcher, _statuses, _tmp) = slow_rig();
    let handle = link.spawn().unwrap();
    wait_state(&link, "the agent is launched", |s| s.child.is_some());
    link.quit();
    handle.join().unwrap();
    assert_eq!(
        launcher.ended.load(Ordering::SeqCst),
        1,
        "the starting agent was left behind as an orphan"
    );
    launcher.stop_all();
}

/// The OS service manager (launchd, systemd) over the fake platform: what it reports, and its agent, which it starts
/// itself (never through the app's launcher) and which tries again while another agent holds the data folder, as the
/// service's agent does (`run --wait`).
struct FakeServiceManager {
    dirs: Dirs,
    state: Mutex<ServiceState>,
    agent: Mutex<Option<Running>>,
    refused: AtomicUsize,
    /// Why each start was refused, so a failed test says it.
    refusals: Mutex<Vec<String>>,
    /// Told each time the job's agent has started (see [`FakeServiceManager::on_start`]).
    started: Mutex<Option<std::sync::mpsc::Sender<()>>>,
    done: std::sync::atomic::AtomicBool,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl FakeServiceManager {
    fn new(dirs: Dirs, installed: bool, supervises: bool) -> Arc<FakeServiceManager> {
        Arc::new(FakeServiceManager {
            dirs,
            state: Mutex::new(ServiceState {
                installed,
                supervises,
                pending: false,
            }),
            agent: Mutex::new(None),
            refused: AtomicUsize::new(0),
            refusals: Mutex::new(Vec::new()),
            started: Mutex::new(None),
            done: std::sync::atomic::AtomicBool::new(false),
            thread: Mutex::new(None),
        })
    }

    fn probe(self: &Arc<Self>) -> ServiceProbe {
        let me = self.clone();
        Arc::new(move || Ok(*lock(&me.state)))
    }

    fn set(&self, installed: bool, supervises: bool) {
        *lock(&self.state) = ServiceState {
            installed,
            supervises,
            pending: false,
        };
    }

    /// A receiver told each time the job's agent has started (holds the data folder), for a test to wait on.
    fn on_start(&self) -> Receiver<()> {
        let (tx, rx) = channel();
        *lock(&self.started) = Some(tx);
        rx
    }

    /// A registration is under way (or over): the job is absent and the service's agent will come.
    fn set_pending(&self, pending: bool) {
        lock(&self.state).pending = pending;
    }

    /// Runs its job: starts the agent, again and again while it is refused; when the agent exits (asked to), its
    /// "process" ends (the lock is freed) and, while the service still supervises, it is started again.
    fn start_job(self: &Arc<Self>) {
        let me = self.clone();
        *lock(&self.thread) = Some(std::thread::spawn(move || {
            while !me.done.load(Ordering::SeqCst) {
                let fake = Fake::new();
                match Running::start(me.dirs.clone(), fake.platform(), Box::new(fake.clone()), Box::new(|_| Ok(()))) {
                    Ok(r) => {
                        *lock(&me.agent) = Some(r);
                        if let Some(tx) = lock(&me.started).as_ref() {
                            // silent: a test that stopped listening no longer waits for it
                            #[allow(clippy::let_underscore_must_use)]
                            let _ = tx.send(());
                        }
                        while !me.done.load(Ordering::SeqCst) && me.agent_running() {
                            // pace: how often the fake looks at its agent.
                            std::thread::sleep(Duration::from_millis(20));
                        }
                        if let Some(r) = lock(&me.agent).take() {
                            r.stop();
                        }
                        if !lock(&me.state).supervises {
                            return;
                        }
                    }
                    Err(e) => {
                        lock(&me.refusals).push(e.to_string());
                        me.refused.fetch_add(1, Ordering::SeqCst);
                        // pace: the service manager's restart interval, shortened for the test.
                        std::thread::sleep(Duration::from_millis(20));
                    }
                }
            }
        }));
    }

    fn agent_running(&self) -> bool {
        lock(&self.agent).as_ref().is_some_and(|r| !r.stopped())
    }

    fn stop(&self) {
        self.done.store(true, Ordering::SeqCst);
        if let Some(t) = lock(&self.thread).take() {
            let _ = t.join();
        }
        if let Some(r) = lock(&self.agent).take() {
            r.stop();
        }
    }
}

#[test]
fn with_the_service_supervising_the_app_never_starts_an_agent_of_its_own() {
    // The idle fallback (a service that starts nothing is replaced after a few rechecks) never fires here: at the 1 ms test
    // pace its 4 rechecks of 50 ticks are about 200 ms, which the service's agent may not beat on a loaded runner. It has its own
    // tests: machine::table::a_service_that_starts_nothing_is_replaced_by_the_apps_own_without_retry and
    // a_lock_held_resets_the_count_of_a_service_that_starts_nothing.
    let r = rig_with(
        false,
        super::machine::Tuning {
            idle_rechecks: u32::MAX,
            ..patient()
        },
    );
    let manager = FakeServiceManager::new(r.link.dirs.clone(), true, true);
    r.link.set_service_probe(manager.probe());
    let handle = r.link.spawn().unwrap();
    // The service's agent comes up after the app (a login with a slow disk): the app waits for it.
    wait_state(&r.link, "waiting for the service", |s| s.phase == Phase::WaitingForService);
    manager.start_job();
    running(&r.link, &r.statuses);
    assert_eq!(
        r.launcher.launches.load(Ordering::SeqCst),
        0,
        "the app started an agent beside the service's"
    );
    assert!(!r.link.started_by_this_app());
    // Rule 53: a refresh with the service supervising ends nothing this app did not start.
    refresh_and_wait(&r.link);
    assert!(manager.agent_running() && r.link.connected());
    assert!(!r.link.quit(), "the service's agent stays");
    handle.join().unwrap();
    assert!(manager.agent_running());
    manager.stop();
}

/// Production-like counts, shrunk so that a few dozen looks outlast the old fallback (idle rechecks of the service) many times.
/// A pending registration is never given up on here; the give-up has its own tests,
/// machine::table::a_pending_registration_that_never_ends_is_given_up_on_after_the_longest_wait_and_the_app_starts_its_own_agent
/// and giving_up_on_a_pending_registration_lasts_while_it_stays_pending_and_ends_with_it. Why: the give-up is counted
/// in ticks (3000, 3 s at the 1 ms test pace) while these tests wait for 60 looks, and under I/O load 60 looks took longer
/// than 3 s, so the link gave up and started its own agent (2 of 10 runs on the Windows test VM under I/O load).
fn pending_tuning() -> super::machine::Tuning {
    super::machine::Tuning {
        service_recheck: 5,
        idle_rechecks: 2,
        pending_recheck: 2,
        pending_max: u32::MAX,
        ..patient()
    }
}

/// The app waits for a registration under way and uses the service's agent once it is up. The tuning never gives up on the
/// registration (see [`pending_tuning`]); the give-up is covered by
/// machine::table::a_pending_registration_that_never_ends_is_given_up_on_after_the_longest_wait_and_the_app_starts_its_own_agent
/// and giving_up_on_a_pending_registration_lasts_while_it_stays_pending_and_ends_with_it.
#[test]
fn a_pending_registration_is_waited_for_and_the_services_agent_finds_the_data_folder_free() {
    let r = rig_with(false, pending_tuning());
    let manager = FakeServiceManager::new(r.link.dirs.clone(), false, false);
    manager.set_pending(true);
    r.link.set_service_probe(manager.probe());
    let handle = r.link.spawn().unwrap();
    wait_state(&r.link, "waiting for the registration", |s| {
        s.phase == Phase::WaitingForService && s.stall.is_some_and(|(_, k)| k == super::Stall::RegisteringService)
    });
    // Many times the old fallback (two idle rechecks of five looks): the app starts nothing.
    wait_state(&r.link, "the old fallback has passed", |s| s.looks >= 60);
    assert_eq!(
        r.launcher.launches.load(Ordering::SeqCst),
        0,
        "the app started an agent while the service was registering"
    );
    // The registration ends with the service: its agent starts, and finds the folder free (an exit with code 3 is refused()).
    // The agent is up before the service reports itself registered. Why: once the service supervises, a link with these
    // counts falls back to its own agent after two idle rechecks, about 10 ms at the test pace, so a slow start of the
    // service's agent (a loaded Windows runner, CI run 7855) raced the fallback. The wait for the registration is what this
    // test is about; the fallback has its own tests.
    let started = manager.on_start();
    manager.start_job();
    started
        .recv_timeout(HANG_GUARD)
        .unwrap_or_else(|_| panic!("the service's agent never started: {:?}", lock(&manager.refusals)));
    manager.set(true, true);
    running(&r.link, &r.statuses);
    assert_eq!(r.launcher.launches.load(Ordering::SeqCst), 0);
    assert!(!r.link.started_by_this_app());
    assert_eq!(
        manager.refused.load(Ordering::SeqCst),
        0,
        "the service's agent was refused: {:?}",
        lock(&manager.refusals)
    );
    assert!(!r.link.quit(), "the service's agent stays");
    handle.join().unwrap();
    manager.stop();
}

#[test]
fn a_pending_registration_that_ends_with_no_service_falls_back_to_the_apps_own_agent() {
    let r = rig_with(false, pending_tuning());
    let manager = FakeServiceManager::new(r.link.dirs.clone(), false, false);
    manager.set_pending(true);
    r.link.set_service_probe(manager.probe());
    let handle = r.link.spawn().unwrap();
    wait_state(&r.link, "waiting for the registration", |s| s.phase == Phase::WaitingForService);
    manager.set_pending(false); // refused, switched off or used up: nothing is coming
    running(&r.link, &r.statuses);
    assert!(r.link.started_by_this_app(), "the app waited for a service that is not coming");
    assert_eq!(r.launcher.launches.load(Ordering::SeqCst), 1);
    r.link.quit();
    handle.join().unwrap();
    manager.stop();
}

#[test]
fn turning_launch_at_login_on_hands_the_agent_over_to_the_service() {
    let r = rig(false);
    let manager = FakeServiceManager::new(r.link.dirs.clone(), false, false);
    r.link.set_service_probe(manager.probe());
    let handle = r.link.spawn().unwrap();
    running(&r.link, &r.statuses);
    assert!(r.link.started_by_this_app());
    // The switch: the service is registered and its manager starts its agent at once (refused while ours runs).
    manager.set(true, true);
    manager.start_job();
    r.link.refresh_service();
    wait_state(&r.link, "the service's agent took over", |s| {
        s.connected() && !s.started_by_this_app()
    });
    assert!(
        manager.agent_running(),
        "connected to an agent that is not the service's (refused {} times)",
        manager.refused.load(Ordering::SeqCst)
    );
    assert_eq!(r.launcher.child(), Child::Exited { code: Some(0) }, "the app's own agent was ended");
    assert_eq!(r.launcher.launches.load(Ordering::SeqCst), 1, "no agent of the app's own again");
    assert!(!r.link.quit(), "the service's agent stays");
    handle.join().unwrap();
    assert!(manager.agent_running());
    manager.stop();
}

#[test]
fn turning_launch_at_login_off_brings_back_an_agent_of_the_apps_own() {
    let r = rig(false);
    let manager = FakeServiceManager::new(r.link.dirs.clone(), true, true);
    r.link.set_service_probe(manager.probe());
    manager.start_job();
    let handle = r.link.spawn().unwrap();
    running(&r.link, &r.statuses);
    assert!(!r.link.started_by_this_app());
    // The switch: the service is removed. This manager leaves its agent running (as an unregister that does not
    // stop the job would): the app asks it to exit over its connection and starts its own.
    manager.set(false, false);
    r.link.refresh_service();
    wait_state(&r.link, "an agent of the app's own after the service was removed", |s| {
        s.started_by_this_app()
    });
    assert!(!manager.agent_running(), "the former service's agent was asked to exit");
    assert_eq!(r.launcher.launches.load(Ordering::SeqCst), 1);
    assert!(r.link.quit(), "the app's own agent is stopped on quit");
    handle.join().unwrap();
    manager.stop();
}

/// The pid the stub launcher reports: this test process, which the test holds, so it can never be another program's (ER-14, rule 53).
fn held_pid() -> u32 {
    std::process::id()
}

/// A launcher that does what the test says, counting what the link asks of it: after a launch the process is in
/// `after_launch` (running and silent, or exited with a code), until `finish` ends it.
struct StubLauncher {
    launches: AtomicUsize,
    finished: AtomicUsize,
    after_launch: Child,
    state: Mutex<Child>,
    /// Held by a test to keep a launch from happening (the launcher thread blocks on it), so the window between the machine
    /// asking for a launch and the process existing can be looked at as long as the test wants.
    gate: Mutex<()>,
}

impl StubLauncher {
    fn new(after_launch: Child) -> Arc<StubLauncher> {
        Arc::new(StubLauncher {
            launches: AtomicUsize::new(0),
            finished: AtomicUsize::new(0),
            after_launch,
            state: Mutex::new(Child::None),
            gate: Mutex::new(()),
        })
    }

    fn launches(&self) -> usize {
        self.launches.load(Ordering::SeqCst)
    }
}

struct StubShared(Arc<StubLauncher>);

impl Launcher for StubShared {
    fn launch(&self) -> Result<(), String> {
        let me = &self.0;
        drop(lock(&me.gate));
        if matches!(*lock(&me.state), Child::Running { .. }) {
            return Ok(());
        }
        me.launches.fetch_add(1, Ordering::SeqCst);
        *lock(&me.state) = me.after_launch;
        Ok(())
    }
    fn child(&self) -> Child {
        *lock(&self.0.state)
    }
    fn finish(&self, _: Duration) {
        self.0.finished.fetch_add(1, Ordering::SeqCst);
        *lock(&self.0.state) = Child::Exited { code: None };
    }
}

struct StubRig {
    link: Arc<AgentLink>,
    launcher: Arc<StubLauncher>,
    statuses: Receiver<AgentStatus>,
    _tmp: paddock_testkit::PrivateTemp,
}

fn stub_rig(after_launch: Child) -> StubRig {
    stub_rig_tuned(after_launch, super::machine::Tuning::default())
}

/// [`stub_rig`] with other counts (see `machine::Tuning`).
fn stub_rig_tuned(after_launch: Child, tuning: super::machine::Tuning) -> StubRig {
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let dirs = Dirs::at(tmp.path().join("data"));
    let (tx, rx) = channel();
    let sink = Recorder::new(tx);
    let launcher = StubLauncher::new(after_launch);
    let link = AgentLink::tuned(
        dirs,
        env!("CARGO_PKG_VERSION"),
        sink,
        Box::new(StubShared(launcher.clone())),
        FAST,
        tuning,
    );
    StubRig {
        link,
        launcher,
        statuses: rx,
        _tmp: tmp,
    }
}

/// A discovery file of this build that names a dead agent: nothing answers at its endpoint.
fn stale_file() -> Discovery {
    Discovery {
        endpoint: "dyno-test-nothing-listens-here".into(),
        token: "00".into(),
        pid: 1,
        started: 0,
        version: env!("CARGO_PKG_VERSION").into(),
        protocol: dyno_core::protocol::PROTOCOL_VERSION,
        build: String::new(),
    }
}

/// An agent that holds the data folder (and its lock) and has been started by somebody else.
fn other_agent(dirs: &Dirs) -> Running {
    let fake = Fake::new();
    Running::start(dirs.clone(), fake.platform(), Box::new(fake.clone()), Box::new(|_| Ok(()))).unwrap()
}

/// Another agent that has taken the data folder's lock and not yet written its discovery file: it is still starting. Nothing of
/// it runs, so nothing writes `agent.json` until [`SlowHolder::start`]. A running agent ([`other_agent`]) would not do as this
/// holder: its discovery guard writes its own file again at the next watch (30 s), and a test that put another file there and
/// counted looks past that saw the link connect to it (CI run 7672, macOS, at 94 of 100 looks).
struct SlowHolder {
    dirs: Dirs,
    lock: dyno_agent::instance::InstanceLock,
}

impl SlowHolder {
    fn take(dirs: &Dirs) -> SlowHolder {
        SlowHolder {
            dirs: dirs.clone(),
            lock: dyno_agent::instance::InstanceLock::acquire(dirs).expect("the data folder is free"),
        }
    }

    /// The holder finishes starting with the lock it holds (no moment without it) and writes its discovery file.
    fn start(self) -> Running {
        let fake = Fake::new();
        Running::start_with_lock(
            self.dirs,
            fake.platform(),
            Box::new(fake.clone()),
            Box::new(|_| Ok(())),
            dyno_agent::disk::DiskPorts::none(),
            Ok(self.lock),
        )
        .unwrap()
    }
}

/// Every status up to and including the first with `state`.
fn collect_until(rx: &Receiver<AgentStatus>, state: AgentState) -> Vec<AgentStatus> {
    let mut seen = Vec::new();
    let end = Instant::now() + HANG_GUARD;
    while Instant::now() < end {
        if let Ok(s) = rx.recv_timeout(Duration::from_millis(200)) {
            let done = s.state == state;
            seen.push(s);
            if done {
                return seen;
            }
        }
    }
    panic!("never reached {state:?}: {seen:?}");
}

#[test]
fn the_stub_launchers_pid_is_a_process_this_test_holds() {
    // A made-up pid such as 4242 can belong to a real program on the machine running the tests.
    assert_eq!(held_pid(), std::process::id());
    assert!(
        paddock_proc::ProcessId::of(held_pid()).is_some(),
        "the held pid names a live process"
    );
}

#[test]
fn a_stale_discovery_file_beside_a_slow_lock_holder_is_not_ready_and_launches_nothing_more() {
    // The wait's note comes after a few ticks: the wait is counted past it in looks, never timed. Why: every look that probes
    // the held lock costs the settled re-check (about 0.4 s), so the 100 looks this test counted took 27 s on an idle Mac and
    // ran past the hang guard on a loaded Windows runner (CI run 7854, 77 looks in 40 s).
    let r = stub_rig_tuned(
        Child::Exited {
            code: Some(dyno_agent::cli::EXIT_ALREADY_RUNNING),
        },
        super::machine::Tuning {
            note_after: 5,
            ..super::machine::Tuning::default()
        },
    );
    // Another agent holds the data folder but is slow to write its file; the file there is an old agent's.
    let holder = SlowHolder::take(&r.link.dirs);
    stale_file().write(&r.link.dirs.discovery()).unwrap();
    let handle = r.link.spawn().unwrap();
    wait_state(&r.link, "waiting for the holder", |s| s.phase == Phase::WaitingForHolder);
    wait_state(&r.link, "the wait for the holder is noted", |s| {
        s.stall.is_some_and(|(_, k)| k == Stall::OtherAgentHolds)
    });
    let_it_look(&r.link, LOOKS_WHILE_HELD);
    assert_eq!(r.launcher.launches(), 0, "the link launched agents that the holder's lock refuses");
    assert!(!r.link.connected(), "a stale file was taken for the agent");
    let seen: Vec<AgentStatus> = r.statuses.try_iter().collect();
    assert!(
        seen.iter().all(|s| !matches!(s.state, AgentState::Failed | AgentState::Restarting)),
        "a false outage was reported: {seen:?}"
    );
    assert_eq!(
        Discovery::read(&r.link.dirs.discovery()),
        Some(stale_file()),
        "the stale file was replaced during the wait"
    );
    // The holder writes its file: the link connects, still without another launch.
    let holder = holder.start();
    running(&r.link, &r.statuses);
    assert_eq!(r.launcher.launches(), 0);
    r.link.quit();
    handle.join().unwrap();
    holder.stop();
}

/// Starts the link and waits until it says that the agent it launched does not answer.
///
/// The first look is held until the link has said that the system does not answer: on a busy machine that note comes before the
/// launch, and a test that takes it for the agent's presses Retry while there is nothing to end (CI runs 12727 and 14015, Windows).
fn spawn_and_wait_for_the_silent_agent(r: &StubRig) -> std::thread::JoinHandle<()> {
    let answers = Arc::new(Mutex::new(()));
    let held = lock(&answers);
    let probe = answers.clone();
    r.link.set_service_probe(Arc::new(move || {
        drop(lock(&probe));
        Ok(ServiceState::default())
    }));
    let handle = r.link.spawn().unwrap();
    wait_state(&r.link, "a stall for a system that does not answer", |s| {
        s.stall.is_some_and(|(_, k)| k == Stall::ServiceNotAnswering)
    });
    assert_eq!(r.launcher.launches(), 0, "launched before the first look was answered");
    drop(held);
    wait_state(&r.link, "a stall for an agent that never wrote its discovery file", |s| {
        s.stall.is_some_and(|(_, k)| k == Stall::AgentNotAnswering)
    });
    // The wait counts from the moment the launch is asked for, so the note can come before the launcher has run.
    assert!(until(HANG_GUARD, || r.launcher.launches() == 1), "the agent was not launched");
    handle
}

#[test]
fn an_agent_that_never_answers_is_reported_with_retry_and_retry_ends_that_process_and_launches_again() {
    let r = stub_rig(Child::Running { pid: held_pid() });
    let handle = spawn_and_wait_for_the_silent_agent(&r);
    assert_eq!(r.launcher.launches(), 1, "it keeps waiting, it does not start another");
    assert_eq!(r.launcher.finished.load(Ordering::SeqCst), 0);
    // Retry: the held process is ended through its handle, then launched again.
    r.link.retry();
    wait_state(&r.link, "the second launch", |s| s.child == Some(2));
    assert!(
        until(HANG_GUARD, || r.launcher.launches() == 2),
        "Retry did not launch the agent again"
    );
    assert_eq!(
        r.launcher.finished.load(Ordering::SeqCst),
        1,
        "the old process was not ended through the launcher"
    );
    r.link.quit();
    handle.join().unwrap();
    assert_eq!(r.launcher.launches(), 2);
}

/// After Retry ends the agent, the launcher still reports that process as exited until the next launch has really happened.
/// A look in that window must not be read as the new agent having exited (the retry then backed off and launched a third).
#[test]
fn a_look_between_retry_asking_for_a_launch_and_the_launch_does_not_judge_the_new_agent_by_the_old_ones_exit() {
    let r = stub_rig(Child::Running { pid: 4242 });
    let handle = spawn_and_wait_for_the_silent_agent(&r);
    // The second launch is held back: the machine has asked for it, the process does not exist yet.
    let hold = lock(&r.launcher.gate);
    r.link.retry();
    wait_state(&r.link, "the second launch is asked for", |s| s.child == Some(2));
    let_it_look(&r.link, 8);
    let seen = r.link.transitions().current();
    assert_eq!(
        (seen.child, matches!(seen.phase, Phase::Starting { child: 2 })),
        (Some(2), true),
        "looks while the launch was held back took the old agent's exit for the new one's: {seen:?}"
    );
    drop(hold);
    until(HANG_GUARD, || r.launcher.launches() == 2);
    assert_eq!(r.launcher.launches(), 2);
    r.link.quit();
    handle.join().unwrap();
}

#[test]
fn another_agent_that_holds_the_folder_without_answering_is_reported_with_retry() {
    let r = stub_rig(Child::Exited {
        code: Some(dyno_agent::cli::EXIT_ALREADY_RUNNING),
    });
    // As after a replace: no file names the agent that still holds the folder.
    let holder = SlowHolder::take(&r.link.dirs);
    let handle = r.link.spawn().unwrap();
    // The look that finds the lock held re-checks it at a pace (paddock-proc), so a stall may show for the look first: wait for the one
    // that names the holder.
    let s = wait_state(&r.link, "a stall that names the other agent holding the data folder", |s| {
        s.stall.map(|(_, k)| k) == Some(Stall::OtherAgentHolds)
    });
    assert_eq!(s.stall.map(|(_, k)| k), Some(Stall::OtherAgentHolds));
    assert_eq!(r.launcher.launches(), 0);
    // Retry launches although the folder is held (the loser of two exits with code 3).
    r.link.retry();
    assert!(
        until(HANG_GUARD, || r.launcher.launches() == 1),
        "Retry did not run the connection steps again"
    );
    let holder = holder.start();
    running(&r.link, &r.statuses);
    r.link.quit();
    handle.join().unwrap();
    holder.stop();
}

#[test]
fn a_login_service_that_starts_no_agent_is_waited_for_then_replaced_by_the_apps_own_with_a_note() {
    let r = rig_with(false, super::machine::Tuning::default());
    // It says it supervises; nothing ever runs (switched off in Login Items, a job launchd dropped, a unit that fails).
    let manager = FakeServiceManager::new(r.link.dirs.clone(), true, true);
    r.link.set_service_probe(manager.probe());
    let handle = r.link.spawn().unwrap();
    let seen = collect_until(&r.statuses, AgentState::Running);
    wait_state(&r.link, "connected", |s| s.connected());
    assert_eq!(
        r.launcher.launches.load(Ordering::SeqCst),
        1,
        "the app never started an agent of its own"
    );
    assert!(r.link.started_by_this_app());
    assert!(
        r.sink.stalled_with(Stall::WaitingForService),
        "no stall was reported while waiting for the service"
    );
    // The note says what happened (it is also in the log).
    assert!(
        seen.iter()
            .filter_map(|s| s.message.as_deref())
            .any(|m| m.contains("did not start")),
        "{seen:?}"
    );
    // The hand-over does not take the app's agent away again: the service has shown it starts nothing.
    refresh_and_wait(&r.link);
    assert!(r.link.connected() && matches!(r.launcher.child(), Child::Running { .. }));
    assert_eq!(r.launcher.launches.load(Ordering::SeqCst), 1);
    // A registered service keeps its agent on quit, so the app's own is ended through the launcher.
    r.link.quit();
    handle.join().unwrap();
    r.launcher.finish(Duration::ZERO);
}

#[test]
fn taking_the_agent_back_waits_for_the_former_agent_to_release_the_data_folder_before_launching() {
    let r = rig(false);
    let manager = FakeServiceManager::new(r.link.dirs.clone(), true, true);
    r.link.set_service_probe(manager.probe());
    // The service's agent, started by somebody else. It releases the data folder (the lock) only when the test
    // lets it, as on Windows where the lock goes only once the process has fully exited.
    let former = other_agent(&r.link.dirs);
    let handle = r.link.spawn().unwrap();
    running(&r.link, &r.statuses);
    // The connection has been made and the service looked at: it supervises.
    wait_state(&r.link, "the service is known", |s| s.connected());
    refresh_and_wait(&r.link);
    manager.set(false, false);
    r.link.refresh_service();
    wait_state(&r.link, "the former agent is taken back", |s| {
        matches!(s.phase, Phase::TakingBack { .. })
    });
    assert!(until(HANG_GUARD, || former.stopped()), "the former agent was not asked to exit");
    // It has been asked to exit but still holds the folder: the link must wait, looking again, and launch nothing. A look that
    // finds the lock held re-checks it `HELD_CHECKS` times, `HELD_TICK` apart (about 0.4 s), so every look costs wall-clock time:
    // 50 looks took 20 s on an idle machine and more than the hang guard on a loaded CI runner (macOS, 2026-10-31: stuck at 45 looks).
    // Three answered looks after the ask show the link waiting and looking again; that no launch happens at any look is the
    // machine's invariant (the model check covers every interleaving).
    let_it_look(&r.link, LOOKS_WHILE_HELD);
    assert_eq!(
        r.launcher.launches.load(Ordering::SeqCst),
        0,
        "launched while the former agent held the folder"
    );
    former.stop();
    wait_state(
        &r.link,
        "an agent of the app's own after the former agent released the folder",
        |s| s.started_by_this_app(),
    );
    assert_eq!(r.launcher.launches.load(Ordering::SeqCst), 1);
    assert!(r.link.quit());
    handle.join().unwrap();
}

#[test]
fn quit_reports_the_agent_it_stopped_even_though_asking_it_to_exit_ended_its_process() {
    // The stub's `finish` ends the process at once, as asking the agent to exit does: the outcome was decided at the
    // moment of the quit, from the child that was held then, and is not read again afterwards.
    let r = stub_rig(Child::Running { pid: held_pid() });
    let handle = r.link.spawn().unwrap();
    wait_state(&r.link, "the agent is launched", |s| s.child.is_some());
    assert!(
        r.link.quit(),
        "the process this app started was running when it quit, and quit logged that it stopped it"
    );
    handle.join().unwrap();
    assert_eq!(r.launcher.finished.load(Ordering::SeqCst), 1);
}

#[test]
fn requests_fail_fast_with_agent_unavailable_while_not_connected() {
    let r = rig(true);
    assert_eq!(r.link.call(Request::Settings).unwrap_err().code, ErrorCode::AgentUnavailable);
    assert!(!r.link.connected());
}

#[test]
fn an_agent_that_cannot_be_started_is_reported_with_a_reason() {
    let r = rig(true);
    let handle = r.link.spawn().unwrap();
    let s = wait_for(&r.statuses, AgentState::Restarting);
    assert!(s.message.unwrap().contains("no agent program"));
    r.link.quit();
    handle.join().unwrap();
}

// ------------------------------------------------------------------------------------------------ new in ADR 0025

#[test]
fn a_quit_is_taken_at_once_while_the_service_probe_never_answers() {
    // The owner thread never blocks (ADR 0025): a port that hangs for ever only delays its own answer.
    let r = stub_rig(Child::None);
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let g = gate.clone();
    r.link.set_service_probe(Arc::new(move || {
        let open = lock(&g.0);
        drop(g.1.wait_while(open, |o| !*o).unwrap_or_else(|e| e.into_inner()));
        Ok(ServiceState::default())
    }));
    let handle = r.link.spawn().unwrap();
    assert!(r.link.transitions().wait_steps(10, HANG_GUARD), "the owner stopped stepping");
    assert!(!r.link.quit(), "nothing was started");
    handle.join().unwrap();
    assert!(r.link.transitions().current().stopped());
    *lock(&gate.0) = true;
    gate.1.notify_all();
}

/// A sink whose status notification blocks until the gate opens (a UI thread that is busy).
struct BlockedSink {
    gate: Arc<(Mutex<bool>, Condvar)>,
}

impl Sink for BlockedSink {
    fn live(&self, _: LiveUpdate) {}
    fn alert(&self, _: Alert) {}
    fn activity(&self, _: ActivityEntry) {}
    fn agent(&self, _: AgentStatus) {
        let open = lock(&self.gate.0);
        drop(self.gate.1.wait_while(open, |o| !*o).unwrap_or_else(|e| e.into_inner()));
    }
}

#[test]
fn a_quit_is_taken_at_once_while_the_shell_is_blocked_on_a_notification() {
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let launcher = StubLauncher::new(Child::Running { pid: held_pid() });
    let link = AgentLink::paced(
        Dirs::at(tmp.path().join("data")),
        env!("CARGO_PKG_VERSION"),
        Arc::new(BlockedSink { gate: gate.clone() }),
        Box::new(StubShared(launcher.clone())),
        FAST,
    );
    let handle = link.spawn().unwrap();
    wait_state(&link, "the agent is launched", |s| s.child.is_some());
    assert!(link.quit());
    handle.join().unwrap();
    *lock(&gate.0) = true;
    gate.1.notify_all();
}

#[test]
fn a_request_uses_the_connection_that_was_just_published_even_before_the_state_that_says_so() {
    // The step that makes a connection publishes it (`UsePeer`) before its snapshot; the worker that subscribes to the live
    // stream starts in between and used to read the older snapshot, which was already "settled" without a connection (a
    // stall had been shown), so its request failed as unavailable and the subscription was never made.
    let r = rig(false);
    r.launcher.launch().unwrap();
    let found = Discovery::read(&r.link.dirs.discovery()).expect("the in-process agent wrote its file");
    let peer = ports::connect(&found, &(r.sink.clone() as Arc<dyn Sink>)).unwrap();
    *lock(&r.link.peer) = Some(peer);
    assert!(
        !r.link.connected() && r.link.transitions().current().settled(),
        "the link has not published a connection (never spawned: settled, not connected)"
    );
    assert!(r.link.call(Request::Settings).is_ok(), "a published connection is used at once");
    r.launcher.finish(Duration::ZERO);
}

/// Login-start diagnosis (2026-10-31): `SMAppService.status` took about 30 s at login, so the look that starts an attempt does not
/// ask the login service when an agent is already there to connect to (its discovery file beside a held lock). This pins the
/// whole path: the machine marks the look as a decision look, the driver passes that on, and the probe is not called while that
/// look runs. A driver that forwards `deciding: false` (the mutant) calls the probe during the first look.
#[test]
fn the_first_look_does_not_ask_the_login_service_when_an_agent_is_there_to_connect_to() {
    let r = rig(false);
    // An agent of this build is "there": its lock is held and its discovery file is written (its endpoint answers nobody).
    let _held = dyno_agent::instance::InstanceLock::acquire(&r.link.dirs).expect("the test takes the agent lock");
    Discovery {
        endpoint: "no-such-endpoint".into(),
        token: "00".into(),
        pid: std::process::id(),
        started: 0,
        version: env!("CARGO_PKG_VERSION").into(),
        protocol: dyno_core::protocol::PROTOCOL_VERSION,
        build: String::new(),
    }
    .write(&r.link.dirs.discovery())
    .unwrap();
    // The probe records how many looks had been answered when it was first called: 0 means during the first look.
    let first_call_after_looks = Arc::new(std::sync::atomic::AtomicU64::new(u64::MAX));
    let (seen, link) = (first_call_after_looks.clone(), r.link.clone());
    r.link.set_service_probe(Arc::new(move || {
        let looks = link.transitions().current().looks;
        let _ = seen.compare_exchange(u64::MAX, looks, Ordering::SeqCst, Ordering::SeqCst);
        Ok(ServiceState::default())
    }));
    let handle = r.link.spawn().unwrap();
    // Let the link look a few times (the first look decides to connect, the connect fails, the waits that follow look again).
    wait_state(&r.link, "three looks answered", |s| s.looks >= 3);
    let at = first_call_after_looks.load(Ordering::SeqCst);
    assert!(
        at != 0,
        "the service was asked during the first (decision) look, which must not wait for it"
    );
    r.link.quit();
    handle.join().unwrap();
    r.launcher.finish(Duration::ZERO);
}

/// A launcher that only writes its launches into a shared log (the order test below).
struct LoggingLauncher {
    log: Arc<Mutex<Vec<&'static str>>>,
    launched: std::sync::mpsc::Sender<()>,
}

impl Launcher for LoggingLauncher {
    fn launch(&self) -> Result<(), String> {
        lock(&self.log).push("launch");
        let _ = self.launched.send(());
        Err("this launcher starts nothing".into())
    }
    fn child(&self) -> Child {
        Child::None
    }
    fn finish(&self, _: Duration) {}
}

/// Bug 7538-1, the order: the first run's registration (the hook) is done before the link's first launch. The hook
/// waits for a launch for a bounded grace: a link that launches without waiting for it is seen at once (the launch ends the
/// wait, and the log reads launch before the end of the hook), a correct link makes the hook wait out the grace and launches
/// after it. The grace only ever turns a missed bug into a pass, never a pass into a failure.
#[test]
fn the_first_runs_registration_is_done_before_the_first_launch() {
    const GRACE: Duration = Duration::from_millis(300);
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let log = Arc::new(Mutex::new(Vec::new()));
    let (launched_tx, launched_rx) = channel();
    let (status_tx, _status_rx) = channel();
    let link = AgentLink::tuned(
        Dirs::at(tmp.path().join("data")),
        env!("CARGO_PKG_VERSION"),
        Recorder::new(status_tx),
        Box::new(LoggingLauncher {
            log: log.clone(),
            launched: launched_tx,
        }),
        FAST,
        patient(),
    );
    let hook_log = log.clone();
    link.before_first_launch(Box::new(move || {
        lock(&hook_log).push("register: start");
        let _ = launched_rx.recv_timeout(GRACE);
        lock(&hook_log).push("register: done");
    }));
    link.spawn().unwrap();
    wait_state(&link, "the first launch", |_| lock(&log).contains(&"launch"));
    assert_eq!(
        *lock(&log),
        ["register: start", "register: done", "launch"],
        "the link launched an agent before the registration was done"
    );
    link.quit();
}

#[test]
fn an_agent_of_another_build_of_the_same_version_is_asked_to_exit_and_the_new_one_is_used() {
    use dyno_agent::build_id::{build_key, own_build_id};
    // The app asks for this build; the running agent's file says it is another one (an older install of the same version).
    let r = rig_keyed(false, patient(), &build_key(env!("CARGO_PKG_VERSION"), &own_build_id()));
    let old = other_agent(&r.link.dirs);
    let mut d = Discovery::read(&r.link.dirs.discovery()).expect("the old agent wrote its file");
    d.build = "0ld0ld0ld0ld0ld0".into();
    d.write(&r.link.dirs.discovery()).unwrap();
    // The old agent's "process": once asked to exit it ends and frees the data folder (what an exiting process does).
    let asked = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let ended = asked.clone();
    let process = std::thread::spawn(move || {
        paddock_testkit::wait_until("the old agent to be asked to exit", || old.stopped());
        ended.store(true, Ordering::SeqCst);
        old.stop();
    });
    let handle = r.link.spawn().unwrap();
    running(&r.link, &r.statuses);
    wait_state(&r.link, "the new agent after the old one was asked to exit", |s| {
        s.started_by_this_app()
    });
    assert!(
        asked.load(Ordering::SeqCst),
        "the agent of the older build was asked to exit and is not the one in use"
    );
    assert_eq!(
        r.launcher.launches.load(Ordering::SeqCst),
        1,
        "one new agent, started once the folder was free"
    );
    let now = Discovery::read(&r.link.dirs.discovery()).expect("the new agent's file");
    assert_eq!(now.build, own_build_id(), "the link now talks to the new build");
    assert!(r.link.quit());
    handle.join().unwrap();
    process.join().unwrap();
}

#[test]
fn the_wanted_key_follows_a_replaced_agent_file_and_keeps_the_last_answer_when_it_cannot_be_read() {
    use dyno_agent::build_id::build_key;
    let dir = paddock_testkit::private_tempdir().unwrap();
    let path = dir.path().join("paddock-dyno-agent");
    std::fs::write(&path, b"build one").unwrap();
    let there = std::sync::Arc::new(AtomicBool::new(true));
    let (p, ok) = (path.clone(), there.clone());
    let source = super::ports::wanted_key_source("1.1.0", move || {
        if ok.load(Ordering::SeqCst) {
            Ok(p.clone())
        } else {
            Err("gone".into())
        }
    });
    let one = source();
    assert_eq!(one, build_key("1.1.0", &dyno_agent::build_id::file_build_id(&path).unwrap()));
    assert_eq!(source(), one, "an unchanged file keeps its answer");
    let next = dir.path().join("paddock-dyno-agent.new");
    std::fs::write(&next, b"build two!").unwrap();
    std::fs::rename(&next, &path).unwrap();
    let two = source();
    assert_ne!(two, one, "a replaced file is hashed again");
    there.store(false, Ordering::SeqCst);
    assert_eq!(source(), two, "an unreadable program keeps the last answer");
    let never = super::ports::wanted_key_source("1.1.0", || Err("no program".into()));
    assert_eq!(never(), "1.1.0", "with no answer yet the version alone decides");
}

#[test]
fn an_app_updated_while_it_runs_uses_the_agent_of_the_new_build_and_says_to_restart() {
    use dyno_agent::build_id::{build_key, own_build_id};
    // The app started from build A. The files on disk are build B now, and so is the only agent the launcher can start (the
    // in-process agent's build is this test program's). Before the fix the link asked every such agent to exit, forever.
    let r = rig_keyed(false, patient(), env!("CARGO_PKG_VERSION"));
    let key = std::sync::Arc::new(Mutex::new(build_key(env!("CARGO_PKG_VERSION"), "aaaaaaaaaaaaaaaa")));
    let cell = key.clone();
    r.link.set_wanted_source(Arc::new(move || lock(&cell).clone()));
    assert_eq!(
        r.link.wanted_key(),
        build_key(env!("CARGO_PKG_VERSION"), "aaaaaaaaaaaaaaaa"),
        "the first read is the build the app started from"
    );
    assert!(!r.link.app_updated());
    *lock(&key) = build_key(env!("CARGO_PKG_VERSION"), &own_build_id());
    let handle = r.link.spawn().unwrap();
    running(&r.link, &r.statuses);
    wait_state(&r.link, "the new build is in use", |s| s.started_by_this_app());
    assert_eq!(
        r.launcher.launches.load(Ordering::SeqCst),
        1,
        "the agent of the new build was started once and never evicted"
    );
    assert!(matches!(r.launcher.child(), Child::Running { .. }));
    assert!(r.link.app_updated());
    assert_eq!(*lock(&r.sink.updated), [true], "the chip is told once to restart Dyno");
    assert!(r.link.quit());
    handle.join().unwrap();
}

#[test]
fn an_agent_of_the_file_on_disk_is_used_whatever_version_it_reports() {
    use dyno_agent::build_id::{build_key, own_build_id};
    // The app runs as an older version; the files on disk (and the only agent that can start) are a newer one. Before the fix
    // the version never matched: the agent was asked to exit and started again, forever.
    let r = rig_keyed(false, patient(), "0.0.1");
    let key = build_key("0.0.1", &own_build_id());
    r.link.set_wanted_source(Arc::new(move || key.clone()));
    let handle = r.link.spawn().unwrap();
    running(&r.link, &r.statuses);
    assert_eq!(
        r.launcher.launches.load(Ordering::SeqCst),
        1,
        "at most one launch, no eviction loop"
    );
    assert!(r.launcher.refused.lock().unwrap().is_empty());
    assert!(r.link.quit());
    handle.join().unwrap();
}

#[test]
fn an_unreadable_agent_program_is_logged_once_per_reason_with_the_reason() {
    let _ = crate::logging::testlog::lines(); // installs the capture before anything is logged
    let marker = format!("unique-{}", std::process::id());
    let why = marker.clone();
    let no_program = super::ports::wanted_key_source("1.1.0", move || Err(format!("{why} is missing")));
    let scratch = paddock_testkit::canonical_tempdir();
    let gone = scratch.join("gone");
    let g = gone.clone();
    let no_file = super::ports::wanted_key_source("1.1.0", move || Ok(g.clone()));
    for _ in 0..3 {
        assert_eq!(no_program(), "1.1.0");
        assert_eq!(no_file(), "1.1.0");
    }
    let lines = crate::logging::testlog::lines();
    let told = |needle: &str| lines.iter().filter(|l| l.contains(needle)).count();
    assert_eq!(
        told(&format!("{marker} is missing")),
        1,
        "one line per reason, however many reads: {lines:?}"
    );
    assert_eq!(told(&format!("{} cannot be read", gone.display())), 1, "{lines:?}");
}

#[test]
fn the_updated_flag_latches_once_the_files_have_changed() {
    use dyno_agent::build_id::build_key;
    let r = rig_keyed(false, patient(), "1.0.0");
    let key = std::sync::Arc::new(Mutex::new(build_key("1.0.0", "aaaaaaaaaaaaaaaa")));
    let cell = key.clone();
    r.link.set_wanted_source(Arc::new(move || lock(&cell).clone()));
    r.link.wanted_key();
    *lock(&key) = build_key("1.0.0", "bbbbbbbbbbbbbbbb");
    r.link.wanted_key();
    assert!(r.link.app_updated());
    // Another read (the look and connect threads both read) that sees the old key again does not clear it.
    *lock(&key) = build_key("1.0.0", "aaaaaaaaaaaaaaaa");
    r.link.wanted_key();
    assert!(r.link.app_updated(), "the flag flapped back");
    assert_eq!(*lock(&r.sink.updated), [true], "the chip is told once");
}

#[test]
fn an_agent_of_the_file_on_disk_with_another_protocol_is_marked_so_it_is_not_evicted() {
    use dyno_agent::build_id::build_key;
    let key = build_key("1.1.0", "aaaa");
    let mut d = disc_built("1.2.0", "aaaa");
    d.protocol = dyno_core::protocol::PROTOCOL_VERSION + 1;
    let h = super::ports::hint_of(&d, &key);
    assert!(!h.same_build && h.of_disk_file, "{h:?}");
    let other = super::ports::hint_of(&disc_built("1.1.0", "bbbb"), &key);
    assert!(!other.same_build && !other.of_disk_file, "another build is replaced as before");
}

#[test]
fn a_first_read_without_a_build_id_does_not_make_a_later_hashed_read_an_update() {
    use dyno_agent::build_id::build_key;
    let r = rig_keyed(false, patient(), "1.0.0");
    let key = std::sync::Arc::new(Mutex::new("1.0.0".to_string())); // the file could not be hashed yet
    let cell = key.clone();
    r.link.set_wanted_source(Arc::new(move || lock(&cell).clone()));
    r.link.wanted_key();
    *lock(&key) = build_key("1.0.0", "aaaaaaaaaaaaaaaa");
    r.link.wanted_key();
    assert!(!r.link.app_updated(), "a key that gained its build id is not a replaced file");
    *lock(&key) = build_key("1.0.0", "bbbbbbbbbbbbbbbb");
    r.link.wanted_key();
    assert!(r.link.app_updated(), "the hashed build changed: updated");
}

/// The wiring from the link's `wanted_key` latch through the driver's look to the machine: an agent that holds the folder, is the
/// installed file (its build is the wanted one) and speaks another protocol is left alone, and the chip's cause depends on whether this
/// app really was updated while it ran.
fn installed_agent_of_another_protocol(updated: bool) -> Option<Stall> {
    use dyno_agent::build_id::build_key;
    let r = stub_rig(Child::Exited {
        code: Some(dyno_agent::cli::EXIT_ALREADY_RUNNING),
    });
    let holder = other_agent(&r.link.dirs);
    let mut file = holder.discovery.clone();
    file.protocol = dyno_core::protocol::PROTOCOL_VERSION + 1;
    file.build = "aaaaaaaaaaaaaaaa".into();
    file.write(&r.link.dirs.discovery()).unwrap();
    let key = Arc::new(Mutex::new(build_key(
        env!("CARGO_PKG_VERSION"),
        if updated { "bbbbbbbbbbbbbbbb" } else { "aaaaaaaaaaaaaaaa" },
    )));
    let cell = key.clone();
    r.link.set_wanted_source(Arc::new(move || lock(&cell).clone()));
    r.link.wanted_key(); // the build this app started from
    *lock(&key) = build_key(env!("CARGO_PKG_VERSION"), "aaaaaaaaaaaaaaaa"); // the files on disk now
    let handle = r.link.spawn().unwrap();
    let s = wait_state(&r.link, "a stall for the installed agent of another protocol", |s| {
        matches!(s.stall.map(|(_, k)| k), Some(Stall::AppUpdated | Stall::AgentMismatch))
    });
    assert_eq!(r.launcher.launches(), 0, "nothing is started beside it");
    r.link.quit();
    handle.join().unwrap();
    s.stall.map(|(_, k)| k)
}

#[test]
fn the_installed_agent_of_another_protocol_is_an_update_only_when_the_link_saw_the_files_change() {
    assert_eq!(installed_agent_of_another_protocol(true), Some(Stall::AppUpdated));
    assert_eq!(installed_agent_of_another_protocol(false), Some(Stall::AgentMismatch));
}
