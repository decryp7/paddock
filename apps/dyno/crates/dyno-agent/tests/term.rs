//! TERM ends the real `dyno-agent` (macOS sends it at logout and shutdown, launchd at unload). The first VM run found an agent
//! that ignored it and needed KILL. These tests start the real binary on a temporary data folder (`PADDOCK_DYNO_DATA_DIR`), send TERM and
//! wait for it to exit; the wait is the family's hang guard, which only keeps a broken agent from hanging the test.
//!
//! After TERM the agent has 10 s, by the clock; then it ends itself with 143. A computer that stands still for so long therefore changes how
//! it ends. So TERM is sent only where TERM is the subject, and a stop that had begun by then is "not measured" there ([`stopped_by_term`]). Every other test asks
//! the agent to stop as the app does ([`ends`]), which has no such limit: a stop that hangs is red there.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use paddock_proc::ProcessId;
use paddock_testkit::{TestChild, TestCommand, HANG_GUARD};
use std::process::Stdio;
use std::sync::mpsc::channel;
use std::time::Duration;

/// An agent this test started. It is ended and reaped when dropped, so a failed assertion never leaves one running; a test that
/// stops it itself takes the child out with [`Agent::into_child`].
struct Agent(Option<TestChild>);

impl Agent {
    fn id(&self) -> u32 {
        self.0.as_ref().expect("the agent is held").id()
    }

    fn into_child(mut self) -> TestChild {
        self.0.take().expect("the agent is held")
    }

    /// `None` while it runs, else how it ended.
    fn exited(&mut self) -> Option<std::process::ExitStatus> {
        self.0.as_mut().and_then(|c| c.try_wait().ok().flatten())
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            if let Some(id) = ProcessId::of(child.id()) {
                let _ = paddock_proc::end(id);
            }
            let _ = child.wait();
        }
    }
}

