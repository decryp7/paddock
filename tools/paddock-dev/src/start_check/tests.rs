//! Tests of the start check. A fake world answers; nothing here reaches a network, a store or the machine's own state (ER-14).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use crate::prerequisites::registry::Registry;
use std::cell::RefCell;

/// A register of invented start entries, one of each kind.
const REG: &str = r#"
version = 1

[[prerequisite]]
id = "net"
what = "a network of its own"
scope = "start"
when = "on-demand"
cost = "fast"
check = "own-network"
on_failure = "stop"
setup = "give the job container a network of its own"
lock = "none"
owner = "test"

[[prerequisite]]
id = "cache"
what = "the actions cache answers"
scope = "start"
when = "on-demand"
cost = "fast"
check = "actions-cache"
on_failure = "stop"
setup = "restart the cache service"
lock = "none"
owner = "test"

[[prerequisite]]
id = "store"
what = "the store answers"
scope = "start"
when = "on-demand"
cost = "fast"
check = "store-answers"
on_failure = "warn"
setup = "start the store"
lock = "none"
owner = "test"

[[prerequisite]]
id = "store-write"
what = "the store takes a write"
scope = "start"
when = "on-demand"
cost = "fast"
check = "store-round-trip"
on_failure = "warn"
setup = "free space on the store"
lock = "none"
owner = "test"

[[prerequisite]]
id = "ci"
what = "the CI server answers"
scope = "start"
when = "on-demand"
cost = "fast"
check = "server-answers"
on_failure = "stop"
setup = "check the CI server"
lock = "none"
owner = "test"

[[prerequisite]]
id = "upload"
what = "the results service answers"
scope = "start"
when = "on-demand"
cost = "fast"
check = "round-trip"
on_failure = "stop"
setup = "check the results service"
lock = "none"
owner = "test"

[[prerequisite]]
id = "tool"
what = "a program at its version"
scope = "start"
when = "on-demand"
cost = "fast"
check = ["tool", "--version"]
on_failure = "stop"
expect = "tool 1.2"
setup = "install tool 1.2"
lock = "none"
owner = "test"

[[prerequisite]]
id = "tree"
what = "a worktree entry"
scope = "worktree"
when = "eager"
cost = "fast"
provides = ["x"]
check = "files"
setup = "./dev make x"
lock = "none"
owner = "test"
"#;

/// Every line the command prints for `lines`, in order, the one verdict at the first failure that stops the job.
fn render(reg: &Registry, lines: &[Line]) -> Vec<String> {
    let mut given = false;
    let mut out = Vec::new();
    for l in lines {
        out.extend(render_line(reg, l, given));
        given |= l.stops();
    }
    out
}

fn reg() -> Registry {
    Registry::parse(REG).unwrap_or_else(|e| panic!("{e:?}"))
}

fn ids(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// A fake machine: what each kind finds, and which kinds were asked.
struct Fake {
    net: Seen,
    cache: Seen,
    store: Seen,
    write: Seen,
    ci: Seen,
    upload: Seen,
    tool: Seen,
    asked: RefCell<Vec<&'static str>>,
}

impl Fake {
    fn healthy() -> Fake {
        Fake {
            net: Seen::Ok,
            cache: Seen::Ok,
            store: Seen::Ok,
            write: Seen::Ok,
            ci: Seen::Ok,
            upload: Seen::Ok,
            tool: Seen::Ok,
            asked: RefCell::new(Vec::new()),
        }
    }
}

impl World for Fake {
    fn server_answers(&self) -> Seen {
        self.asked.borrow_mut().push("server-answers");
        self.ci.clone()
    }
    fn round_trip(&self) -> Seen {
        self.asked.borrow_mut().push("round-trip");
        self.upload.clone()
    }
    fn store_answers(&self) -> Seen {
        self.asked.borrow_mut().push("store-answers");
        self.store.clone()
    }
    fn store_round_trip(&self) -> Seen {
        self.asked.borrow_mut().push("store-round-trip");
        self.write.clone()
    }
    fn actions_cache(&self) -> Seen {
        self.asked.borrow_mut().push("actions-cache");
        self.cache.clone()
    }
    fn own_network(&self) -> Seen {
        self.asked.borrow_mut().push("own-network");
        self.net.clone()
    }
    fn program(&self, argv: &[String], expect: &str) -> Seen {
        assert_eq!((argv, expect), (&ids(&["tool", "--version"])[..], "tool 1.2"));
        self.asked.borrow_mut().push("program");
        self.tool.clone()
    }
}

#[test]
fn the_real_register_declares_start_checks_with_no_address_in_them() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let real = crate::prerequisites::registry::load(&root).unwrap().unwrap();
    let starts: Vec<&str> = real
        .entries
        .iter()
        .filter(|e| e.scope == Scope::Start)
        .map(|e| e.id.as_str())
        .collect();
    for want in [
        "ci-server",
        "results-upload",
        "actions-cache",
        "own-network",
        "compile-cache-server",
        "compile-cache-roundtrip",
    ] {
        assert!(starts.contains(&want), "{want} is declared: {starts:?}");
    }
}

