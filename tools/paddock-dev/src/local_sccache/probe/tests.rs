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

/// The limits of a test world by what its server does (ER-12: a limit is never the verdict of a request that is answered). A request that
/// the fake never answers (a compile of a silent, queued or holding server, the statistics of a silent one) ends at a short limit: a
/// slower machine reaches the same verdict later. Every other request is answered or refused at once, and its limit is long: it only
/// ends a hang, so a loaded machine that starts the fake client late (run 11348: 300 ms, os error 49) never turns an answer into
/// "did not answer".
fn limits_for(mode: Mode) -> Limits {
    // clock: expires — a fake server that never answers a compile (silent, queued or holding) or never answers statistics (silent)
    const NEVER_ANSWERED: Duration = Duration::from_millis(300);
    const ONLY_A_HANG: Duration = paddock_testkit::wait::HANG_GUARD;
    Limits {
        probe: if matches!(mode, Mode::Silent | Mode::Queue | Mode::Holds) {
            NEVER_ANSWERED
        } else {
            ONLY_A_HANG
        },
        stats: if mode == Mode::Silent { NEVER_ANSWERED } else { ONLY_A_HANG },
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
    /// Accepts and closes the connection at once.
    Drops,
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
                        if compile {
                            r.fetch_add(1, Ordering::SeqCst);
                            c.fetch_add(1, Ordering::SeqCst);
                        }
                        match mode {
                            Mode::Silent => held.push(out),
                            Mode::Drops => drop(out),
                            Mode::Queue | Mode::Holds if compile => held.push(out),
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
    /// What the fake server does ([`limits_for`] reads it).
    mode: Mode,
}

/// The fake `sccache`: it records start and stop in `calls`, and sends the other requests to the server's port and prints the answer.
const SCRIPT: &str = r#"#!/bin/bash
here="$(dirname "$0")"
ask() { exec 3<>/dev/tcp/127.0.0.1/"$SCCACHE_SERVER_PORT" || exit 7; printf '%s\n' "$1" >&3; out=$(cat <&3); [ -n "$out" ] || exit 8; printf '%s\n' "$out"; }
case "$1" in
  --version) echo "sccache 0.22.0" ;;
  # Like the real one, it returns once the server listens (a condition, bounded by the hang guard `@HANG_LOOPS@` looks of 50 ms, never by a speed), or at once when nothing will ever listen.
  --start-server) echo start >>"$here/calls"; for _ in $(seq @HANG_LOOPS@); do (exec 3<>/dev/tcp/127.0.0.1/"$SCCACHE_SERVER_PORT") 2>/dev/null && break; [ -e "$here/nolisten" ] && break; sleep 0.05; done ;;
  # Like the real one, it returns once the server no longer listens (bounded by the hang guard `@HANG_LOOPS@` looks of 50 ms).
  --stop-server) echo stop >>"$here/calls"; for _ in $(seq @HANG_LOOPS@); do (exec 3<>/dev/tcp/127.0.0.1/"$SCCACHE_SERVER_PORT") 2>/dev/null || break; [ -e "$here/nostop" ] && break; sleep 0.05; done ;;
  --show-adv-stats) [ -e "$here/failstats" ] && exit 5; ask stats ;;
  *) echo "${SCCACHE_DIR:-unset}|${SCCACHE_ERROR_LOG:-unset}|${SCCACHE_IGNORE_SERVER_IO_ERROR:-unset}" >>"$here/envs"; if [ -e "$here/failcompile" ]; then echo "sccache: error: Can't assign requested address (os error 49)" >&2; exit 2; fi; ask compile ;;
esac
"#;

/// The fake sccache as written to disk: its waits for a server to start or stop (a condition, never a speed) last as long as the hang guard,
/// written into the text because the tool starts it with a clean environment.
fn script() -> String {
    let looks = paddock_testkit::wait::HANG_GUARD.as_secs() * 20;
    SCRIPT.replace("@HANG_LOOPS@", &looks.to_string())
}

