//! Tests of the compile probe and the proof of a stuck server (decision 815 of 2026-12-20). The server is a fake on a free loopback port in
//! this test process (it accepts, and answers, answers late or never, as each test says); the sccache program is a script that talks to
//! that port; the home is a temporary folder. The real server on the default port, the real home and the real tools are never seen
//! (ER-14), and no test ends a process it did not start.

use super::*;
use crate::local_sccache::{Install, Look, Outcome, STAMP_FORMAT, format_file, install_path, prepare_look, restart_with, run_folder};
use paddock_proc::Terminated;
use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

fn quick() -> Limits {
    Limits {
        probe: Duration::from_millis(1500),
        stats: Duration::from_millis(1500),
        window: Duration::from_millis(100),
        cpu_quiet: Duration::from_millis(250),
        gap: Duration::from_secs(600),
        reuse: Duration::ZERO,
        grace: Duration::ZERO,
    }
}

// ---- the proof, as a table ----

fn base() -> Evidence {
    Evidence {
        unanswered: 2,
        ours: true,
        children: Moving::No,
        cpu: Moving::No,
        counter: Counter::Still,
        identified: true,
    }
}

#[test]
fn only_all_conditions_together_prove_a_server_stuck_and_each_missing_one_names_itself() {
    assert_eq!(judge(&base()), Verdict::Stuck);
    assert_eq!(
        judge(&Evidence {
            counter: Counter::Silent,
            ..base()
        }),
        Verdict::Stuck,
        "no answer even to statistics"
    );
    let one = |e: Evidence, word: &str| match judge(&e) {
        Verdict::NotProven(why) => assert!(why.contains(word), "{why}"),
        Verdict::Stuck => panic!("stuck on {e:?}"),
    };
    one(Evidence { unanswered: 1, ..base() }, "fewer than two");
    one(Evidence { unanswered: 0, ..base() }, "fewer than two");
    one(Evidence { ours: false, ..base() }, "not our server");
    one(
        Evidence {
            identified: false,
            ..base()
        },
        "identified",
    );
    one(
        Evidence {
            children: Moving::Yes,
            ..base()
        },
        "child process",
    );
    one(
        Evidence {
            children: Moving::Unknown,
            ..base()
        },
        "child processes could not",
    );
    one(
        Evidence {
            cpu: Moving::Yes,
            ..base()
        },
        "CPU",
    );
    one(
        Evidence {
            cpu: Moving::Unknown,
            ..base()
        },
        "CPU use could not",
    );
    one(
        Evidence {
            counter: Counter::Moved,
            ..base()
        },
        "counter moves",
    );
    one(
        Evidence {
            counter: Counter::Unreadable,
            ..base()
        },
        "counter could not",
    );
}

#[test]
fn the_counter_moves_when_it_changes_between_readings_or_by_more_than_the_probes() {
    assert_eq!(counter_moved(Some(5), Some(5), Some(5), 2), Counter::Still);
    assert_eq!(
        counter_moved(Some(5), Some(7), Some(7), 2),
        Counter::Still,
        "the probes' own two requests"
    );
    assert_eq!(
        counter_moved(Some(5), Some(8), Some(8), 2),
        Counter::Moved,
        "a third request came from somewhere"
    );
    assert_eq!(
        counter_moved(Some(5), Some(5), Some(6), 2),
        Counter::Moved,
        "it moved while watched"
    );
    assert_eq!(counter_moved(None, Some(5), Some(5), 2), Counter::Unreadable);
    assert_eq!(counter_moved(Some(5), None, Some(5), 2), Counter::Unreadable);
}

