// ci-runs-reader: the tests serve recorded runs through the one Gitea reader; no pass/fail verdict on a commit
//! The report of two recorded runs (13480 passed, 13367 failed), and of the first one with changed jobs.

use super::model::Micros;
use super::read::{Place, report};
use super::report::{Cause, FailedTest, Holder, Job, JobAt, Kind, OtherWork, Outcome, Report, RunOutcome, WaitedFor};
use crate::ci_runs::client::Client;
use crate::ci_runs::testutil::Fake;
use crate::run_settings::Settings;
use paddock_run::mask::Secrets;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The recordings that these tests read, below `tests/fixtures/runs`.
pub(crate) const PAGE_SHAPES: [&str; 2] = ["run-page-passed", "run-page-failed"];
const PASSED: u64 = 13480;
const FAILED: u64 = 13367;
const S: Micros = 1_000_000;
const SERVER: &str = "https://gitea.invalid";
const API: &str = "https://gitea.invalid/api/v1/repos/example/paddock";

fn folder(run: u64) -> PathBuf {
    let shape = PAGE_SHAPES[usize::from(run == FAILED)];
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/runs").join(shape)
}

/// The recorded server of `run`, with its jobs after `edit`.
fn server(run: u64, edit: impl Fn(&mut Vec<Value>)) -> Fake {
    let dir = folder(run);
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap();
    let mut f = Fake::from_dir(&dir, "example/paddock");
    let mut jobs: Value = serde_json::from_str(&read(&format!("jobs-{run}.json"))).unwrap();
    let sha = jobs["jobs"][0]["head_sha"].as_str().unwrap().to_string();
    edit(jobs["jobs"].as_array_mut().unwrap());
    jobs["total_count"] = jobs["jobs"].as_array().unwrap().len().into();
    f.json(&format!("{API}/actions/runs/{run}/jobs?limit=50&page=1"), jobs.clone());
    f.json(&format!("{API}/actions/jobs?limit=50&page=1"), jobs);
    f.file(&format!("{API}/raw/.gitea/workflows/ci.yml?ref={sha}"), &read("workflow.yml"));
    f
}

fn ask(f: &mut Fake, run: u64) -> Report {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let settings = Settings::read(&root).unwrap();
    let place = Place {
        server: SERVER,
        repo: "example/paddock",
        settings: &settings,
        secrets: Secrets::default(),
        now: 1_798_550_000 * S,
    };
    report(&mut Client::new(f, SERVER, "example/paddock", "t"), place, run).unwrap()
}

fn job_name<'r>(r: &'r Report, at: &JobAt) -> &'r str {
    r.jobs[at.0].name.as_str()
}

/// The parts of the time, in seconds.
fn parts(r: &Report) -> Vec<(String, i64)> {
    let time = r.time.as_ref().unwrap();
    assert_eq!(time.left_over(), 0, "every second has its part");
    let name = |k: &Kind| match k {
        Kind::Work(k) => k.as_str().to_string(),
        k => format!("{k:?}"),
    };
    time.parts.iter().map(|p| (name(&p.kind), p.took / S)).collect()
}

fn named(parts: &[(&str, i64)]) -> Vec<(String, i64)> {
    parts.iter().map(|(k, s)| ((*k).to_string(), *s)).collect()
}

