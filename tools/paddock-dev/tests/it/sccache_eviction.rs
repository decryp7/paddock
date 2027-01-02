//! Why no folder but sccache's own may sit under `SCCACHE_DIR` (ADR 0111; Paddock run 8373, job 42677, E0463 "can't find crate for
//! `foldhash`"): sccache's local cache is one LRU over every file below its folder, so a cargo target file placed there is evicted
//! as soon as an insert takes the folder over `SCCACHE_CACHE_SIZE`. Linux CI set `SCCACHE_DIR` to the whole `/sccache` mount, where
//! `./dev` kept paddock-dev's build folder, and rlibs vanished in the middle of a build.
//!
//! This is the real sccache with a 1 MiB cap on a private folder and a private port, never the machine's server (ER-14, ER-45).
//! It runs on every OS (the LRU is sccache's own, the same everywhere). It needs `sccache` and `rustc` on PATH: the CI image has both. Without them the test fails with a message that says what is
//! missing (never a silent pass, ER-33); the control below is its positive control: the same file beside the cache folder, not in
//! it, survives, so the test can tell eviction from a file that was never there.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use paddock_dev::ci_tool::{Ran, ToolCall};
use paddock_dev::local_sccache::start_server;
use paddock_dev::sccache_answer::{self, Answer};
use paddock_env::{Os, winpath};
use paddock_testkit::TestCommand;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A cargo build folder's rlib of 3 MiB, three times the cap.
const RLIB: &str = "paddock-dev/rustc-x/release/libfoldhash.rlib";

/// How long sccache waits here for a server that starts, and how long a server stays that nobody asks: as long as a test waits for anything.
/// sccache's own ten seconds for a start were too short on a Windows machine that stood still (run 15906, job 104164).
pub(crate) const PATIENCE: Duration = paddock_testkit::HANG_GUARD;

/// A port for sccache's server, derived from this process and a counter (the server binds it itself; nothing here binds and drops a
/// listener to read its port). `Cache::start` checks that the server answering on it is this test's own, and tries another port if not.
fn free_port() -> u16 {
    static NEXT: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let base = 30_000 + (u16::try_from(std::process::id() % 20_000).unwrap_or(0));
    base.wrapping_add(n) % 20_000 + 30_000
}

/// Whether sccache's `--start-server` error says the port, not the setup, is the problem, so another port is worth a try: "Address in use"
/// (EADDRINUSE; Windows words it "Only one usage of each socket address", os error 10048) or Windows' WSAEACCES, "forbidden by its
/// access permissions" (os error 10013): Windows reserves port ranges (Hyper-V, WSL, `netsh int ipv4 show excludedportrange`) and a
/// bind inside one fails like that (run 8555, port 49316). A plain "Permission denied" is not listed: it is as likely the cache folder.
fn port_is_unusable(stderr: &str) -> bool {
    [
        "Address in use",
        "Address already in use",
        "os error 98",
        "os error 48",
        "os error 10048",
        "os error 10013",
        "forbidden by its access permissions",
    ]
    .iter()
    .any(|needle| stderr.contains(needle))
}

/// sccache with its own server on a private port, a 1 MiB cap and `cache_dir` as its folder; the server stops with the value.
pub(crate) struct Cache {
    cache_dir: PathBuf,
    port: u16,
    work: PathBuf,
}

impl Cache {
    pub(crate) fn command(&self, program: &str) -> TestCommand {
        let mut c = TestCommand::new_in(program, &self.work);
        // Every config file sccache reads is named, inside the test's own folder (they need not exist: a missing file is the
        // default config), so it never reads the machine's (ER-14). sccache still asks the OS for its folders elsewhere (the disk
        // and dist cache defaults, src/config.rs:103 and :110); TestCommand makes the folders it redirects to, without which every
        // start panicked on Windows (runs 8529, 8532).
        c.env("SCCACHE_CONF", self.conf())
            .env("SCCACHE_CACHED_CONF", self.work.join("sccache-cached-config.toml"))
            .env("SCCACHE_DIR", &self.cache_dir)
            .env("SCCACHE_CACHE_SIZE", "1M")
            .env("SCCACHE_SERVER_PORT", self.port.to_string())
            .env("SCCACHE_IGNORE_SERVER_IO_ERROR", "1")
            // The server of a test that was killed ends by itself, and no other one ends between two questions.
            .env("SCCACHE_IDLE_TIMEOUT", PATIENCE.as_secs().to_string())
            .env("RUSTUP_AUTO_INSTALL", "0");
        c
    }