#[test]
fn the_fake_sccache_as_written_holds_no_unreplaced_placeholder_and_waits_as_long_as_the_hang_guard() {
    let text = script();
    assert!(!text.contains('@'), "an unreplaced placeholder: {text}");
    assert!(
        text.contains(&format!("seq {}", paddock_testkit::wait::HANG_GUARD.as_secs() * 20)),
        "{text}"
    );
}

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
    std::fs::write(&bin, script()).unwrap();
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
        mode,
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
        self.run().join(format!("bypass-{}", self.env["SCCACHE_SERVER_PORT"])).exists()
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
    prepare_with(w, Some(w.program.clone()), limits_for(w.mode), &|_| me())
}

fn off_reason(out: &Outcome) -> &str {
    match out {
        Outcome::Off { reason, warn: true } => reason,
        other => panic!("expected a warned Off, got {other:?}"),
    }
}

// ---- one test per kind of server ----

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
        // conformance: freed-port — the fake server of this test binds this very port when the fake `--start-server` runs; holding it would block that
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
        limits: limits_for(Mode::Healthy),
    }
}

/// A restart with a fresh bypass: the fake ends on `--stop-server` and comes up on `--start-server`, as the real one does. With
/// `listening`: false nothing listens when the restart begins (the server was gone).
fn restart_with_a_fresh_bypass(listening: bool) {
    let w = world(Mode::Healthy);
    let port = w.server.port;
    let cache = w.home.path().join("cache").display().to_string();
    std::fs::create_dir_all(w.run()).unwrap();
    set_bypass(&w.run(), &port.to_string());
    assert!(w.bypass(), "positive control: the bypass is fresh");
    let calls = install_path(&w.env).unwrap().with_file_name("calls");
    let World {
        home,
        env,
        server,
        program,
        mode: _,
    } = w;
    let server = if listening {
        Some(server)
    } else {
        drop(server);
        None
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let thread = {
        let (calls, cancel) = (calls.clone(), cancel.clone());
        std::thread::spawn(move || {
            let seen = |what: &'static str| {
                let (calls, cancel) = (calls.clone(), cancel.clone());
                move || cancel.load(Ordering::SeqCst) || std::fs::read_to_string(&calls).is_ok_and(|t| t.lines().any(|l| l == what))
            };
            if server.is_some() {
                paddock_testkit::wait::wait_until("the fake stop was called", seen("stop"));
            }
            drop(server);
            paddock_testkit::wait::wait_until("the fake start was called", seen("start"));
            (!cancel.load(Ordering::SeqCst)).then(|| FakeServer::start_on(Mode::Healthy, &cache, port))
        })
    };
    let who = |_: u16| Some(program.clone());
    let (kids, say) = (|_: u16| false, |_: &str| {});
    let look = restart_look(&who, &kids, &say);
    let done = crate::local_sccache::restart_with(&env, paddock_testkit::wait::HANG_GUARD, &look, Duration::ZERO);
    // The restart is over: a thread still waiting for a start that never came ends (a red run is quick, never a hang).
    cancel.store(true, Ordering::SeqCst);
    let _server = thread.join().unwrap();
    assert!(done.is_ok(), "{done:?}");
    let wanted: &[&str] = if listening { &["stop", "start"] } else { &["start"] };
    let made = std::fs::read_to_string(&calls).unwrap_or_default();
    assert_eq!(made.lines().collect::<Vec<_>>(), wanted, "the restart stops and starts");
    let run = run_folder(&env).unwrap();
    assert!(
        !run.join(format!("bypass-{port}")).exists(),
        "the bypass about the old server is gone"
    );
    drop(home);
}

#[test]
fn a_restart_with_a_fresh_bypass_stops_the_server_and_starts_one() {
    restart_with_a_fresh_bypass(true);
}