#[test]
fn a_run_that_passed_says_where_its_time_went() {
    let mut f = server(PASSED, |_| {});
    let r = ask(&mut f, PASSED);
    assert_eq!(r.outcome().words(), "Passed, 3 tests could not look");
    assert_eq!(r.ended(), Ok(1_798_543_045 * S));
    let chain = r.chain.as_ref().unwrap();
    let links: Vec<(&str, &Cause)> = chain.links.iter().map(|l| (job_name(&r, &l.job), &l.cause)).collect();
    assert_eq!(
        links,
        [
            ("plan (affected projects)", &Cause::First),
            ("paddock-dev (windows-latest)", &Cause::Needed(JobAt(0)))
        ]
    );
    assert_eq!(chain.ran_on, 0);
    let time = r.time.as_ref().unwrap();
    assert_eq!(time.length, 1321 * S, "from 10:55:24 to 11:17:25");
    assert_eq!(
        parts(&r),
        named(&[
            ("setup", 461),
            ("compile", 306),
            ("WaitedForJob", 216),
            ("Other", 159),
            ("test", 152),
            ("records", 20),
            ("WaitedForMachine", 4)
        ])
    );
    // The wait inside the last job, for the tool that another job of this run built.
    let waits = r.jobs[chain.links[1].job.0].waits.as_ref().unwrap();
    let [wait] = waits.as_slice() else { panic!("{waits:?}") };
    let WaitedFor::Other(OtherWork {
        held_by: Ok(Holder::Job(at)),
        ..
    }) = &wait.on
    else {
        panic!("{wait:?}")
    };
    assert_eq!(job_name(&r, at), "dev-tool-prebuild (windows-latest)");
    assert_eq!(r.failures, Ok(Vec::new()));
    let again = r.repeat.as_ref().unwrap();
    assert_eq!(again.command.as_ref().unwrap().as_str(), "./dev land refactor/old-landing-out");
    let tools = again.tools.as_ref().unwrap();
    let nodes = tools.iter().map(|t| {
        let node = t.versions.iter().find(|(name, _)| name.as_str() == "node").unwrap();
        (t.machine.as_str(), node.1.as_ref().unwrap().as_str())
    });
    assert_eq!(
        nodes.collect::<Vec<_>>(),
        [("runner-1", "v24.19.0"), ("runner-2", "v24.22.0"), ("runner-3", "v24.15.0")]
    );
    let left_out = r.jobs.iter().find(|j| matches!(j.outcome, Outcome::DidNotRun(_))).unwrap();
    let Outcome::DidNotRun(Ok(why)) = &left_out.outcome else {
        panic!("{left_out:?}")
    };
    assert_eq!(why.as_str(), "the plan left it out: the change does not reach it");
}

#[test]
fn a_run_that_failed_ends_its_chain_at_the_first_failure() {
    let mut f = server(FAILED, |_| {});
    // The message of the commit that the run tested.
    let message = "Merge feat/no-clock-gates (5a8c770cb) into trial of origin/main\n\nPaddock-Member: feat/no-clock-gates\n\
                   Paddock-Sync-Sha: 5a8c770cbdcdb2651f4bd82411fb6f83100ab283\nPaddock-Trial-Activate: dyno,pitcrew,pitwall,spotter\n";
    let url = format!("{API}/git/commits/c42adc27cdca27851369f6c906a549b3a486096c");
    f.json(&url, json!({"commit": {"message": message}}));
    let r = ask(&mut f, FAILED);
    assert_eq!(r.outcome(), RunOutcome::Other(Outcome::Failed));
    // It is a trial: its plan needs everything, and only its log names the commit that it was compared with.
    assert_eq!(r.run.compared_with, Err("its plan names no commit that it compared with".into()));
    assert_eq!(
        r.repeat.as_ref().unwrap().command.as_ref().unwrap().as_str(),
        "./dev ci dispatch ci.yml --trial feat/no-clock-gates --onto origin/main --activate dyno,pitcrew,pitwall,spotter --max 2h"
    );
    let tests = r.failures.as_ref().unwrap().iter().map(|f| f.tests.as_ref().unwrap());
    let flaky: Vec<&FailedTest> = tests.flat_map(|t| &t.flaky).collect();
    let [flaky] = flaky.as_slice() else { panic!("{flaky:?}") };
    assert!(flaky.name.as_str().starts_with("dyno-agent disk::centre::tests::"), "{flaky:?}");
    assert!(flaky.said[0].as_str().contains(".rs:"), "what it said at the first try: {flaky:?}");
    let red: Vec<&str> = r
        .jobs
        .iter()
        .filter(|j| j.outcome == Outcome::Failed)
        .map(|j| j.name.as_str())
        .collect();
    assert_eq!(
        red,
        [
            "paddock-dev (windows-latest)",
            "paddock-dev (macos-latest)",
            "app dyno (windows-latest)"
        ]
    );
    let chain = r.chain.as_ref().unwrap();
    let links: Vec<&str> = chain.links.iter().map(|l| job_name(&r, &l.job)).collect();
    assert_eq!(links, ["plan (affected projects)", "paddock-dev (macos-latest)"]);
    let failures: Vec<&str> = r.failures.as_ref().unwrap().iter().map(|f| job_name(&r, &f.job)).collect();
    assert_eq!(failures, red);
    assert_eq!(chain.ran_on, 1667 * S, "the other jobs ran on after it");
    assert_eq!(
        parts(&r),
        named(&[
            ("test", 232),
            ("setup", 213),
            ("compile", 165),
            // 87 s of it in the job itself, whose Clippy found every processor in use.
            ("WaitedForMachine", 94),
            ("Other", 52),
            ("records", 13)
        ])
    );
}