    /// sccache's configuration file here.
    pub(crate) fn conf(&self) -> PathBuf {
        self.work.join("sccache-config.toml")
    }

    /// Has every client wait [`PATIENCE`] for a server that it starts: sccache reads that time in no variable, only in its file.
    fn write_conf(&self) {
        std::fs::create_dir_all(&self.work).unwrap();
        std::fs::write(self.conf(), format!("server_startup_timeout_ms = {}\n", PATIENCE.as_millis())).unwrap();
    }

    /// Starts the server on a port of its own and checks that the server answering there is this one: its "Cache location" must be
    /// `cache_dir`. A port some other sccache already serves answers with another folder, and is skipped without stopping that
    /// server (it is not ours); after five tries the test fails rather than run on a server it does not own. The failure names, for
    /// every try, the port, both exit codes, what sccache printed, the server's own log and who listens on the port (ER-27).
    pub(crate) fn start(cache_dir: &Path, work: &Path) -> Cache {
        let mut tries = Vec::new();
        for _ in 0..5 {
            let c = Cache {
                cache_dir: cache_dir.to_path_buf(),
                port: free_port(),
                work: work.to_path_buf(),
            };
            c.write_conf();
            let log = c.work.join(format!("sccache-server-{}.log", c.port));
            let started = c
                .start_first(&log)
                .expect("sccache is on PATH (the CI image has it): not measured otherwise");
            let answer = c.answer();
            let ours = matches!(&answer, Answer::Numbers(stats) if c.is_named_in(stats));
            if started.success && ours {
                return c;
            }
            // Only the port itself is worth another try: one that is taken or refused, or a server that started here but answers with
            // another folder. Any other failure (a panic, a storage error) fails now.
            let taken = port_is_unusable(&started.stderr) || started.success;
            tries.push(format!(
                "port {port}: --start-server {s1}, output {e1:?}; its statistics: {said}; \
                 listener: {who}; server log ({log}): {tail}",
                port = c.port,
                s1 = started.how,
                e1 = tail(started.stderr.as_bytes()),
                said = match &answer {
                    Answer::Numbers(stats) => stats
                        .lines()
                        .find(|l| l.starts_with("Cache location"))
                        .unwrap_or("no location")
                        .into(),
                    other => format!("{other:?}"),
                },
                who = listener(c.port),
                log = log.display(),
                tail = std::fs::read(&log).map_or_else(|e| format!("<none: {e}>"), |b| tail(&b)),
            ));
            // Not ours (a taken port, or a server of another folder): forget it without stopping anything.
            std::mem::forget(c);
            if !taken {
                panic!(
                    "sccache did not start this test's own server, for a reason another port cannot fix; env passed: SCCACHE_DIR={}, \
                     SCCACHE_CACHE_SIZE=1M, SCCACHE_SERVER_PORT=<port>, SCCACHE_IGNORE_SERVER_IO_ERROR=1, SCCACHE_CONF and \
                     SCCACHE_CACHED_CONF in {}; try:\n{}",
                    cache_dir.display(),
                    work.display(),
                    tries.join("\n")
                );
            }
        }
        panic!(
            "no port in five tries served this test's own sccache server (a Cache location other than {}); env passed: \
             SCCACHE_DIR={}, SCCACHE_CACHE_SIZE=1M, SCCACHE_SERVER_PORT=<port>, SCCACHE_IGNORE_SERVER_IO_ERROR=1; tries:\n{}",
            cache_dir.display(),
            cache_dir.display(),
            tries.join("\n")
        );
    }

    /// Where sccache is: a child of a test does not find it on its own path.
    pub(crate) fn program(&self) -> PathBuf {
        self.command("sccache").into_parts().0.get_program().into()
    }

