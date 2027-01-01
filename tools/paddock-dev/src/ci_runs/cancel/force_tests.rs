//! `ci cancel --force` against a stand-in that answers as Gitea did on 1 January 2027: the ordinary cancel gives 200 and changes nothing.

use super::*;
use crate::ci_runs::replay::{FORGOTTEN_SHAPE, dir_of};
use crate::health::tests::Scripted;
use serde_json::json;
use std::time::Duration;

const API: &str = "https://gitea.invalid/api/v1/repos/example/paddock/actions";

/// The server: what a cancel does to the jobs, and whether the end by force works.
struct Gitea {
    jobs: Vec<Value>,
    /// What the jobs are after the ordinary cancel.
    then: Option<Vec<Value>>,
    /// The ordinary cancel ends the run.
    ends_at_once: bool,
    ends: bool,
    status: &'static str,
    posts: Vec<String>,
}

impl Http for Gitea {
    fn get_json(&mut self, url: &str, _: &str) -> Result<Value, String> {
        if url.contains("/runs/15278/jobs") {
            return Ok(json!({"total_count": self.jobs.len(), "jobs": self.jobs}));
        }
        assert_eq!(url, format!("{API}/runs/15278"));
        Ok(json!({"id": 15278, "status": self.status, "cancel_url": format!("{API}/runs/15278/cancel")}))
    }
    fn post_json(&mut self, url: &str, _: &str, _: &Value) -> Result<Value, String> {
        let what = url.strip_prefix(&format!("{API}/runs/15278/")).expect("an address of this run");
        self.posts.push(what.to_string());
        if what == "cancel" {
            self.jobs = self.then.take().unwrap_or_else(|| self.jobs.clone());
            if self.ends_at_once {
                self.status = "cancelled";
            }
        } else if self.ends {
            self.status = "cancelled";
        }
        Ok(Value::Null)
    }
}

fn recorded() -> Vec<Value> {
    let text = std::fs::read(dir_of(FORGOTTEN_SHAPE).join("jobs-15278.json")).unwrap();
    serde_json::from_slice::<Value>(&text).unwrap()["jobs"].as_array().unwrap().clone()
}

fn gitea(jobs: Vec<Value>) -> Gitea {
    Gitea {
        jobs,
        then: None,
        ends_at_once: false,
        ends: true,
        status: "in_progress",
        posts: Vec::new(),
    }
}

/// Six minutes after the last job ended.
fn now() -> i64 {
    (crate::ci_runs::time::ts("2027-01-01T04:54:06Z").unwrap() * 1000.0) as i64
}

fn force(gitea: &mut Gitea, health: Healthz) -> Result<Cancelled, NotForced> {
    let on = Target {
        server: "https://gitea.invalid",
        repo: "example/paddock",
        token: "t",
    };
    let mut reach = Scripted::new().parts(vec![health]);
    force_run(gitea, &mut reach, &on, 15278, &now, &mut |_: Duration| {})
}

/// A job beside the recorded ones.
fn beside(job: Value) -> Vec<Value> {
    let mut jobs = recorded();
    jobs.push(job);
    jobs
}

#[test]
fn a_forgotten_run_gets_the_ordinary_cancel_and_then_the_other() {
    let mut server = gitea(recorded());
    assert_eq!(force(&mut server, Healthz::Pass), Ok(Cancelled::Ended { run: 15278 }));
    assert_eq!(server.posts, ["cancel", "force-cancel"]);
    // The ordinary one is enough when the server hands out the last job after it.
    let mut server = gitea(recorded());
    server.then = Some(
        recorded()
            .into_iter()
            .map(|mut j| {
                if j["status"] == "requested" {
                    j["status"] = json!("queued");
                }
                j
            })
            .collect(),
    );
    assert_eq!(force(&mut server, Healthz::Pass), Ok(Cancelled::GoesOn { run: 15278 }));
    assert_eq!(server.posts, ["cancel"]);
    let mut server = gitea(recorded());
    server.ends = false;
    let got = force(&mut server, Healthz::Pass);
    assert!(
        matches!(&got, Err(NotForced::NotMeasured(why)) if why.contains("unfinished")),
        "{got:?}"
    );
    let mut server = gitea(recorded());
    server.status = "success";
    assert!(matches!(force(&mut server, Healthz::Pass), Ok(Cancelled::AlreadyFinished { .. })));
    assert!(server.posts.is_empty());
}