#[test]
fn a_restart_with_a_fresh_bypass_and_nothing_listening_starts_one() {
    restart_with_a_fresh_bypass(false);
}

/// A stop that does not end the server: the same process still listens after the wait. The error carries what the stop said, with or
/// without a bypass, and never the bypass text or a success.
fn a_stop_that_does_not_end_the_server(bypass: bool) {
    let w = world(Mode::Healthy);
    std::fs::create_dir_all(w.run()).unwrap();
    std::fs::write(install_path(&w.env).unwrap().with_file_name("nostop"), "").unwrap();
    if bypass {
        set_bypass(&w.run(), &w.server.port.to_string());
    }
    let who = |_: u16| Some(w.program.clone());
    let (kids, say) = (|_: u16| false, |_: &str| {});
    let err = crate::local_sccache::restart_with(
        &w.env,
        paddock_testkit::wait::HANG_GUARD,
        &restart_look(&who, &kids, &say),
        Duration::ZERO,
    )
    .unwrap_err();
    assert!(
        err.contains("did not end after its stop") && err.contains("its --stop-server answered"),
        "{err}"
    );
    assert!(!err.contains("did not answer a test compile"), "never the bypass text: {err}");
    assert_eq!(w.bypass(), bypass, "a server that still listens keeps its bypass, and none is made");
    assert_eq!(w.calls(), ["stop"], "no start over a running server");
}

#[test]
fn a_stop_that_does_not_end_the_server_is_an_error_naming_the_stop_with_a_bypass() {
    a_stop_that_does_not_end_the_server(true);
}

#[test]
fn a_stop_that_does_not_end_the_server_is_an_error_naming_the_stop_without_a_bypass() {
    a_stop_that_does_not_end_the_server(false);
}

#[test]
fn a_build_runs_with_the_wrappers_variables_or_with_the_cache_off_by_the_one_shared_function() {
    use crate::ci_tool::ToolCall;
    let has = |call: ToolCall, k: &str, v: &str| call.child_env(&HashMap::new()).iter().any(|(a, b)| a == k && b == v);
    let ready = crate::local_sccache::Ready {
        bin: PathBuf::from("sccache"),
        vars: vec![("SCCACHE_MARK".into(), "1".into())],
    };
    let none = HashMap::new();
    assert!(has(
        crate::local_sccache::apply_or_off(ToolCall::new("cargo"), Some(&ready), &none),
        "SCCACHE_MARK",
        "1"
    ));
    assert!(
        has(
            crate::local_sccache::apply_or_off(ToolCall::new("cargo"), None, &none),
            "PADDOCK_SCCACHE",
            "off"
        ),
        "no wrapper: the shim is told, for the generators as for the push gates"
    );
    // A wrapper the caller chose is a choice: the tool tells the shim nothing.
    let chosen: HashMap<String, String> = [("RUSTC_WRAPPER".to_string(), "other-wrapper".to_string())].into();
    assert!(
        crate::local_sccache::declined(&chosen).is_some(),
        "positive control: the caller's wrapper counts as a choice"
    );
    assert!(
        !has(
            crate::local_sccache::apply_or_off(ToolCall::new("cargo"), None, &chosen),
            "PADDOCK_SCCACHE",
            "off"
        ),
        "a choice of the caller is left as it is"
    );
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
    // clock: expires — a server whose compile never ends
    let err = crate::local_sccache::restart_with(&w.env, Duration::from_millis(300), &restart_look(&who, &busy, &say), Duration::ZERO)
        .unwrap_err();
    assert!(err.contains("still busy"), "{err}");
    assert!(w.bypass(), "a restart that did not happen does not end the bypass");
    // Statistics that cannot be read while a bypass is fresh: the server is stuck, a person ends its process (this tool never does).
    std::fs::write(install_path(&w.env).unwrap().with_file_name("failstats"), "").unwrap();
    let idle = |_: u16| false;
    let err = crate::local_sccache::restart_with(
        &w.env,
        paddock_testkit::wait::HANG_GUARD,
        &restart_look(&who, &idle, &say),
        Duration::ZERO,
    )
    .unwrap_err();
    assert!(
        err.contains("end its process") && err.contains(&format!("{:?}", me().unwrap())),
        "the process is named: {err}"
    );
    assert!(w.bypass(), "still bypassed");
    assert!(w.calls().is_empty(), "nothing was stopped by the tool: {:?}", w.calls());
}