/// Waits until `ready` holds. It stops at once, saying how, when the agent has exited (it will never be ready), and after `guard`
/// when it is still running (hung or starved); both messages say which, so a failure explains itself (ER-27).
fn wait_ready(agent: &mut Agent, mut ready: impl FnMut() -> bool, guard: Duration) -> Result<(), String> {
    let began = std::time::Instant::now();
    loop {
        if ready() {
            return Ok(());
        }
        if let Some(status) = agent.exited() {
            return Err(format!(
                "the agent exited before it was ready ({status:?}, after {:?})",
                began.elapsed()
            ));
        }
        if began.elapsed() >= guard {
            return Err(format!("the agent was still running but not ready after {guard:?}"));
        }
        // pace: how often the file and the child are looked at; the guard above is the harness's bound.
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn start(dir: &std::path::Path) -> Agent {
    start_as(dir, &["run"])
}

/// As the login service starts it.
fn start_as_the_service(dir: &std::path::Path) -> Agent {
    start_as(dir, &["run", dyno_agent::cli::WAIT])
}

fn start_as(dir: &std::path::Path, words: &[&str]) -> Agent {
    start_program(env!("CARGO_BIN_EXE_paddock-dyno-agent").as_ref(), dir, words)
}

fn start_program(program: &std::path::Path, dir: &std::path::Path, words: &[&str]) -> Agent {
    // Its standard error goes to a file beside the data folder, one per agent, for `evidence` (the line a forced end writes).
    let stderr = std::fs::File::create(stderr_file(dir, &format!("{}", next_agent()))).expect("the stderr file");
    Agent(Some(
        TestCommand::new(program)
            .args(words)
            .env(dyno_core::names::DATA_VARIABLE, dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(stderr)
            .spawn()
            .expect("the agent program starts"),
    ))
}

fn next_agent() -> u32 {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
}

fn stderr_file(dir: &std::path::Path, n: &str) -> std::path::PathBuf {
    dir.parent()
        .expect("the data folder has a parent")
        .join(format!("agent-{n}.stderr"))
}

/// What the agents of `dirs` wrote (their standard error and their dated log), for a failing assertion's message (ER-27): a
/// forced end says there whether the start or the stop ran out of time and what the stop was waiting on.
fn evidence(dirs: &dyno_agent::paths::Dirs) -> String {
    let mut out = String::new();
    let parent = dirs.root().parent().expect("the data folder has a parent");
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(parent)
        .map(|d| d.filter_map(|e| e.ok().map(|e| e.path())).collect())
        .unwrap_or_default();
    files.extend(
        std::fs::read_dir(dirs.logs())
            .map(|d| d.filter_map(|e| e.ok().map(|e| e.path())).collect::<Vec<_>>())
            .unwrap_or_default(),
    );
    for f in files.iter().filter(|p| p.extension().is_some_and(|x| x == "stderr" || x == "log")) {
        let text = std::fs::read_to_string(f).unwrap_or_default();
        let name = f.file_name().and_then(|n| n.to_str()).unwrap_or("?");
        out.push_str(&format!("\n---- {name} ----\n{text}"));
    }
    out
}

/// The agent is ready when its discovery file is there; a failure says how, with what the agent wrote (ER-27).
fn ready(agent: &mut Agent, dirs: &dyno_agent::paths::Dirs) {
    wait_ready(
        agent,
        || dyno_agent::discovery::Discovery::read(&dirs.discovery()).is_some(),
        HANG_GUARD,
    )
    .unwrap_or_else(|why| panic!("{why}{}", evidence(dirs)));
}

/// Asks the child to stop with SIGTERM through paddock-proc, by the identity of the process this test holds (its own unreaped
/// `Child`, so its pid cannot have been handed on).
fn term(child: &Agent) {
    let id = ProcessId::of(child.id()).expect("the child is running");
    assert!(paddock_proc::ask(id), "the TERM was not delivered");
}

/// Waits for the child to exit (on a thread, so the wait itself is bounded by the guard); ends it and fails when it does not.
fn exits(agent: Agent) -> std::process::ExitStatus {
    let mut child = agent.into_child();
    let id = child.id();
    let (tx, rx) = channel();
    let waiter = std::thread::spawn(move || {
        let status = child.wait().expect("wait");
        let _ = tx.send(status);
    });
    match rx.recv_timeout(HANG_GUARD) {
        Ok(status) => {
            waiter.join().unwrap();
            status
        }
        Err(_) => {
            if let Some(id) = ProcessId::of(id) {
                let _ = paddock_proc::end(id);
            }
            panic!("the agent did not end (it had to be killed)");
        }
    }
}

/// Asks the agent that runs to stop, as the app does, and sees it end cleanly, however long that takes.
fn ends(mut agent: Agent, dirs: &dyno_agent::paths::Dirs) {
    use dyno_core::protocol::Request;
    // One try to connect has 10 s, which a computer that stands still can use up.
    let mut connected = Err("not tried".to_string());
    let connects = || {
        connected = dyno_agent::cli::connect(dirs);
        connected.is_ok()
    };
    if let Err(why) = wait_ready(&mut agent, connects, HANG_GUARD) {
        panic!("{why}; the last try to connect: {:?}{}", connected.err(), evidence(dirs));
    }
    let (peer, _) = connected.unwrap();
    // Its answer can get lost, because it ends; how it ended says the rest.
    let answer = dyno_agent::cli::ask_within(&peer, Request::Shutdown, HANG_GUARD);
    peer.close();
    let status = exits(agent);
    assert_eq!(status.code(), Some(0), "{status:?}, {answer:?}{}", evidence(dirs));
}

/// Sends TERM to the agent that runs and sees it end cleanly. `Some`: its stop had begun when the 10 s ran out, which a test can't judge.
/// "Waiting on nothing" is an agent that had not begun to stop after 10 s: red. Nearly always it didn't notice the signal; a computer
/// that stands still for 10 s right after TERM can give the same words.
#[must_use]
fn stopped_by_term(agent: Agent, dirs: &dyno_agent::paths::Dirs) -> Option<String> {
    term(&agent);
    let status = exits(agent);
    let said = evidence(dirs);
    let began = said.contains("the stop did not finish in time") && !said.contains("waiting on nothing");
    if status.code() == Some(143) && began {
        return Some(format!("the agent's stop took longer than its 10 s{said}"));
    }
    assert_eq!(status.code(), Some(0), "{status:?}{said}");
    None
}

#[test]
fn term_stops_a_running_agent_cleanly_and_removes_its_discovery_file() {
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let dirs = dyno_agent::paths::Dirs::at(tmp.path().join("data"));
    let mut child = start(dirs.root());
    // Ready: the agent has written its discovery file (the handshake the app uses). The wait is on the file and on the child.
    ready(&mut child, &dirs);
    if let Some(why) = stopped_by_term(child, &dirs) {
        paddock_testkit::not_measured!(&why, "run it on a computer with less to do");
    }
    assert!(!dirs.discovery().exists(), "the discovery file was left behind");
    paddock_testkit::lock::await_free("the agent lock is released", || dyno_agent::instance::is_held(&dirs));
}

#[test]
fn term_sent_while_the_agent_is_starting_still_ends_it() {
    // TERM right after the spawn lands before the handlers, or in the middle of the start, or after it: whichever, the agent
    // ends (the start does not look at the flag, a thread of its own does).
    for _ in 0..3 {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let dirs = dyno_agent::paths::Dirs::at(tmp.path().join("data"));
        let child = start(dirs.root());
        term(&child);
        let _ = exits(child);
        paddock_testkit::lock::await_free("the agent lock is released", || dyno_agent::instance::is_held(&dirs));
    }
}

/// The agent's own log (login-start diagnosis, 2026-10-31): one dated paddock-log file per process, with a line per step of the start
/// and a millisecond count, so a slow connect after login can be told from the agent's side (store open, endpoint bound, running)
/// and from the app's. Names and numbers only. The agent started by launchd has no stderr that anyone reads: this file is it.
#[test]
fn the_agents_start_and_stop_are_in_its_own_dated_log_with_millisecond_counts() {
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let dirs = dyno_agent::paths::Dirs::at(tmp.path().join("data"));
    let mut child = start(dirs.root());
    ready(&mut child, &dirs);
    ends(child, &dirs);
    let file = std::fs::read_dir(dirs.logs())
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("paddock-dyno-agent.") && n.ends_with(".log"))
        })
        .expect("a paddock-dyno-agent.<day>.log in the log folder");
    let lines: Vec<serde_json::Value> = std::fs::read_to_string(file)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let at = |what: &str| {
        lines
            .iter()
            .position(|l| l["@m"].as_str() == Some(what))
            .unwrap_or_else(|| panic!("no {what:?} in {lines:#?}"))
    };
    let order = [
        "Agent starting",
        "Agent lock taken",
        "Agent store open",
        "Agent endpoint bound",
        "Agent running",
        "Agent stopping",
        "Agent stopped",
    ];
    let places: Vec<usize> = order.iter().map(|w| at(w)).collect();
    assert!(places.windows(2).all(|w| w[0] < w[1]), "in order: {places:?}");
    for step in [
        "Agent lock taken",
        "Agent store open",
        "Agent endpoint bound",
        "Agent running",
        "Agent stopped",
    ] {
        assert!(
            lines[at(step)]["ElapsedMs"].is_u64(),
            "{step} carries ElapsedMs: {}",
            lines[at(step)]
        );
    }
    let starting = &lines[at("Agent starting")];
    assert!(starting["ParentPid"].is_u64() && starting["Arch"].is_string(), "{starting}");
    assert_eq!(lines[at("Agent endpoint bound")]["DiscoveryWritten"], serde_json::Value::Bool(true));
    let text = serde_json::to_string(&lines).unwrap();
    assert!(
        !text.contains(tmp.path().to_str().unwrap()),
        "no path of the test folder in the log: {text}"
    );
}

