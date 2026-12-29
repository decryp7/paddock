// ci-runs-reader: the tests serve recorded runs through the one Gitea reader; no pass/fail verdict on a commit
//! The two runs are the recorded ones of the page. In 13367 other jobs ran than in 13480, and two of those that both ran failed there.

use super::compare::{BACK, Compared, Comparison, Same, earlier};
use super::read_tests::{PASSED, SERVER, server};
use crate::ci_runs::client::{Client, RunInfo, WholeJob};
use crate::ci_runs::testutil::Fake;
use serde_json::{Value, json};
use std::path::Path;

const API: &str = "https://gitea.invalid/api/v1/repos/example/paddock/actions";
const FAILED: u64 = 13367;
const S: i64 = 1_000_000;

fn list(page: u32) -> String {
    format!("{API}/workflows/ci.yml/runs?status=success&limit=50&page={page}")
}

/// What the server said of `run`: the run itself (`run`) or its `jobs`.
fn recorded(what: &str, run: u64) -> Value {
    let shape = if run == PASSED { "run-page-passed" } else { "run-page-failed" };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/runs").join(shape);
    serde_json::from_str(&std::fs::read_to_string(dir.join(format!("{what}-{run}.json"))).unwrap()).unwrap()
}

fn jobs_at(run: u64) -> String {
    format!("{API}/runs/{run}/jobs?limit=50&page=1")
}

/// The recorded run 13480 under the number `id`, as the server's list has it.
fn listed(id: u64) -> Value {
    let mut run = recorded("run", PASSED);
    run["id"] = id.into();
    run
}

fn answer(f: &mut Fake, runs: &[Value]) {
    f.json(&list(1), json!({"total_count": runs.len(), "workflow_runs": runs}));
}

/// A server that has the jobs of both runs.
fn both() -> Fake {
    let mut f = server(PASSED, |_| {});
    f.json(&format!("{API}/runs/{FAILED}"), recorded("run", FAILED));
    f.json(&jobs_at(FAILED), recorded("jobs", FAILED));
    f
}

/// The recorded run `run`, as if it had been made after every other one.
fn own(f: &mut Fake, run: u64) -> (RunInfo, Vec<WholeJob>) {
    let mut c = Client::new(f, SERVER, "example/paddock", "t");
    let mut info = c.run(run).unwrap().unwrap();
    info.id = 20_000;
    (info, c.run_jobs(run).unwrap().unwrap())
}

fn compared(f: &mut Fake, (run, jobs): &(RunInfo, Vec<WholeJob>)) -> Result<Compared, String> {
    earlier(&mut Client::new(f, SERVER, "example/paddock", "t"), run, jobs)
}

