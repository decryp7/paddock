//! One measurement, never for main: a home folder with an installed Dyno in it, and every test of the workspace run inside that home.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::disallowed_methods)]

use std::collections::BTreeMap;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

/// Every file and folder below `dir`: when it was changed, and what is in it.
fn seen(dir: &Path, into: &mut BTreeMap<PathBuf, (Option<SystemTime>, Vec<u8>)>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        let facts = std::fs::symlink_metadata(&path).unwrap();
        let bytes = if facts.is_file() {
            std::fs::read(&path).unwrap()
        } else {
            Vec::new()
        };
        into.insert(path.clone(), (facts.modified().ok(), bytes));
        if facts.is_dir() {
            seen(&path, into);
        }
    }
}

fn differences(before: &BTreeMap<PathBuf, (Option<SystemTime>, Vec<u8>)>, home: &Path) -> Vec<String> {
    let mut now = BTreeMap::new();
    seen(home, &mut now);
    let mut all: Vec<String> = now
        .iter()
        .filter(|(p, v)| before.get(*p) != Some(*v))
        .map(|(p, _)| format!("new or changed: {}", p.display()))
        .collect();
    all.extend(
        before
            .keys()
            .filter(|p| !now.contains_key(*p))
            .map(|p| format!("gone: {}", p.display())),
    );
    all
}

#[test]
fn measure_the_whole_run_beside_an_installed_dyno() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let old_home = PathBuf::from(std::env::var_os("HOME").unwrap());
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let home = tmp.path().join("home");
    let socket = tmp.path().join("agent.sock");
    let agent = format!(
        r#"{{"endpoint":"{}","token":"{}","pid":{},"started":1,"version":"1.1.0","protocol":7,"build":"x"}}"#,
        socket.display(),
        "ab".repeat(32),
        std::process::id()
    );
    for (file, text) in [
        (".local/share/dyno/settings.json", r#"{"version":1,"launchAtLogin":true}"#),
        (".local/share/dyno/dyno.db", "the installed Dyno's history"),
        (".local/share/dyno/agent/settings.json", r#"{"version":1,"launchAtLogin":true}"#),
        (".local/share/dyno/agent/dyno.db", "the installed Dyno's history"),
        (".local/share/dyno/agent/agent.lock", ""),
        (".local/share/dyno/agent/agent.json", agent.as_str()),
        (".config/dyno/settings.json", r#"{"version":1,"launchAtLogin":true}"#),
        (
            ".config/systemd/user/dyno-agent.service",
            "[Service]\nExecStart=/usr/lib/dyno/dyno-agent run\n",
        ),
        (".config/autostart/Dyno.desktop", "[Desktop Entry]\nName=Dyno\n"),
        (".cache/dyno/x", "x"),
        (".local/state/dyno/logs/dyno.2027-01-01.log", "x"),
    ] {
        let path = home.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let asked = Arc::new(AtomicUsize::new(0));
    let listener = UnixListener::bind(&socket).unwrap();
    let count = asked.clone();
    std::thread::spawn(move || {
        for one in listener.incoming() {
            drop(one);
            count.fetch_add(1, Ordering::SeqCst);
        }
    });
    let mut before = BTreeMap::new();
    seen(&home, &mut before);

    let mut run = Command::new("cargo");
    run.args([
        "nextest",
        "run",
        "--workspace",
        "--locked",
        "--no-fail-fast",
        "--color",
        "never",
        "--retries",
        "0",
        "--status-level",
        "fail",
    ])
    .args(["-E", "not test(measure_the_whole_run_beside_an_installed_dyno)"])
    .current_dir(&root)
    .env("HOME", &home)
    .env(
        "CARGO_HOME",
        std::env::var_os("CARGO_HOME").map_or(old_home.join(".cargo"), PathBuf::from),
    )
    .env(
        "RUSTUP_HOME",
        std::env::var_os("RUSTUP_HOME").map_or(old_home.join(".rustup"), PathBuf::from),
    );
    for (name, _) in std::env::vars_os() {
        let name = name.to_string_lossy().into_owned();
        if name.starts_with("NEXTEST") || name.starts_with("CARGO_PKG") || name.starts_with("CARGO_MANIFEST") || name.starts_with("XDG_") {
            run.env_remove(name);
        }
    }
    let out = run.stdin(Stdio::null()).output().unwrap();
    let text = String::from_utf8_lossy(&out.stderr).into_owned();
    let lines: Vec<&str> = text
        .lines()
        .filter(|l| l.contains("Summary") || l.contains(" FAIL ") || l.contains("panicked at") || l.starts_with("error"))
        .collect();
    println!("the whole run: {:?}\n{}", out.status, lines.join("\n"));
    let found = differences(&before, &home);
    println!("asked {} times; in the home folder: {found:#?}", asked.load(Ordering::SeqCst));
    assert!(text.contains("Summary"), "no run: {}", &text[text.len().saturating_sub(3000)..]);
    assert_eq!(asked.load(Ordering::SeqCst), 0);
    assert!(
        found
            .iter()
            .all(|one| !one.to_lowercase().contains("dyno") && !one.contains("systemd") && !one.contains("autostart")),
        "{found:#?}"
    );

    // What it would look like: a program that takes this home for its own.
    let program = |word: &str| {
        let mut one = Command::new(env!("CARGO_BIN_EXE_dyno-agent"));
        one.arg(word)
            .env("HOME", &home)
            .env("PADDOCK_TEST_RUN", "1")
            .env_remove("XDG_DATA_HOME")
            .env_remove("XDG_STATE_HOME");
        one.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        one
    };
    program("status").status().unwrap();
    assert!(asked.load(Ordering::SeqCst) > 0, "the socket can be seen to be asked");
    let mut real = program("run").spawn().unwrap();
    let began = Instant::now();
    let mut caught = Vec::new();
    while caught.is_empty() && began.elapsed() < Duration::from_secs(60) {
        std::thread::sleep(Duration::from_millis(200));
        caught = differences(&before, &home);
    }
    real.kill().unwrap();
    real.wait().unwrap();
    println!("control: {caught:#?}");
    assert!(caught.iter().any(|one| one.contains("dyno")), "a change can be seen");
    assert!(out.status.success(), "a test of the run is red, see above");
}
