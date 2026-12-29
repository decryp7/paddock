// ci-runs-reader: the tests of the held dispatch play the list of runs in which it finds its own by the token
//! The held dispatch over a scripted server: no real one is asked (ER-14).

use super::*;

/// The dispatch over a scripted server: a run is listed with the dispatch token only after the dispatch was posted.
struct Server {
    posted: Vec<serde_json::Value>,
    /// Whether the server ever lists the run.
    lists_run: bool,
    /// The answer to the dispatch gets lost.
    answer_lost: bool,
}

impl crate::http::Http for Server {
    fn get_json(&mut self, url: &str, _token: &str) -> Result<serde_json::Value, String> {
        if url.contains("/branches/") {
            return Ok(serde_json::json!({"commit": {"id": "a".repeat(40)}}));
        }
        if url.contains("/actions/runs?") {
            let token = self
                .posted
                .last()
                .and_then(|b| b["inputs"]["dispatch_id"].as_str().map(str::to_string));
            let runs: Vec<serde_json::Value> = match token {
                Some(t) if self.lists_run && url.contains("event=workflow_dispatch") && !url.contains("branch=") => vec![
                    serde_json::json!({"id": 9002, "path": "ci.yml@refs/heads/train/queue", "status": "queued", "event": "workflow_dispatch",
                                       "display_title": "chore(train): the newest run, not ours"}),
                    serde_json::json!({"id": 9001, "path": "ci.yml@refs/heads/train/queue", "status": "queued", "event": "workflow_dispatch",
                                       "display_title": format!("ci [dispatch {t}]")}),
                ],
                _ => Vec::new(),
            };
            return Ok(serde_json::json!({"total_count": runs.len(), "workflow_runs": runs}));
        }
        Err(format!("HTTP 404 ({url})"))
    }
    fn send_json(&mut self, method: &str, url: &str, _token: &str, body: Option<&serde_json::Value>) -> Result<serde_json::Value, String> {
        assert!(
            method == "POST" && url.ends_with("/actions/workflows/ci.yml/dispatches"),
            "{method} {url}"
        );
        self.posted.push(body.cloned().unwrap_or_default());
        if self.answer_lost {
            return Err("curl exited with exit status: 52: curl: (52) Empty reply from server".into());
        }
        Ok(serde_json::Value::Null)
    }
}

struct StepClock(std::time::Duration);
impl crate::wait::Clock for StepClock {
    fn elapsed(&self) -> std::time::Duration {
        self.0
    }
    fn sleep(&mut self, d: std::time::Duration) {
        self.0 += d;
    }
}

fn checkout() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join(".gitea/workflows")).unwrap();
    std::fs::create_dir_all(tmp.path().join("apps")).unwrap();
    std::fs::write(
        tmp.path().join(".gitea/workflows/ci.yml"),
        "on:\n  workflow_dispatch:\n    inputs:\n      dispatch_id:\n        default: \"\"\n      since_run:\n        default: \"\"\n      base:\n        default: \"\"\njobs:\n  t:\n    runs-on: ubuntu-latest\n",
    )
    .unwrap();
    tmp
}

fn send(server: &mut Server, root: &Path, git_ref: &str) -> (Result<Sent, String>, String) {
    let target = crate::ci_runs::dispatch::Target {
        server: "https://gitea.invalid",
        repo: "decryp7/paddock",
        token: "t",
    };
    let d = HeldDispatch {
        target,
        root,
        git_ref,
        until: crate::wait::Until::test(std::time::Duration::from_secs(60)),
    };
    let mut log = Vec::new();
    let mut clock = StepClock(std::time::Duration::ZERO);
    let base = vec![("base".to_string(), "b".repeat(40))];
    let r = dispatch_held(server, &d, "ci.yml", &base, &mut clock, None, &mut log);
    (r, String::from_utf8(log).unwrap())
}