#[test]
fn only_the_installed_tool_may_restart() {
    let home = tempfile::tempdir().unwrap();
    let h = home.path();
    std::fs::create_dir_all(h.join("bin").join("abc")).unwrap();
    std::fs::create_dir_all(h.join("bin-source").join("xyz")).unwrap();
    let held = |entry: &str| h.join("held").join(entry).join("paddock-dev-1-2");
    assert!(is_installed_tool(h, &h.join("bin").join("abc").join("paddock-dev")));
    assert!(
        is_installed_tool(h, &held("abc")),
        "a hold of an installed entry is the installed tool"
    );
    assert!(!is_installed_tool(h, &held("xyz")), "a hold of a build from a worktree is not");
    assert!(!is_installed_tool(h, &h.join("bin-source").join("xyz").join("paddock-dev")));
    assert!(!is_installed_tool(h, Path::new("/work/wt/target/debug/paddock-dev")));
    assert!(installed_tool_hint(h).is_none(), "no program in the entry yet");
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
}

struct FakeServer {
    port: u16,
    mode: Arc<Mutex<Mode>>,
    requests: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    seen_compiles: Arc<AtomicU64>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl FakeServer {
    fn start(mode: Mode, folder: &str) -> FakeServer {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let mode = Arc::new(Mutex::new(mode));
        let requests = Arc::new(AtomicU64::new(5));
        let stop = Arc::new(AtomicBool::new(false));
        let seen_compiles = Arc::new(AtomicU64::new(0));
        let (m, r, s, c, folder) = (
            mode.clone(),
            requests.clone(),
            stop.clone(),
            seen_compiles.clone(),
            folder.to_string(),
        );
        let thread = std::thread::spawn(move || {
            let mut held: Vec<TcpStream> = Vec::new();
            while !s.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((conn, _)) => {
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
                            Mode::SlowFirst if compile && nth == 0 => {
                                let stop = s.clone();
                                std::thread::spawn(move || {
                                    for _ in 0..40 {
                                        if stop.load(Ordering::SeqCst) {
                                            return;
                                        }
                                        std::thread::sleep(Duration::from_millis(100));
                                    }
                                    let _ = out.write_all(b"late\n");
                                });
                            }
                            _ => {
                                let text = if compile {
                                    "compiled\n".to_string()
                                } else {
                                    format!(
                                        "Compile requests                      {}\nEffective cache mode            ReadWrite\nCache location                  Local disk: \"{folder}\"\n",
                                        r.load(Ordering::SeqCst)
                                    )
                                };
                                let _ = out.write_all(text.as_bytes());
                            }
                        }
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(10)),
                }
            }
        });
        FakeServer {
            port,
            mode,
            requests,
            stop,
            seen_compiles,
            thread: Some(thread),
        }
    }

    fn set(&self, mode: Mode) {
        *self.mode.lock().unwrap() = mode;
    }
}

impl Drop for FakeServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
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
  --version) echo "sccache 0.20.1" ;;
  --start-server) echo start >>"$here/calls" ;;
  --stop-server) echo stop >>"$here/calls" ;;
  --show-adv-stats) ask stats ;;
  *) ask compile ;;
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
        self.run().join("bypass").exists()
    }
}

/// A look at the process table that a test drives: the listener's identity (this very test process, which no test ever ends), the CPU
/// time it reads, and a record of every end; `on_end` is what a restart does to the fake server.
struct FakeProcs<'a> {
    id: Option<ProcessId>,
    cpu_step: Duration,
    cpu: Mutex<Duration>,
    ended: Mutex<Vec<ProcessId>>,
    on_end: &'a dyn Fn(),
}

impl<'a> FakeProcs<'a> {
    fn new(cpu_step: Duration, on_end: &'a dyn Fn()) -> FakeProcs<'a> {
        FakeProcs {
            id: me(),
            cpu_step,
            cpu: Mutex::new(Duration::ZERO),
            ended: Mutex::new(Vec::new()),
            on_end,
        }
    }
}

impl Procs for FakeProcs<'_> {
    fn listener(&self, _: u16) -> Option<ProcessId> {
        self.id
    }

    fn cpu(&self, _: ProcessId) -> Option<Duration> {
        let mut c = self.cpu.lock().unwrap();
        *c += self.cpu_step;
        Some(*c)
    }

    fn end(&self, id: ProcessId, _: Duration) -> Terminated {
        self.ended.lock().unwrap().push(id);
        (self.on_end)();
        Terminated::Gracefully
    }
}