/// The page is made while the run is still going: its own job is open, and says nothing of the others.
#[test]
fn the_job_that_makes_the_page_may_still_run() {
    let page = json!({"id": 999_999, "run_id": PASSED, "name": crate::ci_runs::client::PAGE_JOB, "status": "in_progress", "conclusion": null,
        "runner_name": "runner-1", "created_at": "2026-12-29T11:17:26Z", "started_at": "2026-12-29T11:17:30Z", "completed_at": null, "steps": []});
    let mut f = server(PASSED, |jobs| jobs.push(page.clone()));
    let r = ask(&mut f, PASSED);
    assert_eq!(r, ask(&mut server(PASSED, |_| {}), PASSED));
}

/// `change` made to the job of the last link.
fn with_last(change: impl Fn(&mut Value)) -> Report {
    let edit = |jobs: &mut Vec<Value>| {
        let last = jobs.iter_mut().find(|j| j["name"] == "paddock-dev (windows-latest)").unwrap();
        change(last);
    };
    ask(&mut server(PASSED, edit), PASSED)
}

#[test]
fn a_run_with_another_open_job_is_never_passed() {
    let r = with_last(|j| {
        j["status"] = json!("in_progress");
        j["conclusion"] = Value::Null;
        j["completed_at"] = Value::Null;
    });
    assert_eq!(r.outcome(), RunOutcome::Other(Outcome::Open));
    let why = r.ended().unwrap_err();
    assert_eq!(why.as_str(), "paddock-dev (windows-latest) is not over yet");
    assert!(r.chain.is_err() && r.time.is_err(), "{:?} {:?}", r.chain, r.time);
}

#[test]
fn a_run_with_a_cancelled_job_is_never_passed() {
    let r = with_last(|j| j["conclusion"] = json!("cancelled"));
    assert_eq!(r.outcome(), RunOutcome::Other(Outcome::Cancelled));
}

/// A job that no machine ever took: the server gave up on it, with no start and no end.
#[test]
fn a_run_with_a_job_that_never_reported_is_never_passed() {
    let r = with_last(|j| {
        j["status"] = json!("queued");
        j["conclusion"] = Value::Null;
        for key in ["started_at", "completed_at"] {
            j[key] = Value::Null;
        }
        j["runner_name"] = json!("");
        j["steps"] = json!([]);
    });
    assert_eq!(r.outcome(), RunOutcome::Other(Outcome::Open));
    let r = with_last(|j| j["conclusion"] = json!("a_new_word"));
    assert!(matches!(r.outcome(), RunOutcome::Other(Outcome::NotKnown(_))), "{:?}", r.outcome());
}