#[test]
fn nothing_is_sent_for_a_run_that_must_not_be_ended_so() {
    let begun = json!({"id": 1, "name": "release / publish (cargo registry, release)", "status": "completed", "conclusion": "success",
        "started_at": "2027-01-01T04:45:00Z", "completed_at": "2027-01-01T04:46:00Z"});
    let on_a_runner = json!({"id": 1, "name": "app dyno", "status": "in_progress", "started_at": "2027-01-01T04:45:00Z"});
    for (jobs, health, why) in [
        (beside(begun), Healthz::Pass, "begun to publish"),
        (beside(on_a_runner), Healthz::Pass, "doesn't stand still"),
        (recorded(), Healthz::Fails(vec!["cache"]), "`cache` fails"),
    ] {
        let mut server = gitea(jobs);
        let got = force(&mut server, health);
        assert!(
            matches!(&got, Err(NotForced::Refused(said)) if said.contains(why)),
            "{why}: {got:?}"
        );
        assert!(server.posts.is_empty(), "{why}");
    }
    let mut server = gitea(recorded());
    let got = force(&mut server, Healthz::Unknown("HTTP 404".into()));
    let why = "is not known: HTTP 404";
    assert!(matches!(&got, Err(NotForced::NotMeasured(said)) if said.contains(why)), "{got:?}");
    assert!(server.posts.is_empty(), "{why}");
}

/// What became of the run while the ordinary cancel had its time is said as it is.
#[test]
fn what_the_ordinary_cancel_did_is_said() {
    let mut server = gitea(recorded());
    server.ends_at_once = true;
    assert_eq!(force(&mut server, Healthz::Pass), Ok(Cancelled::Sent { run: 15278 }));
    assert_eq!(server.posts, ["cancel"]);
    let mut server = gitea(recorded());
    server.then = Some(beside(
        json!({"id": 1, "name": "publish", "status": "in_progress", "started_at": "2027-01-01T04:54:10Z"}),
    ));
    let got = force(&mut server, Healthz::Pass);
    assert!(
        matches!(&got, Err(NotForced::Refused(said)) if said.contains("cancel was sent") && said.contains("begun to publish")),
        "{got:?}"
    );
    assert_eq!(server.posts, ["cancel"]);
}

/// A `publish` that the server forgot has no start, and a skipped one has the year 1970, as in run 15271. Neither has put anything out.
#[test]
fn a_publish_that_never_began_stops_nothing() {
    let waits = json!({"id": 1, "name": "publish", "status": "requested", "started_at": "0001-01-01T00:00:00Z"});
    let skipped = json!({"id": 1, "name": "publish", "status": "completed", "conclusion": "skipped",
        "started_at": "1970-01-01T08:00:00+08:00", "completed_at": "1970-01-01T08:00:00+08:00"});
    for job in [waits, skipped] {
        let mut server = gitea(beside(job.clone()));
        assert_eq!(force(&mut server, Healthz::Pass), Ok(Cancelled::Ended { run: 15278 }), "{job}");
    }
}

#[test]
fn a_publish_job_is_known_by_its_name() {
    for (name, is) in [
        ("publish", true),
        ("publish (cargo registry, release)", true),
        ("release / publish", true),
        ("publisher", false),
        ("check publish", false),
        ("run page", false),
    ] {
        assert_eq!(is_publish_job(name), is, "{name}");
    }
}