/// A second agent on a held data folder is refused and says so in its own dated log: the exit code 3 the app reads, why, who holds the
/// folder (its pid, from its discovery file) and what started the refused one. This is the line a bundle needs when "another Dyno agent
/// holds the data folder" is shown.
#[test]
fn a_refused_second_agent_logs_why_who_holds_the_folder_and_exit_code_3() {
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let dirs = dyno_agent::paths::Dirs::at(tmp.path().join("data"));
    let mut first = start(dirs.root());
    let first_pid = first.id();
    ready(&mut first, &dirs);
    let second = exits(start(dirs.root()));
    assert_eq!(
        second.code(),
        Some(dyno_agent::cli::EXIT_ALREADY_RUNNING),
        "{second:?}{}",
        evidence(&dirs)
    );
    ends(first, &dirs);
    let file = std::fs::read_dir(dirs.logs())
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("paddock-dyno-agent.") && n.ends_with(".log"))
        })
        .expect("a paddock-dyno-agent.<day>.log");
    let lines: Vec<serde_json::Value> = std::fs::read_to_string(file)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let refused = lines
        .iter()
        .find(|l| l["@m"].as_str() == Some("Agent refused: another agent holds the data folder"))
        .unwrap_or_else(|| panic!("no refusal in {lines:#?}"));
    assert_eq!(refused["ExitCode"], 3);
    assert_eq!(refused["HolderPid"], u64::from(first_pid));
    assert!(refused["Reason"].is_string() && refused["ParentName"].is_string(), "{refused}");
}

fn waits(agent: &mut Agent, dirs: &dyno_agent::paths::Dirs) {
    let said = || evidence(dirs).contains("Agent waits: another agent holds the data folder");
    wait_ready(agent, said, HANG_GUARD).unwrap_or_else(|why| panic!("{why}{}", evidence(dirs)));
}

fn is_the_agent(agent: &Agent, dirs: &dyno_agent::paths::Dirs) -> bool {
    dyno_agent::discovery::Discovery::read(&dirs.discovery()).is_some_and(|d| d.pid == agent.id())
}