#[test]
fn the_probe_runs_without_the_fallback_variable() {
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
}

#[test]
fn while_a_bypass_is_fresh_the_next_start_goes_straight_to_uncached_without_asking_the_server() {
    let w = world(Mode::Silent);
    let _ = prepare(&w);
    let asked = w.server.requests.load(Ordering::SeqCst);
    let (out, _) = prepare(&w);
    assert!(off_reason(&out).contains("s ago"), "{out:?}");
    assert_eq!(w.server.requests.load(Ordering::SeqCst), asked, "no request reached the server");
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
    let (out, _) = prepare_with(&w, Some("/usr/local/bin/other-sccache".into()), limits_for(w.mode), &|_| me());
    assert!(matches!(out, Outcome::Off { .. }), "{out:?}");
    assert!(w.calls().is_empty());
}

#[test]
fn a_probe_whose_listener_changed_meanwhile_is_not_measured_and_changes_nothing() {
    let w = world(Mode::Healthy);
    let n = AtomicU64::new(0);
    let other = ProcessId::of(1);
    let flip = |_: u16| if n.fetch_add(1, Ordering::SeqCst) < 1 { me() } else { other };
    let (out, _) = prepare_with(&w, Some(w.program.clone()), limits_for(w.mode), &flip);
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
        reuse: paddock_testkit::wait::HANG_GUARD,
        ..limits_for(w.mode)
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

// ---- the table of server states ----
//
// One row per state a server can be in, with the verdict, whether a bypass file is written and what the user reads. `row` is an
// exhaustive `match`, and `after` chains the states, so a new state without a row does not compile.

#[derive(Clone, Copy, Debug)]
enum State {
    /// Nothing compiles; every request is answered at once.
    Idle,
    /// A queue of short compiles: each waits, statistics answer, the finished work rises.
    QueueOfShortCompiles,
    /// Every slot is on a long compile: statistics answer, the finished work stands still, the listener has a child process.
    AllSlotsOnLongCompiles,
    /// Accepts connections and answers nothing, not even statistics.
    Silent,
    /// Accepts and closes the connection at once.
    AcceptsAndDrops,
    /// Answers nothing, not even statistics, and the listener has a child process (a compile runs).
    SilentWithChild,
    /// Answers statistics, holds the compile, and no compile runs (no child process).
    AnswersStatisticsButNoCompile,
    /// The server runs another release than this tool pins (asked through its own client).
    AnotherRelease,
    /// Nothing listens on the port.
    Absent,
    /// The client cannot connect for the compile: os error 49 (EADDRNOTAVAIL).
    ConnectError49,
}

/// The state after `s`, `None` after the last: the one list of all states.
fn after(s: State) -> Option<State> {
    match s {
        State::Idle => Some(State::QueueOfShortCompiles),
        State::QueueOfShortCompiles => Some(State::AllSlotsOnLongCompiles),
        State::AllSlotsOnLongCompiles => Some(State::Silent),
        State::Silent => Some(State::SilentWithChild),
        State::SilentWithChild => Some(State::AcceptsAndDrops),
        State::AcceptsAndDrops => Some(State::AnswersStatisticsButNoCompile),
        State::AnswersStatisticsButNoCompile => Some(State::AnotherRelease),
        State::AnotherRelease => Some(State::Absent),
        State::Absent => Some(State::ConnectError49),
        State::ConnectError49 => None,
    }
}

/// What a test run does to the world before the call.
#[derive(Clone, Copy)]
enum Prep {
    Nothing,
    /// The port is one nothing listens on.
    ClosedPort,
    /// The fake client fails every test compile with os error 49.
    FailCompile,
    /// The listener runs release 0.20.1 (its own client is the one that may ask it).
    OlderRelease,
}

struct Row {
    mode: Mode,
    prep: Prep,
    /// Whether the listener has a child process.
    children: bool,
    /// `None`: the build uses the cache (`Ready`); `Some(text)`: this build goes uncached and the reason contains `text`.
    off: Option<&'static str>,
    /// Whether the bypass file of the port exists afterwards (what the shim and the next start read).
    bypass: bool,
    /// What the user reads besides: a line said while preparing (`Ready`), or more of the reason (`Off`).
    reads: &'static str,
    /// The structured events, in order.
    events: &'static [&'static str],
    /// Compiles that reached the server.
    compiles: u64,
    /// The calls the tool made to the program (never a stop).
    calls: &'static [&'static str],
}