fn with(f: &mut Fake, own: &(RunInfo, Vec<WholeJob>)) -> Comparison {
    match compared(f, own) {
        Ok(Compared::With(c)) => c,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_run_with_the_same_jobs_is_compared_job_by_job_the_largest_difference_first() {
    let mut f = both();
    let mut own = own(&mut f, PASSED);
    for (name, by) in [("gitleaks (secret scan)", -40 * S), ("crate (windows-latest)", 90 * S)] {
        let job = own.1.iter_mut().find(|j| j.times.name == name).unwrap();
        job.times.completed = job.times.completed.map(|at| at + by);
    }
    let run = listed(PASSED);
    answer(&mut f, &[run]);
    let c = with(&mut f, &own);
    assert_eq!(c.run, PASSED);
    // From 10:55:20 to the end of paddock-dev on Windows, 11:17:25; both were made at the same moment here.
    let Same::Run(Some(here), Some(there)) = c.same else {
        panic!("{:?}", c.same);
    };
    assert_eq!(
        (here, c.made),
        (there, own.0.created_at.parse::<jiff::Timestamp>().ok().map(|t| t.as_microsecond()))
    );
    assert!((21 * 60 * S..24 * 60 * S).contains(&here), "{here}");
    let said: Vec<_> = c.jobs.iter().take(3).map(|p| (p.job.as_str(), p.longer() / S)).collect();
    assert_eq!(said[..2], [("crate (windows-latest)", 90), ("gitleaks (secret scan)", -40)]);
    assert_eq!(said[2].1, 0);
    assert_eq!((c.jobs.len(), c.without.len()), (19, 0), "the job that was skipped is in neither");
    assert_eq!(c.jobs[0].took.1, 459 * S);
}

#[test]
fn the_longest_job_is_compared_alone_when_other_jobs_ran() {
    let mut f = both();
    let own = own(&mut f, FAILED);
    let run = listed(PASSED);
    answer(&mut f, &[run]);
    let c = with(&mut f, &own);
    assert_eq!((c.run, c.same), (PASSED, Same::LongestJob));
    // paddock-dev on Windows took longer still, but it failed.
    let said: Vec<_> = c.jobs.iter().map(|p| (p.job.as_str(), p.took)).collect();
    assert_eq!(said, [("crate (windows-latest)", (1940 * S, 459 * S))]);
}

#[test]
fn a_job_that_was_skipped_makes_no_run_a_different_one() {
    let mut f = both();
    let mut own = own(&mut f, PASSED);
    let all = own.1.len();
    own.1.retain(|j| !j.times.name.starts_with("app "));
    assert_eq!(own.1.len(), all - 1);
    answer(&mut f, &[listed(PASSED)]);
    assert!(matches!(with(&mut f, &own).same, Same::Run(..)));
}

#[test]
fn two_jobs_of_one_name_are_never_taken_for_the_longest_one() {
    let mut f = both();
    let own = own(&mut f, FAILED);
    let mut jobs = recorded("jobs", PASSED);
    let twin = jobs["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["name"] == "crate (windows-latest)")
        .unwrap()
        .clone();
    jobs["jobs"].as_array_mut().unwrap().push(twin);
    jobs["jobs"].as_array_mut().unwrap().last_mut().unwrap()["id"] = 99_999.into();
    jobs["total_count"] = jobs["jobs"].as_array().unwrap().len().into();
    f.json(&jobs_at(PASSED), jobs);
    answer(&mut f, &[listed(PASSED)]);
    assert_eq!(compared(&mut f, &own), Ok(Compared::NoneFits(1)));
}

#[test]
fn a_job_that_failed_here_is_named_and_its_time_is_not_compared() {
    let mut f = both();
    let own = own(&mut f, FAILED);
    // An earlier run with the same jobs, all green.
    let mut green = recorded("jobs", FAILED);
    for j in green["jobs"].as_array_mut().unwrap() {
        j["conclusion"] = "success".into();
    }
    f.json(&jobs_at(FAILED), green);
    let run = listed(FAILED);
    answer(&mut f, &[run]);
    let c = with(&mut f, &own);
    assert!(matches!(c.same, Same::Run(..)));
    assert_eq!(
        c.without,
        [
            "app dyno (windows-latest)",
            "paddock-dev (macos-latest)",
            "paddock-dev (windows-latest)"
        ]
    );
    assert_eq!(c.jobs.len() + 3, own.1.len());
}

#[test]
fn only_earlier_green_runs_of_this_workflow_are_looked_at_and_five_at_most() {
    let mut f = both();
    let own = own(&mut f, FAILED);
    let odd = |id: u64, key: &str, value: &str| {
        let mut run = listed(id);
        run[key] = value.into();
        run
    };
    let mut runs = vec![
        listed(20_001),
        odd(19_999, "conclusion", "failure"),
        odd(19_998, "status", "in_progress"),
        odd(19_997, "path", "debrief.yml@refs/heads/main"),
    ];
    let good = 14_000..14_000 + BACK as u64 + 1;
    runs.extend(good.clone().rev().map(listed));
    // None of them has a job of this run, but for the oldest, which is one too far back.
    let mut others = recorded("jobs", PASSED);
    for j in others["jobs"].as_array_mut().unwrap() {
        j["name"] = format!("other {}", j["name"]).into();
    }
    for id in good.clone() {
        let jobs = if id == good.start {
            recorded("jobs", PASSED)
        } else {
            others.clone()
        };
        f.json(&jobs_at(id), jobs);
    }
    answer(&mut f, &runs);
    assert_eq!(compared(&mut f, &own), Ok(Compared::NoneFits(BACK)));
}

#[test]
fn a_run_that_was_started_again_has_no_length() {
    let mut f = both();
    let own = own(&mut f, PASSED);
    let mut run = listed(PASSED);
    run["run_attempt"] = 2.into();
    answer(&mut f, &[run]);
    assert!(matches!(with(&mut f, &own).same, Same::Run(Some(_), None)));
}

#[test]
fn a_run_whose_tests_were_chosen_by_hand_is_compared_with_none() {
    // The server knows no list of its runs: asking for it would be an error.
    let mut f = both();
    let mut own = own(&mut f, PASSED);
    own.0.path = "run-test.yml@refs/heads/x".into();
    assert_eq!(compared(&mut f, &own), Ok(Compared::ByHand));
}

#[test]
fn what_the_server_does_not_say_is_an_error_and_not_none() {
    let mut f = both();
    let own = own(&mut f, PASSED);
    assert!(compared(&mut f, &own).unwrap_err().contains("no workflow ci.yml"));
    let run = listed(14_000);
    answer(&mut f, &[run]);
    assert!(compared(&mut f, &own).unwrap_err().contains("jobs of run 14000"));
}

#[test]
fn a_run_older_than_the_pages_that_are_read_is_said_and_the_end_of_the_list_is_none() {
    let mut f = both();
    let mut own = own(&mut f, PASSED);
    own.0.id = 100;
    let full: Vec<Value> = (0..50).map(|n| listed(15_000 + n)).collect();
    for page in 1..=4 {
        f.json(&list(page), json!({"total_count": 500, "workflow_runs": full}));
    }
    assert!(
        compared(&mut f, &own)
            .unwrap_err()
            .contains("only the newest 200 green runs of ci.yml")
    );
    f.json(&list(3), json!({"total_count": 101, "workflow_runs": full[..1]}));
    assert_eq!(compared(&mut f, &own), Ok(Compared::NoneFits(0)));
}