fn me() -> Option<ProcessId> {
    ProcessId::of(std::process::id())
}

struct Scene {
    program: Option<String>,
    children: bool,
    cpu_step: Duration,
    installed: bool,
}

fn scene(w: &World) -> Scene {
    Scene {
        program: Some(w.program.clone()),
        children: false,
        cpu_step: Duration::ZERO,
        installed: true,
    }
}

/// [`prepare_look`] against the world, with the process table of the scene; returns the outcome, what was said and the ends made.
fn prepare(w: &World, s: &Scene, on_end: &dyn Fn()) -> (Outcome, Vec<String>, Vec<ProcessId>) {
    prepare_with(w, s, on_end, quick())
}

fn prepare_with(w: &World, s: &Scene, on_end: &dyn Fn(), limits: Limits) -> (Outcome, Vec<String>, Vec<ProcessId>) {
    let said = std::cell::RefCell::new(Vec::new());
    let say = |l: &str| said.borrow_mut().push(l.to_string());
    let who = |_: u16| s.program.clone();
    let kids = |_: u16| s.children;
    let procs = FakeProcs::new(s.cpu_step, on_end);
    let out = prepare_look(
        &w.env,
        Install::Never,
        None,
        &Look {
            program_of: &who,
            has_children: &kids,
            say: &say,
            idle_window: Duration::ZERO,
            procs: &procs,
            limits,
            installed: s.installed,
        },
    );
    (out, said.into_inner(), procs.ended.into_inner().unwrap())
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
    let (out, _, ended) = prepare(&w, &scene(&w), &|| {});
    assert!(matches!(out, Outcome::Ready(_)), "{out:?}");
    assert!(ended.is_empty() && w.calls().is_empty(), "never touched: {:?}", w.calls());
    assert!(!w.bypass());
    assert_eq!(w.events(), ["probe-answered"]);
    assert_eq!(
        w.server.seen_compiles.load(Ordering::SeqCst),
        1,
        "one real compile went through the server"
    );
}

#[test]
fn a_slow_server_whose_second_compile_answers_is_slow_and_never_called_stuck() {
    let w = world(Mode::SlowFirst);
    let (out, said, ended) = prepare(&w, &scene(&w), &|| {});
    assert!(matches!(out, Outcome::Ready(_)), "{out:?}");
    assert!(said.iter().any(|l| l.contains("was slow") && l.contains("not touched")), "{said:?}");
    assert!(ended.is_empty() && w.calls().is_empty());
    assert!(!w.bypass(), "a server that answers is used");
    assert_eq!(
        w.events(),
        ["probe-failed", "probe-slow"],
        "the failure is an event, the slow server is not stuck"
    );
}

#[test]
fn a_busy_server_with_a_compile_running_is_never_touched() {
    let w = world(Mode::Silent);
    let (out, _, ended) = prepare(
        &w,
        &Scene {
            children: true,
            ..scene(&w)
        },
        &|| {},
    );
    assert!(
        off_reason(&out).contains("not proven stuck") && off_reason(&out).contains("child process"),
        "{out:?}"
    );
    assert!(ended.is_empty() && w.calls().is_empty());
    assert!(w.bypass(), "this build runs without the cache");
    assert!(w.events().contains(&"bypass".to_string()));
}

#[test]
fn a_busy_server_whose_cpu_moves_is_never_touched() {
    let w = world(Mode::Silent);
    let (out, _, ended) = prepare(
        &w,
        &Scene {
            cpu_step: Duration::from_secs(1),
            ..scene(&w)
        },
        &|| {},
    );
    assert!(off_reason(&out).contains("CPU"), "{out:?}");
    assert!(ended.is_empty() && w.calls().is_empty());
}

