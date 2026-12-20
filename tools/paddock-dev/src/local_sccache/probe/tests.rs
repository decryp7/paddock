//! Tests of the compile probe and the bypass (decision 815 of 2026-12-20). The server is a fake on a free loopback port in this test
//! process (it accepts, and answers, answers late or never, as each test says); the sccache program is a script that talks to that port;
//! the home is a temporary folder. The real server on the default port, the real home and the real tools are never seen (ER-14), and no
//! test ends a process.

use super::*;
use crate::local_sccache::{Install, Look, Outcome, install_path, prepare_look, run_folder};
use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

fn quick() -> Limits {
    Limits {
        probe: Duration::from_millis(1500),
        stats: Duration::from_millis(1500),
        window: Duration::from_millis(100),
        reuse: Duration::ZERO,
    }
}

// ---- the fake server and the fake sccache ----

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// Answers every request at once.
    Healthy,
    /// Accepts and never answers (stuck).
    Silent,
    /// The first compile request is answered long after the limit, later ones at once (slow, not stuck).
    SlowFirst,
    /// A queue: every compile waits, while statistics answer at once and the finished work rises with each look.
    Queue,
    /// Compiles are held for good (every slot is busy on a long compile), statistics answer at once and the finished work stands still.
    Holds,
}

struct FakeServer {
    port: u16,
    requests: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    seen_compiles: Arc<AtomicU64>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl FakeServer {
    fn start(mode: Mode, folder: &str) -> FakeServer {
        FakeServer::start_on(mode, folder, 0)
    }

    /// On `port` (0: any free one).
    fn start_on(mode: Mode, folder: &str, port: u16) -> FakeServer {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let mode = Arc::new(Mutex::new(mode));
        let requests = Arc::new(AtomicU64::new(5));
        let hits = Arc::new(AtomicU64::new(7));
        let stop = Arc::new(AtomicBool::new(false));
        let seen_compiles = Arc::new(AtomicU64::new(0));
        let (m, r, h, s, c, folder) = (
            mode.clone(),
            requests.clone(),
            hits.clone(),
            stop.clone(),
            seen_compiles.clone(),
            folder.to_string(),
        );
        let thread = std::thread::spawn(move || {
            let mut held: Vec<TcpStream> = Vec::new();
            while !s.load(Ordering::SeqCst) {
                if let Ok((conn, _)) = listener.accept() {
                    {
                        let mode = *m.lock().unwrap();
                        let _ = conn.set_nonblocking(false);
                        let mut line = String::new();
                        let _ = BufReader::new(conn.try_clone().unwrap()).read_line(&mut line);
                        let mut out = conn;
                        let compile = line.trim() == "compile";
                        let nth = if compile {
                            r.fetch_add(1, Ordering::SeqCst);
                            c.fetch_add(1, Ordering::SeqCst)
                        } else {
                            u64::MAX
                        };
                        match mode {
                            Mode::Silent => held.push(out),
                            Mode::Queue | Mode::Holds if compile => held.push(out),
                            Mode::SlowFirst if compile && nth == 0 => {
                                // Answered only when the test ends: long after any limit.
                                held.push(out);
                            }
                            _ => {
                                let text = if compile {
                                    "compiled\n".to_string()
                                } else {
                                    if mode == Mode::Queue {
                                        h.fetch_add(1, Ordering::SeqCst);
                                    }
                                    format!(
                                        "Cache hits                            {}\nCache misses                          2\nCompile requests                      {}\nEffective cache mode            ReadWrite\nCache location                  Local disk: \"{folder}\"\n",
                                        h.load(Ordering::SeqCst),
                                        r.load(Ordering::SeqCst)
                                    )
                                };
                                let _ = out.write_all(text.as_bytes());
                            }
                        }
                    }
                }
            }
        });
        FakeServer {
            port,
            requests,
            stop,
            seen_compiles,
            thread: Some(thread),
        }
    }
}

impl Drop for FakeServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wakes the accepting thread, which looks at the flag after each connection.
        let _ = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Everything one test needs: the home, the program, the environment and the server.
struct World {
    home: tempfile::TempDir,
    env: HashMap<String, String>,
    server: FakeServer,
    program: String,
}

/// The fake `sccache`: it records start and stop in `calls`, and sends the other requests to the server's port and prints the answer.
const SCRIPT: &str = r#"#!/bin/bash
here="$(dirname "$0")"
ask() { exec 3<>/dev/tcp/127.0.0.1/"$SCCACHE_SERVER_PORT" || exit 7; printf '%s\n' "$1" >&3; cat <&3; }
case "$1" in
  --version) echo "sccache 0.22.0" ;;
  --start-server) echo start >>"$here/calls" ;;
  --stop-server) echo stop >>"$here/calls" ;;
  --show-adv-stats) [ -e "$here/failstats" ] && exit 5; ask stats ;;
  *) echo "${SCCACHE_DIR:-unset}|${SCCACHE_ERROR_LOG:-unset}|${SCCACHE_IGNORE_SERVER_IO_ERROR:-unset}" >>"$here/envs"; [ -e "$here/failcompile" ] && exit 3; ask compile ;;
