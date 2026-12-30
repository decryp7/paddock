// ci-runs-reader: the tests serve recorded runs through the one Gitea reader; no pass/fail verdict on a commit
//! The report of two recorded runs (13480 passed, 13367 failed), and of the first one with changed jobs.

use super::facts;
use super::model::Micros;
use super::read::{Place, raw, report};
use super::report::{Cause, FailedTest, Holder, Job, JobAt, Kind, OtherWork, Outcome, Report, RunOutcome, WaitedFor};
use crate::ci_runs::client::Client;
use crate::ci_runs::dispatch::{RunKind, new_dispatch_id};
use crate::ci_runs::testutil::Fake;
use crate::run_settings::Settings;
use paddock_run::mask::Secrets;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The recordings that these tests read, below `tests/fixtures/runs`.
pub(crate) const PAGE_SHAPES: [&str; 2] = ["run-page-passed", "run-page-failed"];
pub(crate) const PASSED: u64 = 13480;
const FAILED: u64 = 13367;
const S: Micros = 1_000_000;
pub(crate) const SERVER: &str = "https://gitea.invalid";
const API: &str = "https://gitea.invalid/api/v1/repos/example/paddock";

fn folder(run: u64) -> PathBuf {
    let shape = PAGE_SHAPES[usize::from(run == FAILED)];
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/runs").join(shape)
}