fn row(s: State) -> Row {
    const OFF_ASKING: &str = "did not answer `--show-adv-stats`";
    const OFF_BYPASS: &str = "did not answer a test compile";
    let base = Row {
        mode: Mode::Healthy,
        prep: Prep::Nothing,
        children: false,
        off: None,
        bypass: false,
        reads: "",
        events: &[],
        compiles: 0,
        calls: &[],
    };
    match s {
        State::Idle => Row {
            events: &["probe-answered"],
            compiles: 1,
            ..base
        },
        State::QueueOfShortCompiles => Row {
            mode: Mode::Queue,
            off: Some("busy"),
            events: &["probe-busy"],
            compiles: 1,
            ..base
        },
        State::AllSlotsOnLongCompiles => Row {
            mode: Mode::Holds,
            children: true,
            off: Some("busy"),
            events: &["probe-busy"],
            compiles: 1,
            ..base
        },
        State::Silent => Row {
            mode: Mode::Silent,
            off: Some(OFF_BYPASS),
            bypass: true,
            reads: "./dev sccache restart",
            events: &["bypass"],
            ..base
        },
        State::SilentWithChild => Row {
            mode: Mode::Silent,
            children: true,
            off: Some("busy"),
            events: &["probe-busy"],
            ..base
        },
        State::AcceptsAndDrops => Row {
            mode: Mode::Drops,
            off: Some(OFF_ASKING),
            ..base
        },
        State::AnswersStatisticsButNoCompile => Row {
            mode: Mode::Holds,
            off: Some(OFF_BYPASS),
            bypass: true,
            reads: "./dev sccache restart",
            events: &["probe-failed", "bypass"],
            compiles: 1,
            ..base
        },
        State::AnotherRelease => Row {
            prep: Prep::OlderRelease,
            reads: "runs release 0.20.1",
            events: &["probe-answered"],
            compiles: 1,
            ..base
        },
        State::Absent => Row {
            prep: Prep::ClosedPort,
            off: Some(OFF_ASKING),
            calls: &["start"],
            ..base
        },
        State::ConnectError49 => Row {
            prep: Prep::FailCompile,
            reads: "the compile probe could not look",
            events: &["probe-not-measured"],
            ..base
        },
    }
}