#[test]
fn a_busy_server_whose_request_counter_moves_is_never_touched() {
    let w = world(Mode::Healthy);
    // It answers statistics, other builds' requests keep arriving, and a compile is not answered within the limit.
    let program = install_path(&w.env).unwrap();
    std::fs::write(&program, SCRIPT.replace("*) ask compile ;;", "*) sleep 30 ;;")).unwrap();
    let requests = w.server.requests.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let bumper = {
        let stop = stop.clone();
        std::thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                requests.fetch_add(1, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(10));
            }
        })
    };
    let (out, _, ended) = prepare(&w, &scene(&w), &|| {});
    stop.store(true, Ordering::SeqCst);
    bumper.join().unwrap();
    assert!(off_reason(&out).contains("counter moves"), "{out:?}");
    assert!(ended.is_empty() && w.calls().is_empty());
}

#[test]
fn a_foreign_server_that_answers_nothing_is_never_touched() {
    let w = world(Mode::Silent);
    let (out, _, ended) = prepare(
        &w,
        &Scene {
            program: Some("/usr/local/bin/other-sccache".into()),
            ..scene(&w)
        },
        &|| {},
    );
    assert!(matches!(out, Outcome::Off { .. }), "{out:?}");
    assert!(ended.is_empty() && w.calls().is_empty());
}

#[test]
fn a_server_a_newer_tool_set_up_that_answers_nothing_is_never_touched() {
    let w = world(Mode::Silent);
    std::fs::create_dir_all(w.run()).unwrap();
    std::fs::write(format_file(&w.run()), format!("{}\n", STAMP_FORMAT + 1)).unwrap();
    let (out, _, ended) = prepare(&w, &scene(&w), &|| {});
    assert!(off_reason(&out).contains("not our server"), "{out:?}");
    assert!(ended.is_empty() && w.calls().is_empty());
}

#[test]
fn a_mismatched_server_that_answers_is_used_as_it_is_and_never_touched() {
    let w = world(Mode::Healthy);
    // It runs another folder than this run wants: the fake answers with the folder the world was made with.
    let mut env = w.env.clone();
    env.insert("SCCACHE_DIR".into(), w.home.path().join("other").display().to_string());
    let w = World { env, ..w };
    let (out, said, ended) = prepare(&w, &scene(&w), &|| {});
    assert!(matches!(out, Outcome::Ready(_)), "builds go on: {out:?}");
    assert!(said.iter().any(|l| l.contains("does not match")), "{said:?}");
    assert!(ended.is_empty() && w.calls().is_empty());
}

#[test]
fn a_stuck_server_is_saved_then_ended_by_identity_and_started_again_by_the_installed_tool() {
    let w = world(Mode::Silent);
    let fix = || w.server.set(Mode::Healthy);
    let (out, said, ended) = prepare(&w, &scene(&w), &fix);
    assert!(matches!(out, Outcome::Ready(_)), "the build uses the new server: {out:?}");
    assert_eq!(ended, [me().unwrap()], "ended once, by its verified identity");
    assert!(
        said.iter().any(|l| l.contains("is stuck") && l.contains("saving its state")),
        "{said:?}"
    );
    let saved: Vec<_> = std::fs::read_dir(w.run())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("stuck-"))
        .collect();
    assert_eq!(saved.len(), 1, "its state is saved first");
    let dir = saved[0].path();
    assert!(dir.join("summary.txt").is_file() && dir.join("sockets.txt").is_file() && dir.join("server-log-tail.txt").is_file());
    let size: u64 = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.metadata().unwrap().len())
        .sum();
    assert!(size < 4 * SAVED_BYTES as u64, "bounded: {size}");
    let all = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| std::fs::read_to_string(e.path()).unwrap_or_default())
        .collect::<String>();
    assert!(!all.contains("PADDOCK_DEV_HOME"), "no environment is saved");
    assert_eq!(
        w.events(),
        [
            "probe-failed",
            "probe-failed",
            "stuck-assessed",
            "restart",
            "restart-ended",
            "probe-answered"
        ]
    );
    assert!(!w.bypass(), "the new server is used");
    assert!(
        !w.calls().contains(&"stop".to_string()),
        "the polite stop is never asked of a stuck server"
    );
}