/// Everything is read once: each address at most one time, and one log for each job that ran.
#[test]
fn a_report_asks_for_everything_once() {
    for (run, ran) in [(PASSED, 19), (FAILED, 31)] {
        let mut f = server(run, |_| {});
        ask(&mut f, run);
        let mut asked = f.requested().to_vec();
        let logs = asked.iter().filter(|u| u.ends_with("/logs")).count();
        let all = asked.len();
        asked.sort();
        let twice: Vec<&String> = asked.windows(2).filter(|w| w[0] == w[1]).map(|w| &w[0]).collect();
        assert_eq!((logs, twice), (ran, Vec::<&String>::new()), "{asked:#?}");
        println!("{run}: {all} requests");
    }
}

/// A commit message of characters that nobody sees is no title.
#[test]
fn an_unseen_title_is_not_known() {
    let mut f = server(FAILED, |_| {});
    let sha = "c42adc27cdca27851369f6c906a549b3a486096c";
    let url = format!("{API}/git/commits/{sha}");
    f.json(&url, json!({"sha": sha, "commit": {"message": "Merge a into b\n\nand more"}}));
    assert_eq!(ask(&mut f, FAILED).run.title.unwrap().as_str(), "Merge a into b");
    f.json(&url, json!({"sha": sha, "commit": {"message": "\u{200b}\u{202e}"}}));
    let why = ask(&mut f, FAILED).run.title.unwrap_err();
    assert!(why.as_str().contains("nobody sees"), "{why}");
}

/// What can't be read is said at its place, and the rest of the report stands.
#[test]
fn what_cannot_be_read_is_said_and_never_taken_for_nothing() {
    let mut f = server(PASSED, |_| {});
    let sha = "7b7cbd21cb97933aca86a3e71c07f7cb584596bc";
    f.remove_json(&format!("{API}/raw/.gitea/workflows/ci.yml?ref={sha}"));
    f.error(&format!("{API}/actions/jobs?limit=50&page=1"), "the server is away");
    f.fail(94593, "cut off");
    let r = ask(&mut f, PASSED);
    let last = r.jobs.iter().find(|j| j.name.as_str() == "paddock-dev (windows-latest)").unwrap();
    assert!(
        last.needs.as_ref().is_err_and(|w| w.as_str().contains("no such file")),
        "{:?}",
        last.needs
    );
    assert!(
        last.waits.as_ref().is_err_and(|w| w.as_str().contains("cut off")),
        "{:?}",
        last.waits
    );
    let logs = &r.not_measured.as_ref().unwrap().logs;
    assert_eq!((logs.read, logs.of), (18, 19));
    assert_ne!(r.outcome(), RunOutcome::Passed);
}

/// A log that stops in the middle of its tests says so beside its last line; a whole one says nothing of the kind.
#[test]
fn a_log_that_was_cut_says_so() {
    let cut = |f: &mut Fake| {
        let r = ask(f, PASSED);
        let of = |j: &Job| Some((j.name.to_string(), j.last_line.as_ref().ok()?.as_ref()?.cut.clone()?.to_string()));
        r.jobs.iter().filter_map(of).collect::<Vec<_>>()
    };
    let mut f = server(PASSED, |_| {});
    assert_eq!(cut(&mut f), [], "every log of it is whole");
    let log = std::fs::read_to_string(folder(PASSED).join("log-94593.txt")).unwrap();
    let (before, _) = log.rsplit_once("Summary").unwrap();
    f.log(94593, before);
    let found = cut(&mut f);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, "paddock-dev (windows-latest)");
    assert!(!found[0].1.is_empty());
}