#[test]
fn a_register_entry_that_names_an_address_is_refused() {
    for bad in ["restart http://some.host:9000/x", "start it on 10.1.2.3 first"] {
        let text = REG.replace("start the store", bad);
        let err = Registry::parse(&text).unwrap_err().join("\n");
        assert!(err.contains("names an address") && err.contains("`store`"), "{bad}: {err}");
    }
}

#[test]
fn a_start_entry_is_checked_by_a_kind_never_made_and_has_no_files_or_requirements() {
    let bad = REG.replace("check = \"own-network\"", "check = \"files\"");
    assert!(
        Registry::parse(&bad)
            .unwrap_err()
            .join("\n")
            .contains("a start entry is checked by one of the start kinds")
    );
    let bad = REG.replacen("check = \"actions-cache\"", "check = \"actions-cache\"\nprovides = [\"a/b\"]", 1);
    assert!(
        Registry::parse(&bad)
            .unwrap_err()
            .join("\n")
            .contains("provides, keys and requires nothing")
    );
    let bad = REG.replace(
        "check = \"files\"\nsetup = \"./dev make x\"",
        "check = \"own-network\"\nsetup = \"./dev make x\"",
    );
    assert!(
        Registry::parse(&bad)
            .unwrap_err()
            .join("\n")
            .contains("a worktree entry is checked by")
    );
}

#[test]
fn each_need_is_asked_once_in_register_order_and_nothing_else_is_asked() {
    let w = Fake::healthy();
    let lines = run(&reg(), &ids(&["store", "net"]), &w).unwrap();
    assert_eq!(lines.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(), ["net", "store"]);
    assert_eq!(*w.asked.borrow(), ["own-network", "store-answers"]);
    let text = render(&reg(), &lines);
    assert_eq!(text.len(), 2, "one line per need and no verdict: {text:?}");
    assert!(
        text[0].starts_with("start-check: net ok (") && text[1].starts_with("start-check: store ok ("),
        "{text:?}"
    );
    assert_eq!(exit_of(&lines), paddock_cli::Exit::Ok);
}

#[test]
fn an_unknown_need_or_a_worktree_entry_is_an_error_naming_the_known_ones() {
    for bad in ["nope", "tree"] {
        let err = run(&reg(), &ids(&["net", bad]), &Fake::healthy()).unwrap_err();
        assert!(
            err.contains(&format!("`{bad}` is not a start check"))
                && err.contains("known: net, cache, store, store-write, ci, upload, tool"),
            "{err}"
        );
    }
}

#[test]
fn a_failed_need_ends_with_one_typed_verdict_that_names_the_cause_and_the_next_step() {
    let mut w = Fake::healthy();
    w.cache = Seen::Failed("the Actions cache service did not answer (timed out)".into());
    w.ci = Seen::Failed("the CI server did not answer from this job: timed out".into());
    let lines = run(&reg(), &ids(&["net", "cache", "ci"]), &w).unwrap();
    let text = render(&reg(), &lines);
    let verdicts: Vec<&String> = text.iter().filter(|l| l.contains(VERDICT)).collect();
    assert_eq!(verdicts.len(), 1, "one verdict: {text:?}");
    assert_eq!(
        verdicts[0],
        "::error::infra: start check failed: cache: the Actions cache service did not answer (timed out). Next step: restart the cache service"
    );
    assert_eq!(exit_of(&lines), paddock_cli::Exit::Failure);
}