#[test]
fn a_worktrees_own_tool_never_restarts_a_stuck_server_it_names_the_installed_tool() {
    let w = world(Mode::Silent);
    let (out, _, ended) = prepare(
        &w,
        &Scene {
            installed: false,
            ..scene(&w)
        },
        &|| {},
    );
    let why = off_reason(&out);
    assert!(
        why.contains("stuck") && why.contains("only the installed tool") && why.contains("Next:"),
        "{why}"
    );
    assert!(ended.is_empty() && w.calls().is_empty());
    assert!(w.bypass());
}

#[test]
fn a_restart_that_another_holds_and_a_second_one_inside_the_minimum_gap_do_not_happen() {
    let w = world(Mode::Silent);
    std::fs::create_dir_all(w.run()).unwrap();
    // Another restart is running: its lock is held.
    let held = match paddock_proc::InstanceLock::claim(&w.run().join("restart.lock")).unwrap() {
        paddock_proc::Claim::Acquired(l) => l,
        other => panic!("{other:?}"),
    };
    let (out, _, ended) = prepare(&w, &scene(&w), &|| {});
    assert!(off_reason(&out).contains("another restart"), "{out:?}");
    assert!(ended.is_empty());
    drop(held);
    // A restart was made a moment ago: not again.
    note_restart(&w.run());
    let (out, _, ended) = prepare(&w, &scene(&w), &|| {});
    assert!(off_reason(&out).contains("minimum between two restarts"), "{out:?}");
    assert!(ended.is_empty() && w.calls().is_empty());
    assert!(
        w.events().iter().filter(|e| *e == "bypass").count() >= 2,
        "every bypass is an event"
    );
}

#[test]
fn the_explicit_restart_ends_a_stuck_server_without_asking_it_to_stop() {
    let w = world(Mode::Silent);
    let who = |_: u16| Some(w.program.clone());
    let kids = |_: u16| false;
    let say = |_: &str| {};
    let fix = || w.server.set(Mode::Healthy);
    let procs = FakeProcs::new(Duration::ZERO, &fix);
    let look = Look {
        program_of: &who,
        has_children: &kids,
        say: &say,
        idle_window: Duration::ZERO,
        procs: &procs,
        limits: quick(),
        installed: true,
    };
    let done = restart_with(&w.env, Duration::from_secs(5), &look, Duration::ZERO, None);
    assert!(done.is_ok(), "{done:?}");
    assert_eq!(procs.ended.lock().unwrap().len(), 1);
    assert!(!w.calls().contains(&"stop".to_string()), "{:?}", w.calls());
}

#[test]
fn a_probe_that_cannot_look_is_not_measured_and_changes_nothing() {
    let w = world(Mode::Healthy);
    std::fs::remove_file(w.home.path().join("fakebin").join("rustc")).unwrap();
    let (out, _, ended) = prepare(&w, &scene(&w), &|| {});
    assert!(matches!(out, Outcome::Ready(_)), "no verdict, no bypass, no stop: {out:?}");
    assert!(ended.is_empty() && !w.bypass());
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
        let (out, _, _) = prepare_with(&w, &scene(&w), &|| {}, limits);
        assert!(matches!(out, Outcome::Ready(_)));
    }
    assert_eq!(
        w.server.seen_compiles.load(Ordering::SeqCst),
        1,
        "the second call reused the answer"
    );
}

// ---- the shim ----