esac
"#;

fn world(mode: Mode) -> World {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    let cache = home.path().join("cache").display().to_string();
    let tools = home.path().join("fakebin");
    std::fs::create_dir_all(&tools).unwrap();
    // A compiler that answers `-vV` at once.
    let rustc = tools.join("rustc");
    std::fs::write(&rustc, "#!/bin/sh\necho 'rustc 1.0.0'\n").unwrap();
    let server = FakeServer::start(mode, &cache);
    let mut env: HashMap<String, String> = HashMap::new();
    env.insert("PADDOCK_DEV_HOME".into(), home.path().display().to_string());
    env.insert("SCCACHE_DIR".into(), cache);
    env.insert("PATH".into(), format!("{}:/usr/bin:/bin", tools.display()));
    env.insert("SCCACHE_SERVER_PORT".into(), server.port.to_string());
    let bin = install_path(&env).unwrap();
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    std::fs::write(&bin, SCRIPT).unwrap();
    for p in [&bin, &rustc] {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    // What `./dev sccache env` did once on this machine.
    crate::local_sccache::write_shim(&bin).unwrap();
    let program = bin.display().to_string();
    World {
        home,
        env,
        server,
        program,
    }
}

impl World {
    fn run(&self) -> PathBuf {
        run_folder(&self.env).unwrap()
    }

    fn calls(&self) -> Vec<String> {
        let f = install_path(&self.env).unwrap().with_file_name("calls");
        std::fs::read_to_string(f).unwrap_or_default().lines().map(str::to_string).collect()
    }

    fn events(&self) -> Vec<String> {
        std::fs::read_to_string(self.run().join("events.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .filter_map(|v| v["event"].as_str().map(str::to_string))
            .collect()
    }

    fn bypass(&self) -> bool {
        self.run().join(format!("bypass-{}", self.server.port)).exists()
    }
}

fn me() -> Option<ProcessId> {
    ProcessId::of(std::process::id())
}

/// [`prepare_look`] against the world; `listener` is the identity the look reports for the port (each call).
fn prepare_with(w: &World, program: Option<String>, limits: Limits, listener: &dyn Fn(u16) -> Option<ProcessId>) -> (Outcome, Vec<String>) {
    prepare_with_kids(w, program, limits, listener, false)
}

/// As [`prepare_with`]; `children`: whether the listener has a child process (a compile runs).
fn prepare_with_kids(
    w: &World,
    program: Option<String>,
    limits: Limits,
    listener: &dyn Fn(u16) -> Option<ProcessId>,
    children: bool,
) -> (Outcome, Vec<String>) {
    let said = std::cell::RefCell::new(Vec::new());
    let say = |l: &str| said.borrow_mut().push(l.to_string());
    let who = |_: u16| program.clone();
    let kids = move |_: u16| children;
    let out = prepare_look(
        &w.env,
        Install::Never,
        None,
        &Look {
            program_of: &who,
            has_children: &kids,
            say: &say,
            idle_window: Duration::ZERO,
            listener_id: listener,
            limits,
        },
    );
    (out, said.into_inner())
}

fn prepare(w: &World) -> (Outcome, Vec<String>) {
    prepare_with(w, Some(w.program.clone()), quick(), &|_| me())
}

fn off_reason(out: &Outcome) -> &str {
    match out {
        Outcome::Off { reason, warn: true } => reason,
        other => panic!("expected a warned Off, got {other:?}"),
    }
}

// ---- one test per kind of server ----

#[test]
fn a_healthy_server_answers_the_test_compile_and_is_used_untouched() {
    let w = world(Mode::Healthy);
    let (out, _) = prepare(&w);
    assert!(matches!(out, Outcome::Ready(_)), "{out:?}");
    assert!(w.calls().is_empty(), "never started or stopped: {:?}", w.calls());
    assert!(!w.bypass());
    assert_eq!(w.events(), ["probe-answered"]);
    assert_eq!(
        w.server.seen_compiles.load(Ordering::SeqCst),
        1,
        "one real compile went through the server"
    );
}

#[test]
fn a_server_too_slow_for_the_limit_leads_to_a_bypass_that_ends_nothing() {
    let w = world(Mode::SlowFirst);
    let limits = Limits {
        probe: Duration::from_millis(200),
        ..quick()
    };
    // The first compile is held past the limit, as a store that needs seconds a request would hold it.
    let (out, _) = prepare_with(&w, Some(w.program.clone()), limits, &|_| me());
    assert!(off_reason(&out).contains("did not answer"), "{out:?}");
    assert!(w.bypass() && w.calls().is_empty(), "a bypass only; the server is never touched");
}

#[test]
fn a_server_working_through_a_queue_is_busy_not_stuck_and_leaves_no_bypass_file() {
    let w = world(Mode::Queue);
    let limits = Limits {
        probe: Duration::from_millis(300),
        ..quick()
    };
    let (out, _) = prepare_with(&w, Some(w.program.clone()), limits, &|_| me());
    assert!(off_reason(&out).contains("busy"), "this build only goes uncached: {out:?}");
    assert!(!w.bypass(), "no shared file: no other build is told anything");
    assert_eq!(w.events(), ["probe-busy"]);
    assert!(w.calls().is_empty());
}

#[test]
fn the_probe_runs_in_the_servers_environment() {
    let w = world(Mode::Healthy);
    let (out, _) = prepare(&w);
    assert!(matches!(out, Outcome::Ready(_)), "{out:?}");
    let envs = std::fs::read_to_string(install_path(&w.env).unwrap().with_file_name("envs")).unwrap();
    let line = envs.lines().next().unwrap();
    let (dir, log) = line.split_once('|').unwrap();
    assert_eq!(dir, w.home.path().join("cache").display().to_string(), "{line}");
    assert!(log.contains("sccache-run") && log != "unset", "{line}");
}

#[test]
fn finished_work_counts_hits_misses_and_writes_and_never_the_requests_taken_in() {
    assert_eq!(
        finished_work("Compile requests  9\nCache hits  3\nCache misses  4\nCache writes  1\n"),
        Some(8)
    );
    assert_eq!(finished_work("Cache hits rate  50 %\nCompile requests  9\n"), None);
    assert_eq!(finished_work("Compile requests  9\nCache hits  3\n"), Some(3));
    assert_eq!(finished_work("nothing here"), None);
}

#[test]
fn a_fresh_start_clears_a_bypass_that_has_run_out() {
    let w = world(Mode::Healthy);
    // The port nothing listens on yet: the fake server of this test binds it when the fake `sccache --start-server` is called.
    let port = {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        l.local_addr().unwrap().port()
    };
    let mut env = w.env.clone();
    env.insert("SCCACHE_SERVER_PORT".into(), port.to_string());
    let run = run_folder(&env).unwrap();
    std::fs::create_dir_all(&run).unwrap();
    set_bypass(&run, &port.to_string());
    age_bypass(&run, port, 3600);
    assert!(
        run.join(format!("bypass-{port}")).exists() && bypass_age(&run, &port.to_string()).is_none(),
        "positive control: the file is there and has run out"
    );
    let cache = w.home.path().join("cache").display().to_string();
    let started: Arc<Mutex<Option<FakeServer>>> = Arc::new(Mutex::new(None));
    let calls = install_path(&env).unwrap().with_file_name("calls");
    let waiter = {
        let started = started.clone();
        std::thread::spawn(move || {
            paddock_testkit::wait::wait_until("the fake start was called", || {
                std::fs::read_to_string(&calls).is_ok_and(|t| t.lines().any(|l| l == "start"))
            });
            *started.lock().unwrap() = Some(FakeServer::start_on(Mode::Healthy, &cache, port));
        })
    };
    let w2 = World { env, ..w };
    let (out, _) = prepare(&w2);
    waiter.join().unwrap();
    assert!(matches!(out, Outcome::Ready(_)), "{out:?}");
    assert!(
        !run.join(format!("bypass-{port}")).exists(),
        "a server started here answers for itself: the old bypass file is gone"
    );
}

/// A look for a restart: the listener is this process, `children` says whether a compile runs.
fn restart_look<'a>(who: &'a dyn Fn(u16) -> Option<String>, kids: &'a dyn Fn(u16) -> bool, say: &'a dyn Fn(&str)) -> Look<'a> {
    Look {
        program_of: who,
        has_children: kids,
        say,
        idle_window: Duration::ZERO,
        listener_id: &|_| me(),
        limits: quick(),
    }
}

#[test]
fn a_restart_that_does_not_happen_keeps_the_bypass_and_one_that_cannot_ask_names_the_process_to_end() {
    let w = world(Mode::Healthy);
    std::fs::create_dir_all(w.run()).unwrap();
    set_bypass(&w.run(), &w.server.port.to_string());
    assert!(w.bypass());
    let who = |_: u16| Some(w.program.clone());
    let say = |_: &str| {};
    // Busy for longer than it waits: nothing was restarted, so the bypass about the server stays.
    let busy = |_: u16| true;
    let err = crate::local_sccache::restart_with(&w.env, Duration::from_millis(300), &restart_look(&who, &busy, &say), Duration::ZERO)
        .unwrap_err();
    assert!(err.contains("still busy"), "{err}");
    assert!(w.bypass(), "a restart that did not happen does not end the bypass");
    // Statistics that cannot be read while a bypass is fresh: the server is stuck, a person ends its process (this tool never does).
    std::fs::write(install_path(&w.env).unwrap().with_file_name("failstats"), "").unwrap();
    let idle = |_: u16| false;
    let err = crate::local_sccache::restart_with(&w.env, Duration::from_millis(300), &restart_look(&who, &idle, &say), Duration::ZERO)
        .unwrap_err();
    assert!(
        err.contains("end its process") && err.contains(&format!("{:?}", me().unwrap())),
        "the process is named: {err}"
    );
    assert!(w.bypass(), "still bypassed");
    assert!(w.calls().is_empty(), "nothing was stopped by the tool: {:?}", w.calls());
}

#[test]
fn a_server_with_a_child_process_is_busy_even_when_the_finished_work_stands_still() {
    let w = world(Mode::Holds);
    let limits = Limits {
        probe: Duration::from_millis(300),
        ..quick()
    };
    // Every slot busy on long compiles: the test compile waits, statistics answer, nothing finishes within the window.
    let (out, _) = prepare_with_kids(&w, Some(w.program.clone()), limits, &|_| me(), true);
    assert!(off_reason(&out).contains("busy"), "{out:?}");
    assert!(!w.bypass(), "no bypass file for a working server");
    assert_eq!(w.events(), ["probe-busy"]);
    // Positive control: the same server without a compile running is stuck.
    let w = world(Mode::Holds);
    let (out, _) = prepare_with_kids(&w, Some(w.program.clone()), limits, &|_| me(), false);
    assert!(off_reason(&out).contains("did not answer"), "{out:?}");
    assert!(w.bypass());
}

#[test]
fn the_probe_runs_without_the_fallback_and_a_failed_compile_is_not_a_healthy_server() {
    let w = world(Mode::Healthy);
    let mut env = w.env.clone();
    env.insert("SCCACHE_IGNORE_SERVER_IO_ERROR".into(), "1".into());
    let w = World { env, ..w };
    let (out, _) = prepare(&w);
    assert!(matches!(out, Outcome::Ready(_)), "{out:?}");
    let envs = std::fs::read_to_string(install_path(&w.env).unwrap().with_file_name("envs")).unwrap();
    assert!(
        envs.lines().all(|l| l.ends_with("|unset")),
        "the test compile never saw the fallback variable: {envs:?}"
    );
    // A compile that fails is not measured, never healthy.
    std::fs::write(install_path(&w.env).unwrap().with_file_name("failcompile"), "").unwrap();
    let (out, _) = prepare(&w);
    assert!(matches!(out, Outcome::Ready(_)), "no verdict, no bypass: {out:?}");
    assert!(!w.bypass());
    assert!(w.events().contains(&"probe-not-measured".to_string()), "{:?}", w.events());
}

#[test]
fn the_probe_goes_through_the_client_of_the_release_the_server_runs() {
    use std::os::unix::fs::PermissionsExt;
    let w = world(Mode::Healthy);
    let new = install_path(&w.env).unwrap();
    let old = new.parent().unwrap().parent().unwrap().join("0.20.1").join("sccache");
    std::fs::create_dir_all(old.parent().unwrap()).unwrap();
    std::fs::write(&old, SCRIPT.replace("  *) echo \"", "  *) echo x >>\"$here/oldcompiles\"; echo \"")).unwrap();
    std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (out, _) = prepare_with(&w, Some(old.display().to_string()), quick(), &|_| me());
    assert!(matches!(out, Outcome::Ready(_)), "{out:?}");
    assert!(
        old.with_file_name("oldcompiles").exists(),
        "the test compile ran through the older client"
    );
    assert!(!new.with_file_name("envs").exists(), "and not through this tool's pin");
}

#[test]
fn a_silent_server_gives_a_bypass_one_warning_naming_the_hand_command_and_one_event_and_is_never_touched() {
    let w = world(Mode::Silent);
    let (out, _) = prepare(&w);
    let reason = off_reason(&out).to_string();
    assert!(reason.contains("./dev sccache restart") && reason.contains("minutes"), "{reason}");
    assert!(!reason.contains("bin"), "no 'newest entry in bin' hint: {reason}");
    assert!(w.bypass(), "the shim is told");
    assert_eq!(w.events(), ["bypass"]);
    assert!(w.calls().is_empty(), "no stop, no start");
}

#[test]
fn while_a_bypass_is_fresh_the_next_start_goes_straight_to_uncached_without_asking_the_server() {
    let w = world(Mode::Silent);
    let _ = prepare(&w);
    let asked = w.server.requests.load(Ordering::SeqCst);
    let started = std::time::Instant::now();
    let (out, _) = prepare(&w);
    assert!(off_reason(&out).contains("s ago"), "{out:?}");
    assert_eq!(w.server.requests.load(Ordering::SeqCst), asked, "no request reached the server");
    assert!(started.elapsed() < Duration::from_millis(500));
    assert!(w.events().contains(&"bypass-kept".to_string()));
}

#[test]
fn a_bypass_dated_in_the_future_counts_as_none() {
    let w = world(Mode::Healthy);
    std::fs::create_dir_all(w.run()).unwrap();
    let f = w.run().join(format!("bypass-{}", w.server.port));
    std::fs::write(&f, "x\n").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&f)
        .unwrap()
        .set_modified(std::time::SystemTime::now() + Duration::from_secs(3600))
        .unwrap();
    assert!(bypass_age(&w.run(), &w.server.port.to_string()).is_none());
}

