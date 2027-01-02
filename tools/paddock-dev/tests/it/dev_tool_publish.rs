//! `conformance/ci/dev-tool-publish.sh` (ADR 0022 R0b) uploads the tool the way Gitea's generic package store accepts it. Gitea answers
//! HTTP 500 "request Content-Type isn't multipart/form-data" to a PUT that curl's `--data-binary` labelled as a form (run 7769).
#![allow(clippy::unwrap_used, clippy::expect_used)]
// windows-twin: none: it runs a shell script that only runs on Linux and macOS
#![cfg(unix)]
use super::wrapper::{BUILD_FOLDER_ENV, Fixture, built_tool, cargo_builds, fake_rustc, install_cargo};
use paddock_testkit::TestCommand;
use paddock_testkit::{Actions, Case};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// A store that behaves like Gitea's generic packages: 404 for what was not uploaded, 500 for a PUT labelled as a form, 409 for a
/// file that exists, else 201; a GET returns the stored bytes. `refuse` makes the PUT of a file with that name ending answer a status.
struct Store {
    addr: String,
    files: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
    order: Arc<Mutex<Vec<String>>>,
    /// The version folders a DELETE removed (the path as asked).
    deleted: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Store {
    fn start(seed: BTreeMap<String, Vec<u8>>, refuse: Option<(&'static str, &'static str)>) -> Store {
        Store::start_with(seed, refuse, false)
    }

    /// `hide_sha_once`: the first GET of a `.sha256` answers 404 although it is stored (another run finished between the writer's
    /// check and its upload).
    fn start_with(seed: BTreeMap<String, Vec<u8>>, refuse: Option<(&'static str, &'static str)>, hide_sha_once: bool) -> Store {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let files = Arc::new(Mutex::new(seed));
        let order = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let deleted = Arc::new(Mutex::new(Vec::new()));
        let hide = Arc::new(AtomicBool::new(hide_sha_once));
        let (fs, od, st, dl) = (files.clone(), order.clone(), stop.clone(), deleted.clone());
        let thread = std::thread::spawn(move || {
            for conn in listener.incoming() {
                if st.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut c) = conn else { continue };
                let mut head = Vec::new();
                let mut b = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && c.read(&mut b).map(|n| n == 1).unwrap_or(false) {
                    head.push(b[0]);
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                let lower = head.to_lowercase();
                let mut first = head.split_whitespace();
                let (method, path) = (first.next().unwrap_or("").to_string(), first.next().unwrap_or("").to_string());
                let len: usize = lower
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().parse().unwrap_or(0)))
                    .unwrap_or(0);
                let mut body = vec![0u8; len];
                let _ = c.read_exact(&mut body);
                let (reply, out) = if method == "PUT" {
                    if lower.contains("content-type: application/x-www-form-urlencoded") {
                        ("500 Internal Server Error", Vec::new())
                    } else if let Some((_, status)) = refuse.filter(|(suffix, _)| path.ends_with(suffix)) {
                        (status, Vec::new())
                    } else {
                        let mut files = fs.lock().unwrap();
                        match files.entry(path.clone()) {
                            std::collections::btree_map::Entry::Occupied(_) => ("409 Conflict", Vec::new()),
                            std::collections::btree_map::Entry::Vacant(v) => {
                                v.insert(body);
                                od.lock().unwrap().push(path);
                                ("201 Created", Vec::new())
                            }
                        }
                    }
                } else if method == "DELETE" {
                    let folder = format!("{path}/");
                    fs.lock().unwrap().retain(|k, _| !k.starts_with(&folder));
                    dl.lock().unwrap().push(path.clone());
                    ("204 No Content", Vec::new())
                } else if path.ends_with(".sha256") && fs.lock().unwrap().contains_key(&path) && hide.swap(false, Ordering::SeqCst) {
                    ("404 Not Found", Vec::new())
                } else if let Some(stored) = fs.lock().unwrap().get(&path) {
                    ("200 OK", stored.clone())
                } else {
                    ("404 Not Found", Vec::new())
                };
                let _ = write!(c, "HTTP/1.1 {reply}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", out.len());
                let _ = c.write_all(&out);
            }
        });
        Store {
            addr,
            files,
            order,
            deleted,
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = std::net::TcpStream::connect(&self.addr);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct Run {
    out: std::process::Output,
    consumer_hash: String,
}

impl Run {
    fn stdout(&self) -> String {
        String::from_utf8_lossy(&self.out.stdout).into_owned()
    }
    fn stderr(&self) -> String {
        String::from_utf8_lossy(&self.out.stderr).into_owned()
    }
}

/// The three modes of the publish script in the order dev-tool.yml runs them: `--plan` and `--build` in the build job, `--upload` in
/// the job with the write token. Each runs with `bash -x`, so a leaked secret would show in the trace.
fn publish(store: &Store) -> Run {
    publish_with(store, |_, _| {})
}

/// The output lines a mode wrote to `GITHUB_OUTPUT`.
fn output(file: &std::path::Path, key: &str) -> String {
    std::fs::read_to_string(file)
        .unwrap_or_default()
        .lines()
        .rev()
        .find_map(|l| l.strip_prefix(&format!("{key}=")).map(str::to_string))
        .unwrap_or_default()
}

/// As [`publish`], with a chance to change what the build job hands over: the artifact's folder and the output line.
fn publish_with(store: &Store, tamper: impl FnOnce(&std::path::Path, &mut String)) -> Run {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let rustc = fake_rustc(scratch.path(), "rustc", "1.90.0", "aaaa", "x86_64-unknown-linux-gnu");
    let shims = f.cargo_home.path().join("shims");
    // The publish script passes `CARGO_TARGET_DIR` (one throw-away tool, no compile cache), not `--config build.target-dir`.
    install_cargo(&shims, false, |c| {
        c.when(
            &Case::new().env_is_set("CARGO_TARGET_DIR"),
            cargo_builds(
                BUILD_FOLDER_ENV,
                Actions::new(),
                &built_tool("built-by-shim", "{env:PADDOCK_DEV_HASH}"),
            ),
        )
    });
    std::fs::copy(rustc, shims.join("rustc")).unwrap();
    std::fs::create_dir_all(f.root().join("conformance/ci")).unwrap();
    let script = f.root().join("conformance/ci/dev-tool-publish.sh");
    std::fs::copy(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .unwrap()
            .join("conformance/ci/dev-tool-publish.sh"),
        &script,
    )
    .unwrap();
    let (consumer_hash, _) = f.both(&[("RUSTC", shims.join("rustc").display().to_string())]);
    let outputs = scratch.path().join("outputs");
    let assets = scratch.path().join("assets");
    let built = assets.join("dev-tool-linux");
    let mode = |args: &[&str], env: &[(&str, &str)]| {
        let mut c = TestCommand::new("bash");
        c.arg("-x")
            .arg(&script)
            .args(args)
            .current_dir(f.root())
            .path_first(&shims)
            .env("CARGO_HOME", f.cargo_home.path())
            .env("PADDOCK_DEV_PACKAGES", format!("http://{}/generic", store.addr))
            .env("GITHUB_OUTPUT", &outputs)
            .env_remove("RUSTC")
            .env_remove("GITHUB_STEP_SUMMARY")
            .env_remove("PUBLISH_TOKEN");
        for (k, v) in env {
            c.env(k, v);
        }
        c.output().unwrap()
    };
    let plan = mode(&["--plan"], &[("PADDOCK_DEV_TOKEN", READ_SECRET)]);
    if !plan.status.success() || output(&outputs, "needed") != "true" {
        return Run { out: plan, consumer_hash };
    }
    let (hash, name) = (output(&outputs, "hash"), output(&outputs, "name"));
    let build = mode(
        &["--build", built.to_str().unwrap()],
        &[("DEV_TOOL_HASH", &hash), ("DEV_TOOL_NAME", &name)],
    );
    if !build.status.success() {
        return Run { out: build, consumer_hash };
    }
    let mut line = format!("{hash} {name} {}", output(&outputs, "sha256"));
    tamper(&built, &mut line);
    let out = mode(
        &["--upload", assets.to_str().unwrap()],
        &[
            ("PUBLISH_TOKEN", SECRET),
            ("TOOL_LINUX", &line),
            ("TOOL_WINDOWS", ""),
            ("TOOL_MACOS", ""),
        ],
    );
    for part in [&plan, &build] {
        let log = format!("{}{}", String::from_utf8_lossy(&part.stdout), String::from_utf8_lossy(&part.stderr));
        assert!(!log.contains(READ_SECRET), "the read token leaked into the log");
    }
    Run { out, consumer_hash }
}

const READ_SECRET: &str = "read-token-5555555555";
const SECRET: &str = "write-token-0123456789";

fn names(keys: &[String]) -> Vec<String> {
    keys.iter().map(|k| k.rsplit('/').next().unwrap().to_string()).collect()
}

#[test]
fn the_tool_is_uploaded_binary_first_then_its_checksum_under_the_consumers_hash_and_no_secret_is_printed() {
    let store = Store::start(BTreeMap::new(), None);
    let r = publish(&store);
    assert!(r.out.status.success(), "{}\n{}", r.stdout(), r.stderr());
    let order = store.order.lock().unwrap().clone();
    assert_eq!(
        names(&order),
        [
            "paddock-dev-x86_64-unknown-linux-gnu",
            "paddock-dev-x86_64-unknown-linux-gnu.sha256"
        ],
        "binary first, checksum last"
    );
    // The consumer (the wrapper every CI job runs) asks for the version the script published under.
    assert!(
        order.iter().all(|k| k.contains(&format!("/paddock-dev/{}/", r.consumer_hash))),
        "published under {order:?}, consumers ask for {}",
        r.consumer_hash
    );
    // The trace (bash -x) and the output never hold the token.
    assert!(
        !r.stdout().contains(SECRET) && !r.stderr().contains(SECRET),
        "the token leaked into the log"
    );
}

#[test]
fn a_server_error_on_the_binary_stops_the_job_and_no_checksum_is_uploaded() {
    let store = Store::start(
        BTreeMap::new(),
        Some(("paddock-dev-x86_64-unknown-linux-gnu", "503 Service Unavailable")),
    );
    let r = publish(&store);
    assert!(!r.out.status.success());
    assert!(
        r.stderr()
            .contains("::error::dev-tool: upload of paddock-dev-x86_64-unknown-linux-gnu failed (HTTP 503"),
        "{}",
        r.stderr()
    );
    assert!(
        store.order.lock().unwrap().is_empty(),
        "nothing was stored, in particular no checksum"
    );
}

#[test]
fn a_binary_that_is_already_stored_is_checked_before_its_checksum_is_uploaded() {
    // First a normal publish, to get the bytes this script produces; then a store that holds only the binary (a half-finished run).
    let first = Store::start(BTreeMap::new(), None);
    assert!(publish(&first).out.status.success());
    let stored = first.files.lock().unwrap().clone();
    let binary_only: BTreeMap<_, _> = stored
        .iter()
        .filter(|(k, _)| !k.ends_with(".sha256"))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();

    let same = Store::start(binary_only.clone(), None);
    let r = publish(&same);
    assert!(r.out.status.success(), "{}\n{}", r.stdout(), r.stderr());
    assert_eq!(
        names(&same.order.lock().unwrap()),
        ["paddock-dev-x86_64-unknown-linux-gnu.sha256"],
        "only the missing checksum is uploaded"
    );

    let other: BTreeMap<_, _> = binary_only.keys().map(|k| (k.clone(), b"another build".to_vec())).collect();
    let differs = Store::start(other, None);
    let r = publish(&differs);
    assert!(!r.out.status.success());
    assert!(
        r.stderr().contains("::error::dev-tool:") && r.stderr().contains("differs"),
        "{}",
        r.stderr()
    );
    assert!(
        differs.order.lock().unwrap().is_empty(),
        "no checksum for a binary that is not ours"
    );
}

#[test]
fn a_tool_that_is_already_stored_is_not_built_again() {
    let first = Store::start(BTreeMap::new(), None);
    assert!(publish(&first).out.status.success());
    let full = Store::start(first.files.lock().unwrap().clone(), None);
    let r = publish(&full);
    assert!(r.out.status.success(), "{}", r.stderr());
    assert!(r.stdout().contains("already published"), "{}", r.stdout());
    assert!(full.order.lock().unwrap().is_empty());
}

/// The artifact and the output line come from a job that ran foreign code: the job with the write token uploads only what it can check.
#[test]
fn what_the_build_job_hands_over_is_checked_before_anything_is_uploaded() {
    type Tamper = fn(&std::path::Path, &mut String);
    let cases: [(&str, Tamper, &str); 8] = [
        (
            "other bytes",
            |d, _| std::fs::write(d.join("paddock-dev-x86_64-unknown-linux-gnu"), b"another tool").unwrap(),
            "is not the file its build job named",
        ),
        (
            "a missing file",
            |d, _| std::fs::remove_file(d.join("paddock-dev-x86_64-unknown-linux-gnu")).unwrap(),
            "did not arrive",
        ),
        (
            "a link",
            |d, _| {
                std::fs::rename(d.join("paddock-dev-x86_64-unknown-linux-gnu"), d.join("../real")).unwrap();
                std::os::unix::fs::symlink("../real", d.join("paddock-dev-x86_64-unknown-linux-gnu")).unwrap();
            },
            "did not arrive",
        ),
        (
            "another system's file name",
            |_, l| *l = l.replace("x86_64-unknown-linux-gnu", "aarch64-apple-darwin"),
            "is not `<hash> paddock-dev-x86_64-unknown-linux-gnu <sha256>`",
        ),
        (
            "a path in the name",
            |_, l| *l = l.replace("paddock-dev-x86_64-unknown-linux-gnu", "paddock-dev-../../x"),
            "the build job's output is not",
        ),
        ("a short hash", |_, l| *l = l[1..].to_string(), "the build job's output is not"),
        (
            "no checksum",
            |_, l| *l = l[..l.len() - 64].to_string(),
            "the build job's output is not",
        ),
        ("a second line", |_, l| *l = format!("{l}\n{l}"), "the build job's output is not"),
    ];
    for (what, tamper, said) in cases {
        let store = Store::start(BTreeMap::new(), None);
        let r = publish_with(&store, tamper);
        assert!(!r.out.status.success(), "{what}: accepted");
        assert!(
            r.stderr().contains("::error::dev-tool:") && r.stderr().contains(said),
            "{what}: {}",
            r.stderr()
        );
        assert!(store.order.lock().unwrap().is_empty(), "{what}: something was uploaded");
    }
}

/// One file that does not match, and one upload the server refuses, keep neither of the other files back; the step is still red.
#[test]
fn one_bad_file_or_failed_upload_does_not_hold_back_the_others() {
    let assets = tempfile::tempdir().unwrap();
    let hash = "a".repeat(40);
    let line = |os: &str, name: &str, bytes: &str| {
        let dir = assets.path().join(format!("dev-tool-{os}"));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join(name), bytes).unwrap();
        let sum = TestCommand::new("shasum").args(["-a", "256"]).arg(dir.join(name)).output().unwrap();
        format!("{hash} {name} {}", &String::from_utf8(sum.stdout).unwrap()[..64])
    };
    let (linux, windows, macos) = (
        "paddock-dev-x86_64-unknown-linux-gnu",
        "paddock-dev-x86_64-pc-windows-msvc.exe",
        "paddock-dev-aarch64-apple-darwin",
    );
    let lines = [
        line("linux", linux, "one"),
        line("windows", windows, "two"),
        line("macos", macos, "three"),
    ];
    let script = super::check::repo_root().join("conformance/ci/dev-tool-publish.sh");
    let run = |store: &Store| {
        let out = TestCommand::new("bash")
            .arg(&script)
            .arg("--upload")
            .arg(assets.path())
            .current_dir(super::check::repo_root())
            .env("PADDOCK_DEV_PACKAGES", format!("http://{}/generic", store.addr))
            .env_remove("GITHUB_OUTPUT")
            .env_remove("GITHUB_STEP_SUMMARY")
            .env("PUBLISH_TOKEN", SECRET)
            .env("TOOL_LINUX", &lines[0])
            .env("TOOL_WINDOWS", &lines[1])
            .env("TOOL_MACOS", &lines[2])
            .output()
            .unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    let refuses = Store::start(BTreeMap::new(), Some((linux, "503 Service Unavailable")));
    let (ok, err) = run(&refuses);
    assert!(
        !ok && err.contains("HTTP 503") && err.contains("1 of 3 file(s) not published"),
        "{err}"
    );
    let rest = [
        windows.to_string(),
        format!("{windows}.sha256"),
        macos.to_string(),
        format!("{macos}.sha256"),
    ];
    assert_eq!(names(&refuses.order.lock().unwrap()), rest);

    std::fs::write(assets.path().join("dev-tool-linux").join(linux), "changed").unwrap();
    let store = Store::start(BTreeMap::new(), None);
    let (ok, err) = run(&store);
    assert!(!ok && err.contains("is not the file its build job named"), "{err}");
    assert_eq!(names(&store.order.lock().unwrap()), rest);

    // The build job named its file, but the artifact never arrived (its upload timed out).
    std::fs::remove_file(assets.path().join("dev-tool-linux").join(linux)).unwrap();
    let store = Store::start(BTreeMap::new(), None);
    let (ok, err) = run(&store);
    assert!(
        !ok && err.contains("linux: paddock-dev-x86_64-unknown-linux-gnu did not arrive"),
        "{err}"
    );
    assert_eq!(names(&store.order.lock().unwrap()), rest);

    // An earlier run stored the binary and stopped before its checksum, and this run's build has other bytes: no checksum for it.
    std::fs::write(assets.path().join("dev-tool-linux").join(linux), "one").unwrap();
    let half = BTreeMap::from([(format!("/generic/paddock-dev/{hash}/{linux}"), b"an earlier build".to_vec())]);
    let store = Store::start(half, None);
    let (ok, err) = run(&store);
    assert!(!ok && err.contains("already exists under") && err.contains("differs"), "{err}");
    assert_eq!(names(&store.order.lock().unwrap()), rest);
}

#[test]
fn the_upload_never_starts_what_it_uploads_and_the_build_refuses_the_write_token() {
    let store = Store::start(BTreeMap::new(), None);
    // The stand-in tool becomes a script that leaves a mark when it is started; its checksum is handed over correctly.
    let mark = tempfile::tempdir().unwrap();
    let path = mark.path().join("started");
    let r = publish_with(&store, |d, line| {
        let f = d.join("paddock-dev-x86_64-unknown-linux-gnu");
        paddock_testkit::exe::write_program(&f, format!("#!/bin/sh\ntouch '{}'\n", path.display())).unwrap();
        let sum = TestCommand::new("shasum").args(["-a", "256"]).arg(&f).output().unwrap();
        let sum = String::from_utf8(sum.stdout).unwrap()[..64].to_string();
        let keep = line.len() - 64;
        line.replace_range(keep.., &sum);
    });
    assert!(r.out.status.success(), "{}", r.stderr());
    assert_eq!(store.order.lock().unwrap().len(), 2);
    assert!(
        !path.try_exists().unwrap(),
        "the job with the write token started the tool it uploads"
    );

    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .join("conformance/ci/dev-tool-publish.sh");
    for mode in ["--plan", "--build"] {
        let out = TestCommand::new("bash")
            .arg(&script)
            .args([mode, "unused"])
            .env("PUBLISH_TOKEN", SECRET)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(!out.status.success() && err.contains("the write token reached"), "{mode}: {err}");
    }
}