/// The shim as `./dev sccache env` writes it, in a home of its own, run with a stand-in `rustc` and a stand-in sccache.
fn shim_says(setup: impl FnOnce(&Path), off: bool) -> String {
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
    setup(&home.path().join("sccache-run"));
    // A listener, so that the shim's `up` says the server is there (a stuck server accepts connections too).
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let mut cmd = std::process::Command::new(&shim);
    cmd.arg(&rustc)
        .arg("-vV")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("SCCACHE_SERVER_PORT", listener.local_addr().unwrap().port().to_string());
    if off {
        cmd.env("PADDOCK_SCCACHE", "off");
    }
    let out = cmd.output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[test]
fn the_shim_uses_a_server_that_accepts_unless_off_or_bypassed() {
    assert_eq!(
        shim_says(|_| {}, false),
        "VIA-SCCACHE",
        "positive control: a listening server is used"
    );
    assert_eq!(shim_says(|_| {}, true), "PLAIN-RUSTC", "PADDOCK_SCCACHE=off bypasses it");
    assert_eq!(shim_says(set_bypass, false), "PLAIN-RUSTC", "a fresh bypass file bypasses it");
    let old = |run: &Path| {
        set_bypass(run);
        let f = std::fs::File::options().write(true).open(run.join("bypass")).unwrap();
        f.set_modified(std::time::SystemTime::now() - Duration::from_secs(60 * 60)).unwrap();
    };
    assert_eq!(shim_says(old, false), "VIA-SCCACHE", "an old one is ignored");
}

// ---- the real path ----

/// A silent server that is a real process (perl), with nothing filled in by hand for the evidence: the identity comes from `lsof`, the
/// CPU and the children from the OS, and the end is the real one (it is our own child). Only the command line the identity check reads is
/// given (a perl process cannot run as the pinned sccache binary).
#[test]
fn a_real_silent_server_process_is_proven_stuck_and_ended_by_its_real_identity() {
    let Ok(mut child) = std::process::Command::new("perl")
        .args([
            "-MIO::Socket::INET",
            "-e",
            "$|=1; my $l=IO::Socket::INET->new(Listen=>16,LocalAddr=>'127.0.0.1',LocalPort=>0) or die; print $l->sockport,\"\\n\"; my @h; while (my $c=$l->accept) { push @h,$c }",
        ])
        .stdout(std::process::Stdio::piped())
        .spawn()
    else {
        paddock_testkit::not_measured!("perl is not installed here", "run it on a machine that has perl");
    };
    let mut first = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut first).unwrap();
    let port: u16 = first.trim().parse().unwrap();
    // Its parent reaps it when it ends (a daemon is reaped by the init process; a zombie child would read as an unknown process).
    let (tx, waited) = std::sync::mpsc::channel();
    let pid = child.id();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait().unwrap());
    });
    let w = world(Mode::Healthy);
    let mut env = w.env.clone();
    env.insert("SCCACHE_SERVER_PORT".into(), port.to_string());
    if RealProcs.listener(port).is_none() {
        let _ = RealProcs.end(ProcessId::of(pid).unwrap(), Duration::ZERO);
        paddock_testkit::not_measured!("lsof does not name the listener here", "run it on a machine that has lsof");
    }
    let program = w.program.clone();
    let who = |_: u16| Some(program.clone());
    let kids = crate::local_sccache::listener_has_children;
    let say = |_: &str| {};
    let out = prepare_look(
        &env,
        Install::Never,
        None,
        &Look {
            program_of: &who,
            has_children: &kids,
            say: &say,
            idle_window: Duration::ZERO,
            procs: &RealProcs,
            limits: quick(),
            installed: true,
        },
    );
    // A server that was not ended must fail this test, never hang it.
    let Ok(status) = waited.recv_timeout(Duration::from_secs(10)) else {
        panic!("the silent server was not ended: {out:?}");
    };
    assert!(!status.success(), "the silent server was ended by a signal: {status:?}");
    let events = std::fs::read_to_string(run_folder(&env).unwrap().join("events.jsonl")).unwrap();
    for e in ["probe-failed", "stuck-assessed", "restart", "restart-ended"] {
        assert!(events.contains(&format!("\"{e}\"")), "{e} in {events}");
    }
    assert!(
        w.calls().contains(&"start".to_string()),
        "a new server was asked for after it: {out:?}"
    );
}

#[test]
fn the_limits_come_from_the_measurements_and_keep_their_order() {
    let l = Limits::real();
    assert!(
        l.probe >= Duration::from_secs(20),
        "twice the 10 s a slow server was measured to need"
    );
    assert!(l.stats <= l.probe && l.gap >= Duration::from_secs(600));
}