    /// Starts the server the way `./dev` does, before any step, with this cache's settings.
    fn start_first(&self, log: &Path) -> Result<Ran, String> {
        let text = |s: std::ffi::OsString| s.into_string().unwrap();
        let env = self
            .command("sccache")
            .env("SCCACHE_ERROR_LOG", log)
            .env("SCCACHE_LOG", "debug")
            .environment();
        let env = env.into_iter().map(|(k, v)| (text(k), text(v))).collect();
        let program = self.program();
        let call = |arg: &str| {
            ToolCall::new(program.to_string_lossy())
                .args([arg])
                .pass(["SCCACHE_*", "RUSTUP_*"])
                .cwd(&self.work)
        };
        start_server(call, &self.work.join("start.log"), |c| c.run(&env, &mut std::io::sink()))
    }

    /// Whether `stats` are of a server with this cache's folder.
    fn is_named_in(&self, stats: &str) -> bool {
        stats
            .lines()
            .any(|l| l.starts_with("Cache location") && location_names(l, &self.cache_dir, Os::current()))
    }

    /// How many compiles this cache's server was asked for since it started; `None` when it has no server. Asking starts nothing.
    pub(crate) fn asked(&self) -> Option<u64> {
        self.ask().unwrap_or_else(|why| panic!("{why}"))
    }

    fn ask(&self) -> Result<Option<u64>, String> {
        let text = match self.answer() {
            Answer::Numbers(text) => text,
            Answer::NoServer => return Ok(None),
            // A server that ends lets the question go unanswered.
            Answer::NotKnown(_) if !self.is_listened_on()? => return Ok(None),
            Answer::NotKnown(why) => return Err(format!("port {} answers and its server does not: {why}", self.port)),
        };
        if !self.is_named_in(&text) {
            return Err(format!("another server: {text}"));
        }
        let count = text.lines().find_map(|l| l.strip_prefix("Compile requests ")?.trim().parse().ok());
        count.map(Some).ok_or_else(|| format!("no count in {text}"))
    }

    /// What this cache's client says about the server on its port.
    fn answer(&self) -> Answer {
        sccache_answer::ask(|more| {
            let out = self.command("sccache").arg(sccache_answer::QUESTION).args(more).output();
            out.map_err(|e| e.to_string()).map(|out| Ran {
                success: out.status.success(),
                code: out.status.code(),
                how: out.status.to_string(),
                gave_up: false,
                stdout: String::from_utf8(out.stdout).map_err(|e| e.to_string()),
                stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            })
        })
    }

    /// Whether somebody listens on the port.
    fn is_listened_on(&self) -> Result<bool, String> {
        use std::io::ErrorKind::{ConnectionRefused, ConnectionReset};
        let at = std::net::SocketAddr::from(([127, 0, 0, 1], self.port));
        match std::net::TcpStream::connect_timeout(&at, paddock_testkit::HANG_GUARD) {
            Ok(_) => Ok(true),
            // Reset: the listener went while it took the connection.
            Err(e) if matches!(e.kind(), ConnectionRefused | ConnectionReset) => Ok(false),
            Err(e) => Err(format!("whether somebody listens on port {} is not known: {e}", self.port)),
        }
    }

    /// Ends the server.
    pub(crate) fn stop(&self) {
        let _ = self.command("sccache").arg("--stop-server").output();
    }

    /// Writes one small crate; what `sccache` is told to compile it.
    pub(crate) fn one_crate(&self) -> Vec<String> {
        std::fs::create_dir_all(self.work.join("out")).unwrap();
        std::fs::write(self.work.join("x.rs"), "pub fn f() -> u8 { 1 }\n").unwrap();
        [
            "rustc",
            "--crate-type=lib",
            "--crate-name=x",
            "--edition=2021",
            "--emit=dep-info,link",
        ]
        .map(String::from)
        .into_iter()
        .chain([
            format!("--out-dir={}", self.work.join("out").display()),
            self.work.join("x.rs").display().to_string(),
        ])
        .collect()
    }