#[test]
fn every_state_of_a_server_gives_its_verdict_its_bypass_and_its_words() {
    use std::os::unix::fs::PermissionsExt;
    let mut state = Some(State::Idle);
    let mut seen = 0;
    while let Some(s) = state {
        seen += 1;
        let r = row(s);
        let mut w = world(r.mode);
        let tools = install_path(&w.env).unwrap();
        let mut program = Some(w.program.clone());
        match r.prep {
            Prep::Nothing => {}
            Prep::ClosedPort => {
                // conformance: freed-port — nothing may listen on it (a bound socket that does not listen never refuses on macOS); the fake client only connects
                let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap().local_addr().unwrap().port();
                w.env.insert("SCCACHE_SERVER_PORT".into(), free.to_string());
                std::fs::write(tools.with_file_name("nolisten"), "").unwrap();
            }
            Prep::FailCompile => std::fs::write(tools.with_file_name("failcompile"), "").unwrap(),
            Prep::OlderRelease => {
                let old = tools.parent().unwrap().parent().unwrap().join("0.20.1").join("sccache");
                std::fs::create_dir_all(old.parent().unwrap()).unwrap();
                std::fs::write(
                    &old,
                    script().replace("  *) echo \"", "  *) echo x >>\"$here/oldcompiles\"; echo \""),
                )
                .unwrap();
                std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o755)).unwrap();
                program = Some(old.display().to_string());
            }
        }
        let limits = limits_for(r.mode);
        let (out, said) = prepare_with_kids(&w, program, limits, &|_| me(), r.children);
        let seen_text = format!("{s:?}: {out:?} said {said:?}");
        match (&out, r.off) {
            (Outcome::Ready(_), None) => {
                assert!(r.reads.is_empty() || said.iter().any(|l| l.contains(r.reads)), "{seen_text}");
            }
            (Outcome::Off { reason, warn: true }, Some(text)) => {
                assert!(reason.contains(text) && reason.contains(r.reads), "{seen_text}");
                assert!(!reason.contains("bin"), "no 'newest entry in bin' hint: {seen_text}");
            }
            _ => panic!("the verdict is not the table's: {seen_text}"),
        }
        assert_eq!(w.bypass(), r.bypass, "bypass file: {seen_text}");
        assert_eq!(w.events(), r.events, "events: {seen_text}");
        let reached = w.server.seen_compiles.load(Ordering::SeqCst);
        if matches!(r.mode, Mode::Queue | Mode::Holds) {
            // The limit that runs out also covers the fake client's own start: a client killed before it connected never reached the
            // server, and the verdict is the same (what the test asserts is nothing our side does before the expiry).
            assert!(reached <= r.compiles, "compiles that reached the server: {seen_text}");
        } else {
            assert_eq!(reached, r.compiles, "compiles that reached the server: {seen_text}");
        }
        assert_eq!(w.calls(), r.calls, "the tool only starts, never stops: {seen_text}");
        if matches!(r.prep, Prep::OlderRelease) {
            let old = tools.parent().unwrap().parent().unwrap().join("0.20.1").join("oldcompiles");
            assert!(old.exists(), "the test compile ran through the older client: {seen_text}");
            assert!(
                !tools.with_file_name("envs").exists(),
                "and not through this tool's pin: {seen_text}"
            );
        }
        state = after(s);
    }
    assert_eq!(seen, 10, "every state ran");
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
    let out = paddock_proc::run_bounded(cmd, paddock_proc::Limits::new(paddock_testkit::wait::HANG_GUARD)).unwrap();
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
    let out = paddock_proc::run_bounded(cmd, paddock_proc::Limits::new(paddock_testkit::wait::HANG_GUARD)).unwrap();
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

/// Every process of the machine that probes the compile cache writes into the same `events.jsonl`: each event stays one line.
#[test]
fn events_written_at_the_same_time_keep_their_own_lines() {
    let dir = tempfile::tempdir().unwrap();
    let go = std::sync::Barrier::new(4);
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                go.wait();
                for n in 0..300 {
                    event(
                        dir.path(),
                        "probe",
                        serde_json::json!({ "n": n, "why": "a few fields make many writes" }),
                    );
                }
            });
        }
    });
    let text = std::fs::read_to_string(dir.path().join("events.jsonl")).unwrap();
    let broken = text
        .lines()
        .filter(|l| serde_json::from_str::<serde_json::Value>(l).is_err())
        .count();
    assert_eq!((broken, text.lines().count()), (0, 1200));
}