#[test]
fn the_dispatch_sends_a_token_runs_the_guards_and_returns_the_run_that_carries_it() {
    let root = checkout();
    let mut server = Server {
        posted: Vec::new(),
        lists_run: true,
        answer_lost: false,
    };
    let (r, log) = send(&mut server, root.path(), "feat/f");
    assert_eq!(
        r.unwrap(),
        Sent::Yes { run: 9001 },
        "the run with the token, not the newest (9002): {log}"
    );
    let token = server.posted[0]["inputs"]["dispatch_id"].as_str().unwrap().to_string();
    assert!(token.ends_with(".member"), "{token}");
    assert_eq!(server.posted[0]["ref"], "feat/f");
    // A branch that is not a train has no guard (the guards are the train's: the next test).
    assert!(!log.contains("guard"), "{log}");
    // A server that never lists the run: the dispatch was sent once and is lost, never "the newest run".
    let mut silent = Server {
        posted: Vec::new(),
        lists_run: false,
        answer_lost: false,
    };
    let (r, _) = send(&mut silent, root.path(), "feat/f");
    assert!(
        matches!(r.unwrap(), Sent::Lost(why) if why.contains(&silent.posted[0]["inputs"]["dispatch_id"].as_str().unwrap().to_string()))
    );
    assert_eq!(silent.posted.len(), 1);
    // The answer to the dispatch got lost: the run is found by its token all the same, or it is not known, and nothing is sent again.
    for lists_run in [true, false] {
        let mut lost = Server {
            posted: Vec::new(),
            lists_run,
            answer_lost: true,
        };
        let sent = send(&mut lost, root.path(), "feat/f").0.unwrap();
        match sent {
            Sent::Yes { run: 9001 } => assert!(lists_run),
            Sent::Lost(why) => assert!(!lists_run && why.contains("whether it was sent is not known"), "{why}"),
            other => panic!("{other:?}"),
        }
        assert_eq!(lost.posted.len(), 1);
    }
}

/// A stress run (`./dev ci run-test`) is sent through `dispatch_held`; it once built its request with no look at the landing lock
/// (the reviewer measured one POST with the lock held). With a landing holding the lock in the checkout, a Windows workflow on
/// `run-test/x` waits and sends nothing; the control, with no landing, sends.
#[test]
fn the_dispatch_waits_for_a_landing_that_holds_the_lock_before_it_sends_a_stress_run() {
    let root = checkout();
    std::fs::write(
        root.path().join(".gitea/workflows/ci.yml"),
        "on:\n  workflow_dispatch:\n    inputs:\n      dispatch_id:\n        default: \"\"\n      since_run:\n        default: \"\"\n      base:\n        default: \"\"\njobs:\n  t:\n    runs-on: windows-latest\n",
    )
    .unwrap();
    let dispatch = |server: &mut Server| {
        let d = HeldDispatch {
            target: crate::ci_runs::dispatch::Target {
                server: "https://gitea.invalid",
                repo: "decryp7/paddock",
                token: "t",
            },
            root: root.path(),
            git_ref: "run-test/x",
            until: crate::wait::Until::test(std::time::Duration::from_secs(60)),
        };
        let mut log = Vec::new();
        let mut clock = StepClock(std::time::Duration::ZERO);
        let r = dispatch_held(server, &d, "ci.yml", &[], &mut clock, None, &mut log);
        (r, String::from_utf8(log).unwrap())
    };
    let landing = crate::land_hold::take(root.path(), &["fix/a".to_string()], false);
    assert!(matches!(landing, crate::land_hold::Taken::Held(_)));
    let mut server = Server {
        posted: Vec::new(),
        lists_run: false,
        answer_lost: false,
    };
    let (r, log) = dispatch(&mut server);
    assert!(matches!(r, Ok(Sent::Busy(why)) if why.contains("landing fix/a (local)")), "{log}");
    assert!(server.posted.is_empty(), "nothing is sent while a landing holds the lock: {log}");
    // Control: the landing ended, so the same dispatch is sent.
    drop(landing);
    paddock_testkit::lock::await_free("the landing lock", || {
        crate::land_hold::probe(root.path()) != crate::land_hold::Landing::None
    });
    let (r, log) = dispatch(&mut server);
    assert!(!matches!(r, Ok(Sent::Busy(_))), "{log}");
    assert_eq!(server.posted.len(), 1, "{log}");
}