    /// One cacheable compile: a miss that inserts an entry and so makes the cache fill its cap.
    fn compile_one_crate(&self) {
        let out = self
            .command("sccache")
            .args(self.one_crate())
            .output()
            .expect("rustc is on PATH: not measured otherwise");
        assert!(out.status.success(), "the compile failed: {}", String::from_utf8_lossy(&out.stderr));
        let answer = self.answer();
        let missed = |l: &str| l.starts_with("Cache misses ") && !l.trim_end().ends_with(" 0");
        assert!(
            matches!(&answer, Answer::Numbers(stats) if stats.lines().any(missed)),
            "the compile was not cached, so the test saw no insert: {answer:?}"
        );
    }
}

/// The last 2000 bytes of a program's output, as text.
fn tail(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let start = text.len().saturating_sub(2000);
    let start = (start..=text.len()).find(|i| text.is_char_boundary(*i)).unwrap_or(text.len());
    text[start..].trim().to_string()
}

/// Who listens on `port`, with its pid, from the OS's own tool (`netstat -ano` on Windows, `lsof` elsewhere); diagnostics only.
fn listener(port: u16) -> String {
    let out = if cfg!(windows) {
        TestCommand::new("netstat").args(["-ano", "-p", "TCP"]).output()
    } else {
        TestCommand::new("lsof")
            .args(["-nP", &format!("-iTCP:{port}"), "-sTCP:LISTEN"])
            .output()
    };
    match out {
        Ok(o) => {
            let needle = format!(":{port} ");
            let lines: Vec<String> = String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter(|l| cfg!(not(windows)) || l.contains(&needle))
                .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
                .collect();
            if lines.is_empty() { "nobody".into() } else { lines.join(" | ") }
        }
        Err(e) => format!("<not measured: {e}>"),
    }
}

impl Drop for Cache {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Whether sccache's `Cache location  Local disk: "<dir>"` line names `dir`. sccache prints the folder with Rust's `{:?}`, so on
/// Windows every backslash is doubled; that escaping is undone, and the two folders are compared with `winpath::same` (the shared
/// rule: verbatim prefix stripped, `/` and `\` one separator, case ignored on Windows), never as strings.
fn location_names(line: &str, dir: &Path, os: Os) -> bool {
    let Some((_, quoted)) = line.split_once("Local disk: \"") else {
        return false;
    };
    let printed = quoted.trim_end().trim_end_matches('"');
    let printed = if os == Os::Windows {
        printed.replace("\\\\", "\\")
    } else {
        printed.to_string()
    };
    winpath::same(Path::new(&printed), dir, os)
}

/// A cache whose port `listener` holds: nobody's server is asked or stopped.
fn cache_at(listener: &std::net::TcpListener, scratch: &Path) -> std::mem::ManuallyDrop<Cache> {
    std::mem::ManuallyDrop::new(Cache {
        cache_dir: scratch.join("mount"),
        port: listener.local_addr().unwrap().port(),
        work: scratch.join("work"),
    })
}

/// A server that ends takes the connection of whoever asks and never answers; or it is gone before the question.
#[test]
fn a_server_that_goes_while_it_is_asked_is_nobody() {
    let scratch = tempfile::tempdir().unwrap();
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let cache = cache_at(&listener, scratch.path());
    let server = std::thread::spawn(move || {
        let taken = listener.accept().unwrap();
        // As sccache's own server ends: first it listens no more, then its connections close.
        drop(listener);
        drop(taken);
    });
    assert_eq!(cache.ask(), Ok(None), "gone while it is asked");
    server.join().unwrap();
    assert_eq!(cache.ask(), Ok(None), "gone before the question");
}

/// The client of the pinned release ends well with counters of 0 when nobody listens: that is no server, and never zero requests. While its
/// server runs the same question gives numbers, so the line that tells the two apart is there in the release that is used.
#[test]
fn the_real_client_tells_a_server_without_requests_from_no_server() {
    let scratch = tempfile::tempdir().unwrap();
    let cache = Cache::start(&scratch.path().join("mount"), &scratch.path().join("work"));
    let answer = cache.answer();
    let zero = |l: &str| l.starts_with("Compile requests ") && l.ends_with(" 0");
    assert!(matches!(&answer, Answer::Numbers(stats) if stats.lines().any(zero)), "{answer:?}");
    cache.stop();
    paddock_testkit::wait_until("the port is free", || !cache.is_listened_on().unwrap());
    let plain = cache.command("sccache").arg("--show-stats").output().unwrap();
    let plain = (plain.status.success(), String::from_utf8(plain.stdout).unwrap());
    assert!(plain.0 && plain.1.lines().any(zero), "the made-up counters: {plain:?}");
    assert_eq!(cache.answer(), Answer::NoServer);
}

/// A disk that stands still holds a server up before it answers its starter. Here it waits for a reader of its log, a pipe, and for longer
/// than the ten seconds that sccache waits by itself. Should this test be killed in that time, its server stays at the pipe.
#[cfg(unix)]
#[test]
fn a_server_that_starts_slower_than_sccache_waits_by_itself_is_waited_for() {
    slow(true);
}

#[cfg(unix)]
#[test]
fn planted_without_the_file_sccache_gives_up() {
    slow(false);
}

#[cfg(unix)]
fn slow(with_the_file: bool) {
    let scratch = tempfile::tempdir().unwrap();
    let cache = Cache::start(&scratch.path().join("mount"), &scratch.path().join("work"));
    cache.stop();
    if !with_the_file {
        std::fs::remove_file(cache.conf()).unwrap();
    }
    paddock_testkit::wait_until("the port is free", || cache.asked().is_none());
    let log = scratch.path().join("log");
    assert!(TestCommand::new("mkfifo").arg(&log).status().unwrap().success());
    let pipe = log.clone();
    let reader = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(12)); // clock: data — how slow the disk is: longer than sccache's own ten seconds
        std::io::copy(&mut std::fs::File::open(pipe).unwrap(), &mut std::io::sink())
    });
    let started = cache.start_first(&log).unwrap();
    if started.success {
        assert_eq!(cache.asked(), Some(0));
        cache.stop();
    }
    // A server whose starter gave up can't report to it and ends by itself. Either way the pipe ends with the server, which is waited for
    // before anything is judged.
    paddock_testkit::wait_until("the log's reader has ended", || reader.is_finished());
    reader.join().unwrap().unwrap();
    assert!(started.success, "{started:?}");
}

