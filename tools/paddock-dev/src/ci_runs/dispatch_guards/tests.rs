// ci-runs-reader: the tests of the dispatch guards, over the fake runs API
use super::*;
use crate::ci_runs::testutil::Fake;
use serde_json::{Value, json};

const HEAD: &str = "1111111111111111111111111111111111111111";

fn job(id: u64, name: &str, conclusion: &str) -> Value {
    json!({"id": id, "name": name, "conclusion": conclusion, "status": "completed", "runner_id": 1,
           "started_at": "2026-11-24T01:00:00Z", "completed_at": "2026-11-24T01:10:00Z",
           "steps": [{"name": "run", "conclusion": conclusion, "started_at": "2026-11-24T01:00:00Z", "completed_at": "2026-11-24T01:10:00Z"}]})
}

fn caller(id: u64, name: &str) -> Value {
    json!({"id": id, "name": name, "conclusion": "failure", "status": "completed", "runner_id": 0,
           "started_at": "2026-11-24T01:00:00Z", "completed_at": "2026-11-24T01:10:00Z", "steps": []})
}

fn jobs_of(list: Vec<Value>) -> Vec<TimedJob> {
    let mut f = Fake::default();
    let url = "https://gitea.invalid/api/v1/repos/decryp7/paddock/actions/runs/1/jobs?limit=50&page=1";
    f.json(url, json!({"total_count": list.len(), "jobs": list}));
    let mut c = Client::new(&mut f, "https://gitea.invalid", "decryp7/paddock", "t");
    c.all_jobs(1).unwrap().unwrap()
}

#[test]
fn a_callers_and_an_aggregates_failure_are_not_counted_twice_and_a_cancelled_job_is_not_measured() {
    let jobs = jobs_of(vec![
        caller(1, "everything"),
        job(2, "everything / crate (windows-latest)", "failure"),
        job(3, "installers verdict (the nightly built them, or it fails)", "failure"),
        job(4, "fuzz (paddock-ipc)", "cancelled"),
        job(5, "C100 (every check runs somewhere)", "success"),
        job(6, "mark the green nightly", "skipped"),
    ]);
    assert_eq!(
        failed_jobs(&jobs),
        [
            "everything / crate (windows-latest)",
            "fuzz (paddock-ipc) (cancelled: not measured)"
        ]
    );
    // Positive control: an aggregate that failed alone is a failure of its own.
    let alone = jobs_of(vec![job(3, "installers verdict (the nightly built them, or it fails)", "failure")]);
    assert_eq!(failed_jobs(&alone).len(), 1);
}

const API: &str = "https://gitea.invalid/api/v1/repos/decryp7/paddock/actions";

fn listed(id: u64, path: &str, event: &str, conclusion: &str, title: &str, sha: &str) -> Value {
    json!({"id": id, "path": path, "event": event, "status": "completed", "conclusion": conclusion, "head_sha": sha,
           "display_title": title, "created_at": "2026-11-24T05:00:00Z"})
}

/// The scope line a nightly's plan job logs when it planned one crate job, `name`.
fn foundation_scope(name: &str) -> String {
    let (line, _) = crate::run_scope::TEST_COMPLETE.split_once('\n').unwrap();
    let mut scope: Value = serde_json::from_str(line.strip_prefix("plan scope: ").unwrap()).unwrap();
    scope["expected"] = json!({name: {"job": "crate", "leg": {}, "projects": ["crates"]}});
    format!("plan scope: {scope}\n")
}

/// Decision 892 of 2026-12-22: the weekly run of the inactive apps is a scheduled run on main and the newest finished one, red, yet it is
/// never "the newest nightly": a reader of the newest night reads the night before it and does not even list the weekly run's jobs (an unlisted job
/// request fails the fake). Positive control: the same list with the red run named nightly.yml makes it the nightly.
#[test]
fn a_newer_red_weekly_run_of_the_inactive_apps_is_never_the_newest_nightly() {
    let weekly = |path: &str| {
        let mut f = Fake::default();
        f.json(
            &format!("{API}/runs?branch=main&limit=50&page=1"),
            json!({"total_count": 2, "workflow_runs": [
                listed(911, path, "schedule", "failure", "", HEAD),
                listed(910, "nightly.yml@refs/heads/main", "schedule", "success", "", HEAD),
            ]}),
        );
        f.json(
            &format!("{API}/runs/910/jobs?limit=50&page=1"),
            json!({"total_count": 2, "jobs": [job(50, "everything / plan", "success"), job(51, "everything / crate (ubuntu-latest)", "success")]}),
        );
        f.json(
            &format!("{API}/runs/911/jobs?limit=50&page=1"),
            json!({"total_count": 2, "jobs": [job(60, "everything / plan", "success"), job(61, "everything / app dyno (macos-latest)", "failure")]}),
        );
        f.log(50, &foundation_scope("crate (ubuntu-latest)"));
        f.log(60, "plan scope: none\n");
        f.log(61, "boom\n");
        let mut c = Client::new(&mut f, "https://gitea.invalid", "decryp7/paddock", "t");
        newest_night(&mut c, false)
            .map_err(|u| u.why)
            .map(|n| n.map(|(r, jobs)| (r.id, failed_jobs(&jobs))))
    };
    assert_eq!(
        weekly("weekly-apps.yml@refs/heads/main").unwrap(),
        Some((910, vec![])),
        "the weekly run is no night"
    );
    assert_eq!(
        weekly("nightly.yml@refs/heads/main").unwrap().map(|(id, _)| id),
        Some(911),
        "positive control: the same run under the nightly's name is the newest nightly"
    );
}
