//! Tests of the start check. A fake world answers; nothing here reaches the machine's own state, and the stand-in server is on 127.0.0.1 (ER-14).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use crate::prerequisites::registry::Registry;
use std::collections::HashMap;

/// A register of invented start entries: one that stops the job, one that only warns, and a worktree entry.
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
id = "upload"
what = "the results service answers"
scope = "start"
when = "on-demand"
cost = "fast"
check = "results-service"
on_failure = "warn"
setup = "check the results service"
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

fn reg() -> Registry {
    Registry::parse(REG).unwrap_or_else(|e| panic!("{e:?}"))
}

fn ids(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

struct Fake {
    net: Seen,
    upload: Seen,
}

impl World for Fake {
    fn results_service(&self) -> Seen {
        self.upload.clone()
    }
    fn own_network(&self) -> Seen {
        self.net.clone()
    }
}

fn healthy() -> Fake {
    Fake {
        net: Seen::Ok("interfaces lo, eth0".into()),
        upload: Seen::Ok("fine".into()),
    }
}

/// Every line the command prints for `needs`, and its exit code.
fn command_of(needs: &[&str], world: &Fake) -> (i32, String, String) {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("docs")).unwrap();
    std::fs::write(d.path().join("docs/prerequisites.toml"), REG).unwrap();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = command(d.path(), &ids(needs), world, &mut out, &mut err);
    (code, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
}

#[test]
fn the_real_register_declares_the_two_needs_with_no_address_in_them() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let real = crate::prerequisites::registry::load(&root).unwrap().unwrap();
    let starts: Vec<(&str, OnFailure)> = real
        .entries
        .iter()
        .filter(|e| e.scope == Scope::Start)
        .map(|e| (e.id.as_str(), e.on_failure))
        .collect();
    assert_eq!(starts, [("own-network", OnFailure::Stop), ("results-upload", OnFailure::Warn)]);
}

#[test]
fn a_register_entry_that_names_an_address_or_omits_what_a_failure_does_is_refused() {
    for bad in ["restart http://some.host:9000/x", "start it on 10.1.2.3 first"] {
        let err = Registry::parse(&REG.replace("check the results service", bad))
            .unwrap_err()
            .join("\n");
        assert!(err.contains("names an address") && err.contains("`upload`"), "{bad}: {err}");
    }
    let err = Registry::parse(&REG.replacen("on_failure = \"stop\"\n", "", 1))
        .unwrap_err()
        .join("\n");
    assert!(err.contains("declares `on_failure`"), "{err}");
    let err = Registry::parse(&REG.replace("check = \"own-network\"", "check = \"files\""))
        .unwrap_err()
        .join("\n");
    assert!(err.contains("a start entry is checked by one of the start kinds"), "{err}");
}

#[test]
fn needs_are_asked_in_register_order_and_a_worktree_entry_or_a_typo_is_an_error() {
    let lines = run_with(&reg(), &ids(&["upload", "net"]), &healthy(), &mut |_| {}).unwrap();
    assert_eq!(lines.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(), ["net", "upload"]);
    for bad in ["nope", "tree"] {
        let err = run_with(&reg(), &ids(&[bad]), &healthy(), &mut |_| {}).unwrap_err();
        assert!(
            err.contains(&format!("`{bad}` is not a start check")) && err.contains("known: net, upload"),
            "{err}"
        );
    }
}

#[test]
fn a_healthy_machine_prints_one_line_per_need_with_what_was_seen_and_exits_0() {
    let (code, out, err) = command_of(&["net", "upload"], &healthy());
    assert_eq!((code, err.as_str()), (0, ""));
    let lines: Vec<&str> = out.lines().collect();
    assert!(
        lines[0].starts_with("start-check: net ok (") && lines[0].ends_with("): interfaces lo, eth0"),
        "{out}"
    );
    assert_eq!(lines.len(), 2);
}

#[test]
fn a_failure_that_stops_ends_with_one_typed_verdict_with_the_cause_and_the_next_step() {
    let mut w = healthy();
    w.net = Seen::Failed("this job container sees docker0".into());
    let (code, out, _) = command_of(&["net", "upload"], &w);
    assert_eq!(code, 1);
    let verdicts: Vec<&str> = out.lines().filter(|l| l.contains(VERDICT)).collect();
    assert_eq!(
        verdicts,
        [
            "::error::infra: start check failed: net: this job container sees docker0. Next step: give the job container a network of its own"
        ]
    );
}

#[test]
fn a_failure_that_only_warns_is_counted_and_the_job_goes_on() {
    let mut w = healthy();
    w.upload = Seen::Failed("the results service answered HTTP 502".into());
    let (code, out, _) = command_of(&["net", "upload"], &w);
    assert_eq!(code, 0);
    assert!(out.lines().all(|l| !l.contains(VERDICT)), "{out}");
    assert!(
        out.contains("::warning::start-check: upload FAILED (") && out.contains("counted, the job goes on"),
        "{out}"
    );
}

#[test]
fn what_cannot_be_told_or_does_not_apply_is_said_so_and_never_stops_the_job() {
    let mut w = healthy();
    w.net = Seen::NotApplicable("a host runner".into());
    w.upload = Seen::NotMeasured("no variable".into());
    let (code, out, _) = command_of(&["net", "upload"], &w);
    assert_eq!(code, 0);
    assert!(
        out.contains("start-check: net not applicable: a host runner")
            && out.contains("::warning::start-check: upload NOT MEASURED: no variable"),
        "{out}"
    );
}