#[test]
fn a_failure_that_only_warns_is_counted_and_the_job_goes_on() {
    let mut w = Fake::healthy();
    w.store = Seen::Failed("the store did not answer (connection refused)".into());
    let lines = run(&reg(), &ids(&["store", "net"]), &w).unwrap();
    let text = render(&reg(), &lines);
    assert!(text.iter().all(|l| !l.contains(VERDICT)), "no verdict for a soft need: {text:?}");
    assert!(
        text[1].starts_with("::warning::start-check: store FAILED (") && text[1].contains("counted, the job goes on"),
        "{text:?}"
    );
    assert_eq!(exit_of(&lines), paddock_cli::Exit::Ok);
}

#[test]
fn a_start_entry_must_declare_what_a_failure_does() {
    let bad = REG.replacen("on_failure = \"stop\"\n", "", 1);
    assert!(Registry::parse(&bad).unwrap_err().join("\n").contains("declares `on_failure`"));
    let bad = REG.replacen("on_failure = \"stop\"", "on_failure = \"maybe\"", 1);
    assert!(Registry::parse(&bad).unwrap_err().join("\n").contains("\"maybe\""));
}

#[test]
fn a_need_that_cannot_be_told_is_not_measured_and_never_a_pass_or_a_failure() {
    let mut w = Fake::healthy();
    w.write = Seen::NotMeasured("this step holds no key".into());
    let lines = run(&reg(), &ids(&["store-write"]), &w).unwrap();
    let text = render(&reg(), &lines);
    assert_eq!(text, ["::warning::start-check: store-write NOT MEASURED: this step holds no key"]);
    assert_eq!(exit_of(&lines), paddock_cli::Exit::NotMeasured);
    // Not applicable is said so and is neither a pass nor a failure.
    let mut w = Fake::healthy();
    w.net = Seen::NotApplicable("a host runner".into());
    let lines = run(&reg(), &ids(&["net"]), &w).unwrap();
    assert_eq!(render(&reg(), &lines), ["start-check: net not applicable: a host runner"]);
    assert_eq!(exit_of(&lines), paddock_cli::Exit::Ok);
    let mut w = Fake::healthy();
    // A failure outranks a need that was not measured.
    w.tool = Seen::Failed("`tool --version` said \"tool 1.1\", not \"tool 1.2\"".into());
    let lines = run(&reg(), &ids(&["store-write", "tool"]), &w).unwrap();
    assert_eq!(exit_of(&lines), paddock_cli::Exit::Failure);
}