/// The tool that the last job waited for was built by a job of another run, which stands only in the server's list of all jobs.
#[test]
fn a_job_of_another_run_that_held_the_machine_is_named() {
    let is_holder = |j: &Value| j["name"] == "dev-tool-prebuild (windows-latest)";
    let mut f = server(PASSED, |jobs| jobs.retain(|j| !is_holder(j)));
    let url = format!("{API}/actions/jobs?limit=50&page=1");
    let all = std::fs::read_to_string(folder(PASSED).join(format!("jobs-{PASSED}.json"))).unwrap();
    let mut all: Value = serde_json::from_str(&all).unwrap();
    let holder = all["jobs"].as_array_mut().unwrap().iter_mut().find(|j| is_holder(j)).unwrap();
    holder["run_id"] = json!(13479);
    f.json(&url, all);
    let r = ask(&mut f, PASSED);
    let last = r.jobs.iter().find(|j| j.name.as_str() == "paddock-dev (windows-latest)").unwrap();
    let held = &last.waits.as_ref().unwrap()[0].on;
    let WaitedFor::Other(OtherWork {
        held_by: Ok(Holder::OtherRun { run, job }),
        ..
    }) = held
    else {
        panic!("{held:?}")
    };
    assert_eq!((*run, job.as_str()), (13479, "dev-tool-prebuild (windows-latest)"));
}

/// A run whose workflow calls another file: that one is read too, and its jobs stand in the chain.
#[test]
fn the_files_that_a_workflow_calls_are_read_too() {
    const NIGHT: &str = "jobs:
  gate:
    runs-on: linux
    steps: []
  all:
    name: everything
    needs: gate
    uses: ./.gitea/workflows/part.yml
";
    const PART: &str = "jobs:
  build:
    runs-on: linux
    steps: []
";
    let at = |minute: u32| format!("2026-12-29T10:{minute:02}:00Z");
    let job = |id: u64, name: &str, runner: &str, [made, from, to]: [u32; 3]| {
        json!({"id": id, "run_id": 5, "head_sha": "ab12", "name": name, "status": "completed", "conclusion": "success", "runner_name": runner,
            "created_at": at(made), "started_at": at(from), "completed_at": at(to), "steps": []})
    };
    let jobs = json!({"total_count": 3, "jobs": [
        job(1, "gate", "box", [0, 0, 2]), job(2, "everything", "", [0, 2, 9]), job(3, "build", "box", [2, 3, 9]),
    ]});
    let mut f = Fake::default();
    f.json(
        &format!("{API}/actions/runs/5"),
        json!({"id": 5, "path": "night.yml@refs/heads/main", "event": "schedule", "status": "completed", "conclusion": "success",
            "head_sha": "ab12", "head_branch": "main", "created_at": at(0), "started_at": at(0), "completed_at": at(9), "run_attempt": 1}),
    );
    f.json(&format!("{API}/actions/runs/5/jobs?limit=50&page=1"), jobs.clone());
    f.json(&format!("{API}/actions/jobs?limit=50&page=1"), jobs);
    f.file(&format!("{API}/raw/.gitea/workflows/night.yml?ref=ab12"), NIGHT);
    f.file(&format!("{API}/raw/.gitea/workflows/part.yml?ref=ab12"), PART);
    f.log(1, "2026-12-29T10:00:01.0000000Z a\n");
    f.log(3, "2026-12-29T10:03:01.0000000Z b\n");
    let r = ask(&mut f, 5);
    let links: Vec<&str> = r.chain.as_ref().unwrap().links.iter().map(|l| job_name(&r, &l.job)).collect();
    assert_eq!(links, ["gate", "build"], "{:?}", r.jobs);
    assert_eq!(r.time.as_ref().unwrap().length, 9 * 60 * S);
    f.remove_json(&format!("{API}/raw/.gitea/workflows/part.yml?ref=ab12"));
    let r = ask(&mut f, 5);
    let build = r.jobs.iter().find(|j| j.name.as_str() == "build").unwrap();
    let why = build.needs.as_ref().unwrap_err();
    assert!(why.as_str().contains("part.yml can't be read"), "{why}");
}