#[test]
fn a_server_that_listens_and_does_not_answer_is_an_error_with_what_sccache_said() {
    let scratch = tempfile::tempdir().unwrap();
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let cache = cache_at(&listener, scratch.path());
    // Until this test's process ends: how often it is asked is not counted on.
    std::thread::spawn(move || listener.incoming().for_each(drop));
    let why = cache.ask().unwrap_err();
    assert!(why.starts_with("port ") && why.contains("failed to get stats from server"), "{why}");
}

#[test]
fn the_server_of_another_folder_is_refused() {
    let scratch = tempfile::tempdir().unwrap();
    let own = Cache::start(&scratch.path().join("own"), &scratch.path().join("work"));
    let other = std::mem::ManuallyDrop::new(Cache {
        cache_dir: scratch.path().join("other"),
        port: own.port,
        work: own.work.clone(),
    });
    let why = other.ask().unwrap_err();
    assert!(why.starts_with("another server: "), "{why}");
    assert_eq!(own.ask(), Ok(Some(0)));
}

#[test]
fn the_location_check_reads_windows_forms_of_one_folder_as_the_same() {
    // The form sccache prints on Windows (the folder through Rust's `{:?}`, so every backslash doubled; not captured from a run: runs
    // 8495 and 8509 never got a stats line, see run 8529), against the folder as the test holds it.
    let dir = Path::new(r"C:\gitea-runner\work\8a221e7c66bab078\tmp\.tmpoYlqSG\mount");
    let line = r#"Cache location                  Local disk: "C:\\gitea-runner\\work\\8a221e7c66bab078\\tmp\\.tmpoYlqSG\\mount""#;
    let win = Os::Windows;
    assert!(location_names(line, dir, win), "doubled backslashes are the same folder");
    assert!(
        location_names(
            line,
            Path::new(r"\\?\C:\gitea-runner\work\8a221e7c66bab078\tmp\.tmpoYlqSG\mount"),
            win
        ),
        "verbatim prefix"
    );
    assert!(location_names(&line.replace("gitea-runner", "GITEA-Runner"), dir, win), "case");
    // Positive controls: another folder, and one that only starts like ours, are not ours.
    assert!(!location_names(line, Path::new(r"C:\gitea-runner\work\other\mount"), win));
    assert!(!location_names(
        r#"Cache location  Local disk: "C:\\x\\y""#,
        Path::new(r"C:\x\z"),
        win
    ));
    assert!(!location_names("Cache location  Remote: redis", dir, win));
    // Unix: exact, nothing unescaped.
    assert!(location_names(
        r#"Cache location  Local disk: "/tmp/a/mount""#,
        Path::new("/tmp/a/mount"),
        Os::Linux
    ));
    assert!(!location_names(
        r#"Cache location  Local disk: "/tmp/a/Mount""#,
        Path::new("/tmp/a/mount"),
        Os::Linux
    ));
}