#[test]
fn worktree_ready_never_runs_a_start_entry() {
    use crate::prerequisites::run::{Verdict, ready};
    struct Nothing;
    impl crate::prerequisites::run::Host for Nothing {
        fn exists(&self, _: &str) -> bool {
            panic!("a start entry looks at no worktree file")
        }
        fn key_of(&self, _: &[String]) -> Result<String, String> {
            panic!("no key")
        }
        fn stamp(&self, _: &str) -> Option<String> {
            None
        }
        fn write_stamp(&self, _: &str, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn run_setup(&self, _: &str) -> Result<(), String> {
            panic!("a start entry has no setup to run")
        }
        fn probe(&self, _: &[String]) -> Result<String, String> {
            panic!("no probe")
        }
    }
    let lines = ready(&reg(), &ids(&["net"]), &Nothing, &|_| {}).unwrap();
    assert!(
        matches!(&lines[0].verdict, Verdict::NotMeasured(w) if w.contains("./dev start-check")),
        "{:?}",
        lines[0].verdict
    );
}

// ---- the real machine's looks, against stand-ins on 127.0.0.1 and invented environments ----

mod real {
    use super::super::world::{
        Real, actions_cache_seen, ci_server_seen, own_network_seen, results_service_seen, store_answers, store_round_trip,
    };
    use super::*;
    use crate::health::{Reach, Reacher};
    use std::collections::HashMap;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    /// What the stand-in store does: keeps one object and answers the way an S3 store does, or misbehaves as told.
    #[derive(Clone, Copy, PartialEq)]
    enum Store {
        Healthy,
        RefusesWrites,
        LosesTheObject,
    }

    /// A stand-in S3 store on a free port: the health path, PUT, GET and DELETE of one object. Returns its `host:port` and what it saw
    /// (`METHOD path`, in order). Ends with the test process (a thread per connection, no state outside this function).
    fn stand_in(kind: Store) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        std::thread::spawn(move || {
            let mut object: Vec<u8> = Vec::new();
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { continue };
                let mut buf = Vec::new();
                let mut chunk = [0u8; 8192];
                let head_end = loop {
                    let n = s.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        break None;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break Some(p + 4);
                    }
                };
                let Some(head_end) = head_end else { continue };
                let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                let first = head.lines().next().unwrap_or_default().to_string();
                let want: usize = head
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|v| v.trim().parse().unwrap_or(0))
                    })
                    .unwrap_or(0);
                while buf.len() < head_end + want {
                    let n = s.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                let (method, path) = {
                    let mut w = first.split_whitespace();
                    (w.next().unwrap_or_default().to_string(), w.next().unwrap_or_default().to_string())
                };
                log.lock().unwrap().push(format!("{method} {path}"));
                let (status, body): (&str, Vec<u8>) = match (method.as_str(), kind) {
                    ("GET", _) if path.ends_with("/minio/health/live") => ("200 OK", Vec::new()),
                    ("PUT", Store::RefusesWrites) => (
                        "507 Insufficient Storage",
                        b"<Error><Code>XMinioStorageFull</Code><Message>quota</Message></Error>".to_vec(),
                    ),
                    ("PUT", _) => {
                        object = buf[head_end..head_end + want].to_vec();
                        ("200 OK", Vec::new())
                    }
                    ("GET", Store::LosesTheObject) => ("404 Not Found", Vec::new()),
                    ("GET", _) => ("200 OK", object.clone()),
                    ("DELETE", _) => ("204 No Content", Vec::new()),
                    _ => ("400 Bad Request", Vec::new()),
                };
                let _ = write!(
                    s,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(&body);
            }
        });
        (addr, seen)
    }

    fn env_of(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        let mut m: HashMap<String, String> = [("PATH", std::env::var("PATH").unwrap_or_default())]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect();
        m.extend(pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        m
    }

    fn store_env(addr: &str, dir: &std::path::Path) -> HashMap<String, String> {
        env_of(&[
            ("PADDOCK_SCCACHE_S3_ENDPOINT", &format!("http://{addr}")),
            ("PADDOCK_SCCACHE_S3_BUCKET", "bucket-one"),
            ("PADDOCK_SCCACHE_S3_ACCESS_KEY_ID", "id-one"),
            ("PADDOCK_SCCACHE_S3_SECRET_ACCESS_KEY", "word-two"),
            ("RUNNER_OS", "Linux"),
            ("TMPDIR", &dir.display().to_string()),
        ])
    }

    fn real(env: HashMap<String, String>) -> Real {
        let temp = env.get("TMPDIR").map(std::path::PathBuf::from);
        Real {
            env,
            os: "Linux".into(),
            arch: "x86_64".into(),
            temp,
        }
    }

    #[test]
    fn a_store_that_answers_its_health_path_is_ok_and_one_that_does_not_is_the_finding() {
        let (addr, seen) = stand_in(Store::Healthy);
        assert_eq!(store_answers(&env_of(&[]), false, &addr), Seen::Ok);
        assert_eq!(*seen.lock().unwrap(), ["GET /minio/health/live"]);
        // A port nothing listens on (1 is privileged and unused): the finding names the check and the cause, and nothing is retried.
        let closed = "127.0.0.1:1".to_string();
        let Seen::Failed(why) = store_answers(&env_of(&[]), false, &closed) else {
            panic!("a closed port is a failure")
        };
        assert!(why.contains("the S3 health check") && why.contains(&closed), "{why}");
    }

    #[test]
    fn the_server_check_reads_the_address_from_the_settings_and_is_not_measured_without_one_or_on_a_tag_run() {
        let (addr, _) = stand_in(Store::Healthy);
        let d = tempfile::tempdir().unwrap();
        assert_eq!(real(store_env(&addr, d.path())).store_answers(), Seen::Ok);
        let unset = real(env_of(&[]));
        assert!(matches!(unset.store_answers(), Seen::NotMeasured(w) if w.contains("PADDOCK_SCCACHE_S3_ENDPOINT")));
        let mut tag = store_env(&addr, d.path());
        tag.insert("GITHUB_REF".into(), "refs/tags/app-v1.0.0".into());
        assert!(matches!(real(tag).store_answers(), Seen::NotMeasured(w) if w.contains("tag run")));
    }

    #[test]
    fn a_round_trip_puts_reads_back_whole_and_deletes_one_object_under_the_jobs_prefix() {
        let (addr, seen) = stand_in(Store::Healthy);
        let d = tempfile::tempdir().unwrap();
        assert_eq!(real(store_env(&addr, d.path())).store_round_trip(), Seen::Ok);
        let calls = seen.lock().unwrap().clone();
        let id = std::process::id();
        let object = format!("/bucket-one/paddock-ci/Linux-x86_64/.paddock-start-check-{id}");
        assert_eq!(
            calls,
            [format!("PUT {object}"), format!("GET {object}"), format!("DELETE {object}")]
        );
        assert!(
            std::fs::read_dir(d.path()).unwrap().next().is_none(),
            "nothing is left in the job's temp folder"
        );
    }

    #[test]
    fn a_store_that_refuses_the_write_or_loses_the_object_is_a_failure_and_the_delete_is_still_tried() {
        for (kind, cause) in [(Store::RefusesWrites, "507"), (Store::LosesTheObject, "404")] {
            let (addr, seen) = stand_in(kind);
            let d = tempfile::tempdir().unwrap();
            let Seen::Failed(why) = real(store_env(&addr, d.path())).store_round_trip() else {
                panic!("a failure")
            };
            assert!(why.contains(cause), "{why}");
            assert!(
                !why.contains("id-one") && !why.contains("word-two"),
                "the key is never in a message: {why}"
            );
            assert!(
                seen.lock().unwrap().last().unwrap().starts_with("DELETE "),
                "{:?}",
                seen.lock().unwrap()
            );
        }
    }

    #[test]
    fn the_round_trip_is_not_measured_without_the_jobs_key() {
        let d = tempfile::tempdir().unwrap();
        let mut env = store_env("127.0.0.1:1", d.path());
        env.remove("PADDOCK_SCCACHE_S3_SECRET_ACCESS_KEY");
        env.remove("PADDOCK_SCCACHE_S3_ACCESS_KEY_ID");
        assert!(matches!(real(env).store_round_trip(), Seen::NotMeasured(_)));
    }

    struct Reach1(Reach, std::cell::RefCell<Vec<String>>);
    impl Reacher for Reach1 {
        fn reach(&mut self, url: &str) -> Reach {
            self.1.borrow_mut().push(url.to_string());
            self.0.clone()
        }
    }

    #[test]
    fn the_actions_cache_is_up_on_any_answer_below_500_and_down_on_none_or_a_5xx() {
        let env = env_of(&[("ACTIONS_CACHE_URL", "http://cache.invalid:9/")]);
        for (reach, up) in [
            (Reach::Answered(404), true),
            (Reach::Answered(204), true),
            (Reach::Answered(502), false),
            (Reach::Down("timed out".into()), false),
        ] {
            let mut r = Reach1(reach, Default::default());
            let seen = actions_cache_seen(&env, &mut r);
            assert_eq!(seen == Seen::Ok, up, "{seen:?}");
            assert_eq!(*r.1.borrow(), ["http://cache.invalid:9/"], "one look, no retry");
        }
        // The results server is the second choice; neither set is not measured and nothing is asked.
        let mut r = Reach1(Reach::Answered(200), Default::default());
        assert_eq!(
            actions_cache_seen(&env_of(&[("ACTIONS_RESULTS_URL", "http://r.invalid/")]), &mut r),
            Seen::Ok
        );
        assert_eq!(*r.1.borrow(), ["http://r.invalid/"]);
        let mut r = Reach1(Reach::Answered(200), Default::default());
        assert!(matches!(actions_cache_seen(&env_of(&[]), &mut r), Seen::NotMeasured(_)));
        assert!(r.1.borrow().is_empty());
    }

    /// A stand-in HTTP server that answers every request with `status` and records each request's head.
    fn fixed(status: &'static str) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { continue };
                let mut buf = [0u8; 8192];
                let n = s.read(&mut buf).unwrap_or(0);
                log.lock().unwrap().push(String::from_utf8_lossy(&buf[..n]).to_string());
                let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            }
        });
        (addr, seen)
    }

    #[test]
    fn the_ci_server_is_asked_from_the_jobs_own_environment_and_any_answer_below_500_is_up() {
        for (reach, up) in [
            (Reach::Answered(200), true),
            (Reach::Answered(401), true),
            (Reach::Answered(502), false),
            (Reach::Down("timed out".into()), false),
        ] {
            let mut r = Reach1(reach, Default::default());
            let seen = ci_server_seen(&env_of(&[("GITHUB_SERVER_URL", "https://ci.invalid/")]), &mut r);
            assert_eq!(seen == Seen::Ok, up, "{seen:?}");
            assert_eq!(*r.1.borrow(), ["https://ci.invalid/api/v1/version"]);
        }
        let mut r = Reach1(Reach::Answered(200), Default::default());
        assert!(matches!(ci_server_seen(&env_of(&[]), &mut r), Seen::NotMeasured(w) if w.contains("GITHUB_SERVER_URL")));
        assert!(r.1.borrow().is_empty());
    }

    #[test]
    fn the_results_service_is_asked_with_the_jobs_token_on_its_own_route_and_the_token_never_reaches_a_message() {
        let (addr, seen) = fixed("400 Bad Request");
        let env = env_of(&[
            ("ACTIONS_RESULTS_URL", &format!("http://{addr}/")),
            ("ACTIONS_RUNTIME_TOKEN", "tok-one-two"),
        ]);
        assert_eq!(
            results_service_seen(&env),
            Seen::Ok,
            "a 4xx to an empty request is the service answering"
        );
        let head = seen.lock().unwrap()[0].clone();
        assert!(
            head.starts_with("POST /twirp/github.actions.results.api.v1.ArtifactService/ListArtifacts "),
            "{head}"
        );
        assert!(
            head.contains("Authorization: Bearer tok-one-two"),
            "the job's own token is sent: {head}"
        );
        let (addr, _) = fixed("503 Service Unavailable");
        let env = env_of(&[
            ("ACTIONS_RESULTS_URL", &format!("http://{addr}/")),
            ("ACTIONS_RUNTIME_TOKEN", "tok-one-two"),
        ]);
        let Seen::Failed(why) = results_service_seen(&env) else {
            panic!("a 5xx is the finding")
        };
        assert!(why.contains("503") && !why.contains("tok-one-two"), "{why}");
        let env = env_of(&[
            ("ACTIONS_RESULTS_URL", "http://127.0.0.1:1/"),
            ("ACTIONS_RUNTIME_TOKEN", "tok-one-two"),
        ]);
        let Seen::Failed(why) = results_service_seen(&env) else {
            panic!("no answer is the finding")
        };
        assert!(why.contains("did not answer") && !why.contains("tok-one-two"), "{why}");
        assert!(matches!(
            results_service_seen(&env_of(&[("ACTIONS_RESULTS_URL", "http://x/")])),
            Seen::NotMeasured(_)
        ));
    }

    // The format of /proc/net/dev (proc(5)); the interface names are the ones Docker documents: a container on its own bridge network sees
    // `lo` and one `eth0`; on the host network (`network_mode: host`) it sees the host's own interfaces plus `docker0`, `br-<id>` and one
    // `veth<hash>` per other container. Written to that format by hand: no real capture from the runner was available (a capture of each
    // case is the next positive control, ER-33).
    const HEAD: &str = "Inter-|   Receive                                                |  Transmit\n face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed\n";
    const ROW: &str =
        "     1234      12    0    0    0     0          0         0     1234      12    0    0    0     0       0          0\n";
    fn dev(names: &[&str]) -> String {
        names.iter().fold(HEAD.to_string(), |acc, n| format!("{acc}{n:>16}:{ROW}"))
    }

    #[test]
    fn a_job_container_that_sees_the_hosts_bridges_and_veths_shares_the_hosts_network() {
        assert_eq!(own_network_seen(Some(true), Some(&dev(&["lo", "eth0"]))), Seen::Ok);
        let Seen::Failed(why) = own_network_seen(
            Some(true),
            Some(&dev(&["lo", "enp3s0", "docker0", "br-1a2b3c4d5e6f", "veth9f8e7d6"])),
        ) else {
            panic!("host network")
        };
        assert!(
            why.contains("docker0") && why.contains("br-1a2b3c4d5e6f") && why.contains("veth9f8e7d6"),
            "{why}"
        );
        assert!(!why.contains("enp3s0"), "only the host-only interfaces are named: {why}");
    }

    #[test]
    fn outside_a_linux_container_the_network_check_says_not_applicable_and_an_unreadable_one_is_not_measured() {
        // macOS and Windows host runners have no container network (None); a Linux host runner is not in a container (Some(false)).
        let host = dev(&["docker0"]);
        for (c, n) in [(Some(false), Some(host.as_str())), (None, None)] {
            assert!(matches!(own_network_seen(c, n), Seen::NotApplicable(_)), "{c:?}");
        }
        assert!(matches!(own_network_seen(Some(true), None), Seen::NotMeasured(_)));
    }

    #[cfg(unix)]
    #[test]
    fn a_program_at_its_version_is_ok_and_a_wrong_version_or_a_missing_program_is_the_finding() {
        let r = real(env_of(&[]));
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(r.program(&args(&["echo", "tool 1.2.3"]), "tool 1.2"), Seen::Ok);
        let Seen::Failed(w) = r.program(&args(&["echo", "tool 1.1.0"]), "tool 1.2") else {
            panic!()
        };
        assert!(w.contains("not \"tool 1.2\""), "{w}");
        let Seen::Failed(w) = r.program(&args(&["paddock-no-such-program-xyz"]), "x") else {
            panic!()
        };
        assert!(w.contains("cannot run"), "{w}");
    }
}