/// The recorded server of `run`, with its jobs after `edit`.
pub(crate) fn server(run: u64, edit: impl Fn(&mut Vec<Value>)) -> Fake {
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

/// What `of` says at the place that every test here uses.
pub(crate) fn with_place<T>(of: impl FnOnce(Place<'_>) -> Result<T, String>) -> T {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let settings = Settings::read(&root).unwrap();
    of(Place {
        server: SERVER,
        repo: "example/paddock",
        settings: &settings,
        secrets: Secrets::default(),
        now: 1_798_550_000 * S,
    })
    .unwrap()
}

fn ask(f: &mut Fake, run: u64) -> Report {
    with_place(|place| report(&mut Client::new(f, SERVER, place.repo, "t"), place, run))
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
    assert_eq!(r.outcome().words(), "Passed, 3 tests could not check what they are for");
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
    let compile = time.parts.iter().find(|p| p.kind == Kind::Work("compile".into())).unwrap();
    assert_eq!(
        (compile.longest_step.clone(), compile.longest_took.clone()),
        (Some("Clippy".into()), Ok(Some(153_486_000))),
        "its own time, not the 306 s of all that was compiled"
    );
    for part in &time.parts {
        let took = part.longest_took.clone().unwrap();
        assert_eq!(took.is_some(), part.longest_step.is_some(), "{part:?}");
        assert!(took.is_none_or(|t| t > 0 && t <= part.took), "{part:?}");
    }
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

/// What the page says of who decided, and why no chain is known.
fn decided(r: &Report) -> (String, String) {
    let why = r.chain.as_ref().map(|_| ()).unwrap_err();
    (super::page::sentence(r).as_str().into(), why.as_str().into())
}

/// The recorded jobs of `run`, where `change` is made to the one named `name`.
fn with_job(run: u64, name: &str, change: impl Fn(&mut Value)) -> Report {
    let edit = |jobs: &mut Vec<Value>| change(jobs.iter_mut().find(|j| j["name"] == name).unwrap());
    ask(&mut server(run, edit), run)
}

/// Another one than the page would name may have decided, so it names none.
#[test]
fn a_job_that_may_have_decided_and_is_not_in_the_times_leaves_no_chain() {
    let passed = "Finished in 22.0 min. Passed, 3 tests could not check what they are for.";
    for (key, value, why) in [
        ("started_at", Value::Null, "the server gives no start"),
        ("runner_name", json!(""), "the server names no machine"),
    ] {
        let last = "paddock-dev (windows-latest)";
        let r = with_job(PASSED, last, |j| j[key] = value.clone());
        assert_eq!(decided(&r), (passed.into(), format!("{last}: {why}")));
        assert!(r.time.is_err(), "{:?}", r.time);
        // One that ended before the last one did not decide.
        let r = with_job(PASSED, "crate (macos-latest)", |j| j[key] = value.clone());
        assert_eq!(chain(&r).last().unwrap().0, last);
        // The first job, which that last one needs.
        let plan = "plan (affected projects)";
        let r = with_job(PASSED, plan, |j| j[key] = value.clone());
        assert_eq!(chain(&r), [(last, format!("not known: {plan}: {why}"))]);
    }
}

/// A job of a chain that needs several ones waited for the last of them, so only what is missing of that one makes the cause unknown.
#[test]
fn a_chain_goes_past_a_missing_job_that_nobody_waited_for() {
    let run = 12350;
    let whole = listed(run);
    let links = &whole.chain.as_ref().unwrap().links;
    let end = |j: &JobAt| whole.jobs[j.0].ended.clone().unwrap();
    let needed = |l: &super::report::Link| {
        let mut needs = whole.jobs[l.job.0].needs.clone().unwrap();
        needs.retain(|n| end(n).is_some() && whole.jobs[n.0].machine.as_ref().is_ok_and(Option::is_some));
        needs.sort_by_key(end);
        needs
    };
    // One that ended before the last of them, and that no other link waited for either.
    let beside = |of: &[JobAt]| {
        let on_the_chain = |n: &JobAt| links.iter().any(|l| l.job == *n);
        of.iter().copied().find(|n| !on_the_chain(n) && end(n) < end(&of[of.len() - 1]))
    };
    let several = links.iter().map(needed).collect::<Vec<_>>();
    let (earlier, last) = several.iter().find_map(|n| Some((beside(n)?, n[n.len() - 1]))).unwrap();
    let without = |at: &JobAt| {
        let id = whole.jobs[at.0].id;
        let edit = |all: &mut Value| {
            let jobs = all["jobs"].as_array_mut().unwrap();
            jobs.iter_mut().find(|j| j["id"] == id).unwrap()["runner_name"] = json!("");
        };
        chain(&ask(&mut lists(run, edit), run))
            .into_iter()
            .map(|(_, why)| why)
            .collect::<Vec<_>>()
    };
    let all: Vec<String> = chain(&whole).into_iter().map(|(_, why)| why).collect();
    assert_eq!(without(&earlier), all);
    let why = format!("not known: {}: the server names no machine", job_name(&whole, &last));
    assert_eq!(without(&last)[0], why);
}

#[test]
fn a_job_that_may_have_failed_first_leaves_no_chain() {
    let whole = ask(&mut server(FAILED, |_| {}), FAILED);
    let first = chain(&whole).last().unwrap().0.to_string();
    let red = "Failed, and how long it took is not known. ";
    let said = |r: &Report| {
        let (sentence, why) = decided(r);
        assert!(sentence.starts_with(red) && sentence.ends_with(" jobs failed."), "{sentence}");
        why
    };
    // A name that its file does not have: whether it may fail is not known.
    let why = said(&with_job(FAILED, &first, |j| j["name"] = json!("a job of no file")));
    assert!(
        why.starts_with("a job of no file: it failed, and whether it may is not known: "),
        "{why}"
    );
    let why = said(&with_job(FAILED, &first, |j| j["started_at"] = Value::Null));
    assert_eq!(why, format!("{first}: the server gives no start"));
    let why = said(&with_job(FAILED, &first, |j| j["conclusion"] = json!("a_new_word")));
    assert_eq!(
        why,
        format!("{first}: it may have failed first, for how it ended is not known: the server calls it \"a_new_word\"")
    );
    // One that failed later was not the first, whatever is missing of it.
    let end = |j: &Job| j.ended.clone().unwrap();
    let later = whole
        .jobs
        .iter()
        .filter(|j| j.outcome == Outcome::Failed)
        .max_by_key(|j| end(j))
        .unwrap();
    let r = with_job(FAILED, later.name.as_str(), |j| j["name"] = json!("a job of no file"));
    assert_eq!(chain(&r).last().unwrap().0, first);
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
        let of_all_runs: Vec<&String> = asked.iter().filter(|u| u.contains("/actions/jobs?limit")).collect();
        assert_eq!(of_all_runs, Vec::<&String>::new(), "{run}: its own jobs explain every wait");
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
    // The sums that stand before the cut are not all of its tests.
    let r = ask(&mut f, PASSED);
    let of_cut = r.jobs.iter().find(|j| j.id == 94593).unwrap();
    assert_eq!(of_cut.tests.as_ref().unwrap_err().as_str(), found[0].1);
    assert_eq!(found[0].0, "paddock-dev (windows-latest)");
    assert!(!found[0].1.is_empty());
}

/// From the server to the page: the waits of the run and of its jobs stand beside those of earlier runs.
#[test]
fn a_run_stands_beside_the_pages_of_earlier_ones_with_its_waits() {
    let mut f = server(PASSED, |_| {});
    let own: Value = serde_json::from_str(&std::fs::read_to_string(folder(PASSED).join(format!("run-{PASSED}.json"))).unwrap()).unwrap();
    let first = ask(&mut f, PASSED);
    let before = [1, 2, 3].map(|n| {
        let mut run = own.clone();
        run["id"] = json!(PASSED - n);
        run
    });
    f.json(
        &format!("{API}/actions/workflows/ci.yml/runs?status=success&limit=50&page=1"),
        json!({"total_count": 3, "workflow_runs": before}),
    );
    for n in 1..=3 {
        let mut page = first.clone();
        page.run.id = PASSED - n;
        let at = format!("{SERVER}/example/paddock/actions/runs/{}/artifacts/run-page.json", PASSED - n);
        f.zip(&at, super::report_file::write(&page).into_bytes());
    }
    let r = ask(&mut f, PASSED);
    let c = r.beside.as_ref().unwrap();
    let waits = r.time.as_ref().unwrap().parts.iter().filter(|p| p.kind == Kind::WaitedForMachine);
    let waited = c.run.as_ref().unwrap().waited.as_ref().unwrap();
    assert_eq!(waited.here, waits.map(|p| p.took).sum::<Micros>());
    assert_eq!((waited.middle, waited.of), (waited.here, 3));

    let ui = r.jobs.iter().find(|j| j.name.as_str().starts_with("ui")).unwrap();
    let (made, ready) = (ui.created.clone().unwrap(), r.ready(ui).unwrap());
    assert!(ready > made, "control: the plan had to end first");
    let held = &c.jobs.iter().find(|p| p.job == ui.name).unwrap().held;
    let began = ui.started.clone().unwrap().unwrap();
    assert_eq!(held.waited.as_ref().unwrap().here, began - ready);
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
    let links: Vec<&str> = r
        .chain
        .as_ref()
        .map(|c| c.links.clone())
        .unwrap_or_default()
        .iter()
        .map(|l| job_name(&r, &l.job))
        .collect();
    assert_eq!(links, ["gate", "build"], "{:?}", r.jobs);
    assert_eq!(r.time.as_ref().unwrap().length, 9 * 60 * S);
    f.remove_json(&format!("{API}/raw/.gitea/workflows/part.yml?ref=ab12"));
    let r = ask(&mut f, 5);
    let build = r.jobs.iter().find(|j| j.name.as_str() == "build").unwrap();
    let why = build.needs.as_ref().unwrap_err();
    assert!(why.as_str().contains("part.yml can't be read"), "{why}");
}

/// The one job of both runs without the step that keeps a record.
#[test]
fn a_job_that_keeps_no_record_is_a_fact_and_a_lost_record_is_named() {
    let of = |r: &Report| {
        let of = r.not_measured.as_ref().unwrap();
        let without: Vec<&str> = of.unrecorded.iter().map(|j| job_name(r, j)).collect();
        let gaps: Vec<String> = of.gaps.iter().map(|g| format!("{}: {}", g.what.as_str(), g.why.as_str())).collect();
        (without.join(", "), (of.records.read, of.records.of), gaps)
    };
    let none = "dev-tool-prebuild (windows-latest)".to_string();
    assert_eq!(of(&ask(&mut server(PASSED, |_| {}), PASSED)), (none.clone(), (18, 18), Vec::new()));
    let mut f = server(PASSED, |_| {});
    f.error(
        &format!("{API}/actions/runs/{PASSED}/artifacts?limit=50&page=1"),
        "the server is away",
    );
    let (without, share, gaps) = of(&ask(&mut f, PASSED));
    assert_eq!((without, share, gaps.len()), (none, (0, 18), 18));
    assert!(
        gaps[0].starts_with("the record of plan (affected projects): ") && gaps[0].contains("the server is away"),
        "{gaps:?}"
    );
}

/// The recorded job list of `run`, without its logs and records. The files of its workflows hold only what they say of each job: its name,
/// condition, needs, and what it calls.
fn lists(run: u64, edit: impl Fn(&mut Value)) -> Fake {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/fixtures/run-page/{run}.json"));
    let mut all: Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    edit(&mut all);
    let mut f = Fake::default();
    let jobs = all["jobs"].as_array().unwrap().clone();
    f.json(&format!("{API}/actions/runs/{run}"), all["run"].clone());
    let near: Vec<Value> = all["near"].as_array().unwrap().iter().chain(&jobs).cloned().collect();
    for (of, all) in [(format!("runs/{run}/jobs"), jobs), ("jobs".into(), near)] {
        for (n, page) in all.chunks(50).enumerate() {
            let url = format!("{API}/actions/{of}?limit=50&page={}", n + 1);
            f.json(&url, json!({"total_count": all.len(), "jobs": page}));
        }
    }
    for (path, text) in all["files"].as_object().unwrap() {
        let sha = all["run"]["head_sha"].as_str().unwrap();
        f.file(&format!("{API}/raw/{path}?ref={sha}"), text.as_str().unwrap());
    }
    f
}

fn listed(run: u64) -> Report {
    ask(&mut lists(run, |_| {}), run)
}

/// The chain: each job with its cause, in words.
fn chain(r: &Report) -> Vec<(&str, String)> {
    let cause = |c: &Cause| match c {
        Cause::First => "first".to_string(),
        Cause::StartedAgain => "started again".into(),
        Cause::NotKnown(why) => format!("not known: {}", why.as_str()),
        Cause::Needed(j) => format!("needed {}", job_name(r, j)),
        Cause::Place { waited, held_by } => {
            let who = match held_by {
                Ok(Holder::Job(j)) => job_name(r, j).to_string(),
                Ok(Holder::OtherRun { run, job }) => format!("{} of run {run}", job.as_str()),
                Err(why) => why.as_str().to_string(),
            };
            format!("{} s for a place: {who}", waited / S)
        }
    };
    r.chain
        .as_ref()
        .unwrap()
        .links
        .iter()
        .map(|l| (job_name(r, &l.job), cause(&l.cause)))
        .collect()
}

/// The nightlies 13148 (red) and 12350 (green): one file is called five times, and each job of it has its own call and its own needs.
#[test]
fn a_job_of_a_file_that_is_called_often_has_its_own_call() {
    let fuzz = |of: &str| format!("fuzz crates/paddock-{of}/fuzz (shard 1)");
    let gate = "gate (main changed since the last green nightly?)".to_string();
    for run in [13148, 12350] {
        let r = listed(run);
        let needs = |name: &str| -> Vec<String> {
            let job = r.jobs.iter().find(|j| j.name.as_str() == name).unwrap();
            job.needs.as_ref().unwrap().iter().map(|n| job_name(&r, n).to_string()).collect()
        };
        for (of, before) in [
            ("ipc", None),
            ("plugin-package", None),
            ("view", Some("ipc")),
            ("archive", Some("plugin-package")),
            ("testplan", Some("view")),
        ] {
            assert_eq!(needs(&format!("fuzz (paddock-{of})")), [fuzz(of)], "{run}: what the call brought");
            let waited: Vec<String> = [gate.clone()].into_iter().chain(before.map(fuzz)).collect();
            assert_eq!(needs(&fuzz(of)), waited, "{run}");
        }
    }
    // The last job of a green night needs them all, so its chain is known to the first.
    let night = listed(12350);
    let plan = "plan (affected projects)";
    let last = "paddock-dev (windows-latest)";
    let want = [
        (gate.as_str(), "first".to_string()),
        (plan, format!("needed {gate}")),
        (last, format!("needed {plan}")),
        ("mark the green nightly", format!("needed {last}")),
    ];
    assert_eq!(chain(&night), want);
}

/// The weekly run 12768 calls one file for four apps, and starts more jobs of it later: nothing tells whose they are.
#[test]
fn calls_that_nothing_tells_apart_are_not_known() {
    let r = listed(12768);
    let calls: Vec<&Job> = r.jobs.iter().filter(|j| j.calls).collect();
    assert_eq!(calls.len(), 4);
    assert!(
        calls
            .iter()
            .all(|j| j.needs.as_ref().is_err_and(|w| w.as_str().contains("can't be told")))
    );
    // It ended with Pitwall, and three calls would be left without a job that ends with them.
    let plan = r.jobs.iter().find(|j| j.id == 91903).unwrap();
    assert!(
        plan.needs
            .as_ref()
            .is_err_and(|w| w.as_str().starts_with("which of several calls brought")),
        "{:?}",
        plan.needs
    );
    let [(_, cause)] = chain(&r).try_into().unwrap();
    assert!(cause.starts_with("not known: which of several calls brought"), "{cause}");
    assert_eq!(
        parts(&r),
        named(&[("NotKnown", 810)]),
        "the time before such a job is no wait for a machine"
    );
}

/// Why jobs did not run: the plan speaks only of the jobs of its own file.
#[test]
fn a_job_that_did_not_run_has_the_reason_of_its_own_file() {
    let why = |run, name: &str| {
        let r = listed(run);
        let job = r.jobs.iter().find(|j| j.name.as_str() == name).unwrap();
        let Outcome::DidNotRun(Ok(why)) = &job.outcome else {
            panic!("{:?}", job.outcome)
        };
        why.as_str().to_string()
    };
    let condition = "its condition in nightly.yml was not met";
    for (run, job, expected) in [
        (
            13148,
            "mark the green nightly",
            "audit (advisories on main), which it needs, did not pass",
        ),
        (13148, "installers (Dyno, no publish)", condition),
        (12350, "installers (Dyno, no publish)", condition),
        (12350, "dialog window probe (windows-latest)", condition),
        // One that it needs was left out too, and its condition lets it run all the same.
        (12350, "mark the nightly that built every listed installer", condition),
        (12350, "dev-tool-prebuild (windows-latest)", "its condition in ci.yml was not met"),
    ] {
        assert_eq!(why(run, job), expected, "{run}: {job}");
    }
    // A plan that names none of these jobs left out only the one of its own file.
    let mut plan = with_place(|place| {
        raw(
            &mut Client::new(&mut server(PASSED, |_| {}), SERVER, place.repo, "t"),
            place,
            PASSED,
        )
    })
    .scope;
    let named = &mut plan.as_mut().unwrap().as_mut().unwrap().expected;
    named.remove("dev-tool-prebuild (windows-latest)");
    assert!(named.len() > 5, "control: it is a plan");
    let mut night = with_place(|place| raw(&mut Client::new(&mut lists(12350, |_| {}), SERVER, place.repo, "t"), place, 12350));
    night.scope = plan;
    let r = facts::report(&night);
    let title = night.run.title.clone();
    night.run.title = format!("ci [dispatch {}]", new_dispatch_id(&RunKind::Since(6), false));
    let round = facts::report(&night);
    night.run.title = title;
    let job = round
        .jobs
        .iter()
        .find(|j| j.name.as_str() == "dev-tool-prebuild (windows-latest)")
        .unwrap();
    let why = "the run was started only for what had failed in run 6";
    assert_eq!(job.outcome, Outcome::DidNotRun(Ok(why.into())));
    for (name, expected) in [
        ("installers (Dyno, no publish)", condition),
        (
            "dev-tool-prebuild (windows-latest)",
            "the plan left it out: the change does not reach it",
        ),
    ] {
        let job = r.jobs.iter().find(|j| j.name.as_str() == name).unwrap();
        assert_eq!(job.outcome, Outcome::DidNotRun(Ok(expected.into())), "{name}");
    }
}

/// Run 11269 is a second try, and in 13712 a job of run 13715 held the machine.
#[test]
fn a_chain_says_who_started_a_job_again_and_who_held_its_place() {
    let last = "ui (tokens, contrast, components, entry points, publish dry run, ESLint preset, icons)";
    let again = listed(11269);
    assert_eq!(chain(&again), [(last, "started again".to_string())]);
    assert_eq!(
        parts(&again),
        named(&[("EarlierTry", 1643), ("NotKnown", 177), ("WaitedForMachine", 4)])
    );
    // The jobs that it kept from the first try were listed again after they had begun.
    let kept = again
        .jobs
        .iter()
        .filter(|j| j.created.as_ref().is_err_and(|w| w.as_str() == "a later try listed it again"));
    assert_eq!(kept.count(), 26);
    // The same when it needs nobody: the jobs of the first try stand before it.
    let alone = |all: &mut Value| {
        let text = &mut all["files"][".gitea/workflows/ci.yml"];
        let (before, ui) = text.as_str().unwrap().split_once("\n  ui:\n").unwrap();
        *text = json!(format!("{before}\n  ui:\n{}", ui.replacen("    needs: [plan]\n", "", 1)));
    };
    let alone = ask(&mut lists(11269, alone), 11269);
    assert_eq!(chain(&alone), [(last, "started again".to_string())]);

    let plan = ("plan (affected projects)", "first".to_string());
    let job = "crate (windows-latest)";
    let place = |who: &str| (job, format!("76 s for a place: {who}"));
    assert_eq!(
        chain(&listed(13712)),
        [plan.clone(), place("run-test (windows-latest) of run 13715")]
    );
    let mut f = lists(13712, |all| all["near"] = json!([]));
    assert_eq!(
        chain(&ask(&mut f, 13712)),
        [plan.clone(), place("no job that was read left the machine then")]
    );
    f.error(&format!("{API}/actions/jobs?limit=50&page=1"), "the server is away");
    let unread = ask(&mut f, 13712);
    let (_, why) = &chain(&unread)[1];
    assert!(
        why.contains("the jobs around it can't be read") && why.contains("the server is away"),
        "{why}"
    );
}

/// The times of a log are those of its machine. When its clock is wrong, they would give wrong parts that still add up.
#[test]
fn a_machine_whose_clock_is_off_gives_no_times() {
    let name = "log-94593.txt";
    let log = std::fs::read_to_string(folder(PASSED).join(name)).unwrap();
    let moved = |minutes: i64| {
        let line = |l: &str| {
            let (at, rest) = l.split_once(' ')?;
            let at: jiff::Timestamp = at.parse().ok()?;
            Some(format!("{} {rest}\n", at + jiff::SignedDuration::from_mins(minutes)))
        };
        let text: String = log.lines().map(|l| line(l).unwrap_or_else(|| format!("{l}\n"))).collect();
        let mut f = server(PASSED, |_| {});
        f.log(94593, &text);
        ask(&mut f, PASSED)
    };
    let right = moved(0);
    assert!(
        !parts(&right).iter().any(|(kind, _)| kind == "NotKnown"),
        "control: the clock is right"
    );
    let wrong = moved(-5);
    assert_eq!(
        parts(&wrong),
        named(&[
            ("NotKnown", 1165),
            ("setup", 121),
            ("Other", 30),
            ("WaitedForMachine", 4),
            ("records", 0)
        ])
    );
    let job = wrong
        .jobs
        .iter()
        .find(|j| j.name.as_str() == "paddock-dev (windows-latest)")
        .unwrap();
    let why = job.waits.as_ref().unwrap_err().as_str();
    assert!(why.starts_with("the machine's clock is -29") && why.ends_with(" s off"), "{why}");
    let last = |j: &Job| j.last_line.as_ref().unwrap().clone().unwrap().at;
    assert_eq!(last(job), Err(job.waits.clone().unwrap_err()));
    let same = right.jobs.iter().find(|j| j.id == job.id).unwrap();
    assert!(last(same).is_ok(), "control");
}

/// What a job did after its last step belongs to no step, however long it took.
#[test]
fn a_job_that_goes_on_after_its_last_step_gives_that_time_to_no_step() {
    let longest = |later: &str| {
        let mut f = server(PASSED, |jobs| {
            let last = jobs.iter_mut().find(|j| j["id"] == 94593).unwrap();
            last["completed_at"] = later.into();
        });
        let r = ask(&mut f, PASSED);
        let time = r.time.unwrap();
        let other = time.parts.iter().find(|p| p.kind == Kind::Other).unwrap();
        (other.took / S, other.longest_step.clone().unwrap())
    };
    let (took, step) = longest("2026-12-29T11:17:25Z");
    let (later, same) = longest("2026-12-29T11:47:25Z");
    assert_eq!(later - took, 1800, "control: the time after the steps is in this part");
    assert_eq!(same, step);
}

/// How busy the machines were and what the programs did, from the records of the jobs.
#[test]
fn a_run_says_how_busy_its_machines_were() {
    let of = |run| ask(&mut server(run, |_| {}), run);
    for run in [PASSED, FAILED] {
        let r = of(run);
        let curves = r.load.as_ref().unwrap().machines.as_ref().unwrap();
        assert_eq!(curves.len(), 3, "{run}");
        for c in curves {
            assert!(c.most <= *c.all.as_ref().unwrap(), "{c:?}");
            assert!(c.busy.iter().flatten().all(|b| *b <= c.most), "{c:?}");
            assert!(c.busy.iter().any(Option::is_some) && c.busy.iter().any(Option::is_none), "{c:?}");
        }
    }
    let r = of(PASSED);
    let load = r.load.as_ref().unwrap();
    let curve = &load.machines.as_ref().unwrap()[0];
    assert_eq!((curve.most, &curve.all, curve.busy.len()), (3167, &Ok(3200), 133));
    let of_job = |name| load.jobs.iter().find(|l| r.jobs[l.job.0].name.as_str() == name).unwrap();
    let did = of_job("crate (ubuntu-latest, 1/3)").did.as_ref().unwrap();
    let busy = did.busy.as_ref().unwrap().as_ref().unwrap();
    assert_eq!((&did.own, busy.all, busy.seen / S), (&Ok(Some(206)), 3099, 163));
    assert_eq!(did.least_free, Ok(Some(30_149_705_728)));
    let cache = did.cache.as_ref().unwrap().as_ref().unwrap();
    assert_eq!((cache.hits, cache.misses, cache.refused), (1761, 0, Some(684)));
    let quiet = did.quiet.as_ref().unwrap().as_ref().unwrap();
    assert_eq!((quiet.long / S, quiet.step.as_str()), (1, "Clippy (workspace, every feature)"));
    let programs = did.programs.as_ref().unwrap().iter().map(|p| (p.name.as_str(), p.took.is_ok()));
    assert_eq!(
        programs.collect::<Vec<_>>(),
        [("cargo", true), ("sccache", true), ("rustc", true), ("other", false)]
    );
    assert_eq!(load.warnings, [], "the tests that could not look stand in a section of their own");
    // Without its records the run still has a report, and each job says why it has no numbers.
    let mut f = server(PASSED, |_| {});
    f.error(&format!("{API}/actions/runs/{PASSED}/artifacts?limit=50&page=1"), "HTTP 500");
    let r = ask(&mut f, PASSED);
    let load = r.load.as_ref().unwrap();
    assert_eq!(load.machines, Ok(Vec::new()));
    assert!(!load.jobs.is_empty() && load.jobs.iter().all(|j| j.did.is_err()), "{:?}", load.jobs);
}

/// The compile cache ran in the job, and the numbers that it kept at its end are gone.
#[test]
fn a_job_whose_cache_numbers_are_lost_does_not_read_as_one_without_a_cache() {
    use crate::ci_runs::artifact::{unzip_one, zip_names};
    use crate::ci_runs::{job_record::RECORD_FILE, testutil::zip_of_all};
    let name = "crate (ubuntu-latest, 1/3)";
    let cache_of = |keep: bool| {
        let mut f = server(PASSED, |_| {});
        if !keep {
            let hex = std::fs::read_to_string(folder(PASSED).join("artifact-124825.zip.hex")).unwrap();
            let zip = crate::ci_runs::record::unhex(&hex).unwrap();
            let names = zip_names(&zip).unwrap();
            let read = |n: &String| (n.clone(), unzip_one(&zip, n, 64 << 20).unwrap());
            let left: Vec<_> = names.iter().filter(|n| *n != RECORD_FILE).map(read).collect();
            assert_eq!(left.len() + 1, names.len());
            let left: Vec<_> = left.iter().map(|(n, b)| (n.as_str(), b.as_slice())).collect();
            f.zip(&format!("{API}/actions/artifacts/124825/zip"), zip_of_all(&left, true));
        }
        let r = ask(&mut f, PASSED);
        let load = r.load.as_ref().unwrap();
        let of = load.jobs.iter().find(|l| r.jobs[l.job.0].name.as_str() == name).unwrap();
        of.did.as_ref().unwrap().cache.clone().map(|c| c.is_some())
    };
    assert_eq!(cache_of(true), Ok(true), "control");
    assert_eq!(cache_of(false), Err("the job kept no numbers of it".into()));
}

/// While a job still runs, its machine's curve goes on until now.
#[test]
fn the_curve_of_an_open_run_ends_now() {
    let r = with_last(|j| {
        j["status"] = json!("in_progress");
        j["conclusion"] = Value::Null;
        j["completed_at"] = Value::Null;
    });
    let curves = r.load.as_ref().unwrap().machines.as_ref().unwrap();
    assert!(!curves.is_empty() && curves.iter().all(|c| c.to == 1_798_550_000 * S), "{curves:?}");
}

/// The warning about tests that could not look is left out only where the page names these tests. Here it stands before any test ran, so nobody
/// could read them from it.
#[test]
fn a_warning_about_tests_stays_where_the_tests_are_not_named() {
    let read = |id: u64| std::fs::read_to_string(folder(PASSED).join(format!("log-{id}.txt"))).unwrap();
    let theirs = read(94595);
    let line = theirs.lines().find(|l| l.contains("::warning::not measured: ")).unwrap();
    let mut f = server(PASSED, |_| {});
    f.log(94593, &format!("{line}\n{}", read(94593)));
    let r = ask(&mut f, PASSED);
    let said: Vec<_> = r
        .load
        .as_ref()
        .unwrap()
        .warnings
        .iter()
        .map(|w| (w.text.as_str(), r.jobs[w.jobs[0].0].id))
        .collect();
    assert_eq!(said, [(line.split_once("::warning::").unwrap().1, 94593)]);
}

/// A warning keeps its words and its job, and one about a helper of the settings is told apart.
#[test]
fn the_warnings_of_the_logs_are_in_the_report() {
    let mut f = server(PASSED, |_| {});
    let log = std::fs::read_to_string(folder(PASSED).join("log-94593.txt")).unwrap();
    let at = log.split(' ').next().unwrap();
    let helper = with_place(|place| Ok(place.settings.helpers[0].clone()));
    f.log(
        94593,
        &format!("{at} ::warning::the image is old\n{at} ::warning::{helper} is gone\n{at} ::warning::{helper} is gone\n{log}"),
    );
    let r = ask(&mut f, PASSED);
    let load = r.load.as_ref().unwrap();
    let said = load.warnings.iter().map(|w| {
        let jobs: Vec<u64> = w.jobs.iter().map(|j| r.jobs[j.0].id).collect();
        (w.text.as_str(), w.times, w.helper, jobs)
    });
    let mut said: Vec<_> = said.collect();
    said.sort_by_key(|w| w.2);
    let gone = format!("{helper} is gone");
    assert_eq!(
        said,
        [("the image is old", 1, false, vec![94593]), (gone.as_str(), 2, true, vec![94593])]
    );
}

/// A landing is compared with the newest earlier landing whose page tells: the usual tests that can't look leave it a good run.
#[test]
fn the_sign_of_a_landing_changes_only_with_its_tests() {
    use super::report::Before;
    let own: Value = serde_json::from_str(&std::fs::read_to_string(folder(PASSED).join(format!("run-{PASSED}.json"))).unwrap()).unwrap();
    let landing = own["display_title"].as_str().unwrap();
    assert!(landing.ends_with(".landing]"), "control: {landing}");
    let file = |run: u64| format!("{SERVER}/example/paddock/actions/runs/{run}/artifacts/run-page.json");
    let green = format!("{API}/actions/workflows/ci.yml/runs?status=success&limit=50&page=1");
    let listed = |runs: &[(u64, &str)]| {
        let mut f = server(PASSED, |_| {});
        let one = |(id, title): &(u64, &str)| {
            let mut run = own.clone();
            (run["id"], run["display_title"]) = (json!(id), json!(title));
            run
        };
        let all: Vec<Value> = runs.iter().map(one).collect();
        f.json(&green, json!({"total_count": all.len(), "workflow_runs": all}));
        f
    };
    let before = |r: &Report| {
        let all = r.not_measured.as_ref().unwrap().blind.iter().flat_map(|b| &b.tests);
        all.map(|t| t.before.clone()).collect::<Vec<_>>()
    };
    let runs = [
        (PASSED + 9, landing),
        (PASSED - 1, "a push"),
        (PASSED - 2, landing),
        (PASSED - 3, landing),
    ];
    let mut f = listed(&runs);
    let first = ask(&mut f, PASSED);
    assert_eq!(before(&first), vec![Err("no earlier run has a page yet".into()); 3]);
    assert!(matches!(first.outcome(), RunOutcome::PassedBut { blind: 3, .. }));

    let mut f = listed(&runs);
    f.zip(&file(PASSED - 2), super::report_file::write(&first).into_bytes());
    let second = ask(&mut f, PASSED);
    assert_eq!(before(&second), vec![Ok(Before::Also(PASSED - 2)); 3]);
    assert_eq!(second.outcome(), RunOutcome::Passed);
    let asked: Vec<&String> = f.requested().iter().filter(|u| u.ends_with("run-page.json")).collect();
    // The sign asks for landings before it and stops at the first that tells; the comparison of the times asks for the others, for none twice.
    assert_eq!(asked, [2, 1, 3].map(|n| file(PASSED - n)).iter().collect::<Vec<_>>());
    let says = second.beside.as_ref().unwrap_err().as_str();
    assert!(says.starts_with("only 1 earlier run of the whole work kept a page"), "{says}");

    // The job of one of them did not run in the newest: the one before that is asked for it too.
    let mut without = first.clone();
    let mac = without
        .jobs
        .iter_mut()
        .find(|j| j.name.as_str() == "paddock-dev (macos-latest)")
        .unwrap();
    mac.outcome = Outcome::DidNotRun(Ok("left out".into()));
    let mut f = listed(&runs);
    f.zip(&file(PASSED - 2), super::report_file::write(&without).into_bytes());
    f.zip(&file(PASSED - 3), super::report_file::write(&first).into_bytes());
    let mut both = before(&ask(&mut f, PASSED));
    both.sort_by_key(|b| matches!(b, Ok(Before::Also(run)) if *run == PASSED - 2));
    assert_eq!(both, [3, 2, 2].map(|n| Ok(Before::Also(PASSED - n))));

    // One of the three is not named there.
    let mut fewer = first;
    let of = fewer.not_measured.as_mut().unwrap();
    of.blind.iter_mut().find(|b| b.tests.len() == 2).unwrap().tests.pop();
    let mut f = listed(&runs);
    f.zip(&file(PASSED - 2), super::report_file::write(&fewer).into_bytes());
    let third = ask(&mut f, PASSED);
    assert_eq!(before(&third).iter().filter(|b| **b == Ok(Before::NotNamed(PASSED - 2))).count(), 1);
    assert!(matches!(third.outcome(), RunOutcome::PassedBut { blind: 1, .. }));

    let mut f = server(PASSED, |_| {});
    f.error(&green, "HTTP 502");
    let why = before(&ask(&mut f, PASSED));
    assert_eq!(why, vec![Err("the earlier runs can't be read: HTTP 502".into()); 3]);

    // A nightly is one of main, and is looked at beside the last nightly, however many landings were between them.
    let mut f = Fake::default();
    let of = |id: u64, event: &str| {
        let mut run = own.clone();
        (run["id"], run["event"]) = (json!(id), json!(event));
        run
    };
    let mut all = vec![of(8, "workflow_dispatch")];
    all.extend((1..8).rev().map(|id| of(id, "schedule")));
    f.json(&green, json!({"total_count": all.len(), "workflow_runs": all}));
    let nightly = {
        let mut one = Fake::default();
        one.json(&format!("{API}/actions/runs/9"), of(9, "schedule"));
        Client::new(&mut one, SERVER, "example/paddock", "t").run(9).unwrap().unwrap()
    };
    let test = super::before::Asked {
        test: "t".into(),
        job: "setup".into(),
        labels: Vec::new(),
        why: "w".into(),
        places: super::report::Places { looked: 0, blind: 1 },
        unread: false,
    };
    let read = |f: &mut Fake, of: &[_]| {
        super::before::read(
            &mut Client::new(f, SERVER, "example/paddock", "t"),
            &nightly,
            &mut super::earlier_pages::EarlierPages::of(&nightly),
            of,
        )
        .unwrap()
    };
    let seen = read(&mut f, &[test]);
    assert_eq!(seen.iter().map(|e| e.run).collect::<Vec<_>>(), [7, 6, 5, 4, 3]);
    let mut f = Fake::default();
    assert_eq!(read(&mut f, &[]), [], "nothing to ask about");
    assert!(f.requested().is_empty(), "so nobody is asked");
}

/// The guard of a step's programs can't be tested as root, so another step does it as a user: in another job, as a landing has it, or in the same
/// one, as a nightly has it. When it can't look there either, or that step is gone, it looks nowhere.
#[test]
fn a_test_that_looks_nowhere_any_more_is_news_although_one_place_never_could() {
    use super::report::{Before, Places};
    const LEAK: &str = "leak::a_killed_test_leaves_no_run_and_no_command_behind";
    const AS_ROOT: u64 = 94595;
    const AS_USER: u64 = 94582;
    // On another system it can look, and that says nothing of this one.
    const MAC: u64 = 94583;
    // Stands for the job whose log the server lost.
    const NO_LOG: u64 = 0;
    // What nextest writes, and with `blind` what the step writes behind it.
    let run = |blind: bool| {
        let own = "    Starting 1 test across 1 binary\n        PASS [   0.127s] (1/1) paddock-run::program ";
        let sum = "     Summary [   0.128s] 1 test run: 1 passed, 0 skipped\n";
        let said = match blind {
            true => format!(
                "could not look: paddock-run {LEAK}: no user. Next: make one\n\
                 ::warning::not measured: 1 tests (paddock-run {LEAK}); such a test counts as passed here\n"
            ),
            false => String::new(),
        };
        format!("{own}{LEAK}\n{sum}{said}")
    };
    let page = |job: u64, as_user: Option<bool>, earlier: Option<&Report>| {
        let mut f = server(PASSED, |_| {});
        // The recording has no line of a test that passed, so the one as root gets its line back.
        let always = [(AS_ROOT, run(false)), (MAC, run(false))];
        let more: Vec<(u64, String)> = always.into_iter().chain(as_user.map(|b| (job, run(b)))).collect();
        for id in [AS_ROOT, MAC, if job == NO_LOG { AS_USER } else { job }] {
            let log = std::fs::read_to_string(folder(PASSED).join(format!("log-{id}.txt"))).unwrap();
            let at = log.split(' ').next().unwrap();
            let own = more.iter().filter(|(of, _)| *of == id).flat_map(|(_, m)| m.lines());
            let own: String = own.map(|l| format!("{at} {l}\n")).collect();
            f.log(id, &format!("{own}{log}"));
        }
        if job == NO_LOG {
            f.forget_log(AS_USER);
        }
        let own: Value =
            serde_json::from_str(&std::fs::read_to_string(folder(PASSED).join(format!("run-{PASSED}.json"))).unwrap()).unwrap();
        let mut before = own.clone();
        before["id"] = json!(PASSED - 1);
        let green = format!("{API}/actions/workflows/ci.yml/runs?status=success&limit=50&page=1");
        f.json(&green, json!({"total_count": 1, "workflow_runs": [before]}));
        if let Some(earlier) = earlier {
            let url = format!("{SERVER}/example/paddock/actions/runs/{}/artifacts/run-page.json", PASSED - 1);
            f.zip(&url, super::report_file::write(earlier).into_bytes());
        }
        ask(&mut f, PASSED)
    };
    let leaks = |r: &Report| {
        let all = r.not_measured.as_ref().unwrap().blind.iter().flat_map(|b| &b.tests);
        let of = all.filter(|t| t.what.as_str().ends_with(LEAK));
        of.map(|t| ((t.places.looked, t.places.blind), t.before.clone()))
            .collect::<Vec<_>>()
    };
    let there = Places { looked: 1, blind: 1 };
    let better = || Ok(Before::Better((PASSED - 1, there)));
    let last = page(AS_USER, Some(false), None);
    let lost = "it looked in more places in run 13479, and a log of this run is missing";
    assert_eq!(leaks(&page(NO_LOG, None, Some(&last))), [((0, 1), Err(lost.into()))]);
    for job in [AS_USER, AS_ROOT] {
        let last = page(job, Some(false), None);
        let same = page(job, Some(false), Some(&last));
        assert_eq!(leaks(&same), [((1, 1), Ok(Before::Also(PASSED - 1)))], "{job}");
        assert_eq!(same.outcome(), RunOutcome::Passed);
        let gone = page(job, None, Some(&last));
        assert_eq!(leaks(&gone), [((0, 1), better())], "{job}");
        assert!(matches!(gone.outcome(), RunOutcome::PassedBut { blind: 1, .. }));
        let blind = page(job, Some(true), Some(&last));
        assert_eq!(leaks(&blind), [((0, 2), better()), ((0, 2), better())], "{job}");
        assert!(matches!(blind.outcome(), RunOutcome::PassedBut { blind: 2, .. }));
    }
}

/// The advice of the recorded run: its last job waited 217 s for our tool, and the plan before it built it for 104 s.
#[test]
fn a_run_says_what_would_have_made_it_shorter_from_its_own_logs() {
    use super::advice::{Advice, Saving, What};
    const LAST: u64 = 94593;
    let advice = |change: &dyn Fn(&mut Fake)| -> (Report, Advice) {
        let mut f = server(PASSED, |_| {});
        change(&mut f);
        let r = ask(&mut f, PASSED);
        let a = r.advice.clone().unwrap();
        (r, a)
    };
    let changed = |edit: &dyn Fn(&str, &str) -> String| {
        let log = std::fs::read_to_string(folder(PASSED).join(format!("log-{LAST}.txt"))).unwrap();
        let lines = log.lines().map(|l| match l.split_once(' ') {
            Some((at, rest)) => edit(at, rest) + "\n",
            None => format!("{l}\n"),
        });
        let text: String = lines.collect();
        advice(&|f| f.log(LAST, &text))
    };
    let tool = "building paddock-dev 08324d2e91";
    let of = |(r, a): &(Report, Advice)| -> Vec<(What, usize, Saving)> {
        let tips = a.faster.as_ref().unwrap().as_ref().unwrap();
        let last = |t: &super::advice::Tip| t.jobs.iter().filter(|j| r.jobs[j.0].id == LAST).count();
        let told = tips
            .iter()
            .map(|t| (t.what.clone(), t.jobs.len() - last(t), t.saves.clone().unwrap()));
        told.collect()
    };
    let whole = advice(&|_| ());
    let jobs = whole.1.faster.as_ref().unwrap().as_ref().unwrap()[0].jobs.len();
    let tips = of(&whole);
    assert_eq!((tips.len(), &tips[0].0, tips[0].1, jobs), (1, &What::Before(tool.into()), 4, 5));
    // 104 s + 217 s, and what the schedule itself is off.
    assert!((318 * S..=323 * S).contains(&tips[0].2.most), "{:?}", tips[0].2);
    assert_eq!((whole.1.logs.read, whole.1.logs.of), (19, 19));
    assert_eq!((whole.1.records.read, whole.1.records.of), (18, 18));

    // Waiting for a thing that is only used there is nothing that could have been done before.
    let cargo = "    Blocking waiting for file lock on package cache";
    let other = changed(&|at, rest| match rest.starts_with("dev: another run is building") {
        true => format!("{at} {cargo}"),
        false => format!("{at} {rest}"),
    });
    let wait = other.0.jobs.iter().find(|j| j.id == LAST).unwrap().waits.as_ref().unwrap();
    assert!(
        wait.iter().any(|w| w.to.as_ref().is_ok_and(|to| to - w.from >= 60 * S)),
        "control: {wait:?}"
    );
    let tips = of(&other);
    assert_eq!((tips.len(), &tips[0].0, tips[0].1), (1, &What::Before(tool.into()), 4));
    assert!(tips[0].2.most < 150 * S, "{:?}", tips[0].2);

    // The times of a machine whose clock is off are no times.
    let off = changed(&|at, rest| {
        let at: jiff::Timestamp = at.parse().unwrap();
        format!("{} {rest}", at - jiff::SignedDuration::from_mins(5))
    });
    assert_eq!((off.1.logs.read, off.1.logs.of), (18, 19));
    assert!(of(&off)[0].2.most < 150 * S);

    // Without the needs of the jobs nobody can say what would have begun earlier.
    let sha = "7b7cbd21cb97933aca86a3e71c07f7cb584596bc";
    let (_, blind) = advice(&|f| f.remove_json(&format!("{API}/raw/.gitea/workflows/ci.yml?ref={sha}")));
    assert!(blind.faster.unwrap().unwrap_err().as_str().contains("no such file"));

    // A red run is to become green first.
    let red = ask(&mut server(FAILED, |_| {}), FAILED).advice.unwrap();
    assert_eq!(red.faster, None);
    assert_eq!(red.logs.read, red.logs.of);
}

/// The recorded run where its last job needs nobody, stands on `runner-3` from 11:14:14 to 11:25:26, was listed at `since`, and got its place from the job that
/// `left` says. That machine had room from 11:12:04 to 11:14:24, and none right before and after.
fn waited_on_runner_3(since: &str, left: &str, change: impl Fn(&mut Fake)) -> Report {
    let at = |t: &str| json!(format!("2026-12-29T{t}Z"));
    let edit = |jobs: &mut Vec<Value>| {
        let mut of = |name: &str, field: &str, t: &str| jobs.iter_mut().find(|j| j["name"] == name).unwrap()[field] = at(t);
        of("crate (windows-latest)", "created_at", since);
        of("crate (windows-latest)", "started_at", "11:14:14");
        of("crate (windows-latest)", "completed_at", "11:25:26");
        of("dev-tool-prebuild (windows-latest)", "completed_at", left);
    };
    let mut f = server(PASSED, edit);
    let file = std::fs::read_to_string(folder(PASSED).join("workflow.yml")).unwrap();
    let (before, own) = file.split_once("\n  crate:\n").unwrap();
    let own = own.replacen("    needs: [plan]\n", "", 1);
    let sha = "7b7cbd21cb97933aca86a3e71c07f7cb584596bc";
    f.file(
        &format!("{API}/raw/.gitea/workflows/ci.yml?ref={sha}"),
        &format!("{before}\n  crate:\n{own}"),
    );
    change(&mut f);
    ask(&mut f, PASSED)
}

/// Its records can't be fetched.
fn without_records(f: &mut Fake) {
    f.error(&format!("{API}/actions/runs/{PASSED}/artifacts?limit=50&page=1"), "HTTP 500");
}

/// The tips about a place that `r` gives: the machine, or why its room is not known, and the jobs.
fn places(r: &Report) -> Vec<(super::advice::What, Result<i64, String>, Vec<&str>)> {
    use super::advice::What;
    let tips = r.advice.as_ref().unwrap().faster.as_ref().unwrap().as_ref().unwrap();
    let of_place = tips.iter().filter(|t| !matches!(t.what, What::Before(_)));
    let one = |t: &super::advice::Tip| {
        let saves = t.saves.as_ref().map(|s| s.most / S).map_err(|why| why.as_str().to_string());
        (t.what.clone(), saves, t.jobs.iter().map(|j| job_name(r, j)).collect())
    };
    of_place.map(one).collect()
}

/// A job that waited for a place: whether its machine had room is read from the run's own records, for just that time.
#[test]
fn a_wait_for_a_machine_is_advice_only_when_its_curve_shows_room_in_just_that_time() {
    use super::advice::What;
    let (last, holder) = ("crate (windows-latest)", "11:14:14");
    let machine = || "runner-3".into();
    let room = waited_on_runner_3("11:12:14", holder, |_| ());
    assert_eq!(
        chain(&room).last().unwrap(),
        &(last, "120 s for a place: dev-tool-prebuild (windows-latest)".to_string())
    );
    assert_eq!(places(&room), [(What::Place(machine()), Ok(115), vec![last])]);
    // Ten seconds more, and the machine was full when the wait began.
    let full = waited_on_runner_3("11:12:00", holder, |_| ());
    assert_eq!(places(&full), []);
    // Without its records the machine has no curve, and that is not one without work.
    let blind = waited_on_runner_3("11:12:14", holder, without_records);
    let why = "none of its jobs has a record that says it".to_string();
    assert_eq!(places(&blind), [(What::PlaceNotKnown(machine()), Err(why), vec![last])]);
}

/// Nobody that was read left the place: then the run played again ends too early, and "nothing would have helped" is no answer.
#[test]
fn a_wait_that_no_job_explains_is_not_said_to_be_nothing() {
    let no_logs = |f: &mut Fake| {
        let all = std::fs::read_to_string(folder(PASSED).join(format!("jobs-{PASSED}.json"))).unwrap();
        let all: Value = serde_json::from_str(&all).unwrap();
        for j in all["jobs"].as_array().unwrap() {
            f.forget_log(j["id"].as_u64().unwrap());
        }
    };
    let r = waited_on_runner_3("11:12:14", "11:05:47", no_logs);
    let (_, why) = chain(&r).pop().unwrap();
    assert_eq!(why, "120 s for a place: no job that was read left the machine then");
    let advice = r.advice.as_ref().unwrap();
    let why = "worked out again, this run ends 2.0 min from its real end";
    assert_eq!(advice.faster, Some(Err(why.into())));
    // The job that left the place is known here, and the wait was a real one: the machine was full.
    let r = waited_on_runner_3("11:12:00", "11:14:14", no_logs);
    assert_eq!(r.advice.as_ref().unwrap().faster, Some(Ok(Vec::new())), "control");
}

/// Of a job that ran nobody can say what it would have done earlier when its start or its machine is not known.
#[test]
fn without_the_start_or_the_machine_of_one_job_there_is_no_advice() {
    let name = "crate (macos-latest)";
    for field in ["started_at", "runner_name"] {
        let r = with_job(PASSED, name, |j| j[field] = Value::Null);
        assert!(r.chain.is_ok(), "control: {field}");
        let why = r.advice.unwrap().faster.unwrap().unwrap_err();
        assert!(why.as_str().starts_with(&format!("{name}: ")), "{field}: {why:?}");
    }
}

/// The recorded run where the record of the job "crate (ubuntu-latest, 2/3)" also holds the files of the first part, as `change` leaves them.
fn with_the_first_parts_record(change: impl Fn(&str, Vec<u8>) -> Vec<u8>) -> Report {
    use crate::ci_runs::artifact::{unzip_one, zip_names};
    use crate::ci_runs::{job_record::RECORD_FILE, testutil::zip_of_all};
    let files = |id: u64| -> Vec<(String, Vec<u8>)> {
        let hex = std::fs::read_to_string(folder(PASSED).join(format!("artifact-{id}.zip.hex"))).unwrap();
        let zip = crate::ci_runs::record::unhex(&hex).unwrap();
        let read = |n: String| (n.clone(), unzip_one(&zip, &n, 64 << 20).unwrap());
        zip_names(&zip).unwrap().into_iter().map(read).collect()
    };
    let (first, second) = (124_825, 124_823);
    let more = files(first).into_iter().filter(|(n, _)| n != RECORD_FILE);
    let all: Vec<_> = files(second)
        .into_iter()
        .chain(more.map(|(n, b)| (n.clone(), change(&n, b))))
        .collect();
    let all: Vec<_> = all.iter().map(|(n, b)| (n.as_str(), b.as_slice())).collect();
    let mut f = server(PASSED, |_| {});
    f.zip(&format!("{API}/actions/artifacts/{second}/zip"), zip_of_all(&all, true));
    ask(&mut f, PASSED)
}

/// Two jobs with the same steps and the same input did them twice, and a record that is not whole is not counted as compared.
#[test]
fn work_that_two_jobs_did_with_one_input_is_named_from_their_records() {
    let of = |r: &Report| {
        let a = r.advice.clone().unwrap();
        let again = a.again.iter().map(|a| a.what.as_str().to_string());
        (again.collect::<Vec<_>>(), (a.records.read, a.records.of))
    };
    let none = ask(&mut server(PASSED, |_| {}), PASSED);
    assert_eq!(of(&none), (Vec::new(), (18, 18)), "control");
    let twice = with_the_first_parts_record(|_, b| b);
    let (again, share) = of(&twice);
    assert!(!again.is_empty() && share == (18, 18), "{again:?} {share:?}");
    let cut = with_the_first_parts_record(|n, b| match n.contains("/programs-1976-") {
        true => b[..b.len() / 2].to_vec(),
        false => b,
    });
    assert_eq!(of(&cut).1, (17, 18));
}
