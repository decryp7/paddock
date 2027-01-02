//! The `./dev` wrapper's prebuilt download (ADR 0022 R0b): a hit, a 404, a bad checksum, a binary for another hash and a server that
//! never answers, against a small HTTP server in the test. The wrapper never trusts what it fetched and always falls back to a build.
#![allow(clippy::unwrap_used, clippy::expect_used)]
// windows-twin: none: it runs the ./dev shell wrapper, which Windows runs through Git bash on every job
#![cfg(unix)]
use super::wrapper::{Fixture, NO_KEPT_CACHE, building, fake_rustc, install_cargo, shim_cargo, write_tool};
use paddock_testkit::TestCommand;
use paddock_testkit::{Actions, StandIn};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

/// What the server does for one path.
#[derive(Clone)]
enum Reply {
    Body(Vec<u8>),
    /// A body with one more header line.
    With(&'static str, Vec<u8>),
    /// Its first ten bytes come one by one, 300 ms apart, the rest at once.
    Slow(Vec<u8>),
    /// Accepts the connection and never answers.
    Hang,
    /// Answers with this status line (for example `401 Unauthorized`) and no body.
    Status(&'static str),
}

/// A one-thread HTTP server: serves the routes it was given, 404 for the rest, and records every request's head.
struct Server {
    addr: String,
    requests: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    fn start(routes: Vec<(String, Reply)>) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (req, st) = (requests.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            let mut hung: Vec<TcpStream> = Vec::new();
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
                let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
                req.lock().unwrap().push(head);
                match routes.iter().find(|(p, _)| *p == path).map(|(_, r)| r.clone()) {
                    Some(Reply::Body(body)) => {
                        let _ = write!(c, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                        let _ = c.write_all(&body);
                    }
                    Some(Reply::With(header, body)) => {
                        let _ = write!(
                            c,
                            "HTTP/1.1 200 OK\r\n{header}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = c.write_all(&body);
                    }
                    Some(Reply::Slow(body)) => {
                        let _ = write!(c, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                        for byte in &body[..10] {
                            let _ = c.write_all(&[*byte]);
                            // conformance: hang-guard — a slow server is what is tested; the client gives up only one that is silent for 300 s
                            std::thread::sleep(std::time::Duration::from_millis(300));
                        }
                        let _ = c.write_all(&body[10..]);
                    }
                    Some(Reply::Hang) => hung.push(c),
                    Some(Reply::Status(line)) => {
                        let _ = write!(c, "HTTP/1.1 {line}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    }
                    None => {
                        let _ = write!(c, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    }
                }
            }
        });
        Server {
            addr,
            requests,
            stop,
            thread: Some(thread),
        }
    }

    fn base(&self) -> String {
        format!("http://{}/generic", self.addr)
    }

    fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(&self.addr);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// The text of a stand-in tool that says it was downloaded and claims `hash` as the one it was built for.
fn published_tool(hash: &str) -> Vec<u8> {
    downloaded_tool(hash).single_file_bytes().unwrap()
}

/// The tool itself: answers `--version`, `self` (the hash it claims) and otherwise says it was downloaded.
fn downloaded_tool(hash: &str) -> StandIn {
    StandIn::new(Path::new(""), "paddock-dev")
        .stdout("downloaded-binary")
        .when_args(&["--version"], Actions::new().stdout("0"))
        .when_args(
            &["self"],
            Actions::new()
                .stderr("a word of the downloaded tool")
                .stdout(&format!("embedded {hash}")),
        )
}

fn sha256_of(bytes: &[u8], scratch: &Path) -> String {
    let p = scratch.join("sum-input");
    std::fs::write(&p, bytes).unwrap();
    let out = TestCommand::new("sh")
        .args(["-c", "(sha256sum \"$1\" 2>/dev/null || shasum -a 256 \"$1\") | cut -d' ' -f1"])
        .arg("x")
        .arg(&p)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A fixture, the fake compiler, the hash for it and a scratch folder.
struct Setup {
    f: Fixture,
    scratch: tempfile::TempDir,
    rustc: String,
    hash: String,
}

fn setup() -> Setup {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let rustc = fake_rustc(scratch.path(), "rustc", "1.90.0", "aaaa", "test-host");
    let (hash, _) = f.both(&[("RUSTC", rustc.clone())]);
    Setup { f, scratch, rustc, hash }
}

impl Setup {
    fn route(&self, file: &str) -> String {
        format!("/generic/paddock-dev/{}/{file}", self.hash)
    }

    /// The two routes of a published tool: the file and its checksum line.
    fn published(&self, body: &[u8], sha: &str) -> Vec<(String, Reply)> {
        vec![
            (self.route("paddock-dev-test-host"), Reply::Body(body.to_vec())),
            (
                self.route("paddock-dev-test-host.sha256"),
                Reply::Body(format!("{sha}  paddock-dev-test-host\n").into_bytes()),
            ),
        ]
    }

    /// Runs `./dev hello` with a stand-in cargo. `env` is added to a base that downloads from `server`.
    fn run(&self, server: &Server, env: &[(&str, &str)]) -> (i32, String, String) {
        let shims = self.f.cargo_home.path().join("shims");
        install_cargo(&shims, true, |c| building(c, shim_cargo()));
        let shims_dir = shims.to_path_buf();
        let mut cmd = TestCommand::new("sh");
        cmd.arg(self.f.root().join("dev"))
            .arg("hello")
            .current_dir(self.f.root())
            .path_first(&shims_dir)
            .env("PADDOCK_DEV_HOME", self.scratch.path().join("home"))
            .env("PADDOCK_DEV_TARGET_DIR", self.f.cargo_home.path().join("target"))
            .env("CARGO_HOME", self.f.cargo_home.path())
            .env("RUSTC", &self.rustc)
            .env("PADDOCK_DEV_PACKAGES", server.base())
            .env(NO_KEPT_CACHE.0, NO_KEPT_CACHE.1)
            .env_remove("GITHUB_ACTIONS")
            .env_remove("GITHUB_TOKEN")
            .env_remove("PADDOCK_DEV_TOKEN")
            .env_remove("PADDOCK_DEV_DOWNLOAD");
        cmd.envs(env.iter().copied());
        let out = cmd.output().unwrap();
        (
            out.status.code().unwrap(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    fn built(&self) -> bool {
        self.f.cargo_home.path().join("target").try_exists().unwrap()
    }

    fn cached(&self) -> std::path::PathBuf {
        self.scratch.path().join("home/bin").join(&self.hash).join("paddock-dev-test-host")
    }

    /// No half-written download is left next to the cached tool.
    fn assert_clean(&self) {
        let dir = self.cached().parent().unwrap().to_path_buf();
        let names: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["paddock-dev-test-host"], "leftovers: {names:?}");
    }
}

#[test]
fn a_published_tool_is_downloaded_checked_cached_and_run_without_a_build() {
    let s = setup();
    let body = published_tool(&s.hash);
    let sha = sha256_of(&body, s.scratch.path());
    let server = Server::start(s.published(&body, &sha));
    let (code, out, err) = s.run(&server, &[("PADDOCK_DEV_DOWNLOAD", "1"), ("PADDOCK_DEV_TOKEN", "sekrit-token")]);
    assert_eq!((code, out.trim()), (0, "downloaded-binary"), "{err}");
    assert!(!s.built(), "a hit must not build: {err}");
    assert!(
        err.contains("downloaded paddock-dev") && err.contains(&s.hash) && err.contains("transport checks passed"),
        "phases are logged: {err}"
    );
    s.assert_clean();
    // The auth header came from the environment and reached the server, and nothing printed it.
    assert!(
        server
            .requests()
            .iter()
            .all(|r| r.to_lowercase().contains("authorization: token sekrit-token")),
        "{:?}",
        server.requests()
    );
    assert!(!err.contains("sekrit-token") && !out.contains("sekrit-token"));
    // The next run is a cache hit: no request at all.
    let before = server.requests().len();
    let (code, out, _) = s.run(&server, &[("PADDOCK_DEV_DOWNLOAD", "1")]);
    assert_eq!((code, out.trim()), (0, "downloaded-binary"));
    assert_eq!(server.requests().len(), before);
}

#[test]
fn a_tool_that_is_not_published_falls_back_to_a_build_with_a_notice() {
    let s = setup();
    let server = Server::start(vec![]);
    let (code, out, err) = s.run(&server, &[("PADDOCK_DEV_DOWNLOAD", "1")]);
    assert_eq!((code, out.trim()), (0, "built-by-shim"), "{err}");
    assert!(
        err.contains("::notice::") && err.contains("not published") && err.contains("404"),
        "{err}"
    );
    // A miss can be explained from the log: the compiler, the hashed variable names and the config digests (no values).
    assert!(err.contains("inputs: ") && err.contains("release: 1.90.0"), "{err}");
    assert!(err.contains("| env: ") && err.contains("| configs: "), "{err}");
    assert!(s.built());
    s.assert_clean();
}

#[test]
fn a_download_whose_checksum_differs_is_refused_and_built_instead() {
    let s = setup();
    let body = published_tool(&s.hash);
    let server = Server::start(s.published(&body, &"0".repeat(64)));
    let (code, out, err) = s.run(&server, &[("PADDOCK_DEV_DOWNLOAD", "1")]);
    assert_eq!((code, out.trim()), (0, "built-by-shim"), "{err}");
    assert!(err.contains("::warning::") && err.contains("checksum"), "{err}");
    // How long it is and what the server said of it: enough to see that something on the way changed it.
    let bytes = body.len();
    let said = format!("{bytes} bytes arrived; the server said: Content-Length: {bytes}. Next:");
    assert!(err.contains(&said), "{err}");
    s.assert_clean();
}

/// What a server says goes into the log as one line of plain text, and a checksum file that holds none is not quoted there.
#[test]
fn a_strange_header_and_a_checksum_file_without_a_checksum_do_not_reach_the_log_as_they_are() {
    let s = setup();
    let body = published_tool(&s.hash);
    let name = "paddock-dev-test-host";
    for sum in ["<!DOCTYPE html>\n", "::error::not-a-checksum\n", "abc\n", ""] {
        let server = Server::start(vec![
            (s.route(name), Reply::With("Via: 1.1 \u{1b}[31mproxy", body.clone())),
            (s.route(&format!("{name}.sha256")), Reply::Body(sum.into())),
        ]);
        let (code, out, err) = s.run(&server, &[("PADDOCK_DEV_DOWNLOAD", "1")]);
        assert_eq!((code, out.trim()), (0, "built-by-shim"), "{err}");
        assert!(err.contains("the published one says nothing readable: "), "{sum:?}: {err}");
        assert!(err.contains("the server said: Via: 1.1 [31mproxy, Content-Length: "), "{err}");
        assert!(
            !err.contains('\u{1b}') && !err.contains("DOCTYPE") && !err.contains("not-a-checksum"),
            "{err}"
        );
        std::fs::remove_dir_all(s.scratch.path().join("home/bin")).unwrap();
    }
}

#[test]
fn a_download_built_for_another_hash_is_refused_and_built_instead() {
    let s = setup();
    let body = published_tool(&"f".repeat(40));
    let sha = sha256_of(&body, s.scratch.path());
    let server = Server::start(s.published(&body, &sha));
    let (code, out, err) = s.run(&server, &[("PADDOCK_DEV_DOWNLOAD", "1")]);
    assert_eq!((code, out.trim()), (0, "built-by-shim"), "{err}");
    assert!(err.contains("::warning::") && err.contains("not for hash"), "{err}");
    s.assert_clean();
}

#[test]
fn a_server_that_never_answers_ends_at_the_timeout_and_the_tool_is_built() {
    let s = setup();
    let server = Server::start(vec![(s.route("paddock-dev-test-host.sha256"), Reply::Hang)]);
    let (code, out, err) = s.run(&server, &[("PADDOCK_DEV_DOWNLOAD", "1"), ("PADDOCK_DEV_DOWNLOAD_SILENCE", "1")]);
    assert_eq!((code, out.trim()), (0, "built-by-shim"), "{err}");
    assert!(err.contains("::warning::") && err.contains("could not download"), "{err}");
    s.assert_clean();
}

/// A slow line is no fault: a file whose first bytes take three seconds comes through, because nothing limits the whole of it. The silence that is
/// allowed is the ordinary one, so a machine that stands still for a while turns nothing red here.
#[test]
fn a_slow_download_is_not_given_up() {
    let s = setup();
    let body = published_tool(&s.hash);
    let sha = sha256_of(&body, s.scratch.path());
    let sum = format!("{sha}  paddock-dev-test-host\n").into_bytes();
    let server = Server::start(vec![
        (s.route("paddock-dev-test-host.sha256"), Reply::Slow(sum)),
        (s.route("paddock-dev-test-host"), Reply::Slow(body)),
    ]);
    let (code, out, err) = s.run(&server, &[("PADDOCK_DEV_DOWNLOAD", "1")]);
    assert_eq!((code, out.trim()), (0, "downloaded-binary"), "{err}");
}

#[test]
fn locally_nothing_is_downloaded_unless_asked_and_in_ci_it_is_by_default() {
    let s = setup();
    let body = published_tool(&s.hash);
    let sha = sha256_of(&body, s.scratch.path());
    let server = Server::start(s.published(&body, &sha));
    let (code, out, err) = s.run(&server, &[]);
    assert_eq!((code, out.trim()), (0, "built-by-shim"), "{err}");
    assert!(
        server.requests().is_empty(),
        "a developer's machine builds from source: {:?}",
        server.requests()
    );
    // In CI the job token is the read credential when no PADDOCK_DEV_TOKEN is set.
    let s = setup();
    let server = Server::start(s.published(&body, &sha));
    let (code, out, err) = s.run(&server, &[("GITHUB_ACTIONS", "true"), ("GITHUB_TOKEN", "job-token")]);
    assert_eq!((code, out.trim()), (0, "downloaded-binary"), "{err}");
    assert!(
        server
            .requests()
            .iter()
            .all(|r| r.to_lowercase().contains("authorization: token job-token"))
    );
    assert!(!err.contains("job-token"));
}

#[test]
fn a_release_style_fresh_build_never_downloads() {
    let s = setup();
    let body = published_tool(&s.hash);
    let sha = sha256_of(&body, s.scratch.path());
    let server = Server::start(s.published(&body, &sha));
    let (code, out, err) = s.run(&server, &[("PADDOCK_DEV_DOWNLOAD", "1"), ("PADDOCK_DEV_FRESH", "1")]);
    assert_eq!((code, out.trim()), (0, "built-by-shim"), "{err}");
    assert!(server.requests().is_empty());
}

#[test]
fn a_refused_read_says_whether_a_token_was_sent_and_the_tool_is_built() {
    let s = setup();
    let server = Server::start(vec![(s.route("paddock-dev-test-host.sha256"), Reply::Status("401 Unauthorized"))]);
    let (code, out, err) = s.run(&server, &[("PADDOCK_DEV_DOWNLOAD", "1")]);
    assert_eq!((code, out.trim()), (0, "built-by-shim"), "{err}");
    assert!(
        err.contains("::warning::") && err.contains("HTTP 401") && err.contains("no read token is set"),
        "{err}"
    );
    let s = setup();
    let server = Server::start(vec![(s.route("paddock-dev-test-host.sha256"), Reply::Status("401 Unauthorized"))]);
    let (code, _, err) = s.run(&server, &[("PADDOCK_DEV_DOWNLOAD", "1"), ("PADDOCK_DEV_TOKEN", "t0k")]);
    assert_eq!(code, 0, "{err}");
    assert!(
        err.contains("HTTP 401") && err.contains("a read token was sent") && !err.contains("t0k"),
        "{err}"
    );
}

#[test]
fn a_download_never_touches_the_source_only_cache() {
    let s = setup();
    let body = published_tool(&s.hash);
    let sha = sha256_of(&body, s.scratch.path());
    let server = Server::start(s.published(&body, &sha));
    let (code, out, err) = s.run(&server, &[("PADDOCK_DEV_DOWNLOAD", "1")]);
    assert_eq!((code, out.trim()), (0, "downloaded-binary"), "{err}");
    assert!(s.cached().try_exists().unwrap());
    assert!(
        !s.scratch.path().join("home/bin-source").try_exists().unwrap(),
        "release runs' cache is written by builds only"
    );
}

#[test]
fn a_run_that_never_downloads_builds_into_its_own_cache_whatever_bin_holds() {
    let s = setup();
    // An earlier run (or a developer) left a downloaded tool for this very hash in the shared cache.
    write_tool(&s.cached(), &StandIn::new(Path::new(""), "paddock-dev").stdout("downloaded-binary"));
    let server = Server::start(vec![]);
    let (code, out, err) = s.run(&server, &[("PADDOCK_DEV_DOWNLOAD", "0")]);
    assert_eq!((code, out.trim()), (0, "built-by-shim"), "{err}");
    let source = s.scratch.path().join("home/bin-source").join(&s.hash).join("paddock-dev-test-host");
    assert!(source.try_exists().unwrap(), "built into bin-source: {err}");
    assert!(server.requests().is_empty());
    // The shared cache is untouched, and the source cache serves the next release run without a build.
    let kept = TestCommand::new(s.cached()).output().unwrap();
    assert!(
        String::from_utf8_lossy(&kept.stdout).contains("downloaded-binary"),
        "the shared cache's tool is still the old one"
    );
    std::fs::remove_dir_all(s.f.cargo_home.path().join("target")).unwrap();
    let (code, out, _) = s.run(&server, &[("PADDOCK_DEV_DOWNLOAD", "0")]);
    assert_eq!((code, out.trim()), (0, "built-by-shim"));
    assert!(!s.built(), "the second release run found its own build");
}

#[test]
fn a_server_error_and_a_binary_that_404s_while_its_checksum_exists_both_fall_back_to_a_build() {
    let s = setup();
    let server = Server::start(vec![(
        s.route("paddock-dev-test-host.sha256"),
        Reply::Status("503 Service Unavailable"),
    )]);
    let (code, out, err) = s.run(&server, &[("PADDOCK_DEV_DOWNLOAD", "1")]);
    assert_eq!((code, out.trim()), (0, "built-by-shim"), "{err}");
    assert!(err.contains("::warning::") && err.contains("HTTP 503"), "{err}");
    s.assert_clean();

    let s = setup();
    let body = published_tool(&s.hash);
    let sha = sha256_of(&body, s.scratch.path());
    let only_sum: Vec<_> = s
        .published(&body, &sha)
        .into_iter()
        .filter(|(p, _)| p.ends_with(".sha256"))
        .collect();
    let server = Server::start(only_sum);
    let (code, out, err) = s.run(&server, &[("PADDOCK_DEV_DOWNLOAD", "1")]);
    assert_eq!((code, out.trim()), (0, "built-by-shim"), "{err}");
    assert!(
        err.contains("::notice::") && err.contains("HTTP 404 for paddock-dev-test-host)"),
        "{err}"
    );
    s.assert_clean();
}

#[test]
fn a_shell_trace_of_a_download_never_prints_the_token() {
    let s = setup();
    let server = Server::start(vec![(s.route("paddock-dev-test-host.sha256"), Reply::Status("401 Unauthorized"))]);
    let shims = s.f.cargo_home.path().join("shims");
    install_cargo(&shims, true, |c| building(c, shim_cargo()));
    let shims_dir = shims.to_path_buf();
    let out = TestCommand::new("sh")
        .arg("-x")
        .arg(s.f.root().join("dev"))
        .arg("hello")
        .current_dir(s.f.root())
        .path_first(&shims_dir)
        .env("PADDOCK_DEV_HOME", s.scratch.path().join("home"))
        .env("PADDOCK_DEV_TARGET_DIR", s.f.cargo_home.path().join("target"))
        .env("CARGO_HOME", s.f.cargo_home.path())
        .env("RUSTC", &s.rustc)
        .env(NO_KEPT_CACHE.0, NO_KEPT_CACHE.1)
        .env("PADDOCK_DEV_PACKAGES", server.base())
        .env("PADDOCK_DEV_DOWNLOAD", "1")
        .env("PADDOCK_DEV_TOKEN", "trace-secret-token-9876")
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert!(err.contains("HTTP 401") && err.contains("a read token was sent"), "{err}");
    assert!(!err.contains("trace-secret-token-9876"), "the token reached the trace");
}

// ---- one tool and no other: `PADDOCK_DEV_EXACT_HASH` ----

/// The hash of another tool than this checkout's, as main's is for a branch that changes the tool.
const MAINS: &str = "0123456789abcdef0123456789abcdef01234567";

/// Main's store with the tool under [`MAINS`]; the tool claims `embedded`, and its checksum is `sha` or the right one.
fn store_of_mains(s: &Setup, embedded: &str, sha: Option<String>) -> Server {
    let body = published_tool(embedded);
    let sha = sha.unwrap_or_else(|| sha256_of(&body, s.scratch.path()));
    let file = format!("/generic/paddock-dev/{MAINS}/paddock-dev-test-host");
    Server::start(vec![
        (file.clone(), Reply::Body(body)),
        (
            format!("{file}.sha256"),
            Reply::Body(format!("{sha}  paddock-dev-test-host\n").into_bytes()),
        ),
    ])
}

#[test]
fn the_named_tool_is_used_and_not_the_one_of_this_checkout_also_with_uncommitted_changes() {
    let s = setup();
    let server = store_of_mains(&s, MAINS, None);
    std::fs::write(s.f.root().join("tools/paddock-dev/src/main.rs"), "fn main() { changed }\n").unwrap();
    let env = [("PADDOCK_DEV_DOWNLOAD", "1"), ("PADDOCK_DEV_EXACT_HASH", MAINS)];
    let (code, out, err) = s.run(&server, &env);
    assert_eq!((code, out.trim()), (0, "downloaded-binary"), "{err}");
    assert!(!s.built(), "{err}");
    // From then on it is on the machine: the store isn't asked again.
    let before = server.requests().len();
    assert_eq!(s.run(&server, &env).0, 0);
    assert_eq!(server.requests().len(), before);
}

/// What a branch built and left in the shared cache says of itself that it has the hash. It is not main's: only the store gives that.
#[test]
fn a_tool_that_a_branch_left_in_the_cache_is_not_taken_for_mains() {
    let s = setup();
    let kept = |root: &str| s.scratch.path().join("home").join(root).join(MAINS).join("paddock-dev-test-host");
    let somebodys = |path: &Path| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let tool = StandIn::new(Path::new(""), "paddock-dev")
            .stdout("built-by-a-branch")
            .when_args(&["self"], Actions::new().stdout(&format!("embedded {MAINS}")));
        paddock_testkit::exe::write_program(path, tool.single_file_bytes().unwrap()).unwrap();
    };
    let env = [("PADDOCK_DEV_DOWNLOAD", "1"), ("PADDOCK_DEV_EXACT_HASH", MAINS)];
    somebodys(&kept("bin"));
    let (code, out, err) = s.run(&Server::start(vec![]), &env);
    assert_eq!((code, out.as_str()), (1, ""), "{err}");
    // In the folder of main's tools as well: without the checksum that came with a download, and with one of another file.
    let store = store_of_mains(&s, MAINS, None);
    somebodys(&kept("bin-main"));
    let (code, out, err) = s.run(&Server::start(vec![]), &env);
    assert_eq!((code, out.as_str()), (1, ""), "{err}");
    let (code, out, err) = s.run(&store, &env);
    assert_eq!((code, out.trim()), (0, "downloaded-binary"), "{err}");
    somebodys(&kept("bin-main"));
    let (code, out, err) = s.run(&store, &env);
    assert_eq!((code, out.trim()), (0, "downloaded-binary"), "{err}");
    assert!(err.contains("is not the file that main's store gave"), "{err}");
    assert!(!s.built());
}

/// A tool of main's whose checksum nobody can tell: the kept one is empty, and there is no program that reads one, or it cannot read the
/// tool. Two unknowns are not equal: the run ends.
#[test]
fn a_checksum_that_is_not_known_is_no_match() {
    let s = setup();
    let env = [("PADDOCK_DEV_DOWNLOAD", "1"), ("PADDOCK_DEV_EXACT_HASH", MAINS)];
    let (code, _, err) = s.run(&store_of_mains(&s, MAINS, None), &env);
    assert_eq!(code, 0, "{err}");
    let empty = Server::start(vec![]);
    let (code, out, err) = s.run(&empty, &env);
    assert_eq!((code, out.trim()), (0, "downloaded-binary"), "it is main's: {err}");
    let shims = s.f.cargo_home.path().join("shims");
    for program in ["sha256sum", "shasum"] {
        let no_sum = StandIn::new(&shims, program).answers(Actions::new().stderr("cannot read it").exit(1));
        no_sum.install().unwrap();
    }
    let kept = s
        .scratch
        .path()
        .join("home/bin-main")
        .join(MAINS)
        .join(".paddock-dev-test-host.sum");
    for sum in [std::fs::read_to_string(&kept).unwrap(), String::new()] {
        std::fs::write(&kept, &sum).unwrap();
        let (code, out, err) = s.run(&empty, &env);
        assert_eq!((code, out.as_str()), (1, ""), "kept `{sum}`: {err}");
    }
    // Nor is a download whose checksum cannot be read taken.
    let (code, out, err) = s.run(&store_of_mains(&s, MAINS, None), &env);
    assert_eq!((code, out.as_str()), (1, ""), "{err}");
    assert!(err.contains("has checksum unknown"), "{err}");
}

/// Every way the named tool can be missing or wrong ends the run: no build, no tool of the CI tier, no cached tool of another hash.
#[test]
fn a_named_tool_that_cannot_be_had_ends_the_run_and_nothing_is_built() {
    let s = setup();
    let ci = store_of_mains(&s, MAINS, None);
    let cases = [
        (Server::start(vec![]), "not published"),
        (store_of_mains(&s, MAINS, Some("0".repeat(64))), "checksum"),
        (store_of_mains(&s, &s.hash, None), "is not for hash"),
    ];
    for (server, want) in cases {
        let (code, out, err) = s.run(
            &server,
            &[
                ("PADDOCK_DEV_DOWNLOAD", "1"),
                ("PADDOCK_DEV_EXACT_HASH", MAINS),
                ("PADDOCK_DEV_CI_PACKAGES", &ci.base()),
            ],
        );
        assert_eq!((code, out.as_str()), (1, ""), "{want}: {err}");
        assert!(err.contains(want) && err.contains("this run ends"), "{want}: {err}");
        assert!(
            err.contains("PADDOCK_DEV_EXACT_HASH allows no other tool") && err.contains("in a few minutes"),
            "{err}"
        );
        assert!(!s.built(), "{want}: {err}");
        let asked = want == "is not for hash";
        assert_eq!(
            err.contains("a word of the downloaded tool"),
            asked,
            "what the tool itself says is shown: {err}"
        );
    }
    assert_eq!(ci.requests(), Vec::<String>::new());
}

/// A release builds its own tool, whatever else is said; and a value that is no hash is no answer.
#[test]
fn a_named_tool_is_refused_in_a_run_that_builds_from_source_and_when_it_is_no_hash() {
    let s = setup();
    let server = store_of_mains(&s, MAINS, None);
    for (hash, more) in [
        (MAINS, ("PADDOCK_DEV_DOWNLOAD", "0")),
        (MAINS, ("GITHUB_REF", "refs/tags/v1.0.0")),
        (MAINS, ("PADDOCK_TAG_REHEARSAL", "1")),
        (MAINS, ("PADDOCK_DEV_FRESH", "1")),
        ("main", ("PADDOCK_DEV_DOWNLOAD", "1")),
        (&MAINS[1..], ("PADDOCK_DEV_DOWNLOAD", "1")),
        ("../3456789abcdef0123456789abcdef01234567x", ("PADDOCK_DEV_DOWNLOAD", "1")),
    ] {
        let (code, out, err) = s.run(&server, &[("PADDOCK_DEV_EXACT_HASH", hash), more]);
        assert_eq!((code, out.as_str()), (2, ""), "{hash} {more:?}: {err}");
        assert!(
            err.contains("::error::./dev: PADDOCK_DEV_EXACT_HASH") && err.contains("Next step:"),
            "{err}"
        );
        assert!(!s.built(), "{err}");
    }
    assert_eq!(server.requests(), Vec::<String>::new());
}

// ---- the CI tier (ADR 0126, decisions 3, 4 and 6): `PADDOCK_DEV_CI_PACKAGES`, tried after the main store ----

impl Setup {
    /// A server that serves the tool for this setup's hash, as published by a train's prebuild job (a checksum that matches).
    fn ci_server(&self) -> Server {
        let body = published_tool(&self.hash);
        let sha = sha256_of(&body, self.scratch.path());
        Server::start(self.published(&body, &sha))
    }
}

#[test]
fn a_tool_the_main_store_lacks_is_downloaded_from_the_ci_tier_verified_and_logged_as_such() {
    let s = setup();
    let main = Server::start(vec![]);
    let ci = s.ci_server();
    let (code, out, err) = s.run(
        &main,
        &[
            ("PADDOCK_DEV_DOWNLOAD", "1"),
            ("PADDOCK_DEV_TOKEN", "read-tok"),
            ("PADDOCK_DEV_CI_PACKAGES", &ci.base()),
        ],
    );
    assert_eq!((code, out.trim()), (0, "downloaded-binary"), "{err}");
    assert!(!s.built(), "a CI-tier hit must not build: {err}");
    assert!(
        err.contains("downloaded paddock-dev") && err.contains("from the ci tier") && err.contains("transport checks passed"),
        "the log names the tier: {err}"
    );
    assert!(
        err.contains("not published") && err.contains("main store"),
        "the main store's miss is said, naming the tier: {err}"
    );
    s.assert_clean();
    // Both tiers got the read token, nothing printed it, and the file landed in the shared cache, never in the source-only one.
    assert!(
        ci.requests()
            .iter()
            .all(|r| r.to_lowercase().contains("authorization: token read-tok")),
        "{:?}",
        ci.requests()
    );
    assert!(!err.contains("read-tok"));
    assert!(s.cached().try_exists().unwrap());
    assert!(
        !s.scratch.path().join("home/bin-source").try_exists().unwrap(),
        "a CI-tier download never reaches bin-source"
    );
}

#[test]
fn a_tool_the_main_store_holds_never_asks_the_ci_tier() {
    let s = setup();
    let body = published_tool(&s.hash);
    let sha = sha256_of(&body, s.scratch.path());
    let main = Server::start(s.published(&body, &sha));
    let ci = s.ci_server();
    let (code, out, err) = s.run(&main, &[("PADDOCK_DEV_DOWNLOAD", "1"), ("PADDOCK_DEV_CI_PACKAGES", &ci.base())]);
    assert_eq!((code, out.trim()), (0, "downloaded-binary"), "{err}");
    assert!(err.contains("from the main store"), "{err}");
    assert!(
        ci.requests().is_empty(),
        "one tier answered: the other is not asked ({:?})",
        ci.requests()
    );
}

#[test]
fn a_ci_tier_file_with_a_wrong_checksum_or_another_hash_is_refused_and_the_tool_is_built() {
    // The checksum differs.
    let s = setup();
    let body = published_tool(&s.hash);
    let ci = Server::start(s.published(&body, &"0".repeat(64)));
    let (code, out, err) = s.run(
        &Server::start(vec![]),
        &[("PADDOCK_DEV_DOWNLOAD", "1"), ("PADDOCK_DEV_CI_PACKAGES", &ci.base())],
    );
    assert_eq!((code, out.trim()), (0, "built-by-shim"), "{err}");
    assert!(
        err.contains("::warning::") && err.contains("ci tier") && err.contains("checksum") && err.contains(&"0".repeat(64)),
        "{err}"
    );
    s.assert_clean();
    // It reports another hash.
    let s = setup();
    let body = published_tool(&"f".repeat(40));
    let sha = sha256_of(&body, s.scratch.path());
    let ci = Server::start(s.published(&body, &sha));
    let (code, out, err) = s.run(
        &Server::start(vec![]),
        &[("PADDOCK_DEV_DOWNLOAD", "1"), ("PADDOCK_DEV_CI_PACKAGES", &ci.base())],
    );
    assert_eq!((code, out.trim()), (0, "built-by-shim"), "{err}");
    assert!(
        err.contains("::warning::") && err.contains("ci tier") && err.contains("not for hash"),
        "{err}"
    );
    s.assert_clean();
}

#[test]
fn a_ci_tier_that_lacks_the_tool_too_ends_in_a_build_that_says_both_tiers_missed() {
    let s = setup();
    let ci = Server::start(vec![]);
    let (code, out, err) = s.run(
        &Server::start(vec![]),
        &[("PADDOCK_DEV_DOWNLOAD", "1"), ("PADDOCK_DEV_CI_PACKAGES", &ci.base())],
    );
    assert_eq!((code, out.trim()), (0, "built-by-shim"), "{err}");
    assert!(
        err.contains("main store") && err.contains("ci tier") && err.contains("HTTP 404"),
        "{err}"
    );
    assert!(err.contains("inputs: "), "the miss is explained once, from the log: {err}");
    assert_eq!(err.matches("inputs: ").count(), 1, "{err}");
    assert!(s.built());
}

#[test]
fn a_run_that_never_downloads_or_has_no_ci_tier_configured_never_asks_it() {
    // PADDOCK_DEV_DOWNLOAD=0 (a release run): neither tier is asked.
    let s = setup();
    let main = Server::start(vec![]);
    let ci = s.ci_server();
    let (code, out, err) = s.run(&main, &[("PADDOCK_DEV_DOWNLOAD", "0"), ("PADDOCK_DEV_CI_PACKAGES", &ci.base())]);
    assert_eq!((code, out.trim()), (0, "built-by-shim"), "{err}");
    assert!(
        main.requests().is_empty() && ci.requests().is_empty(),
        "{:?} {:?}",
        main.requests(),
        ci.requests()
    );
    // A fresh build (a tag's) neither.
    let s = setup();
    let ci = s.ci_server();
    let (code, _, err) = s.run(
        &Server::start(vec![]),
        &[
            ("PADDOCK_DEV_DOWNLOAD", "1"),
            ("PADDOCK_DEV_FRESH", "1"),
            ("PADDOCK_DEV_CI_PACKAGES", &ci.base()),
        ],
    );
    assert_eq!(code, 0, "{err}");
    assert!(ci.requests().is_empty());
    // Downloads on, but the variable unset or empty (a push to main, dev-tool.yml): the CI tier does not exist for this run.
    for value in [None, Some("")] {
        let s = setup();
        let ci = s.ci_server();
        let mut env = vec![("PADDOCK_DEV_DOWNLOAD", "1")];
        if let Some(v) = value {
            env.push(("PADDOCK_DEV_CI_PACKAGES", v));
        }
        let (code, out, err) = s.run(&Server::start(vec![]), &env);
        assert_eq!((code, out.trim()), (0, "built-by-shim"), "{err}");
        assert!(ci.requests().is_empty(), "{value:?}");
        assert!(!err.contains("ci tier"), "a run with no CI tier does not mention it: {err}");
    }
}

#[test]
fn a_ci_tier_that_never_answers_ends_at_the_timeout_and_the_tool_is_built() {
    let s = setup();
    let ci = Server::start(vec![(s.route("paddock-dev-test-host.sha256"), Reply::Hang)]);
    let (code, out, err) = s.run(
        &Server::start(vec![]),
        &[
            ("PADDOCK_DEV_DOWNLOAD", "1"),
            ("PADDOCK_DEV_DOWNLOAD_SILENCE", "1"),
            ("PADDOCK_DEV_CI_PACKAGES", &ci.base()),
        ],
    );
    assert_eq!((code, out.trim()), (0, "built-by-shim"), "{err}");
    assert!(
        err.contains("::warning::") && err.contains("could not download") && err.contains("ci tier"),
        "{err}"
    );
    s.assert_clean();
}

#[test]
fn a_shell_trace_of_a_ci_tier_read_never_prints_the_token() {
    let s = setup();
    let ci = Server::start(vec![(s.route("paddock-dev-test-host.sha256"), Reply::Status("401 Unauthorized"))]);
    let shims = s.f.cargo_home.path().join("shims");
    install_cargo(&shims, true, |c| building(c, shim_cargo()));
    let shims_dir = shims.to_path_buf();
    let main = Server::start(vec![]);
    let out = TestCommand::new("sh")
        .arg("-x")
        .arg(s.f.root().join("dev"))
        .arg("hello")
        .current_dir(s.f.root())
        .path_first(&shims_dir)
        .env("PADDOCK_DEV_HOME", s.scratch.path().join("home"))
        .env("PADDOCK_DEV_TARGET_DIR", s.f.cargo_home.path().join("target"))
        .env("CARGO_HOME", s.f.cargo_home.path())
        .env("RUSTC", &s.rustc)
        .env(NO_KEPT_CACHE.0, NO_KEPT_CACHE.1)
        .env("PADDOCK_DEV_PACKAGES", main.base())
        .env("PADDOCK_DEV_CI_PACKAGES", ci.base())
        .env("PADDOCK_DEV_DOWNLOAD", "1")
        .env("PADDOCK_DEV_TOKEN", "ci-trace-secret-5432")
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert!(err.contains("HTTP 401") && err.contains("ci tier"), "{err}");
    assert!(!err.contains("ci-trace-secret-5432"), "the token reached the trace");
}

/// Git for Windows' `sha256sum` writes a backslash before the digest when the file name holds one (a Windows temp path): run 9497, the
/// CI tier's file was refused because its own checksum "did not match" `\204d...` against `204d...`. The launcher reads the digest only.
#[test]
fn a_checksum_tool_that_prefixes_a_backslash_does_not_make_a_good_download_fail() {
    let s = setup();
    let body = published_tool(&s.hash);
    let sha = sha256_of(&body, s.scratch.path());
    let shims = s.f.cargo_home.path().join("shims");
    std::fs::create_dir_all(&shims).unwrap();
    let shim = shims.join("sha256sum");
    paddock_testkit::exe::write_program(
        &shim,
        "#!/bin/sh\nprintf '\\\\%s  %s\\n' \"$(shasum -a 256 \"$1\" | cut -d' ' -f1)\" \"$1\"\n",
    )
    .unwrap();
    let server = Server::start(s.published(&body, &sha));
    let (code, out, err) = s.run(&server, &[("PADDOCK_DEV_DOWNLOAD", "1")]);
    assert_eq!((code, out.trim()), (0, "downloaded-binary"), "{err}");
    assert!(!s.built(), "{err}");
}

// `PADDOCK_DEV_DOWNLOAD` has three meanings that ADR 0022 amendment "local" names: no network, no read token and the release-trust
// folder. `local` is the landing bundle job's value: it reads the shared `bin` cache by content hash and builds on a miss, and it
// never sends a request or a token, whatever the job's environment holds. `0` and every value the wrapper does not know stay the
// strict side: `bin-source`, no request.
const CI_WITH_JOB_TOKEN: [(&str, &str); 2] = [("GITHUB_ACTIONS", "true"), ("GITHUB_TOKEN", "job-token-must-not-be-sent")];

fn run_with(s: &Setup, server: &Server, value: &str) -> (i32, String, String) {
    let mut env = CI_WITH_JOB_TOKEN.to_vec();
    env.push(("PADDOCK_DEV_DOWNLOAD", value));
    s.run(server, &env)
}

#[test]
fn local_reads_the_shared_cache_and_asks_no_server_even_with_a_job_token() {
    let s = setup();
    let body = published_tool(&s.hash);
    let sha = sha256_of(&body, s.scratch.path());
    // The store holds the tool and the cache holds another copy: only the cache may be used.
    let server = Server::start(s.published(&body, &sha));
    write_tool(&s.cached(), &downloaded_tool(&s.hash));
    let (code, out, err) = run_with(&s, &server, "local");
    assert_eq!((code, out.trim()), (0, "downloaded-binary"), "{err}");
    assert!(!s.built(), "a cache hit must not build: {err}");
    assert!(server.requests().is_empty(), "no request, no token: {:?}", server.requests());
    assert!(!err.contains("job-token-must-not-be-sent"));
    assert!(
        !s.scratch.path().join("home/bin-source").try_exists().unwrap(),
        "local does not use the release folder"
    );
}

#[test]
fn local_on_a_miss_builds_into_the_shared_cache_and_asks_no_server() {
    let s = setup();
    let body = published_tool(&s.hash);
    let sha = sha256_of(&body, s.scratch.path());
    let server = Server::start(s.published(&body, &sha));
    let (code, out, err) = run_with(&s, &server, "local");
    assert_eq!((code, out.trim()), (0, "built-by-shim"), "{err}");
    assert!(server.requests().is_empty(), "no request, no token: {:?}", server.requests());
    assert!(
        s.cached().try_exists().unwrap(),
        "built into bin, where the other jobs of the host look: {err}"
    );
    assert!(!s.scratch.path().join("home/bin-source").try_exists().unwrap());
}

#[test]
fn zero_and_every_unknown_value_stay_on_the_strict_side() {
    for value in ["0", "banana", "false", "LOCAL", "no"] {
        let s = setup();
        let body = published_tool(&s.hash);
        let sha = sha256_of(&body, s.scratch.path());
        let server = Server::start(s.published(&body, &sha));
        write_tool(&s.cached(), &downloaded_tool(&s.hash));
        let (code, out, err) = run_with(&s, &server, value);
        assert_eq!(
            (code, out.trim()),
            (0, "built-by-shim"),
            "{value}: a downloaded copy in bin is never used: {err}"
        );
        assert!(
            server.requests().is_empty(),
            "{value}: strict means no request: {:?}",
            server.requests()
        );
        let source = s.scratch.path().join("home/bin-source").join(&s.hash).join("paddock-dev-test-host");
        assert!(source.try_exists().unwrap(), "{value}: built into bin-source: {err}");
    }
}

impl Setup {
    /// Where the tool of this commit lies in the folder `root` of the cache.
    fn kept(&self, root: &str) -> std::path::PathBuf {
        let home = self.scratch.path().join("home");
        home.join(root).join(&self.hash).join("paddock-dev-test-host")
    }
}

/// The two ways to be a release.
const RELEASES: [(&str, &str); 2] = [("GITHUB_REF", "refs/tags/v1.2.3"), ("PADDOCK_TAG_REHEARSAL", "1")];

/// A release with `local` or 0 asks no store and builds its own tool in `bin-source`.
#[test]
fn a_release_that_may_not_download_builds_its_own_tool() {
    for release in RELEASES {
        for value in ["local", "0"] {
            let s = setup();
            let server = s.ci_server();
            write_tool(&s.cached(), &downloaded_tool(&s.hash));
            let env = [&CI_WITH_JOB_TOKEN[..], &[release, ("PADDOCK_DEV_DOWNLOAD", value)]].concat();
            let (code, out, err) = s.run(&server, &env);
            assert_eq!((code, out.trim()), (0, "built-by-shim"), "{release:?} {value}: {err}");
            assert_eq!(server.requests(), Vec::<String>::new(), "{release:?} {value}");
            assert!(s.kept("bin-source").try_exists().unwrap(), "{release:?} {value}: {err}");
        }
    }
}

/// A release takes the tool of its own commit from main's store (roadmap 2066), into a folder that no other job fills.
#[test]
fn a_release_takes_the_tool_of_its_commit_from_mains_store() {
    for release in RELEASES {
        let s = setup();
        let main = s.ci_server();
        // What other jobs left on this computer under this very hash.
        for folder in ["bin", "bin-main", "bin-source"] {
            write_tool(&s.kept(folder), &StandIn::new(Path::new(""), "paddock-dev").stdout("another job's"));
        }
        let (code, out, err) = s.run(&main, &[&CI_WITH_JOB_TOKEN[..], &[release]].concat());
        assert_eq!((code, out.trim()), (0, "downloaded-binary"), "{release:?}: {err}");
        assert!(!s.built() && err.contains("from the main store"), "{release:?}: {err}");
        assert!(s.kept("bin-release").try_exists().unwrap(), "{release:?}: {err}");
    }
}

/// When main's store has none, a release builds its own, and the store that landing runs write is never asked (roadmap 2066).
#[test]
fn a_release_never_takes_the_tool_of_a_landing_run_and_builds_when_mains_store_has_none() {
    for release in RELEASES {
        let s = setup();
        let (main, ci) = (Server::start(vec![]), s.ci_server());
        write_tool(&s.cached(), &downloaded_tool(&s.hash));
        let tier = ci.base();
        let env = [&CI_WITH_JOB_TOKEN[..], &[release, ("PADDOCK_DEV_CI_PACKAGES", tier.as_str())]].concat();
        let (code, out, err) = s.run(&main, &env);
        assert_eq!((code, out.trim()), (0, "built-by-shim"), "{release:?}: {err}");
        assert!(!main.requests().is_empty(), "{release:?}: main's store was asked first: {err}");
        assert_eq!(ci.requests(), Vec::<String>::new(), "{release:?}: the store of the landing runs");
        assert!(
            err.contains("not published") && err.contains("(not downloaded)"),
            "{release:?}: it says so: {err}"
        );
        assert!(s.kept("bin-release").try_exists().unwrap(), "{release:?}: {err}");
    }
}

/// The checks of a download hold in a release too: a file that isn't what its checksum says is never run.
#[test]
fn a_release_builds_when_the_file_from_mains_store_does_not_match_its_checksum() {
    let s = setup();
    let main = Server::start(s.published(&published_tool(&s.hash), &"0".repeat(64)));
    let (code, out, err) = s.run(&main, &[&CI_WITH_JOB_TOKEN[..], &[RELEASES[0]]].concat());
    assert_eq!((code, out.trim()), (0, "built-by-shim"), "{err}");
    assert!(err.contains("::warning::"), "{err}");
}