/// One start, not one every 10 seconds, and no gap when the first one ends.
#[test]
fn the_services_agent_waits_while_another_runs_and_then_takes_over() {
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let dirs = dyno_agent::paths::Dirs::at(tmp.path().join("data"));
    let mut apps = start(dirs.root());
    ready(&mut apps, &dirs);
    let mut services = start_as_the_service(dirs.root());
    waits(&mut services, &dirs);
    assert!(is_the_agent(&apps, &dirs) && services.exited().is_none());
    ends(apps, &dirs);
    let took_over = wait_ready(
        &mut services,
        || dyno_agent::discovery::Discovery::read(&dirs.discovery()).is_some(),
        HANG_GUARD,
    );
    assert!(
        took_over.is_ok() && is_the_agent(&services, &dirs),
        "{took_over:?}{}",
        evidence(&dirs)
    );
    ends(services, &dirs);
}

/// "When it starts the next time" holds for an agent that was started long ago and only waited.
#[test]
fn an_agent_that_waited_logs_as_the_person_chose_meanwhile() {
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let dirs = dyno_agent::paths::Dirs::at(tmp.path().join(dyno_core::names::AGENT_FOLDER));
    let mut apps = start(dirs.root());
    ready(&mut apps, &dirs);
    let mut services = start_as_the_service(dirs.root());
    waits(&mut services, &dirs);
    let settings = r#"{"version":1,"sections":{"pd.logging":{"level":"debug"}}}"#;
    std::fs::write(tmp.path().join("settings.json"), settings).unwrap();
    ends(apps, &dirs);
    ready(&mut services, &dirs);
    ends(services, &dirs);
    let changed = |line: &&str| line.contains("The log's level was changed while this agent waited");
    let said = evidence(&dirs);
    let line = said.lines().find(changed).unwrap_or_else(|| panic!("the level stayed{said}"));
    let line: serde_json::Value = serde_json::from_str(line).unwrap();
    assert_eq!((&line["Before"], &line["Level"]), (&"Info".into(), &"Debug".into()));
}

/// An update replaced the files while it waited. It never runs the old code under the name of the new one: it ends, and the service manager
/// starts the new one.
#[test]
fn an_agent_whose_file_is_replaced_while_it_waits_ends() {
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let dirs = dyno_agent::paths::Dirs::at(tmp.path().join("data"));
    let program = tmp.path().join("agent-of-the-service");
    let source = env!("CARGO_BIN_EXE_paddock-dyno-agent");
    std::fs::copy(source, &program).unwrap();
    let mut apps = start(dirs.root());
    ready(&mut apps, &dirs);
    let mut services = start_program(&program, dirs.root(), &["run", dyno_agent::cli::WAIT]);
    waits(&mut services, &dirs);
    let new = tmp.path().join("new");
    std::fs::copy(source, &new).unwrap();
    std::fs::rename(&new, &program).unwrap();
    let status = exits(services);
    assert_eq!(status.code(), Some(0), "{status:?}{}", evidence(&dirs));
    assert!(is_the_agent(&apps, &dirs), "the one that runs is left alone");
    ends(apps, &dirs);
}

/// Turned off or at the end of the session, the service manager ends an agent that never had its turn.
#[test]
fn term_ends_an_agent_that_waits() {
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let dirs = dyno_agent::paths::Dirs::at(tmp.path().join("data"));
    let mut apps = start(dirs.root());
    ready(&mut apps, &dirs);
    let mut services = start_as_the_service(dirs.root());
    waits(&mut services, &dirs);
    term(&services);
    let status = exits(services);
    // It looks for the signal twice a second. Red with 143 also when the computer stood still for 10 s right after TERM.
    assert_eq!(status.code(), Some(0), "{status:?}{}", evidence(&dirs));
    assert!(is_the_agent(&apps, &dirs), "the one that runs is left alone");
    ends(apps, &dirs);
}