#[test]
fn every_config_file_sccache_reads_is_named_inside_the_tests_scratch() {
    // Run 8529 (job 43889, Windows): with neither variable set, sccache looks its config folder up through the `directories` crate,
    // and every `--start-server` and `--show-stats` panicked with "Unable to get config directory" (src/config.rs:1300, v0.19.0).
    // Both variables keep the test off any machine config on every OS (ER-14); the folder lookups sccache makes anyway are
    // TestCommand's to make work (its redirected folders exist, run 8532).
    let scratch = tempfile::tempdir().unwrap();
    let cache = Cache {
        cache_dir: scratch.path().join("mount"),
        port: 1,
        work: scratch.path().join("work"),
    };
    let c = cache.command("sccache");
    for name in ["SCCACHE_CONF", "SCCACHE_CACHED_CONF"] {
        let value = c
            .get_envs()
            .find(|(k, _)| *k == std::ffi::OsStr::new(name))
            .and_then(|(_, v)| v)
            .unwrap_or_else(|| panic!("{name} is not set, so sccache asks the OS for its config folder"));
        assert!(
            Path::new(value).starts_with(scratch.path()),
            "{name}={value:?} is outside the test's scratch"
        );
    }
    std::mem::forget(cache);
}

fn big_file(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, vec![0u8; 3 * 1024 * 1024]).unwrap();
}

#[test]
fn a_cargo_file_under_the_sccache_folder_is_evicted_once_the_cache_is_over_its_cap() {
    let scratch = tempfile::tempdir().unwrap();
    let mount = scratch.path().join("mount");
    big_file(&mount.join(RLIB));
    let cache = Cache::start(&mount, &scratch.path().join("work"));
    assert!(mount.join(RLIB).try_exists().unwrap(), "nothing evicts before an insert");
    cache.compile_one_crate();
    assert!(
        !mount.join(RLIB).try_exists().unwrap(),
        "sccache kept the 3 MiB cargo file under its folder with a 1 MiB cap: the premise of ADR 0111 is gone"
    );
}

#[test]
fn control_the_same_file_beside_the_sccache_folder_survives() {
    let scratch = tempfile::tempdir().unwrap();
    let mount = scratch.path().join("mount");
    big_file(&mount.join(RLIB));
    // The lane's own folder, one level down: what setup-rust gives a Linux job (ADR 0111).
    let cache = Cache::start(&mount.join("sccache-s1"), &scratch.path().join("work"));
    cache.compile_one_crate();
    assert!(
        mount.join(RLIB).try_exists().unwrap(),
        "a file outside sccache's folder is never its to evict"
    );
    assert!(
        std::fs::read_dir(mount.join("sccache-s1")).unwrap().next().is_some(),
        "the cache itself holds the entry"
    );
}

#[test]
fn a_taken_or_refused_port_is_worth_another_try_and_other_failures_are_not() {
    for taken in [
        "error: Address in use (os error 98)",
        "Failed to start server: Address already in use (os error 48)",
        "An attempt was made to access a socket in a way forbidden by its access permissions. (os error 10013)",
        "bind failed (os error 10013)",
        "Only one usage of each socket address (os error 10048)",
    ] {
        assert!(port_is_unusable(taken), "{taken}");
    }
    for other in [
        "thread 'main' panicked at src/config.rs:103",
        "Failed to create the cache folder (os error 5)",
        "",
    ] {
        assert!(!port_is_unusable(other), "{other}");
    }
}