// ---- the command ----

/// A tree with the invented register, and what `command` wrote for `needs` over `world`.
fn command_of(needs: &[&str], world: &Fake, json: bool) -> (i32, String, String) {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("docs")).unwrap();
    std::fs::write(d.path().join("docs/prerequisites.toml"), REG).unwrap();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = command(d.path(), &ids(needs), world, json, None, &mut out, &mut err);
    (code, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
}

#[test]
fn the_command_prints_one_line_per_need_and_exits_0_when_the_machine_is_healthy() {
    let (code, out, err) = command_of(&["net", "cache"], &Fake::healthy(), false);
    assert_eq!((code, err.as_str()), (0, ""));
    assert_eq!(out.lines().count(), 2, "{out}");
}

#[test]
fn the_command_exits_1_with_the_verdict_on_a_failure_and_6_when_nothing_could_be_told() {
    let mut w = Fake::healthy();
    w.cache = Seen::Failed("no answer".into());
    let (code, out, _) = command_of(&["net", "cache"], &w, false);
    assert_eq!(code, 1);
    assert!(
        out.lines()
            .last()
            .unwrap()
            .starts_with("::error::infra: start check failed: cache: no answer"),
        "{out}"
    );
    let mut w = Fake::healthy();
    w.net = Seen::NotMeasured("not a container".into());
    assert_eq!(command_of(&["net"], &w, false).0, 6);
}