#[test]
fn a_tree_without_a_register_or_a_typo_in_needs_is_an_error_with_a_next_step() {
    let d = tempfile::tempdir().unwrap();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    assert_eq!(command(d.path(), &ids(&["net"]), &healthy(), &mut out, &mut err), 1);
    assert!(String::from_utf8(err).unwrap().contains("declares no register"));
    let (code, _, err) = command_of(&["netz"], &healthy());
    assert_eq!(code, 1);
    assert!(err.contains("`netz` is not a start check") && err.contains("Next step"), "{err}");
}

#[test]
fn worktree_ready_never_runs_a_start_entry() {
    use crate::prerequisites::run::{Host, Verdict, ready};
    struct Nothing;
    impl Host for Nothing {
        fn exists(&self, _: &str) -> Result<bool, String> {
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
        fn forget_stamp(&self, _: &str) -> Result<(), String> {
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

// ---- the real machine's looks ----

mod real {
    use super::super::world::{asked, own_network_seen, results_service_seen};
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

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

    fn env_of(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        let mut m: HashMap<String, String> = [("PATH".to_string(), std::env::var("PATH").unwrap_or_default())]
            .into_iter()
            .collect();
        m.extend(pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        m
    }

    fn served(addr: &str) -> HashMap<String, String> {
        env_of(&[
            ("ACTIONS_RESULTS_URL", &format!("http://{addr}/")),
            ("ACTIONS_RUNTIME_TOKEN", "tok-one-two"),
        ])
    }

    #[test]
    fn the_results_service_is_ok_only_on_its_400_for_an_empty_request_and_the_jobs_token_is_sent_on_its_route() {
        let (addr, seen) = fixed("400 Bad Request");
        assert!(matches!(results_service_seen(&served(&addr)), Seen::Ok(_)));
        let head = seen.lock().unwrap()[0].clone();
        assert!(
            head.starts_with("POST /twirp/github.actions.results.api.v1.ArtifactService/ListArtifacts "),
            "{head}"
        );
        assert!(
            head.contains("Authorization: Bearer tok-one-two"),
            "the job's own token is sent: {head}"
        );
        for status in ["401 Unauthorized", "302 Found", "200 OK", "503 Service Unavailable"] {
            let (addr, _) = fixed(status);
            let Seen::Failed(why) = results_service_seen(&served(&addr)) else {
                panic!("{status} is not the service's 400")
            };
            assert!(why.contains(&status[..3]) && !why.contains("tok-one-two"), "{why}");
        }
        let Seen::Failed(why) = results_service_seen(&env_of(&[
            ("ACTIONS_RESULTS_URL", "http://127.0.0.1:1/"),
            ("ACTIONS_RUNTIME_TOKEN", "tok-one-two"),
        ])) else {
            panic!("no answer is the finding")
        };
        assert!(why.contains("did not answer") && !why.contains("tok-one-two"), "{why}");
    }

    /// The job stops when this check fails, so a service that is only slow may not fail it.
    #[test]
    fn a_slow_results_service_is_waited_for() {
        let (args, config) = asked("http://h/route", "tok-one-two");
        assert_eq!(args, ["-q", "-K", "-", "--speed-limit", "1", "--speed-time", "300"]);
        assert!(!config.contains("max-time") && !config.contains("timeout"), "{config}");
    }

    #[test]
    fn a_missing_variable_is_a_counted_failure_inside_a_job_and_not_measured_elsewhere() {
        assert!(
            matches!(results_service_seen(&env_of(&[("GITHUB_ACTIONS", "true")])), Seen::Failed(w) if w.contains("ACTIONS_RESULTS_URL"))
        );
        assert!(matches!(results_service_seen(&env_of(&[])), Seen::NotMeasured(_)));
        assert!(matches!(
            results_service_seen(&env_of(&[("ACTIONS_RESULTS_URL", "http://x/")])),
            Seen::NotMeasured(_)
        ));
    }

    // The format of /proc/net/dev (proc(5)) with the interface names Docker documents: a container on its own bridge network sees `lo` and
    // one `eth0`; on the host network (`network_mode: host`) it sees the host's own interfaces plus `docker0`, `br-<id>` and one `veth<hash>`
    // per other container. WRITTEN BY HAND: no real capture was available; the ok line of the first CI run names the interfaces a real job
    // sees, and its text replaces these samples.
    const HEAD: &str = "Inter-|   Receive                                                |  Transmit\n face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed\n";
    const ROW: &str =
        "     1234      12    0    0    0     0          0         0     1234      12    0    0    0     0       0          0\n";

    fn dev(names: &[&str]) -> String {
        names.iter().fold(HEAD.to_string(), |acc, n| format!("{acc}{n:>16}:{ROW}"))
    }

    #[test]
    fn a_job_container_that_sees_the_hosts_bridges_and_veths_shares_the_hosts_network() {
        assert_eq!(
            own_network_seen(Some(true), Some(&dev(&["lo", "eth0"]))),
            Seen::Ok("interfaces lo, eth0".into())
        );
        let Seen::Failed(why) = own_network_seen(
            Some(true),
            Some(&dev(&["lo", "enp3s0", "docker0", "br-1a2b3c4d5e6f", "veth9f8e7d6"])),
        ) else {
            panic!("host network")
        };
        assert!(
            why.contains("docker0") && why.contains("br-1a2b3c4d5e6f") && why.contains("veth9f8e7d6") && !why.contains("enp3s0"),
            "{why}"
        );
    }

    #[test]
    fn outside_a_linux_container_it_says_not_applicable_and_an_unreadable_one_is_not_measured() {
        let host = dev(&["docker0"]);
        for (c, n) in [(Some(false), Some(host.as_str())), (None, None)] {
            assert!(matches!(own_network_seen(c, n), Seen::NotApplicable(_)), "{c:?}");
        }
        assert!(matches!(own_network_seen(Some(true), None), Seen::NotMeasured(_)));
    }
}