#[test]
fn a_healthy_answer_ends_an_old_bypass_after_the_age_passed() {
    let w = world(Mode::Healthy);
    std::fs::create_dir_all(w.run()).unwrap();
    set_bypass(&w.run(), &w.server.port.to_string());
    let f = w.run().join(format!("bypass-{}", w.server.port));
    std::fs::File::options()
        .write(true)
        .open(&f)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - Duration::from_secs(3600))
        .unwrap();
    let (out, _) = prepare(&w);
    assert!(matches!(out, Outcome::Ready(_)), "{out:?}");
    assert!(!w.bypass());
}

#[test]
fn a_foreign_server_that_answers_nothing_is_never_touched() {
    let w = world(Mode::Silent);
    let (out, _) = prepare_with(&w, Some("/usr/local/bin/other-sccache".into()), quick(), &|_| me());
    assert!(matches!(out, Outcome::Off { .. }), "{out:?}");
    assert!(w.calls().is_empty());
}

#[test]
fn a_probe_whose_listener_changed_meanwhile_is_not_measured_and_changes_nothing() {
    let w = world(Mode::Healthy);
    let n = AtomicU64::new(0);
    let other = ProcessId::of(1);
    let flip = |_: u16| if n.fetch_add(1, Ordering::SeqCst) < 1 { me() } else { other };
    let (out, _) = prepare_with(&w, Some(w.program.clone()), quick(), &flip);
    assert!(matches!(out, Outcome::Ready(_)), "no verdict, no bypass: {out:?}");
    assert!(!w.bypass());
    assert!(w.events().contains(&"probe-not-measured".to_string()), "{:?}", w.events());
}