/// The app and the login service start together. Either may be first; in the end one agent runs, and it is the service's.
#[test]
fn app_and_service_starting_together_end_with_one_agent() {
    for app_first in [true, false] {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let dirs = dyno_agent::paths::Dirs::at(tmp.path().join("data"));
        let start_app = || start(dirs.root());
        let start_service = || start_as_the_service(dirs.root());
        let (mut apps, mut services) = if app_first {
            let apps = start_app();
            (apps, start_service())
        } else {
            let services = start_service();
            (start_app(), services)
        };
        // Either the app's has the folder, or it was refused because the service's has it.
        let mut refused = None;
        wait_ready(
            &mut services,
            || {
                refused = apps.exited();
                refused.is_some() || is_the_agent(&apps, &dirs)
            },
            HANG_GUARD,
        )
        .unwrap_or_else(|why| panic!("{why}{}", evidence(&dirs)));
        match refused {
            Some(status) => assert_eq!(status.code(), Some(dyno_agent::cli::EXIT_ALREADY_RUNNING), "{}", evidence(&dirs)),
            None => {
                ends(apps, &dirs);
            }
        }
        let took_over = wait_ready(
            &mut services,
            || dyno_agent::discovery::Discovery::read(&dirs.discovery()).is_some(),
            HANG_GUARD,
        );
        assert!(
            took_over.is_ok() && is_the_agent(&services, &dirs),
            "{took_over:?}{}",
            evidence(&dirs)
        );
        ends(services, &dirs);
    }
}

/// ER-14: an agent on a data folder of its own (`PADDOCK_DYNO_DATA_DIR`, as every test and development agent runs) never talks to this
/// computer's helper. The installed helper reads with `powermetrics` and sets and cancels the OS's scheduled wakes: a test agent
/// that reached it read the real machine, made its own stop wait out those calls (CI job 33005) and, on start, cancelled every
/// Dyno wake its fresh folder did not own.
#[test]
fn an_agent_on_a_data_folder_of_its_own_never_asks_this_computers_helper() {
    use dyno_core::protocol::{Reply, Request};
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let dirs = dyno_agent::paths::Dirs::at(tmp.path().join("data"));
    let mut child = start(dirs.root());
    ready(&mut child, &dirs);
    let (peer, _) = dyno_agent::cli::connect(&dirs).unwrap();
    let status = match dyno_agent::cli::ask_within(&peer, Request::HelperStatus, HANG_GUARD) {
        Ok(Reply::HelperStatus(s)) => *s,
        other => panic!("{other:?}{}", evidence(&dirs)),
    };
    peer.close();
    ends(child, &dirs);
    assert_eq!(
        status.state,
        dyno_core::helper_wire::HelperState::NotIncluded,
        "{status:?}{}",
        evidence(&dirs)
    );
    assert!(status.message.contains("data folder of its own"), "{status:?}");
    let log = evidence(&dirs);
    // The status above came from the agent's own "no helper" answer; nothing reached a helper process either.
    for asked in ["Helper call", "Helper build checked"] {
        assert!(!log.contains(asked), "the agent asked a helper ({asked}):{log}");
    }
}

/// A stand-in for an agent that never writes its discovery file: a shell that exits at once, or sleeps.
fn fake_agent(script: &str) -> Agent {
    Agent(Some(
        TestCommand::new("sh")
            .args(["-c", script])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the shell starts"),
    ))
}

/// The harness's readiness wait (CI run 7918: four tests failed after 40 s on a starved host with nothing to say why). An agent
/// that has already exited is reported at once and not waited for to the end of the guard, and the report says it exited.
#[test]
fn the_wait_for_ready_reports_an_agent_that_exited_at_once() {
    let mut agent = fake_agent("exit 7");
    let began = std::time::Instant::now();
    let why = wait_ready(&mut agent, || false, Duration::from_secs(30)).unwrap_err();
    assert!(why.contains("exited before it was ready"), "{why}");
    assert!(why.contains('7'), "the exit code is in the message: {why}");
    assert!(
        began.elapsed() < Duration::from_secs(20),
        "an exited agent is not waited for to the guard: {:?}",
        began.elapsed()
    );
}

/// A hung or starved agent that never writes its file is reported after the guard as still running, and ending the wait's owner ends
/// the agent: no process is left behind (ER-14).
#[test]
fn the_wait_for_ready_names_a_hung_agent_and_dropping_it_ends_the_process() {
    let mut agent = fake_agent("sleep 300");
    let pid = agent.id();
    let why = wait_ready(&mut agent, || false, Duration::from_millis(300)).unwrap_err();
    assert!(why.contains("still running but not ready"), "{why}");
    assert!(ProcessId::of(pid).is_some(), "the stand-in is still running before the drop");
    drop(agent);
    assert!(ProcessId::of(pid).is_none(), "the dropped agent was left running (pid {pid})");
}

/// A discovery file that appears makes the wait return without waiting for the guard.
#[test]
fn the_wait_for_ready_returns_when_the_file_appears() {
    let mut agent = fake_agent("sleep 300");
    let mut looks = 0;
    wait_ready(
        &mut agent,
        || {
            looks += 1;
            looks > 3
        },
        Duration::from_secs(30),
    )
    .unwrap();
}
