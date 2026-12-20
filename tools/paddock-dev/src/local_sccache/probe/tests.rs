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
                            Mode::SlowFirst if compile && nth == 0 => {
                                // Answered only when the test ends: long after any limit.
                                held.push(out);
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
        self.run().join(format!("bypass-{}", self.server.port)).exists()
    }
}

fn me() -> Option<ProcessId> {
    ProcessId::of(std::process::id())
}

/// [`prepare_look`] against the world; `listener` is the identity the look reports for the port (each call).
fn prepare_with(w: &World, program: Option<String>, limits: Limits, listener: &dyn Fn(u16) -> Option<ProcessId>) -> (Outcome, Vec<String>) {
    let said = std::cell::RefCell::new(Vec::new());
    let say = |l: &str| said.borrow_mut().push(l.to_string());
    let who = |_: u16| program.clone();
    let kids = |_: u16| false;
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
        .arg("-vV")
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
fn the_limits_come_from_the_measurements_and_keep_their_order() {
    let l = Limits::real();
    assert!(l.stats < l.probe && l.probe >= Duration::from_secs(20));
}