#[test]
fn a_probe_that_cannot_look_is_not_measured_and_changes_nothing() {
    let w = world(Mode::Healthy);
    std::fs::remove_file(w.home.path().join("fakebin").join("rustc")).unwrap();
    let (out, _) = prepare(&w);
    assert!(matches!(out, Outcome::Ready(_)), "no verdict, no bypass, no stop: {out:?}");
    assert!(!w.bypass());
    assert_eq!(w.events(), ["probe-not-measured"]);
}

#[test]
fn a_probe_answered_a_moment_ago_by_the_same_server_is_not_asked_again() {
    let w = world(Mode::Healthy);
    let limits = Limits {
        reuse: Duration::from_secs(60),
        ..quick()
    };
    for _ in 0..2 {
        let (out, _) = prepare_with(&w, Some(w.program.clone()), limits, &|_| me());
        assert!(matches!(out, Outcome::Ready(_)));
    }
    assert_eq!(
        w.server.seen_compiles.load(Ordering::SeqCst),
        1,
        "the second call reused the answer"
    );
}

// ---- the shim ----

/// The shim as `./dev sccache env` writes it, in a home of its own, run with a stand-in `rustc` and a stand-in sccache. Returns what it
/// printed on stdout and on stderr.
fn shim_says(setup: impl FnOnce(&Path, u16), off: bool) -> (String, String) {
    shim_says_with(setup, off, &["--crate-name", "x"])
}