#[test]
fn the_command_says_json_with_the_verdict_and_every_need() {
    let mut w = Fake::healthy();
    w.ci = Seen::Failed("refused".into());
    let (code, out, _) = command_of(&["ci", "net"], &w, true);
    assert_eq!(code, 1);
    let v: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(v["needs"].as_array().unwrap().len(), 2);
    assert_eq!(v["needs"][1]["outcome"], "failed");
    assert!(v["verdict"].as_str().unwrap().contains("infra: start check failed"));
}

#[test]
fn a_tree_without_a_register_or_a_typo_in_needs_is_an_error_with_a_next_step_and_asks_nothing() {
    let w = Fake::healthy();
    let d = tempfile::tempdir().unwrap();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    assert_eq!(command(d.path(), &ids(&["net"]), &w, false, None, &mut out, &mut err), 1);
    assert!(String::from_utf8(err).unwrap().contains("declares no register"));
    let (code, _, err) = command_of(&["netz"], &w, false);
    assert_eq!(code, 1);
    assert!(err.contains("`netz` is not a start check") && err.contains("Next step"), "{err}");
    assert!(w.asked.borrow().is_empty());
}

#[test]
fn every_finding_that_is_not_ok_is_kept_for_the_job_record_and_printed_before_the_end() {
    let mut w = Fake::healthy();
    w.cache = Seen::Failed("no answer".into());
    w.store = Seen::Failed("refused".into());
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("docs")).unwrap();
    std::fs::write(d.path().join("docs/prerequisites.toml"), REG).unwrap();
    let file = d.path().join("job-record").join(FINDINGS_FILE);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = command(
        d.path(),
        &ids(&["net", "cache", "store"]),
        &w,
        false,
        Some(&file),
        &mut out,
        &mut err,
    );
    assert_eq!(code, 1);
    let kept: Vec<serde_json::Value> = std::fs::read_to_string(&file)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(
        kept.iter().map(|v| v["id"].as_str().unwrap()).collect::<Vec<_>>(),
        ["cache", "store"]
    );
    assert_eq!(
        (kept[0]["outcome"].as_str(), kept[1]["outcome"].as_str()),
        (Some("failed"), Some("failed (warn)"))
    );
}