fn shim_says_with(setup: impl FnOnce(&Path, u16), off: bool, args: &[&str]) -> (String, String) {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join("tools").join("sccache").join("0.20.1");
    std::fs::create_dir_all(dir.join("shim")).unwrap();
    let real = dir.join("sccache");
    std::fs::write(&real, "#!/bin/sh\necho VIA-SCCACHE\n").unwrap();
    let rustc = home.path().join("rustc");
    std::fs::write(&rustc, "#!/bin/sh\necho PLAIN-RUSTC\n").unwrap();
    for p in [&real, &rustc] {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let shim = dir.join("shim").join("sccache");
    std::fs::write(&shim, crate::local_sccache::shim_text(&real)).unwrap();
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::create_dir_all(home.path().join("sccache-run")).unwrap();
    // A listener, so that the shim's `up` says the server is there (a stuck server accepts connections too).
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    setup(&home.path().join("sccache-run"), port);
    let mut cmd = paddock_proc::command(&shim);
    cmd.arg(&rustc)
        .args(args)
        .env("PATH", "/usr/bin:/bin")
        .env_remove("PADDOCK_SCCACHE")
        .env("SCCACHE_SERVER_PORT", port.to_string());
    if off {
        cmd.env("PADDOCK_SCCACHE", "off");
    }
    let out = paddock_proc::run_bounded(cmd, paddock_proc::Limits::new(Duration::from_secs(30))).unwrap();
    (out.stdout_text().trim().to_string(), out.stderr_text())
}

fn age_bypass(run: &Path, port: u16, by: i64) {
    let f = run.join(format!("bypass-{port}"));
    let t = if by >= 0 {
        std::time::SystemTime::now() - Duration::from_secs(by.unsigned_abs())
    } else {
        std::time::SystemTime::now() + Duration::from_secs(by.unsigned_abs())
    };
    std::fs::File::options().write(true).open(f).unwrap().set_modified(t).unwrap();
}

#[test]
fn the_shim_uses_a_server_that_accepts_unless_off_or_bypassed() {
    assert_eq!(
        shim_says(|_, _| {}, false).0,
        "VIA-SCCACHE",
        "positive control: a listening server is used"
    );
    assert_eq!(shim_says(|_, _| {}, true).0, "PLAIN-RUSTC", "PADDOCK_SCCACHE=off bypasses it");
    let (out, err) = shim_says(|run, port| set_bypass(run, &port.to_string()), false);
    assert_eq!(out, "PLAIN-RUSTC", "a fresh bypass file of this port bypasses it");
    assert!(
        err.contains("without the cache") && err.contains("./dev sccache restart"),
        "one line says so: {err:?}"
    );
    assert_eq!(err.lines().count(), 1, "{err:?}");
    assert_eq!(
        shim_says(|run, port| set_bypass(run, &(port.wrapping_add(1)).to_string()), false).0,
        "VIA-SCCACHE",
        "the bypass of another port does not count"
    );
    assert_eq!(
        shim_says(
            |run, port| {
                set_bypass(run, &port.to_string());
                age_bypass(run, port, 3600);
            },
            false
        )
        .0,
        "VIA-SCCACHE",
        "an old one is ignored"
    );
    assert_eq!(
        shim_says(
            |run, port| {
                set_bypass(run, &port.to_string());
                age_bypass(run, port, -3600);
            },
            false
        )
        .0,
        "VIA-SCCACHE",
        "one dated in the future counts as none"
    );
}

#[test]
fn a_build_without_the_cache_leaves_a_choice_alone_our_own_shim_in_a_shell_included() {
    use crate::ci_tool::ToolCall;
    let home = tempfile::tempdir().unwrap();
    let shim = home.path().join("shim").join("sccache");
    let env_of = |pairs: &[(&str, String)]| -> HashMap<String, String> { pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect() };
    let off_in = |env: &HashMap<String, String>| {
        crate::local_sccache::apply_off(ToolCall::new("cargo"), env)
            .child_env(&HashMap::new())
            .iter()
            .any(|(k, v)| k == "PADDOCK_SCCACHE" && v == "off")
    };
    assert!(
        off_in(&env_of(&[])),
        "positive control: no choice, so an unusable server turns it off"
    );
    assert!(
        !off_in(&env_of(&[("RUSTC_WRAPPER", shim.display().to_string())])),
        "a shell that loaded `sccache env` keeps its cache"
    );
    assert!(
        !off_in(&env_of(&[("RUSTC_WRAPPER", "other-wrapper".into())])),
        "a wrapper the caller set stays"
    );
}

#[test]
fn an_older_tool_never_replaces_a_newer_shim() {
    let w = world(Mode::Healthy);
    let bin = install_path(&w.env).unwrap();
    let target = crate::local_sccache::rustc_wrapper_for(&bin);
    let newer = "#!/bin/bash\n# paddock-sccache-shim-format: 99\necho newer\n";
    std::fs::write(&target, newer).unwrap();
    crate::local_sccache::write_shim(&bin).unwrap();
    assert_eq!(std::fs::read_to_string(&target).unwrap(), newer, "a newer format stays");
    std::fs::write(&target, "#!/bin/bash\necho written before the number existed\n").unwrap();
    crate::local_sccache::write_shim(&bin).unwrap();
    assert!(
        std::fs::read_to_string(&target).unwrap().contains("paddock-sccache-shim-format"),
        "an older one is replaced"
    );
}

#[test]
fn the_shim_does_not_say_it_nor_mark_the_window_for_the_version_call_cargo_makes_first() {
    for args in [&["-vV"][..], &["--print", "cfg"][..], &["--print=sysroot"][..]] {
        let (out, err) = shim_says_with(|run, port| set_bypass(run, &port.to_string()), false, args);
        assert_eq!(out, "PLAIN-RUSTC");
        assert!(err.is_empty(), "{args:?}: {err:?}");
    }
    // The window stays unmarked, so the compile after it still says so.
    let (_, err) = shim_says_with(|run, port| set_bypass(run, &port.to_string()), false, &["--crate-name", "x"]);
    assert!(err.contains("without the cache"), "{err:?}");
}

#[test]
fn the_shim_says_so_once_per_bypass_window() {
    let (_, first) = shim_says(
        |run, port| {
            set_bypass(run, &port.to_string());
            std::fs::write(run.join(format!("bypass-{port}.said")), "").unwrap();
        },
        false,
    );
    assert!(first.is_empty(), "already said in this window: {first:?}");
}

#[test]
fn the_shim_gives_a_c_compile_the_client_variables_too() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join("tools").join("sccache").join("0.22.0");
    std::fs::create_dir_all(dir.join("shim")).unwrap();
    let real = dir.join("sccache");
    // The stand-in sccache prints its environment.
    std::fs::write(&real, "#!/bin/sh\nenv\n").unwrap();
    let cc = home.path().join("cc");
    std::fs::write(&cc, "#!/bin/sh\n").unwrap();
    let shim = dir.join("shim").join("sccache");
    std::fs::write(&shim, crate::local_sccache::shim_text(&real)).unwrap();
    for p in [&real, &cc, &shim] {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::create_dir_all(home.path().join("sccache-run")).unwrap();
    let mut cmd = paddock_proc::command(&shim);
    cmd.arg(&cc)
        .args(["-c", "x.c"])
        .env("PATH", "/usr/bin:/bin")
        .env_remove("PADDOCK_SCCACHE")
        .env_remove("SCCACHE_IGNORE_SERVER_IO_ERROR");
    let out = paddock_proc::run_bounded(cmd, paddock_proc::Limits::new(Duration::from_secs(30))).unwrap();
    let text = out.stdout_text();
    assert!(!paddock_ci_config::settings::sccache::CLIENT_ENV.is_empty());
    for (k, v) in paddock_ci_config::settings::sccache::CLIENT_ENV {
        assert!(text.lines().any(|l| l == format!("{k}={v}")), "{k} reaches a C compile: {text:?}");
    }
}

#[test]
fn the_limits_come_from_the_measurements_and_keep_their_order() {
    let l = Limits::real();
    assert!(l.stats < l.probe && l.probe >= Duration::from_secs(20));
}
