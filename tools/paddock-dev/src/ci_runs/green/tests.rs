// ci-runs-reader: the tests of the one definition of green, over the fake runs API
//! The one definition of green (ADR 0117 WP-4), over the fake server of `testutil`.
//!
//! Provenance of the fixtures (ER-14: scrubbed of hostnames, runner names and paths):
//! - `tests/ci-runs/run-8610-jobs.json`: the jobs of train 19's landing run 8610 (the plan job, conformance, and the two failed jobs
//!   `crate (windows-latest)` and `app spotter (macos-latest)`), read through the Actions API on 2026-11-23; server and repository
//!   renamed, runner names replaced. The records have the API's own keys, with each step's `name`, `number` and `conclusion`.
//! - `nextest-run8610-crate-flaky-only.log` and `nextest-run8610-app-gates-flaky-only.log`: excerpts of those two jobs' logs (the
//!   header of each file says what was left out). Each shows one FLAKY test, `FLKY-FL 2/2`, and nothing else; the app log carries
//!   app-gates' real `::error::failed (exit 100): cargo nextest run` and `##[error]` lines.
//! - `nextest-r1-pass.log`: a test that failed both tries beside a FLAKY one (cargo-nextest 0.9.149).
//! - `tests/ci-runs/run-9001-jobs.json` and `nextest-run9001-crates-coverage-flaky-only.log`: the crates job of train 2026-11-26-c's
//!   run 9001 (its coverage step, `cargo llvm-cov nextest`, failed on one FLAKY paddock-ipc test) and an excerpt of its log, read
//!   through the Actions API on 2026-11-25 and scrubbed like the 8610 ones (the header of the log says what was left out).
//! - the plan logs are `run_scope::TEST_COMPLETE`, `TEST_PARTIAL` and `TEST_OS_ONLY` (the line `./dev plan --ci` prints), with the
//!   old `plan verdict: complete=true` line beside it where a test asks for the report-only phase.

use super::*;
use crate::ci_runs::testutil::Fake;
use crate::run_scope;
use serde_json::{Value, json};

const API: &str = "https://gitea.invalid/api/v1/repos/decryp7/paddock/actions";
const JOBS_8610: &str = include_str!("../../../tests/ci-runs/run-8610-jobs.json");
const CRATE_FLAKY: &str = include_str!("../../../tests/ci-runs/nextest-run8610-crate-flaky-only.log");
const APP_FLAKY: &str = include_str!("../../../tests/ci-runs/nextest-run8610-app-gates-flaky-only.log");
const BOTH_TRIES: &str = include_str!("../../../tests/ci-runs/nextest-r1-pass.log");
const JOBS_9001: &str = include_str!("../../../tests/ci-runs/run-9001-jobs.json");
const CRATES_COVERAGE_FLAKY: &str = include_str!("../../../tests/ci-runs/nextest-run9001-crates-coverage-flaky-only.log");
const CRATES: &str = "crates (fmt, workspace hack, unused deps, coverage, deny)";
const CRATE: &str = "crate (windows-latest)";
const APP: &str = "app spotter (macos-latest)";

fn sha(n: u32) -> String {
    format!("{n:040x}")
}

/// The plan log of a run that declares a complete scope and, as the report-only phase still reads, the old line.
fn complete() -> String {
    format!("{}plan verdict: complete=true\n", run_scope::TEST_COMPLETE)
}

/// A job of the real run 8610 by name, given another id and page.
fn real_job(name: &str, run: u64, n: u64) -> Value {
    real_job_in(JOBS_8610, name, run, n)
}

/// A job of a recorded run's jobs (`fixture`) by name, given another id and page.
fn real_job_in(fixture: &str, name: &str, run: u64, n: u64) -> Value {
    let all: Value = serde_json::from_str(fixture).unwrap();
    let mut job = all["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["name"].as_str().is_some_and(|x| x == name || x.starts_with(&format!("{name} "))))
        .unwrap_or_else(|| panic!("no job {name} in the fixture"))
        .clone();
    let id = run * 100 + n;
    job["id"] = json!(id);
    job["html_url"] = json!(format!("https://gitea.invalid/example/paddock/actions/runs/{run}/jobs/{id}"));
    job
}

/// What the fixtures' job names are in a run's scope line (its `expected` map): job id, leg and projects, as the job model gives them.
fn fixture_expected() -> run_scope::ExpectedMap {
    let entry = |name: &str, job: &str, app: Option<&str>, projects: &[&str]| {
        (
            name.to_string(),
            run_scope::Expected {
                job: job.into(),
                leg: app.map(|a| ("app".to_string(), a.to_string())).into_iter().collect(),
                projects: projects.iter().map(|p| p.to_string()).collect(),
                says_end: false,
            },
        )
    };
    run_scope::ExpectedMap::from([
        entry(CRATE, "crate", None, &["crates"]),
        entry(CRATES, "crates", None, &["crates"]),
        entry("crates (ubuntu-latest)", "crates", None, &["crates"]),
        entry(APP, "app", Some("spotter"), &["apps"]),
    ])
}

/// `plan`, a scope line, with the fixture entry of job `name` added to its `expected` map (a name the fixture does not know adds none).
fn plan_expecting(plan: &str, name: &str) -> String {
    let Some(e) = fixture_expected().remove(name) else {
        return plan.to_string();
    };
    let Some((line, rest)) = plan.split_once('\n') else {
        return plan.to_string();
    };
    let Some(line) = line.strip_prefix("plan scope: ") else {
        return plan.to_string();
    };
    let mut v: Value = serde_json::from_str(line).unwrap();
    v["expected"][name] = json!({"job": e.job, "leg": e.leg, "projects": e.projects});
    format!("plan scope: {v}\n{rest}")
}

/// A run of the fake server: the run record, its jobs (the real shape) and their logs.
struct Run {
    id: u64,
    sha: String,
    event: &'static str,
    branch: &'static str,
    conclusion: &'static str,
    status: &'static str,
    attempt: u64,
    plan: String,
    jobs: Vec<Value>,
    logs: Vec<(u64, String)>,
    /// Jobs of earlier attempts, by attempt number.
    earlier: Vec<(u64, Vec<Value>)>,
}

/// The branch of the runs that were dispatched as a landing.
const LANDS: &str = "feat/lands";

impl Run {
    fn landing(id: u64, sha: &str, conclusion: &'static str) -> Run {
        Run {
            id,
            sha: sha.to_string(),
            event: "workflow_dispatch",
            branch: LANDS,
            conclusion,
            status: "completed",
            attempt: 1,
            plan: complete(),
            jobs: vec![real_job("plan", id, 0), real_job("conformance", id, 1)],
            logs: Vec::new(),
            earlier: Vec::new(),
        }
    }
    fn push(id: u64, sha: &str, conclusion: &'static str) -> Run {
        Run {
            event: "push",
            branch: "main",
            ..Run::landing(id, sha, conclusion)
        }
    }
    /// The real failed job `name` with the log it carries.
    fn failing(self, name: &str, log: &str) -> Run {
        self.failing_in(JOBS_8610, name, log)
    }
    /// The failed job `name` of the recorded jobs `fixture`, with the log it carries.
    fn failing_in(mut self, fixture: &str, name: &str, log: &str) -> Run {
        let job = real_job_in(fixture, name, self.id, 2 + self.jobs.len() as u64);
        self.logs.push((job["id"].as_u64().unwrap(), log.to_string()));
        self.jobs.push(job);
        self.plan = plan_expecting(&self.plan, name);
        self
    }
    /// Edits the job `name` of this run.
    fn edit(mut self, name: &str, f: impl FnOnce(&mut Value)) -> Run {
        let job = self
            .jobs
            .iter_mut()
            .find(|j| j["name"].as_str().unwrap().starts_with(name))
            .expect("the job");
        f(job);
        self
    }
    /// Takes job `name` out of the plan's `expected` map: the plan did not declare it.
    fn undeclared(mut self, name: &str) -> Run {
        let (line, rest) = self.plan.split_once('\n').expect("a scope line");
        let mut v: Value = serde_json::from_str(line.strip_prefix("plan scope: ").expect("the scope line")).unwrap();
        v["expected"].as_object_mut().expect("expected").remove(name);
        self.plan = format!("plan scope: {v}\n{rest}");
        self
    }
    /// A run on which a tag may rest: its plan also expects the tests of the Windows set-up program, and they ran.
    fn for_a_tag(mut self) -> Run {
        let d = run_scope::test_for_tag();
        let (name, _) = d.expected.iter().find(|(_, e)| e.job == "setup-windows-tests").unwrap();
        let mut job = real_job("conformance", self.id, 2);
        job["name"] = json!(name);
        self.jobs.push(job);
        self.plan = format!("{}\nplan verdict: complete=true\n", d.line());
        self
    }
    fn partial(mut self, plan: &str) -> Run {
        self.plan = plan.to_string();
        // A job the fixture knows is in the plan's expected map, as the planner writes it (an old line has no map).
        for name in self
            .jobs
            .iter()
            .filter_map(|j| j["name"].as_str().map(str::to_string))
            .collect::<Vec<_>>()
        {
            self.plan = plan_expecting(&self.plan, &name);
        }
        self
    }
    /// The run's title: a run on [`LANDS`] was dispatched as a landing. A recorded run of an old train (`train/*`) was one too, from
    /// before the title said so.
    fn title(&self) -> &'static str {
        if self.branch == LANDS || self.branch.starts_with("train/") {
            "ci [dispatch 0123456789abcdef.full.landing]"
        } else {
            ""
        }
    }
    fn json(&self) -> Value {
        json!({"id": self.id, "display_title": self.title(), "path": format!("ci.yml@refs/heads/{}", self.branch), "event": self.event, "head_branch": self.branch,
               "head_sha": self.sha, "status": self.status, "conclusion": self.conclusion, "run_attempt": self.attempt,
               "created_at": "2026-11-22T00:00:00Z"})
    }
    fn info(&self) -> RunInfo {
        RunInfo {
            id: self.id,
            path: format!("ci.yml@refs/heads/{}", self.branch),
            event: self.event.into(),
            status: self.status.into(),
            conclusion: self.conclusion.into(),
            head_sha: self.sha.clone(),
            head_branch: self.branch.into(),
            created_at: "2026-11-22T00:00:00Z".into(),
            completed_at: String::new(),
            run_attempt: self.attempt,
            title: self.title().into(),
        }
    }
}

/// The server: the run list in pages of 50 (newest first, as given), and each run's jobs and logs.
fn server(runs: &[Run]) -> Fake {
    let mut f = Fake::default();
    for (i, chunk) in runs.chunks(50).enumerate() {
        f.json(
            &format!("{API}/runs?limit=50&page={}", i + 1),
            json!({"total_count": runs.len(), "workflow_runs": chunk.iter().map(Run::json).collect::<Vec<_>>()}),
        );
    }
    for r in runs {
        f.json(
            &format!("{API}/runs/{}/jobs?limit=50&page=1", r.id),
            json!({"total_count": r.jobs.len(), "jobs": r.jobs}),
        );
        for (n, jobs) in &r.earlier {
            f.json(
                &format!("{API}/runs/{}/attempts/{n}/jobs?limit=50&page=1", r.id),
                json!({"total_count": jobs.len(), "jobs": jobs}),
            );
        }
        // A job the server marks success shows what ran only through its log or its record (decision 550, P2-1): every job has a plain log
        // unless the test gives it one or takes it away (`forget_log`).
        for j in r.jobs.iter().filter(|j| j["conclusion"] == "success") {
            f.log(j["id"].as_u64().unwrap(), "ok\n");
        }
        f.log(r.jobs[0]["id"].as_u64().unwrap(), &r.plan);
        for (id, log) in &r.logs {
            f.log(*id, log);
        }
    }
    f
}

/// The plan reached these apps.
fn touched(apps: &[&str]) -> Touched {
    Touched {
        apps: apps.iter().map(|a| a.to_string()).collect(),
        expected: fixture_expected(),
        ..Touched::default()
    }
}

/// The plan reached every crate by a reason that is not a Cargo reach (a UI file, a script): every test of it is touched.
fn reached() -> Touched {
    Touched {
        flags: ["crates".to_string()].into(),
        expected: fixture_expected(),
        ..Touched::default()
    }
}

fn client(f: &mut Fake) -> Client<'_> {
    Client::new(f, "https://gitea.invalid", "decryp7/paddock", "t")
}

fn base(f: &mut Fake, first_parent: &[String], t: Touched) -> Option<Base> {
    find_base(&mut client(f), "ci.yml", first_parent, &mut |_, _| Some(t.clone())).unwrap()
}

/// The outcome of a run on the declared scope.
fn grade_on(f: &mut Fake, r: &Run, t: Touched) -> Outcome {
    grade_run(&mut client(f), &r.info(), &mut |_| Some(t.clone()))
}

fn grade(f: &mut Fake, r: &Run, t: Touched) -> Outcome {
    grade_on(f, r, t)
}

/// The runs are moved into the server: a copy of one, made from its parts.
fn clone_run(r: &Run) -> Run {
    Run {
        id: r.id,
        sha: r.sha.clone(),
        event: r.event,
        branch: r.branch,
        conclusion: r.conclusion,
        status: r.status,
        attempt: r.attempt,
        plan: r.plan.clone(),
        jobs: r.jobs.clone(),
        logs: r.logs.clone(),
        earlier: r.earlier.clone(),
    }
}

fn older_clone(r: &Run) -> Run {
    clone_run(r)
}

fn fix_items(o: &Outcome) -> &[FixItem] {
    match &o.result {
        GradedResult::GreenWithFixItems(items) => items,
        other => panic!("not green with fix items: {other:?}"),
    }
}

#[test]
fn a_landing_run_with_flaky_only_failures_in_untouched_targets_is_complete_green_with_fix_items_and_the_base() {
    // Train 19's 8610 shape, from its real job records and log: the landing run is red, every failed job is a FLAKY test, and the
    // change reached other targets.
    let c = sha(2);
    let mut f = server(&[Run::landing(8610, &c, "failure").failing(CRATE, CRATE_FLAKY)]);
    let b = base(&mut f, std::slice::from_ref(&c), touched(&["debrief"])).expect("a base");
    assert_eq!((b.sha.as_str(), b.run), (c.as_str(), 8610));
    assert_eq!(b.outcome.scope, Scope::Complete);
    let items = fix_items(&b.outcome);
    assert_eq!(items.len(), 1);
    assert_eq!((items[0].job.as_str(), items[0].job_id), (CRATE, 861004));
    assert!(
        items[0].test.contains("a_browser_ended_by_force_leaves_nothing_behind"),
        "{items:?}"
    );
    assert!(items[0].url.ends_with("/actions/runs/8610/jobs/861004"), "{items:?}");
    assert!(b.outcome.is_base() && !b.outcome.is_tag_green(), "a tag needs plain green");
}

/// Roadmap 1994, review 960: a flaky test among last time's failures ended the job, Clippy and the job's own tests never ran, and the run was
/// green with a fix item. A flaky test is forgiven only in a job that did all its steps, whatever left them out.
#[test]
fn a_job_that_left_steps_out_is_never_green_although_only_a_flaky_test_failed() {
    let c = sha(2);
    let graded = |says_end: bool, end: Option<bool>, edit: &dyn Fn(&mut Value)| {
        let said = end.map_or_else(String::new, |early| {
            format!("\n::group::{}\n{}", job_end::RECORD_STEP, job_end::line(early))
        });
        let mut run = Run::landing(8610, &c, "failure")
            .failing(CRATE, &format!("{}{said}", CRATE_FLAKY.trim_end()))
            .edit(CRATE, |j| edit(j));
        if says_end {
            let whole = run
                .plan
                .replace("\"projects\":[\"crates\"]", "\"projects\":[\"crates\"],\"says_end\":true");
            assert_ne!(whole, run.plan);
            run.plan = whole;
        }
        let mut f = server_by_sha(&[run]);
        verdict::landing_verdict_with(&mut client(&mut f), "ci.yml", &c, None, &mut |_, _| Some(touched(&["debrief"]))).0
    };
    let as_it_was = |_: &mut Value| {};
    // A plan from before jobs said how they ended, and a job that did all its steps.
    for (says_end, end) in [(false, None), (false, Some(false)), (true, Some(false))] {
        take_notices();
        let v = graded(says_end, end, &as_it_was);
        assert!(
            matches!(&v, verdict::Verdict::GreenWithFixItems { items, .. } if items.len() == 1),
            "{v:?}"
        );
        // What rests on a job that could not say it is told.
        let told = take_notices().iter().any(|n| n.contains("its log does not tell"));
        assert_eq!(told, end.is_none());
    }
    for (says_end, end, why) in [
        (true, Some(true), "was ended early"),
        (false, Some(true), "was ended early"),
        (true, None, "does not say whether it did all its steps"),
    ] {
        let v = graded(says_end, end, &as_it_was);
        assert!(matches!(&v, verdict::Verdict::NotMeasured(w) if w.contains(why)), "{v:?}");
    }
    // The server's own list: only last time's tests ran, whatever the job says of itself.
    let only_first = |job: &mut Value| {
        let own = "Tests (workspace, every feature)";
        let step = |name: &str, conclusion: &str| json!({"name": name, "number": 1, "status": "completed", "conclusion": conclusion});
        job["steps"] = json!([
            step(crate::plan_since::FIRST_STEP, "failure"),
            step("Clippy", "skipped"),
            step(own, "skipped")
        ]);
    };
    let v = graded(true, Some(false), &only_first);
    assert!(
        matches!(&v, verdict::Verdict::NotMeasured(w) if w.contains("only the tests that failed last time")),
        "{v:?}"
    );
}

#[test]
fn the_base_is_found_among_first_parent_commits_whatever_their_push_run_concluded() {
    // The 8554/8555 shape: the train's run 8554 is green; the pushes after it were cancelled (8341) or failed with a FLAKY only (8555);
    // a push that reused a run declared less. The newest commit has only a cancelled push and a reusing one.
    let (newest, landed, older) = (sha(3), sha(2), sha(1));
    let runs = [
        Run::push(8556, &newest, "success").partial(run_scope::TEST_PARTIAL),
        Run::push(8555, &landed, "failure").failing(CRATE, CRATE_FLAKY),
        Run::push(8341, &newest, "cancelled"),
        Run::landing(8554, &landed, "success"),
        Run::push(8045, &older, "success"),
    ];
    let mut f = server(&runs);
    let b = base(&mut f, &[newest, landed.clone(), older], touched(&["debrief"])).expect("a base");
    assert_eq!(
        b.sha, landed,
        "the cancelled and reusing pushes are no evidence; the old green 8045 is not the base"
    );
    assert_eq!(
        b.run, 8555,
        "the newest complete run of the commit decides, and its FLAKY-only failure is fix items"
    );
    assert!(matches!(b.outcome.result, GradedResult::GreenWithFixItems(_)));
}

#[test]
fn a_flaky_test_in_a_project_the_plan_reached_beyond_cargo_is_red() {
    // A project reached for a reason that is not a Cargo reach (a UI file, a script) touches every test of it. (The strict reading of
    // 2026-11-23 is gone: a Cargo-only reach grades per package, see train_t_ below; decision 95, user 2026-11-26.)
    let c = sha(2);
    let r = Run::landing(8610, &c, "failure").failing(CRATE, CRATE_FLAKY);
    let mut f = server(std::slice::from_ref(&r));
    assert_eq!(base(&mut f, std::slice::from_ref(&c), reached()), None);
    let o = grade(&mut f, &r, reached());
    assert!(matches!(&o.result, GradedResult::Red(why) if why.contains("reached")), "{o:?}");
    // The same log is fix items when the plan reached something else; an app job likewise by its app.
    assert!(matches!(
        grade(&mut f, &r, touched(&["debrief"])).result,
        GradedResult::GreenWithFixItems(_)
    ));
    let app = Run::landing(8611, &c, "failure").failing(APP, APP_FLAKY);
    let mut f = server(std::slice::from_ref(&app));
    assert!(matches!(grade(&mut f, &app, touched(&["spotter"])).result, GradedResult::Red(_)));
    assert!(matches!(
        grade(&mut f, &app, touched(&["dyno"])).result,
        GradedResult::GreenWithFixItems(_)
    ));
}

#[test]
fn a_test_that_failed_both_tries_is_red_even_in_an_untouched_target() {
    let c = sha(2);
    let r = Run::landing(8610, &c, "failure").failing(CRATE, &format!("Job: crate\n{BOTH_TRIES}"));
    let mut f = server(std::slice::from_ref(&r));
    assert_eq!(base(&mut f, std::slice::from_ref(&c), touched(&["debrief"])), None);
    let o = grade(&mut f, &r, touched(&["debrief"]));
    assert!(matches!(&o.result, GradedResult::Red(why) if why.contains("both tries")), "{o:?}");
}

#[test]
fn a_step_that_is_not_a_test_failing_is_red() {
    let c = sha(2);
    let r = Run::landing(8610, &c, "failure").failing(CRATE, "Job: crate\nerror: could not compile `paddock-x`\n");
    let mut f = server(std::slice::from_ref(&r));
    assert_eq!(base(&mut f, std::slice::from_ref(&c), touched(&["debrief"])), None);
    let o = grade(&mut f, &r, touched(&["debrief"]));
    assert!(matches!(&o.result, GradedResult::Red(why) if why.contains("not a test")), "{o:?}");
}

#[test]
fn a_flaky_job_with_another_failed_step_is_red_and_one_with_no_listed_failed_step_is_not_measured() {
    // ER-33: the log shows a FLAKY test, but the API lists a second failed step in the same job (here the real job with a lint step
    // failed too, or with no failed step at all).
    let c = sha(2);
    let with_steps = |steps: &[(&str, &str)]| {
        let steps: Vec<Value> = steps
            .iter()
            .enumerate()
            .map(|(i, (n, c))| json!({"name": n, "number": i, "status": "completed", "conclusion": c}))
            .collect();
        Run::landing(8610, &c, "failure")
            .failing(CRATE, CRATE_FLAKY)
            .edit(CRATE, |j| j["steps"] = json!(steps))
    };
    let test = "Tests (workspace, every feature)";
    let both = with_steps(&[(test, "failure"), ("Clippy", "failure")]);
    let mut f = server(std::slice::from_ref(&both));
    let o = grade(&mut f, &both, touched(&["debrief"]));
    assert!(
        matches!(&o.result, GradedResult::Red(why) if why.contains("Clippy") && why.contains("not a test step")),
        "{o:?}"
    );
    let ok = with_steps(&[("Clippy", "success"), (test, "failure")]);
    let mut f = server(std::slice::from_ref(&ok));
    assert!(matches!(
        grade(&mut f, &ok, touched(&["debrief"])).result,
        GradedResult::GreenWithFixItems(_)
    ));
    let none = with_steps(&[(test, "success")]);
    let mut f = server(std::slice::from_ref(&none));
    assert!(matches!(
        grade(&mut f, &none, touched(&["debrief"])).result,
        GradedResult::NotMeasured(_)
    ));
}

#[test]
fn a_flaky_app_job_with_a_lint_annotation_inside_app_gates_is_red_and_an_unreadable_composite_failure_is_not_measured() {
    // ER-44: app-gates is one step in the API; which command failed inside it is only in the `::error::failed` annotations.
    let c = sha(2);
    let grade_log = |log: &str| {
        let r = Run::landing(8610, &c, "failure").failing(APP, log);
        let mut f = server(std::slice::from_ref(&r));
        grade(&mut f, &r, touched(&["dyno"]))
    };
    // Control: the real capture, whose one failed command is the nextest run and whose app is not reached: fix items.
    assert!(matches!(grade_log(APP_FLAKY).result, GradedResult::GreenWithFixItems(_)));
    // A lint annotation (the real line with its command replaced) is red, though the log also shows only FLAKY tests.
    let lint = APP_FLAKY.replace(
        "cargo nextest run --workspace --profile ci",
        "cargo clippy --workspace --all-targets -- -D warnings",
    );
    assert_ne!(lint, APP_FLAKY);
    let o = grade_log(&lint);
    assert!(matches!(&o.result, GradedResult::Red(why) if why.contains("clippy")), "{o:?}");
    // A composite failure that does not show the failed command and the composite is not measured: one `##[error]` line less.
    let one: String = APP_FLAKY
        .lines()
        .take(APP_FLAKY.lines().count() - 1)
        .map(|l| format!("{l}\n"))
        .collect();
    assert!(matches!(grade_log(&one).result, GradedResult::NotMeasured(_)));
}

#[test]
fn a_step_skipped_because_of_a_failure_makes_the_run_partial_not_green_on_either_basis() {
    // The declared job (conformance) was skipped after another job failed: the run did less than it declared. In the report-only
    // phase the old line (complete=true) still says complete, but fix items need the declared scope to have run (P1-1).
    let c = sha(2);
    let skipped = Run::landing(8610, &c, "failure")
        .failing(CRATE, CRATE_FLAKY)
        .edit("conformance", |j| j["conclusion"] = json!("skipped"));
    let ok = Run::landing(8610, &c, "failure").failing(CRATE, CRATE_FLAKY);
    {
        let mut f = server(std::slice::from_ref(&skipped));
        let o = grade_on(&mut f, &skipped, touched(&["debrief"]));
        assert!(!o.is_base(), "{o:?}");
        assert!(!matches!(o.result, GradedResult::GreenWithFixItems(_)), "{o:?}");
        assert!(o.scope == Scope::Partial, "{o:?}");
        // Positive control: with the job run, the same failure is a base on both bases.
        let mut f = server(std::slice::from_ref(&ok));
        assert!(grade_on(&mut f, &ok, touched(&["debrief"])).is_base(), "ok");
    }
}

#[test]
fn a_newer_failed_full_run_blocks_an_older_green_one_even_when_it_is_graded_but_not_granted() {
    // P1 of review round 2: the older run is complete and green; the newer one failed with only a FLAKY test but a declared job was
    // skipped (or its declared scope cannot be shown). The newest full run decides (ER-15): the commit is not green.
    let c = sha(2);
    let older = Run::push(8600, &c, "success");
    let skipped = Run::landing(8601, &c, "failure")
        .failing(CRATE, CRATE_FLAKY)
        .edit("conformance", |j| j["conclusion"] = json!("skipped"));
    let newer = &skipped;
    {
        let runs = [older_clone(&older), clone_run(newer)];
        let mut f = server(&runs);
        let refs: Vec<RunInfo> = runs.iter().map(Run::info).collect();
        let refs: Vec<&RunInfo> = refs.iter().collect();
        let got = commit_outcome(&mut client(&mut f), &refs, &mut |_| Some(touched(&["debrief"]))).expect("an outcome");
        assert_eq!(got.run, newer.id, "the newer run decides");
        // A line that gives no job names cannot place the FLAKY test: it is red (touched), where a skipped declared job blocks.
        assert!(
            (got.outcome.blocking || matches!(got.outcome.result, GradedResult::Red(_))) && !got.outcome.is_base(),
            "{got:?}"
        );
        let found = find_base(&mut client(&mut f), "ci.yml", std::slice::from_ref(&c), &mut |_, _| {
            Some(touched(&["debrief"]))
        });
        assert_eq!(found.unwrap(), None, "no base");
    }
    // Positive control: a newer run that is only smaller (a smoke push) does not block: the older green decides.
    let smoke = Run::push(8603, &c, "success").partial(run_scope::TEST_PARTIAL);
    let runs = [older_clone(&older), smoke];
    let mut f = server(&runs);
    assert_eq!(base(&mut f, std::slice::from_ref(&c), touched(&[])).map(|b| b.run), Some(8600));
}

#[test]
fn a_declared_job_that_did_not_run_makes_a_run_partial_and_the_old_line_alone_decides_nothing() {
    // P2-0: a skipped declared job makes the run partial, green or not; a run with the old line only (no scope line, as the runs before
    // ADR 0113) declared nothing, so it is partial too (decision 932 of 2026-12-23: the declared scope decides for every producer).
    let c = sha(2);
    for conclusion in ["success", "failure"] {
        let r = Run::landing(8610, &c, conclusion).edit("conformance", |j| j["conclusion"] = json!("skipped"));
        {
            let mut f = server(std::slice::from_ref(&r));
            let o = grade_on(&mut f, &r, touched(&[]));
            assert!(o.scope == Scope::Partial && !o.is_base(), "{conclusion}: {o:?}");
        }
        // The old line on its own (no scope line, as the runs before ADR 0113) declares nothing: partial, never complete.
        let old = Run::landing(8611, &c, conclusion).partial("plan verdict: complete=true\n");
        let mut f = server(std::slice::from_ref(&old));
        let o = grade_on(&mut f, &old, touched(&[]));
        assert_eq!(o.scope, Scope::Partial, "{conclusion}: {o:?}");
        assert!(!o.is_base(), "{conclusion}: {o:?}");
    }
}

#[test]
fn a_cancelled_job_in_a_failed_run_is_not_measured_on_either_basis() {
    let c = sha(2);
    let r = Run::landing(8610, &c, "failure")
        .failing(CRATE, CRATE_FLAKY)
        .edit("conformance", |j| j["conclusion"] = json!("cancelled"));
    let ok = Run::landing(8610, &c, "failure").failing(CRATE, CRATE_FLAKY);
    {
        let mut f = server(std::slice::from_ref(&r));
        let o = grade_on(&mut f, &r, touched(&["debrief"]));
        assert!(!o.is_base(), "{o:?}");
        assert!(!matches!(o.result, GradedResult::GreenWithFixItems(_)), "{o:?}");
        let mut f = server(std::slice::from_ref(&ok));
        assert!(grade_on(&mut f, &ok, touched(&["debrief"])).is_base());
    }
    // A cancelled job the plan did not declare (it is not in the declared scope): the run is still not measured, never fix items.
    let other = Run::landing(8610, &c, "failure")
        .failing(CRATE, CRATE_FLAKY)
        .failing(APP, "Job: app\n")
        .undeclared(APP)
        .edit(APP, |j| j["conclusion"] = json!("cancelled"));
    let mut f = server(std::slice::from_ref(&other));
    assert!(matches!(
        grade_on(&mut f, &other, touched(&["debrief"])).result,
        GradedResult::NotMeasured(_)
    ));
}

#[test]
fn a_smoke_or_partial_run_never_becomes_the_base() {
    let (a, b) = (sha(2), sha(1));
    let runs = [
        Run::push(8700, &a, "success").partial(run_scope::TEST_PARTIAL),
        Run::landing(8701, &b, "success").partial(run_scope::TEST_OS_ONLY),
    ];
    let mut f = server(&runs);
    assert_eq!(base(&mut f, &[a, b], touched(&[])), None, "green but partial is not a base");
}

#[test]
fn a_test_report_that_cannot_be_read_is_not_measured() {
    let c = sha(2);
    // The real capture cut before its summary: nextest started and never finished in the log.
    let cut: String = CRATE_FLAKY
        .lines()
        .filter(|l| !l.contains("Summary"))
        .map(|l| format!("{l}\n"))
        .collect();
    for log in [Some(cut), None] {
        let mut r = Run::landing(8610, &c, "failure");
        match &log {
            Some(l) => r = r.failing(CRATE, l),
            None => {
                r = r.failing(CRATE, "");
                r.logs.clear();
            }
        }
        let mut f = server(std::slice::from_ref(&r));
        let o = grade(&mut f, &r, touched(&["debrief"]));
        assert!(matches!(o.result, GradedResult::NotMeasured(_)), "{o:?}");
        assert_eq!(
            base(&mut f, std::slice::from_ref(&c), touched(&["debrief"])),
            None,
            "not measured is no base"
        );
    }
}

#[test]
fn a_cancelled_run_is_partial_not_measured_never_a_pass_or_a_failure() {
    let c = sha(2);
    let r = Run::push(8341, &c, "cancelled");
    let mut f = server(std::slice::from_ref(&r));
    let o = grade_on(&mut f, &r, Touched::default());
    assert_eq!(o.scope, Scope::Partial);
    assert!(matches!(o.result, GradedResult::NotMeasured(_)), "{o:?}");
    assert!(!o.is_base() && !o.is_tag_green());
    assert_eq!(f.requested().len(), 0, "a cancelled run costs no call");
}

#[test]
fn a_whole_tree_run_is_complete_whatever_its_base_and_ends_the_chain() {
    // A nightly (schedule) or a plan of `all` declares the whole scope without any base: complete, and a base for the next push.
    let c = sha(2);
    let mut nightly = Run::landing(8800, &c, "success");
    nightly.event = "schedule";
    nightly.branch = "main";
    let mut f = server(std::slice::from_ref(&nightly));
    let o = grade(&mut f, &nightly, Touched::default());
    assert_eq!((o.scope, o.result), (Scope::Complete, GradedResult::Green));
    assert_eq!(
        base(&mut f, std::slice::from_ref(&c), Touched::default()).map(|b| b.run),
        Some(8800)
    );
}

/// Nextest's code for a FLAKY test hides the 6 of a test that could not look; the line in the log doesn't.
#[test]
fn a_job_with_a_test_that_could_not_look_is_not_measured_with_and_without_a_flaky_test() {
    let blind = "2026-12-27T12:00:00.0000000Z ::error::not measured: 1 tests (parts a). Next step: install one\n";
    let result = |log: &str, clippy: &str| {
        let r = Run::landing(8610, &sha(2), "failure").failing(CRATE, log).edit(CRATE, |j| {
            j["steps"] = json!([
                {"name": "Clippy", "number": 1, "status": "completed", "conclusion": clippy},
                {"name": "Tests (workspace, every feature)", "number": 2, "status": "completed", "conclusion": "failure"},
            ]);
        });
        let mut f = server(std::slice::from_ref(&r));
        grade(&mut f, &r, touched(&["debrief"])).result
    };
    assert!(
        matches!(result(CRATE_FLAKY, "success"), GradedResult::GreenWithFixItems(_)),
        "the control"
    );
    let only = format!("Job: crate\n{blind}Failure - Main tests\n");
    for log in [format!("{CRATE_FLAKY}{blind}"), only] {
        let got = result(&log, "success");
        assert!(
            matches!(&got, GradedResult::NotMeasured(why) if why.contains("1 tests (parts a)")),
            "{got:?}"
        );
        let got = result(&log, "failure");
        assert!(matches!(&got, GradedResult::Red(why) if why.contains("Clippy")), "{got:?}");
    }
}

#[test]
fn a_run_rerun_in_place_is_graded_on_its_earlier_attempts_too() {
    // P1-3: Gitea keeps the run id on a rerun, so the last attempt's FLAKY-only failure could hide a failed job of attempt 1.
    let c = sha(2);
    let attempt1_failed = vec![
        real_job("plan", 8610, 0),
        real_job("conformance", 8610, 1),
        real_job(CRATE, 8610, 2),
    ];
    let attempt1_clean = vec![real_job("plan", 8610, 0), real_job("conformance", 8610, 1)];
    let rerun = |earlier: Option<Vec<Value>>| {
        let mut r = Run::landing(8610, &c, "failure").failing(CRATE, CRATE_FLAKY);
        r.attempt = 2;
        if let Some(jobs) = earlier {
            r.earlier.push((1, jobs));
        }
        r
    };
    let red = rerun(Some(attempt1_failed));
    let mut f = server(std::slice::from_ref(&red));
    // The failed job's own log shows the failure (a job whose log is missing is asked for its result record instead, decision 172).
    f.log(861002, "Job: crate\nFailure - Main tests\nCleaning up container for job crate\n");
    assert!(matches!(&grade(&mut f, &red, touched(&["debrief"])).result, GradedResult::Red(w) if w.contains("attempt 1")));
    let unread = rerun(None);
    let mut f = server(std::slice::from_ref(&unread));
    assert!(matches!(
        grade(&mut f, &unread, touched(&["debrief"])).result,
        GradedResult::NotMeasured(_)
    ));
    let clean = rerun(Some(attempt1_clean));
    let mut f = server(std::slice::from_ref(&clean));
    assert!(matches!(
        grade(&mut f, &clean, touched(&["debrief"])).result,
        GradedResult::GreenWithFixItems(_)
    ));
}

/// Review P2-1 (decision 550): a job the server marks success with neither a log nor a result record is not measured, never a pass.
#[test]
fn a_success_job_with_neither_log_nor_record_is_not_measured() {
    let bare = Run::landing(8901, &sha(9), "success");
    let mut f = server(std::slice::from_ref(&bare));
    f.forget_log(890101);
    assert!(
        matches!(grade(&mut f, &bare, touched(&[])).result, GradedResult::NotMeasured(w) if w.contains("no log")),
        "no log, no record"
    );
    // The control: the same run with its log is green.
    let mut logged = Run::landing(8901, &sha(9), "success");
    logged.logs.push((890101, "ok\n".into()));
    let mut f = server(std::slice::from_ref(&logged));
    assert_eq!(grade(&mut f, &logged, touched(&[])).result, GradedResult::Green);
}

#[test]
fn the_change_of_a_train_is_measured_from_the_last_good_commit_not_from_its_last_member() {
    // P1-4: a train lands by fast-forward, so `sha^1` is only its last member. Two members, m1 touched the spotter app and m2 the
    // dyno app; the last good commit is B. The FLAKY is in spotter's job: planning from `m2^1` would call it untouched.
    let (head, m1, b) = (sha(3), sha(2), sha(1));
    let good = Run::push(8500, &b, "success");
    let mut f = server(std::slice::from_ref(&good));
    let asked = std::cell::RefCell::new(Vec::new());
    let mut plan_of = |from: &str, to: &str| {
        asked.borrow_mut().push((from.to_string(), to.to_string()));
        // The plan of the range B..head reaches both members' apps; of m1..head (the `^1` range) only dyno.
        Some(if from == b {
            touched(&["spotter", "dyno"])
        } else {
            touched(&["dyno"])
        })
    };
    let t = {
        let runs = Runs::read(&mut client(&mut f), "ci.yml").unwrap();
        touched_since_base(&mut client(&mut f), &runs, &[m1.clone(), b.clone()], &head, &mut plan_of).expect("planned")
    };
    assert_eq!(
        *asked.borrow(),
        vec![(b.clone(), head.clone())],
        "the range starts at the last good commit"
    );
    assert!(t.reaches(APP), "member 1's app is reached");
    // No good commit among the candidates: the change cannot be bounded, every target is reached.
    let mut f = server(&[]);
    let runs = Runs::read(&mut client(&mut f), "ci.yml").unwrap();
    let all = touched_since_base(&mut client(&mut f), &runs, &[m1], &head, &mut plan_of).expect("bounded as everything");
    assert!(all.all && all.reaches(APP) && all.reaches(CRATE));
    // A range that cannot be planned is not measured.
    let mut f = server(std::slice::from_ref(&good));
    let runs = Runs::read(&mut client(&mut f), "ci.yml").unwrap();
    assert_eq!(touched_since_base(&mut client(&mut f), &runs, &[b], &head, &mut |_, _| None), None);
}

#[test]
fn the_search_costs_pages_plus_the_candidate_runs_not_a_call_per_commit() {
    // 200 first-parent commits, 140 runs (three pages): 100 cancelled, 20 partial (a push that reused another run, a smoke run) and
    // 19 more cancelled, then one complete green one. A cancelled run costs nothing; each partial one a job list and a plan log; the
    // green one the same: whatever the number of commits, the calls are the pages plus two per run that is evidence.
    let commits: Vec<String> = (1..=200u32).rev().map(sha).collect();
    let mut runs: Vec<Run> = Vec::new();
    for i in 0..139u32 {
        let id = 9000 - u64::from(i);
        let c = &commits[i as usize];
        runs.push(if (100..120).contains(&i) {
            Run::push(id, c, "success").partial(run_scope::TEST_PARTIAL)
        } else {
            Run::push(id, c, "cancelled")
        });
    }
    runs.push(Run::landing(8000, &commits[139], "success"));
    let mut f = server(&runs);
    let b = base(&mut f, &commits, touched(&[])).expect("the green one is found");
    assert_eq!(b.sha, commits[139]);
    let calls = f.requested().len();
    // The deciding run's jobs that ran each have their log read once more: a job is complete only when its log (or its record) shows the
    // finished run (`job_record::finished`, ER-49), so the budget is the pages, two calls per run that is evidence, and the logs of the
    // jobs of the one run that decides (2 here: the fixture's jobs have a plain log each since decision 550, so none asks for its record).
    let (pages, evidence, deciding_job_logs) = (3, 20 + 1, 2);
    assert_eq!(
        calls,
        pages + 2 * evidence + deciding_job_logs,
        "pages plus a job list and a plan log per run that is evidence, plus the deciding run's job logs: {:?}",
        f.requested().len()
    );
    assert!(
        calls <= usize::try_from(MAX_PAGES).unwrap() + 2 * 201,
        "never more than the pages and two calls per candidate commit"
    );
}

#[test]
fn the_candidates_are_the_first_parent_commits_before_the_asking_one_newest_first() {
    let dir = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let out = crate::git_env::git()
            .arg("-C")
            .arg(dir.path())
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    git(&["init", "-q", "-b", "main"]);
    let mut shas = Vec::new();
    for n in 0..3 {
        git(&["commit", "-q", "--allow-empty", "-m", &format!("c{n}")]);
        shas.push(git(&["rev-parse", "HEAD"]));
    }
    assert_eq!(first_parent_before(dir.path(), &shas[2]), vec![shas[1].clone(), shas[0].clone()]);
    assert!(
        first_parent_before(dir.path(), &"f".repeat(40)).is_empty(),
        "an unknown commit gives no candidates, so everything runs"
    );
}

#[test]
fn the_search_with_a_touched_measure_reads_the_run_list_once() {
    // P2-2: a commit whose run failed with only FLAKY tests needs a measure of what its change touched, which searches for the last good
    // commit in the same run list. 150 commits, runs on three pages; the newest candidate is a FLAKY-only landing (it asks the measure,
    // which is not constant: it plans a range from the base it found), the last one the plain green base. The run list is read in three
    // requests in all, however many measures run.
    let commits: Vec<String> = (1..=150u32).rev().map(sha).collect();
    let mut runs: Vec<Run> = vec![Run::landing(9500, &commits[0], "failure").failing(CRATE, CRATE_FLAKY)];
    for i in 1..139u32 {
        runs.push(Run::push(9000 - u64::from(i), &commits[i as usize], "cancelled"));
    }
    runs.push(Run::landing(8000, &commits[139], "success"));
    let mut f = server(&runs);
    let planned = std::cell::RefCell::new(Vec::new());
    let found = {
        let mut c = client(&mut f);
        let list = Runs::read(&mut c, "ci.yml").unwrap();
        find_base_in(&mut c, &list, &commits, &mut |c, list, sha| {
            let at = commits.iter().position(|x| x == sha).unwrap();
            touched_since_base(c, list, &commits[at + 1..], sha, &mut |b, h| {
                planned.borrow_mut().push((b.to_string(), h.to_string()));
                Some(touched(&["debrief"]))
            })
        })
    };
    // The FLAKY reaches nothing of the change, so the newest commit is the base, with fix items.
    let base = found.expect("a base");
    assert_eq!(base.sha, commits[0]);
    assert!(matches!(base.outcome.result, GradedResult::GreenWithFixItems(_)));
    assert_eq!(
        *planned.borrow(),
        vec![(commits[139].clone(), commits[0].clone())],
        "the range starts at the last good commit"
    );
    let pages = f.requested().iter().filter(|u| u.contains("/runs?limit=50&page=")).count();
    assert_eq!(pages, 3, "the run list is read once: {:?}", f.requested());
}

// ---- ADR 0117 WP-8: the base of a landing dispatch (G1, G14) ----

fn landing_inputs(f: &mut Fake, git_ref: &str, inputs: &[(&str, &str)], chain: &[String]) -> (Vec<(String, String)>, Vec<String>) {
    landing_inputs_as(f, git_ref, true, inputs, chain)
}

/// [`landing_inputs`], for a dispatch that declares itself a landing (`ci dispatch --landing`) or not.
fn landing_inputs_as(
    f: &mut Fake,
    git_ref: &str,
    landing: bool,
    inputs: &[(&str, &str)],
    chain: &[String],
) -> (Vec<(String, String)>, Vec<String>) {
    let given: Vec<(String, String)> = inputs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let mut said = Vec::new();
    let got = super::super::landing::with_landing_base(
        "ci.yml",
        git_ref,
        landing,
        given,
        &mut || Ok(base(f, chain, touched(&[])).map(|b| (b.sha, b.run))),
        &mut |l| said.push(l.to_string()),
    );
    (got, said)
}

#[test]
fn a_landing_carries_the_last_complete_commit_of_main_as_its_landing_base() {
    // The 8554 shape: main's tip was tested by its landing's run; a push after it was cancelled.
    let (tip, older) = (sha(2), sha(1));
    let mut f = server(&[
        Run::push(8341, &tip, "cancelled"),
        Run::landing(8554, &tip, "success"),
        Run::push(8045, &older, "success"),
    ]);
    let (got, said) = landing_inputs(&mut f, "feat/x", &[], &[tip.clone(), older]);
    assert_eq!(got, vec![("landing_base".to_string(), tip)], "{said:?}");
    assert!(said.iter().any(|l| l.contains("run 8554")), "{said:?}");
}

#[test]
fn a_landing_without_a_complete_base_stays_as_it_was_and_the_run_tests_everything() {
    // Fail closed: only a partial run, no run at all, and runs that cannot be read send no base.
    let (a, b) = (sha(2), sha(1));
    let mut f = server(&[Run::push(8700, &a, "success").partial(run_scope::TEST_PARTIAL)]);
    let (got, said) = landing_inputs(&mut f, "feat/x", &[], &[a.clone(), b.clone()]);
    assert!(got.is_empty(), "{got:?}");
    assert!(said.iter().any(|l| l.contains("tests everything")), "{said:?}");
    let mut said = Vec::new();
    let got = super::super::landing::with_landing_base("ci.yml", "feat/x", true, vec![], &mut || Err("HTTP 500".into()), &mut |l| {
        said.push(l.to_string())
    });
    assert!(got.is_empty() && said.iter().any(|l| l.contains("HTTP 500")), "{got:?} {said:?}");
}

#[test]
fn only_a_full_ci_dispatch_of_a_branch_is_a_landing_run_nightly_tags_and_the_other_kinds_stay_whole_tree() {
    let tip = sha(2);
    let mut f = server(&[Run::landing(8554, &tip, "success")]);
    // Positive control: the same world gives the full dispatch a base.
    assert_eq!(landing_inputs(&mut f, "feat/x", &[], std::slice::from_ref(&tip)).0.len(), 1);
    // Whole-tree runs (a tag, a manual run on main, the nightly's ref) and every other kind of run ask for nothing and change nothing.
    for (git_ref, inputs) in [
        ("refs/tags/v1.0.0", vec![]),
        ("main", vec![]),
        ("feat/x", vec![("base", "origin/main")]),
        ("feat/x", vec![("since_run", "8001")]),
        ("feat/x", vec![("os", "linux")]),
        ("feat/x", vec![("app", "dyno")]),
        ("feat/x", vec![("landing_base", "abc")]),
    ] {
        let mut asked = false;
        let given: Vec<(String, String)> = inputs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let got = super::super::landing::with_landing_base(
            "ci.yml",
            git_ref,
            true,
            given.clone(),
            &mut || {
                asked = true;
                Ok(None)
            },
            &mut |_| {},
        );
        assert!(!asked && got == given, "{git_ref} {inputs:?}: asked={asked} got={got:?}");
    }
    // Another workflow (an app's own) is not ci.yml.
    let got = super::super::landing::with_landing_base("dyno.yml", "feat/x", true, vec![], &mut || Ok(Some(("a".into(), 1))), &mut |_| {});
    assert!(got.is_empty());
}

#[test]
fn a_dispatch_that_declares_a_landing_on_a_branch_carries_the_landing_base_and_an_undeclared_one_does_not() {
    // `./dev land` dispatches the branch itself (no name says it): the declaration is what makes it a landing run.
    let tip = sha(2);
    let mut f = server(&[Run::landing(8554, &tip, "success")]);
    let chain = std::slice::from_ref(&tip);
    let (got, _) = landing_inputs_as(&mut f, "ci/landing-run-role", true, &[], chain);
    assert_eq!(got, vec![("landing_base".to_string(), tip.clone())]);
    assert!(
        landing_inputs_as(&mut f, "ci/landing-run-role", false, &[], chain).0.is_empty(),
        "no declaration, no landing"
    );
    assert!(
        landing_inputs_as(&mut f, "main", true, &[], chain).0.is_empty(),
        "main is no landing"
    );
    assert!(landing_inputs_as(&mut f, "ci/x", true, &[("base", "abc")], chain).0 == vec![("base".to_string(), "abc".to_string())]);
}

#[test]
fn a_smoke_push_followed_by_a_code_push_plans_from_the_last_complete_commit() {
    // WP-4's golden: a plumbing-only push (smoke, partial) sits between the last complete commit and the new head, so the landing
    // diffs from the commit before the smoke push (and runs the plumbing change's jobs too).
    let (code, smoke, complete) = (sha(3), sha(2), sha(1));
    let mut f = server(&[
        Run::push(8802, &smoke, "success").partial(run_scope::TEST_PARTIAL),
        Run::landing(8801, &complete, "success"),
    ]);
    let (got, _) = landing_inputs(&mut f, "feat/x", &[], &[code, smoke, complete.clone()]);
    assert_eq!(got, vec![("landing_base".to_string(), complete)]);
}

/// The plan line of a landing run that ran exactly its own diff's narrowed selection: the diff from `base`, the conformance job, and
/// `projects` that ran only their smoke set (the tools vm-smoke phase of a Debrief-spec-only train) or affected tests.
fn landing_line(base: &str, smoke: &[&str], affected: &[&str]) -> String {
    landing_line_from(Some(base), smoke, affected)
}

/// [`landing_line`] of a run that names no base it was diffed from (`None`).
fn landing_line_from(base: Option<&str>, smoke: &[&str], affected: &[&str]) -> String {
    let need = run_scope::Scope {
        jobs: ["conformance".to_string()].into(),
        engines: ["chromium".to_string(), "webkit".to_string()].into(),
        whole: true,
        os_full: true,
        ..run_scope::Scope::default()
    };
    let ran = run_scope::Scope {
        smoke: smoke.iter().map(|s| s.to_string()).collect(),
        affected: affected.iter().map(|s| s.to_string()).collect(),
        ..need.clone()
    };
    format!(
        "{}\n",
        run_scope::ci_scope(ran, false, need, false)
            .with_expected(run_scope::test_names(&["conformance"]))
            .with_base(base)
            .line()
    )
}

/// The server of [`server`], plus each run listed under its own commit (`runs?head_sha=`), as the verdict reader asks.
fn server_by_sha(runs: &[Run]) -> Fake {
    let mut f = server(runs);
    let mut by: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for r in runs {
        by.entry(r.sha.clone()).or_default().push(r.json());
    }
    for (s, list) in by {
        f.json(
            &format!("{API}/runs?head_sha={s}&limit=50&page=1"),
            json!({"total_count": list.len(), "workflow_runs": list}),
        );
    }
    f
}

#[test]
fn a_landing_run_of_its_own_narrowed_diff_lands_but_is_never_a_base_nor_tag_green() {
    // Review round 2, P1-A (the user's decision of 2026-11-23): a train whose ci.yml landing run ran its own diff's selection (here
    // the tools smoke phase, as for a train that touches only a Debrief spec) lands on it.
    let (main, head) = (sha(1), sha(2));
    let landing = Run::landing(8801, &head, "success").partial(&landing_line(&main, &["tools"], &[]));
    let mut f = server_by_sha(&[Run::push(8800, &main, "success"), clone_run(&landing)]);
    let o = grade(&mut f, &landing, touched(&[]));
    assert_eq!((o.scope, o.result.clone()), (Scope::Landing, GradedResult::Green), "{o:?}");
    assert!(o.lands(), "it lands");
    assert!(!o.is_base(), "never a base");
    assert!(!o.is_tag_green(), "never for a tag");
    assert_eq!(o.landing_base.as_deref(), Some(main.as_str()));
    // The landing verdict accepts it; the verdict of a tag or a base does not.
    let (v, from) = verdict::landing_verdict_with(&mut client(&mut f), "ci.yml", &head, None, &mut |_, _| Some(touched(&[])));
    assert_eq!(v, verdict::Verdict::Green { run: 8801 });
    assert_eq!(from.as_deref(), Some(main.as_str()));
    let plain = verdict::verdict_with_touched(&mut client(&mut f), "ci.yml", &head, None, &mut |_| Vec::new(), &mut |_, _| {
        Some(touched(&[]))
    });
    // Run 8983: the reason named the landing run with an empty cause, "8983 ()". It says why the run is not complete here.
    assert!(
        matches!(&plain, verdict::Verdict::Red { reason, .. }
            if reason.contains("8801 (a landing run") && reason.contains("smoke set") && reason.contains("tools") && !reason.contains("8801 ()")),
        "{plain:?}"
    );
    // Not a base: the search goes past it to the complete commit before it.
    assert_eq!(
        base(&mut f, &[head.clone(), main.clone()], touched(&[])).map(|b| b.sha),
        Some(main.clone())
    );
    // Controls: the same run with a job of its need not run, or planned for the whole tree, does not land.
    let short = Run::landing(8802, &head, "success").edit("conformance", |j| j["conclusion"] = json!("skipped"));
    let short = short.partial(&landing_line(&main, &["tools"], &[]));
    let mut f2 = server_by_sha(&[clone_run(&short)]);
    assert!(!grade(&mut f2, &short, touched(&[])).lands());
    let whole = landing_line(&main, &["tools"], &[]).replace("\"need_whole\":false", "\"need_whole\":true");
    let whole = Run::landing(8803, &head, "success").partial(&whole);
    let mut f3 = server_by_sha(&[clone_run(&whole)]);
    assert_eq!(grade(&mut f3, &whole, touched(&[])).scope, Scope::Partial);
}

#[test]
fn a_landing_run_with_a_flaky_test_of_an_untouched_target_has_fix_items_for_the_landing_reader_and_is_partial_for_the_plain_one() {
    // `ci fix-items` records what a landing leaves (docs/ci-schedules.md), and a commit that landed on a landing run is never complete:
    // read through the plain verdict it recorded nothing (8983) and said "last fully tested commit is ..." (9150). The landing reader,
    // the one `ci landing-held` and the queue use, gives the items.
    let (main, head) = (sha(1), sha(2));
    let landing = Run::landing(8821, &head, "failure")
        .failing(CRATE, CRATE_FLAKY)
        .partial(&landing_line(&main, &[], &["app:debrief"]));
    let mut f = server_by_sha(&[Run::push(8820, &main, "success"), clone_run(&landing)]);
    let (v, _) = verdict::landing_verdict_with(&mut client(&mut f), "ci.yml", &head, None, &mut |_, _| Some(touched(&["debrief"])));
    assert!(
        matches!(&v, verdict::Verdict::GreenWithFixItems { run: 8821, items } if items.len() == 1),
        "{v:?}"
    );
    let plain = verdict::verdict_with_touched(&mut client(&mut f), "ci.yml", &head, None, &mut |_| Vec::new(), &mut |_, _| {
        Some(touched(&["debrief"]))
    });
    assert!(matches!(plain, verdict::Verdict::Red { .. }), "{plain:?}");
}

#[test]
fn a_push_reuses_a_landing_run_only_when_it_tested_the_pushs_own_diff() {
    let (main, head, other) = (sha(1), sha(2), sha(3));
    let landing = |base: &str| {
        let mut r = Run::landing(8811, &head, "success").partial(&landing_line(base, &[], &["app:debrief"]));
        // Every job that ran has a log (the reuse reads them for FLAKY tests).
        r.logs.push((r.jobs[1]["id"].as_u64().unwrap(), "ok\n".into()));
        r
    };
    let decide = |r: Run| {
        let mut f = server_by_sha(&[Run::push(8810, &main, "success"), r]);
        crate::ci_runs::reuse::decide_with_touched(
            &mut client(&mut f),
            "ci.yml",
            &head,
            None,
            &mut |_| vec![main.clone()],
            &mut |_, _| Some(touched(&[])),
            &mut |_, _| false,
        )
    };
    assert!(decide(landing(&main)).skip(), "the landing ran this push's diff (from {main})");
    let other_diff = decide(landing(&other));
    assert!(!other_diff.skip(), "another diff: the push runs its own ({other_diff:?})");
}

/// A temporary repository in the shape of main and train 2026-11-26-g on 2026-11-25: main at `b` (b3ad2dd2d), then `x` (4284e23d5,
/// train f's landing); the train was cut from `b`, merged `x` (af3085462) and ends at `y` (4ca4c56ec), to which main fast-forwarded.
/// `x` changes `flip.txt`; `y` changes it back when `revert_flip`, so the diff from `b` does not hold it while the diff from `x` does.
struct Shape {
    dir: tempfile::TempDir,
    b: String,
    x: String,
    y: String,
}

/// A private copy of the shape's template, built once per machine (`paddock_testkit::git_fixture::template`: the shape's 14 git starts are paid once, not
/// by every test that reads it, ER-20); the commits' ids are in the template's `shas` file.
fn train_g_shape(revert_flip: bool) -> Shape {
    let name = if revert_flip { "shape-revert" } else { "shape" };
    let t = paddock_testkit::git_fixture::template_with(
        name,
        include_str!("tests.rs"),
        &[if revert_flip { "revert-flip" } else { "plain" }],
        |build, _, inputs| {
            let revert_flip = inputs == ["revert-flip"];
            let repo = build.join("repo");
            std::fs::create_dir_all(&repo).unwrap();
            let [b, x, y] = build_shape(&repo, revert_flip);
            std::fs::write(build.join("shas"), format!("{b}\n{x}\n{y}\n")).unwrap();
        },
    );
    let dir = tempfile::tempdir().unwrap();
    paddock_testkit::git_fixture::copy_tree(&t.join("repo"), dir.path());
    let shas = std::fs::read_to_string(t.join("shas")).unwrap();
    let mut it = shas.lines().map(str::to_string);
    Shape {
        dir,
        b: it.next().unwrap(),
        x: it.next().unwrap(),
        y: it.next().unwrap(),
    }
}

/// Budget (rule 85): a shape is a file copy of its template, not a build: two copies have the same commits, are private, and a write in
/// one is in neither the other nor the template.
#[test]
fn a_shape_is_a_private_copy_of_its_template_with_the_same_commits() {
    let (a, b) = (train_g_shape(false), train_g_shape(false));
    assert_eq!((&a.b, &a.x, &a.y), (&b.b, &b.x, &b.y));
    assert_ne!(a.dir.path(), b.dir.path());
    std::fs::write(a.dir.path().join("only-a.txt"), "a").unwrap();
    assert!(!b.dir.path().join("only-a.txt").try_exists().unwrap());
    assert!(paddock_testkit::path::is_dir(a.dir.path().join(".git")) && paddock_testkit::path::is_file(a.dir.path().join("y.txt")));
    assert_ne!(train_g_shape(true).dir.path().join("flip.txt"), a.dir.path().join("flip.txt"));
    assert_eq!(
        std::fs::read_to_string(train_g_shape(true).dir.path().join("flip.txt")).unwrap(),
        "a\n"
    );
    assert_eq!(std::fs::read_to_string(a.dir.path().join("flip.txt")).unwrap(), "b\n");
}

/// Builds the shape in `root` and returns the ids of `b`, `x` and `y`.
fn build_shape(root: &std::path::Path, revert_flip: bool) -> [String; 3] {
    let git = |args: &[&str]| {
        let out = crate::git_env::git()
            .arg("-C")
            .arg(root)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    let write = |p: &str, t: &str| std::fs::write(root.join(p), t).unwrap();
    git(&["init", "-q", "-b", "main"]);
    // LF checkouts on every OS before the first checkout (ER-61; the Windows runner's git wrote `a\r\n` here, run 9143).
    paddock_testkit::git_fixture::lf_only(root);
    write("flip.txt", "a\n");
    write("base.txt", "b\n");
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "b"]);
    let b = git(&["rev-parse", "HEAD"]);
    git(&["checkout", "-q", "-b", "train"]);
    write("member.txt", "m\n");
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "member"]);
    git(&["checkout", "-q", "main"]);
    write("flip.txt", "b\n");
    write("x.txt", "x\n");
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "x: train f lands"]);
    let x = git(&["rev-parse", "HEAD"]);
    git(&["checkout", "-q", "train"]);
    git(&[
        "merge",
        "-q",
        "--no-ff",
        "-m",
        "chore(train): merge origin/main (train f landed) into train g",
        "main",
    ]);
    if revert_flip {
        write("flip.txt", "a\n");
    }
    write("y.txt", "y\n");
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "y"]);
    let y = git(&["rev-parse", "HEAD"]);
    git(&["checkout", "-q", "main"]);
    git(&["merge", "-q", "--ff-only", "train"]);
    [b, x, y]
}

/// A recorded run (`tests/ci-runs/reuse-push-base`: runs 9030, 9045, 9054 and 9056 of 2026-11-25, `./dev ci record-fixture`; the
/// plan logs are the `plan scope:` line of each run's plan job, nothing else) on the commit `sha` of the temporary repository, its
/// recorded commits replaced by the shape's (`map`).
fn recorded(id: u64, sha: &str, map: &[(&str, &str)]) -> Run {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ci-runs/reuse-push-base");
    let read = |f: String| std::fs::read_to_string(dir.join(f)).unwrap();
    let run: Value = serde_json::from_str(&read(format!("run-{id}.json"))).unwrap();
    let jobs: Value = serde_json::from_str(&read(format!("jobs-{id}.json"))).unwrap();
    let jobs: Vec<Value> = jobs["jobs"].as_array().unwrap().clone();
    let mut plan = std::fs::read_to_string(dir.join(format!("plan-{id}.log"))).unwrap_or_default();
    for (from, to) in map {
        plan = plan.replace(from, to);
    }
    let leak = |s: &str| -> &'static str { Box::leak(s.to_string().into_boxed_str()) };
    // Every job that ran has a log (the reuse reads them for FLAKY tests); the plan job's is its scope line.
    let logs = jobs
        .iter()
        .skip(1)
        .filter(|j| j["conclusion"].as_str() != Some("skipped"))
        .map(|j| (j["id"].as_u64().unwrap(), "ok\n".to_string()))
        .collect();
    Run {
        id,
        sha: sha.to_string(),
        event: leak(run["event"].as_str().unwrap()),
        branch: leak(run["head_branch"].as_str().unwrap()),
        conclusion: leak(run["conclusion"].as_str().unwrap()),
        status: "completed",
        attempt: 1,
        plan,
        jobs,
        logs,
        earlier: Vec::new(),
    }
}

/// Push run 9056 asks whether train g's landing run 9054 on the same commit can be reused: main moved from `x` to `y`.
fn push_9056_reuse(s: &Shape, before: Option<&str>) -> crate::ci_runs::reuse::Reuse {
    const B: &str = "b3ad2dd2dc1a82f52c3388a4d96af5d2a9e9387d";
    const X: &str = "4284e23d53e0eebe5c7660e210ddbe0a0870f1b0";
    let map = [(B, s.b.as_str()), (X, s.x.as_str())];
    let mut asking = recorded(9056, &s.y, &map);
    asking.status = "in_progress";
    asking.conclusion = "";
    let mut f = server_by_sha(&[
        asking,
        recorded(9054, &s.y, &map),
        recorded(9045, &s.x, &map),
        recorded(9030, &s.b, &map),
    ]);
    crate::ci_runs::reuse::decide_with(&mut client(&mut f), "ci.yml", &s.y, Some(9056), s.dir.path(), before)
}

#[test]
fn a_push_that_fast_forwards_main_reuses_the_landing_run_that_tested_the_diff_from_mains_previous_tip() {
    // Runs 9054 and 9056: the landing run tested the diff from x (main's last complete commit, run 9045); the push moved main from x
    // to y, so its diff is from x too. Its own first-parent line runs through the train and never meets x.
    let s = train_g_shape(false);
    let r = push_9056_reuse(&s, Some(&s.x));
    assert!(matches!(r, crate::ci_runs::reuse::Reuse::Skip { run: 9054, .. }), "{r:?}");
}

#[test]
fn without_the_pushs_before_the_older_base_is_used_and_the_landing_run_is_not_reused() {
    // The control: the same runs with no `before` (no push event): the base is b, two mains back, and the landing run tested less.
    let s = train_g_shape(false);
    let r = push_9056_reuse(&s, None);
    assert!(
        matches!(&r, crate::ci_runs::reuse::Reuse::Run(why) if why.contains(&s.x) && why.contains(&s.b)),
        "{r:?}"
    );
}

#[test]
fn a_landing_diff_from_an_older_main_is_reused_only_when_it_holds_every_path_the_pushs_diff_changes() {
    let s = train_g_shape(false);
    // From b, an ancestor of the push's base x, with every path of x..y in b..y: it tested at least the push's diff.
    assert!(diff_covers(s.dir.path(), &s.b, &s.x, &s.y));
    // A run from a newer commit than the base never covers it, nor a commit git does not know.
    assert!(!diff_covers(s.dir.path(), &s.x, &s.b, &s.y));
    assert!(!diff_covers(s.dir.path(), &"e".repeat(40), &s.x, &s.y));
    // y changes flip.txt back to b's text: x..y holds it, b..y does not, so the diff from b tested less than the push.
    let r = train_g_shape(true);
    assert!(!diff_covers(r.dir.path(), &r.b, &r.x, &r.y));
}

#[test]
fn the_push_chain_is_mains_line_from_before_and_falls_back_to_the_first_parent_line() {
    let s = train_g_shape(false);
    assert_eq!(push_chain(s.dir.path(), &s.y, Some(&s.x)), vec![s.x.clone(), s.b.clone()]);
    let train_line = first_parent_before(s.dir.path(), &s.y);
    assert!(!train_line.contains(&s.x), "the train's own line never meets x: {train_line:?}");
    for before in [
        None,
        Some("0".repeat(40)),
        Some(s.y.clone()),
        Some("e".repeat(40)),
        Some("not a sha".into()),
    ] {
        assert_eq!(push_chain(s.dir.path(), &s.y, before.as_deref()), train_line, "{before:?}");
    }
}

/// A temporary repository in the shape of main and trains i and j on 2026-11-26 (ER-46: invented ids): main at `b`, then `x` (a commit
/// on main, a push run of its own); train i was cut from `b`, merged `x` and ended at `t`, to which main fast-forwarded; train j was
/// cut from `t` and ended at `y`, to which main fast-forwarded. The first-parent line of `t` and `y` never meets `x`.
struct Line {
    dir: tempfile::TempDir,
    b: String,
    x: String,
    t: String,
    y: String,
}

fn train_ij_line() -> Line {
    train_ij_line_with(1)
}

/// [`train_ij_line`] with `members` commits on train i. Beyond one they are written by one `git fast-import` and dated far in the
/// future, so a walk from the tip meets all of them before main's own commit `x`: a train of many members, as on 2026-11-26 (train
/// r's push found `x` 222 commits down the history, past the 200 the candidate line used to read).
fn train_ij_line_with(members: usize) -> Line {
    let dir = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let out = crate::git_env::git()
            .arg("-C")
            .arg(dir.path())
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    let commit = |file: &str, msg: &str| {
        std::fs::write(dir.path().join(file), format!("{msg}\n")).unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", msg]);
        git(&["rev-parse", "HEAD"])
    };
    git(&["init", "-q", "-b", "main"]);
    let b = commit("base.txt", "b");
    if members <= 1 {
        git(&["checkout", "-q", "-b", "train-i"]);
        commit("member-i.txt", "member i");
    } else {
        use std::io::Write;
        let mut script = format!("reset refs/heads/train-i\nfrom {b}\n");
        for n in 0..members {
            let msg = format!("member {n}");
            script.push_str(&format!(
                "commit refs/heads/train-i\ncommitter t <t@example.invalid> {} +0000\ndata {}\n{msg}\n",
                4_102_444_800u64 + n as u64,
                msg.len()
            ));
        }
        let mut child = crate::git_env::git()
            .arg("-C")
            .arg(dir.path())
            .args(["fast-import", "--quiet"])
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(script.as_bytes()).unwrap();
        assert!(child.wait().unwrap().success(), "fast-import");
        git(&["checkout", "-q", "train-i"]);
    }
    git(&["checkout", "-q", "main"]);
    let x = commit("x.txt", "x");
    git(&["checkout", "-q", "train-i"]);
    git(&["merge", "-q", "--no-ff", "-m", "merge main into train i", "main"]);
    let t = git(&["rev-parse", "HEAD"]);
    git(&["checkout", "-q", "main"]);
    git(&["merge", "-q", "--ff-only", "train-i"]);
    git(&["checkout", "-q", "-b", "train-j"]);
    let y = commit("y.txt", "y");
    git(&["checkout", "-q", "main"]);
    git(&["merge", "-q", "--ff-only", "train-j"]);
    Line { dir, b, x, t, y }
}

/// The runs of the line: complete pushes on `b` and `x`; train i's landing and push runs on `t` only narrowed (landing runs, never
/// complete); train j's landing run on `y` narrowed from `x`, and the push run on `y` (`asking`) still going.
fn train_ij_runs(l: &Line) -> Vec<Run> {
    let landing = |id: u64, sha: &str, base: &str| {
        let mut r = Run::landing(id, sha, "success").partial(&landing_line(base, &[], &["app:debrief"]));
        r.logs.push((r.jobs[1]["id"].as_u64().unwrap(), "ok\n".into()));
        r
    };
    let mut asking = Run::push(9084, &l.y, "success");
    asking.status = "in_progress";
    asking.conclusion = "";
    vec![
        asking,
        landing(9082, &l.y, &l.x),
        Run::push(9080, &l.t, "success").partial(&landing_line(&l.x, &[], &["app:debrief"])),
        Run::push(9073, &l.x, "success"),
        Run::push(9030, &l.b, "success"),
    ]
}

#[test]
fn a_push_to_main_reuses_the_landing_run_when_main_moved_through_a_train_that_merged_an_older_tip() {
    // Push run 9084 on main 595a0f688: main moved from t (train i's head) to y; the landing run tested the diff from x, main's last
    // complete commit. The first-parent line of t skips x, so the push's own search found b, two mains back, and ran its own.
    let l = train_ij_line();
    let mut f = server_by_sha(&train_ij_runs(&l));
    let r = crate::ci_runs::reuse::decide_with(&mut client(&mut f), "ci.yml", &l.y, Some(9084), l.dir.path(), Some(&l.t));
    assert!(matches!(r, crate::ci_runs::reuse::Reuse::Skip { run: 9082, .. }), "{r:?}");
}

#[test]
fn a_main_tip_far_down_a_long_trains_history_is_still_a_candidate_base() {
    // Train r (2026-11-26): 242 commits between main's old complete commit and the push, so the tip x that train i merged was commit
    // 222 of the walk: past the 200 the line read, so the push took an older base than the landing dispatch had (x), and `ci reuse`
    // said the landing "does not cover it". The tips that are ancestors are found whatever the length of the history below them.
    let l = train_ij_line_with(250);
    let mut f = server_by_sha(&train_ij_runs(&l));
    let r = crate::ci_runs::reuse::decide_with(&mut client(&mut f), "ci.yml", &l.y, Some(9084), l.dir.path(), Some(&l.t));
    assert!(matches!(r, crate::ci_runs::reuse::Reuse::Skip { run: 9082, .. }), "{r:?}");
    // The measure of what the push touched reads the same line (it read the first-parent line, which never meets x), and finds x
    // as the base of the change, not b or no base.
    let runs = Runs::read(&mut client(&mut f), "ci.yml").unwrap();
    let line = candidate_line(l.dir.path(), &l.y, &runs);
    let found = find_base_in(&mut client(&mut f), &runs, &line, &mut |_, _, _| None);
    assert_eq!(found.map(|b| b.sha), Some(l.x.clone()), "{line:?}");
}

#[test]
fn the_verdicts_hint_names_the_last_complete_commit_and_the_pushs_base_is_the_newer_landing() {
    // Run 9150: `ci verdict` said "the last fully tested commit on main is 62049e300" while the push's base and the landing's were
    // 3258361e7: the hint and the base read different lines. They read one candidate line (here below a 250-member train), and since
    // decision 884 of 2026-12-22 they differ on purpose: the hint says where a complete run last tested main (x), the push's base is
    // the newest commit a landing run of its own diff proves (t, train i's push, which ran the diff from x).
    let l = train_ij_line_with(250);
    let runs = &train_ij_runs(&l)[1..];
    let mut f = server_by_sha(runs);
    let planned = crate::plan_cmd::green_base_in(&mut client(&mut f), l.dir.path(), &l.y, Some(&l.t), &mut |_| {});
    assert_eq!(planned.unwrap().map(|b| b.0), Some(l.t.clone()), "the push's base");
    let v = verdict::verdict_in(&mut client(&mut f), "ci.yml", &l.y, None, l.dir.path());
    assert!(
        matches!(&v, verdict::Verdict::Red { reason, .. } if reason.contains(&format!("the last commit of main with a complete green run of its own diff is {}", l.x))),
        "{v:?}"
    );
}

#[test]
fn the_push_the_planner_and_the_next_landing_dispatch_take_the_newest_base_on_mains_own_line() {
    // One definition of a base, one candidate line: the planner's base for a push and the landing base of the next dispatch (from main's
    // tip, tip included) both name train i's landed commit t, never the first-parent line's x or b (decision 884 of 2026-12-22). The
    // tip y has a landing run of its own diff, but the push run 9084 on it is still going and decides the commit as unfinished, so
    // it is no base yet: the older proven one is taken, never a wider pass (ER-33).
    let l = train_ij_line();
    let mut f = server_by_sha(&train_ij_runs(&l));
    let planned = crate::plan_cmd::green_base_in(&mut client(&mut f), l.dir.path(), "main", Some(&l.t), &mut |_| {});
    assert_eq!(planned.unwrap().map(|b| b.0), Some(l.t.clone()), "the planner's base for the push");
    let mut f = server_by_sha(&train_ij_runs(&l));
    let landing = crate::plan_cmd::green_base_over(&mut client(&mut f), l.dir.path(), "main", true, None, &mut |_| {});
    assert_eq!(
        landing.unwrap().map(|b| b.0),
        Some(l.t.clone()),
        "the landing base of the next train"
    );
}

#[test]
fn the_next_landing_dispatch_takes_mains_tip_when_a_complete_push_run_tested_it() {
    // The control: with a complete run on y itself, y is the base (the tip is a candidate), whatever the line below it holds.
    let l = train_ij_line();
    let mut runs = train_ij_runs(&l);
    runs[0] = Run::push(9084, &l.y, "success");
    let mut f = server_by_sha(&runs);
    let landing = crate::plan_cmd::green_base_over(&mut client(&mut f), l.dir.path(), "main", true, None, &mut |_| {});
    assert_eq!(landing.unwrap().map(|b| b.0), Some(l.y.clone()));
}

#[test]
fn the_main_line_holds_main_tips_that_are_ancestors_only_and_falls_back_to_the_first_parent_line() {
    let l = train_ij_line();
    let elsewhere = "e".repeat(40);
    let tips = vec![l.y.clone(), l.t.clone(), elsewhere, l.x.clone()];
    let below = first_parent_before(l.dir.path(), &l.y);
    assert_eq!(below.len(), 3, "t, train i's member and b: {below:?}");
    let with = |head: Vec<&String>| head.into_iter().cloned().chain(below.iter().skip(1).cloned()).collect::<Vec<_>>();
    // The tip and the tips below it that are ancestors, then the first-parent line (without what is already there).
    assert_eq!(main_line(l.dir.path(), "main", true, None, &tips), with(vec![&l.y, &l.t, &l.x]));
    // A push's own commit is left out; an unknown tip (a forced-away commit) never becomes a candidate.
    assert_eq!(main_line(l.dir.path(), &l.y, false, Some(&l.t), &tips), with(vec![&l.t, &l.x]));
    // No tips (the run list holds no push of main): the first-parent line, as before.
    let mut line = vec![l.y.clone()];
    line.extend(below);
    assert_eq!(main_line(l.dir.path(), "main", true, None, &[]), line);
}

#[test]
fn the_pushs_before_comes_from_the_push_event_only() {
    let dir = tempfile::tempdir().unwrap();
    let event = dir.path().join("event.json");
    std::fs::write(&event, r#"{"before":"4284e23d53e0eebe5c7660e210ddbe0a0870f1b0","after":"x"}"#).unwrap();
    let path = event.display().to_string();
    let env = |name: &'static str| {
        let path = path.clone();
        move |k: &str| match k {
            "GITHUB_EVENT_NAME" => Some(name.to_string()),
            "GITHUB_EVENT_PATH" => Some(path.clone()),
            _ => None,
        }
    };
    assert_eq!(
        push_before(&env("push")).as_deref(),
        Some("4284e23d53e0eebe5c7660e210ddbe0a0870f1b0")
    );
    assert_eq!(push_before(&env("workflow_dispatch")), None);
}

#[test]
fn a_landing_accepts_its_narrowed_run_without_a_second_one() {
    // A branch touching only a Debrief spec, whose ci.yml landing run ran the tools smoke phase: the reader that `./dev land` asks says green at
    // once, so nothing is dispatched again.
    let (main, head) = (sha(1), sha(2));
    let landing = Run::landing(8821, &head, "success").partial(&landing_line(&main, &["tools"], &[]));
    let mut f = server_by_sha(&[Run::push(8820, &main, "success"), landing]);
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut c = Client::new(&mut f, "https://gitea.invalid", "decryp7/paddock", "t");
    assert_eq!(
        verdict::verdict_landing_at(&mut c, "ci.yml", &head, &root),
        verdict::Verdict::Green { run: 8821 }
    );
}

/// The package level (user decision 2026-11-24): the plan reached the crates workspace through Cargo alone, at the packages `reached`;
/// the workspace holds paddock-chromium (the 8610 FLAKY test's package) and paddock-core.
fn packages(reached: &[&str]) -> Touched {
    Touched {
        flags: ["crates".to_string()].into(),
        cargo_only: ["crates".to_string()].into(),
        packages: [("crates".to_string(), reached.iter().map(|p| p.to_string()).collect())].into(),
        members: [("crates".to_string(), ["paddock-chromium", "paddock-core"].map(String::from).into())].into(),
        expected: fixture_expected(),
        ..Touched::default()
    }
}

#[test]
fn a_flaky_test_in_an_untouched_package_is_a_fix_item_and_landable() {
    // The 8610 log: a FLAKY test of paddock-chromium. The change reached the crates workspace, but only paddock-core.
    let c = sha(2);
    let r = Run::landing(8610, &c, "failure").failing(CRATE, CRATE_FLAKY);
    let mut f = server(std::slice::from_ref(&r));
    let o = grade(&mut f, &r, packages(&["paddock-core"]));
    assert!(o.lands() && !o.is_tag_green(), "{o:?}");
    let items = fix_items(&o);
    assert_eq!(items.len(), 1);
    assert!(items[0].test.starts_with("paddock-chromium::it "), "{items:?}");
    // Positive control (ER-33): with the test's own package changed, the same run blocks.
    let o = grade(&mut f, &r, packages(&["paddock-chromium"]));
    assert!(matches!(&o.result, GradedResult::Red(why) if why.contains("touched code")), "{o:?}");
    assert!(!o.lands());
}

/// The plan reached the crates workspace through Cargo, at paddock-core only; the workspace holds paddock-ipc (the 9001 FLAKY test's
/// package) and paddock-core.
fn ipc_untouched() -> Touched {
    Touched {
        flags: ["crates".to_string()].into(),
        cargo_only: ["crates".to_string()].into(),
        packages: [("crates".to_string(), ["paddock-core".to_string()].into())].into(),
        members: [("crates".to_string(), ["paddock-ipc", "paddock-core"].map(String::from).into())].into(),
        expected: fixture_expected(),
        ..Touched::default()
    }
}

#[test]
fn a_flaky_test_in_the_crates_coverage_step_is_graded_only_when_the_coverage_floor_ran_after_it() {
    // Run 9001: the crates job's coverage step (cargo llvm-cov nextest, then the coverage floor) failed on one FLAKY paddock-ipc
    // test. The executor stopped at nextest's exit 100, so the floor never ran: not measured, naming it (before the fix the job had
    // "no step known to run tests").
    let c = sha(3);
    let r = Run::landing(9001, &c, "failure").failing_in(JOBS_9001, CRATES, CRATES_COVERAGE_FLAKY);
    let mut f = server(std::slice::from_ref(&r));
    let o = grade(&mut f, &r, ipc_untouched());
    assert!(
        matches!(&o.result, GradedResult::NotMeasured(why) if why.contains("coverage-gate") && why.contains("not measured")),
        "{o:?}"
    );
    assert!(!o.lands());
    // With the floor run after the tests and passed, the FLAKY test in an untouched package is a fix item and the run lands.
    let floored = format!("{CRATES_COVERAGE_FLAKY}2026-11-24T17:53:44.0000000Z ran: ../dev coverage-gate lcov.info 90 (exit 0, 0.4 s)\n");
    let r = Run::landing(9001, &c, "failure").failing_in(JOBS_9001, CRATES, &floored);
    let mut f = server(std::slice::from_ref(&r));
    let o = grade(&mut f, &r, ipc_untouched());
    assert!(o.lands() && !o.is_tag_green(), "{o:?}");
    let items = fix_items(&o);
    assert_eq!(items.len(), 1);
    assert!(items[0].test.starts_with("paddock-ipc::it endings::"), "{items:?}");
    // The step names its tests that could not look behind all this (roadmap 1849). They count as passed there, so neither answer changes.
    let blind = "2026-11-24T17:53:45.0000000Z could not look: parts t::a: no gauge. Next: install one\n2026-11-24T17:53:45.0000000Z \
                 ::warning::not measured: 1 tests (parts t::a); such a test counts as passed here\n";
    for (log, lands) in [(CRATES_COVERAGE_FLAKY, false), (floored.as_str(), true)] {
        let r = Run::landing(9001, &c, "failure").failing_in(JOBS_9001, CRATES, &format!("{log}{blind}"));
        let mut f = server(std::slice::from_ref(&r));
        let o = grade(&mut f, &r, ipc_untouched());
        assert_eq!(o.lands(), lands, "{o:?}");
        if lands {
            assert_eq!(fix_items(&o).len(), 1);
        } else {
            assert!(
                matches!(&o.result, GradedResult::NotMeasured(why) if why.contains("coverage-gate")),
                "{o:?}"
            );
        }
    }
    // Positive control (ER-12, ER-33): the same log with the test failing both tries blocks, floor or not.
    let both = floored.replace("TRY 2 PASS", "TRY 2 FAIL").replace("FLKY-FL 2/2", "TRY 2 FAIL");
    assert_ne!(both, floored);
    let r = Run::landing(9001, &c, "failure").failing_in(JOBS_9001, CRATES, &both);
    let mut f = server(std::slice::from_ref(&r));
    let o = grade(&mut f, &r, ipc_untouched());
    assert!(matches!(&o.result, GradedResult::Red(why) if why.contains("both tries")), "{o:?}");
    assert!(!o.lands());
}

#[test]
fn the_same_flaky_test_in_a_touched_package_blocks() {
    let c = sha(2);
    let r = Run::landing(8610, &c, "failure").failing(CRATE, CRATE_FLAKY);
    let mut f = server(std::slice::from_ref(&r));
    let o = grade(&mut f, &r, packages(&["paddock-chromium", "paddock-core"]));
    assert!(matches!(&o.result, GradedResult::Red(why) if why.contains("touched code")), "{o:?}");
    assert!(!o.lands());
    // A project reached for a reason that is not a Cargo reach (a UI file, a lockfile) touches every test of it.
    let mut whole = packages(&["paddock-core"]);
    whole.cargo_only.clear();
    assert!(matches!(grade(&mut f, &r, whole).result, GradedResult::Red(_)));
}

#[test]
fn a_test_that_failed_both_tries_blocks_on_the_package_level_too() {
    let c = sha(2);
    let r = Run::landing(8610, &c, "failure").failing(CRATE, &format!("Job: crate\n{BOTH_TRIES}"));
    let mut f = server(std::slice::from_ref(&r));
    let o = grade(&mut f, &r, packages(&[]));
    assert!(matches!(&o.result, GradedResult::Red(why) if why.contains("both tries")), "{o:?}");
}

#[test]
fn a_flaky_test_the_graph_cannot_place_blocks() {
    let c = sha(2);
    let r = Run::landing(8610, &c, "failure").failing(CRATE, CRATE_FLAKY);
    let mut f = server(std::slice::from_ref(&r));
    // The crate is no package of the job's workspace (a renamed crate, a log of another workspace): fail closed.
    let mut unknown = packages(&["paddock-core"]);
    unknown.members.insert("crates".into(), ["paddock-core".to_string()].into());
    let o = grade(&mut f, &r, unknown);
    assert!(matches!(&o.result, GradedResult::Red(why) if why.contains("cannot place")), "{o:?}");
    // The workspace's packages were not read at all: fail closed too.
    let mut unread = packages(&["paddock-core"]);
    unread.members.clear();
    assert!(matches!(grade(&mut f, &r, unread).result, GradedResult::Red(_)));
    // Positive control: with the package known the same run lands.
    assert!(grade(&mut f, &r, packages(&["paddock-core"])).lands());
}

#[test]
fn the_package_level_reads_the_job_test_and_plan() {
    let t = packages(&["paddock-core"]);
    assert!(matches!(t.reaches_test(CRATE, "paddock-core::it a::b"), Reach::Touched(_)));
    assert!(matches!(t.reaches_test(CRATE, "paddock-chromium a::b"), Reach::Untouched(_)));
    // Not reached at the job level: untouched whatever the package.
    assert!(matches!(t.reaches_test(APP, "spotter-render::real_browser a"), Reach::Untouched(_)));
    // A Playwright test of a reached project has no package level: touched.
    assert!(matches!(
        t.reaches_test("crates (ubuntu-latest)", "[chromium] › a.spec.ts:1:2 › t"),
        Reach::Touched(_)
    ));
    // An app's Rust tests narrow in the app's own workspace.
    let mut app = Touched {
        apps: ["spotter".to_string()].into(),
        cargo_only: ["app:spotter".to_string()].into(),
        app_cargo: [("spotter".to_string(), "apps/spotter/app/src-tauri".to_string())].into(),
        members: [("apps/spotter/app/src-tauri".to_string(), ["spotter-render".to_string()].into())].into(),
        expected: fixture_expected(),
        ..Touched::default()
    };
    assert!(matches!(
        app.reaches_test(APP, "spotter-render::real_browser a"),
        Reach::Untouched(_)
    ));
    app.packages
        .insert("apps/spotter/app/src-tauri".into(), ["spotter-render".to_string()].into());
    assert!(matches!(app.reaches_test(APP, "spotter-render::real_browser a"), Reach::Touched(_)));
    // The plan's JSON gives the packages and cargoOnly.
    let p = Touched::from_plan(&json!({"crates": true, "apps": [], "packages": {"crates": ["paddock-core"]}, "cargoOnly": ["crates"]}));
    assert_eq!(p.packages["crates"], ["paddock-core".to_string()].into());
    assert!(p.cargo_only.contains("crates"));
    // `all`: the change cannot be bounded, everything is touched.
    let all = Touched { all: true, ..t };
    assert!(matches!(all.reaches_test(CRATE, "paddock-chromium a::b"), Reach::Touched(_)));
}

/// Train t's shape (decision 95, user 2026-11-26; ER-12): the plan reached the crates workspace through the lockfile alone, and
/// the lock diff left no package of the workspace changed. The plan's own JSON is read (`from_plan`), so no flag is set by hand.
fn lock_only_plan(changed: &[&str]) -> Touched {
    let plan = json!({"crates": true, "apps": [], "packages": {"crates": changed}, "cargoOnly": ["crates"]});
    let mut t = Touched::from_plan(&plan);
    t.members = [("crates".to_string(), ["paddock-chromium", "paddock-core"].map(String::from).into())].into();
    t
}

#[test]
fn train_t_a_flaky_test_in_a_package_the_lock_diff_left_unchanged_is_a_fix_item_and_lands() {
    let c = sha(2);
    let r = Run::landing(8610, &c, "failure").failing(CRATE, CRATE_FLAKY);
    let mut f = server(std::slice::from_ref(&r));
    let o = grade(&mut f, &r, lock_only_plan(&[]));
    assert!(o.lands() && !o.is_tag_green(), "{o:?}");
    assert_eq!(fix_items(&o).len(), 1, "{o:?}");
    // Positive control (ER-33): the same run with the test's package changed blocks.
    let o = grade(&mut f, &r, lock_only_plan(&["paddock-chromium"]));
    assert!(matches!(&o.result, GradedResult::Red(why) if why.contains("touched code")), "{o:?}");
    assert!(!o.lands());
}

/// Train aa's shape (run 9329, ER-12): the plan reached the crates workspace through ci.yml steps that cannot alter a test (the plan
/// job, artifact uploads: `packageGraded`) and through a few changed crates. The plan's own JSON is read, so no flag is set by hand.
fn ci_graded_plan(changed: &[&str]) -> Touched {
    let plan = json!({"crates": true, "apps": [], "packages": {"crates": changed}, "cargoOnly": [], "packageGraded": ["crates"]});
    let mut t = Touched::from_plan(&plan);
    t.members = [("crates".to_string(), ["paddock-chromium", "paddock-core"].map(String::from).into())].into();
    t
}

#[test]
fn train_aa_a_flaky_test_in_a_package_a_ci_yml_change_that_cannot_alter_a_test_left_alone_lands() {
    let c = sha(2);
    let r = Run::landing(8610, &c, "failure").failing(CRATE, CRATE_FLAKY);
    let mut f = server(std::slice::from_ref(&r));
    let o = grade(&mut f, &r, ci_graded_plan(&["paddock-core"]));
    assert!(o.lands() && !o.is_tag_green(), "{o:?}");
    assert_eq!(fix_items(&o).len(), 1, "{o:?}");
    // Positive control (ER-33): the same run with the test's own package changed blocks.
    let o = grade(&mut f, &r, ci_graded_plan(&["paddock-chromium"]));
    assert!(matches!(&o.result, GradedResult::Red(why) if why.contains("touched code")), "{o:?}");
    // Control (user decision 173, 2026-11-29): without `packageGraded` the reason beyond Cargo is not CI plumbing (a Rust build input, a UI
    // file, a global file) and every test of the project is touched (fail closed).
    let mut whole = ci_graded_plan(&["paddock-core"]);
    whole.cargo_only.clear();
    let o = grade(&mut f, &r, whole);
    assert!(
        matches!(&o.result, GradedResult::Red(why) if why.contains("not a Cargo reach")),
        "{o:?}"
    );
}

#[test]
fn a_job_reaches_by_the_projects_its_runs_expected_map_gives_not_by_its_name() {
    let expected = run_scope::ExpectedMap::from([(
        "renamed checks (x)".to_string(),
        run_scope::Expected {
            job: "checks".into(),
            projects: ["paddock-dev".to_string()].into(),
            ..Default::default()
        },
    )]);
    let with = |flag: &str| Touched {
        flags: [flag.to_string()].into(),
        expected: expected.clone(),
        ..Touched::default()
    };
    assert!(with("paddockDev").reaches("renamed checks (x)"));
    assert!(!with("crates").reaches("renamed checks (x)"));
    // A name the line does not hold cannot be placed: reached, the safe side.
    assert!(with("crates").reaches("another name"));
}

/// Main's tool reads the run of a branch that brings a workspace: its plan has no flag for it, which is no "not reached".
#[test]
fn a_job_of_a_project_that_this_plan_does_not_know_is_reached() {
    let of = |project: &str| Touched {
        flags: ["crates".to_string()].into(),
        expected: run_scope::ExpectedMap::from([(
            "new".to_string(),
            run_scope::Expected {
                job: "new".into(),
                projects: [project.to_string()].into(),
                ..Default::default()
            },
        )]),
        ..Touched::default()
    };
    assert!(of("new-place").reaches("new"));
    assert!(
        !of("conformance").reaches("new"),
        "control: a known project without its flag is not reached"
    );
    assert!(!of("ci-image").reaches("new"), "control: also one that has no plan output");
}

/// User decision 287: a job that ran the `Test cache not held` step (a test-cache step wrote `held=false`) is listed so the verdict can show
/// it; a job whose step was skipped (the cache held), a failed one, or no such step is not. The grade is never read from it.
#[test]
fn a_job_that_ran_the_cache_not_held_step_is_listed_and_a_skipped_or_failed_one_is_not() {
    let job = |name: &str, steps: &[(&str, &str)]| {
        crate::ci_runs::client::TimedJob::from_json(&json!({
            "id": 1, "name": name, "conclusion": "success", "status": "completed",
            "steps": steps.iter().map(|(n, c)| json!({"name": n, "conclusion": c})).collect::<Vec<_>>(),
        }))
    };
    let jobs = [
        job(
            "crate (windows-latest)",
            &[
                ("Test cache store check", "success"),
                ("Test cache not held (store check)", "success"),
            ],
        ),
        job(
            "crate (ubuntu-latest)",
            &[
                ("Test cache store check", "success"),
                ("Test cache not held (store check)", "skipped"),
            ],
        ),
        job("paddock-dev (macos-latest)", &[("Test cache not held (record)", "failure")]),
        job("ui", &[("Run tests", "success")]),
    ];
    assert_eq!(cache_not_held(&jobs), vec!["crate (windows-latest)".to_string()]);
    assert_eq!(CACHE_NOT_HELD_STEP, "Test cache not held");
}

/// The job logs a fake server was asked for, by job id.
fn logs_read(f: &Fake) -> Vec<u64> {
    f.requested()
        .iter()
        .filter_map(|u| u.split("/jobs/").nth(1)?.strip_suffix("/logs")?.parse().ok())
        .collect()
}

#[test]
fn the_base_search_reads_no_job_log_of_a_run_it_cannot_accept_and_the_landing_reader_still_does() {
    // The landing dispatch walks every run since the last complete green one and read ~11 job logs of each landing-scope run to prove
    // it finished: 487 of 541 requests (190 s) for an answer `is_base` (complete scope only) could never take. The search leaves them;
    // the readers that do accept a landing run (the landing verdict, a push's reuse) are not changed: this test fails when the flag is
    // turned the wrong way round in either place.
    let (main, head) = (sha(1), sha(2));
    let landing = Run::landing(8801, &head, "success").partial(&landing_line(&main, &["tools"], &[]));
    let full = Run::push(8800, &main, "success");
    let (landing_plan, landing_conformance) = (880100, 880101);
    let mut f = server_by_sha(&[clone_run(&landing), clone_run(&full)]);

    let line = [head.clone(), main.clone()];
    let b = find_base(&mut client(&mut f), "ci.yml", &line, &mut |_, _| Some(touched(&[]))).unwrap();
    assert_eq!(
        b.map(|b| b.run),
        Some(8800),
        "the complete run is the base; the landing run never is"
    );
    let read = logs_read(&f);
    assert!(read.contains(&landing_plan), "its plan log says what scope it ran: {read:?}");
    assert!(
        !read.contains(&landing_conformance),
        "no finished-check log of a run the search cannot accept: {read:?}"
    );
    assert!(
        read.contains(&880001),
        "a run that can be the base is still proven finished: {read:?}"
    );

    // The landing reader accepts a landing-scope run, so it proves it finished: its log is read and the run lands.
    let mut f = server_by_sha(&[clone_run(&landing)]);
    let info = landing.info();
    let got = commit_outcome_for(&mut client(&mut f), &[&info], false, true, &mut |_| Some(touched(&[]))).expect("an outcome");
    assert!(got.outcome.lands() && !got.outcome.is_base(), "{got:?}");
    assert!(
        logs_read(&f).contains(&landing_conformance),
        "the landing reader reads it: {:?}",
        logs_read(&f)
    );
    // And a graded run with no flag (`ci verdict`, a tag) keeps its full reading.
    let mut f = server_by_sha(&[clone_run(&landing)]);
    let o = grade(&mut f, &landing, touched(&[]));
    assert_eq!(o.scope, Scope::Landing);
    assert!(logs_read(&f).contains(&landing_conformance), "{:?}", logs_read(&f));
}

/// A server that counts how its reads come: one by one, or together in a bulk call.
struct Counting<'a> {
    inner: &'a mut Fake,
    singles: usize,
    bulk_calls: usize,
    bulk_urls: usize,
}

impl crate::http::Http for Counting<'_> {
    fn get_json(&mut self, url: &str, token: &str) -> Result<Value, String> {
        self.singles += 1;
        self.inner.get_json(url, token)
    }
    fn get_json_many(&mut self, urls: &[String], token: &str) -> Vec<Result<Value, String>> {
        self.bulk_calls += 1;
        self.bulk_urls += urls.len();
        urls.iter().map(|u| self.inner.get_json(u, token)).collect()
    }
    fn get_text(&mut self, url: &str, token: &str) -> Result<String, String> {
        self.inner.get_text(url, token)
    }
}

/// A server that gives logs only when `together` of them are asked for at once, or all that are left of `left`.
struct InBulk<'a> {
    inner: &'a mut Fake,
    together: usize,
    left: usize,
}

impl crate::http::Http for InBulk<'_> {
    fn get_json(&mut self, url: &str, token: &str) -> Result<Value, String> {
        self.inner.get_json(url, token)
    }
    fn get_text(&mut self, url: &str, _token: &str) -> Result<String, String> {
        Err(format!("{url} was asked for alone"))
    }
    fn get_text_many(&mut self, urls: &[String], token: &str) -> Vec<Result<String, String>> {
        let want = self.together.min(self.left);
        self.left -= urls.len().min(self.left);
        let answer = |u: &String| {
            if urls.len() == want {
                self.inner.get_text(u, token)
            } else {
                Err(format!("{} were asked for and not {want}", urls.len()))
            }
        };
        urls.iter().map(answer).collect()
    }
}

/// Roadmap 1925: a verdict asked for 21 logs one after the other. The first job that doesn't show its end still decides, and no log is asked for
/// after it.
#[test]
fn the_logs_of_a_run_are_asked_for_eight_at_a_time() {
    let mut run = Run::landing(8901, &sha(9), "success");
    run.jobs.extend((2..20).map(|n| real_job("conformance", 8901, n)));
    let read = |spoil: &dyn Fn(&mut Fake)| {
        let mut f = server(std::slice::from_ref(&run));
        spoil(&mut f);
        let mut http = InBulk {
            inner: &mut f,
            together: 8,
            left: run.jobs.len(),
        };
        let mut client = Client::new(&mut http, "https://gitea.invalid", "decryp7/paddock", "t");
        let jobs = client.all_jobs(run.id).unwrap().unwrap();
        let got = all_finished(&mut client, &run.info(), &jobs);
        (got, http.left)
    };
    assert_eq!(read(&|_| ()), (Ok(()), 0));
    let (got, left) = read(&|f| {
        f.fail(890_112, "curl exited with 22: 500");
        f.forget_log(890_110);
        f.forget_log(890_118);
    });
    assert!(
        matches!(&got, Err(GradedResult::NotMeasured(why)) if why.contains("it has no log")),
        "{got:?}"
    );
    assert_eq!(left, 4, "the third eight is not asked for");
}

#[test]
fn the_run_list_is_read_in_two_round_trips_and_a_short_first_page_in_one() {
    // Rule 85, a bulk reader's budget: a landing's base search read six list pages one after the other (3.8 s here). Page 1 says
    // whether more exist; then pages 2..=MAX_PAGES go in one bulk call. The number of requests is bounded by MAX_PAGES whatever the
    // number of runs on the server.
    let runs: Vec<Run> = (0..120u32)
        .map(|n| Run::push(9000 - u64::from(n), &sha(n + 1), "success"))
        .collect();
    let mut f = server(&runs);
    let mut c = Counting {
        inner: &mut f,
        singles: 0,
        bulk_calls: 0,
        bulk_urls: 0,
    };
    let read = Runs::read(&mut Client::new(&mut c, "https://gitea.invalid", "decryp7/paddock", "t"), "ci.yml").expect("the list");
    assert_eq!(read.main_tips().len(), 120);
    // 120 runs are three pages: the first alone, the other two together, none past the end.
    assert_eq!(
        (c.singles, c.bulk_calls, c.bulk_urls),
        (1, 1, 2),
        "one first page, then the rest together"
    );
    // A short first page ends the list: one request, no bulk call.
    let mut f = server(&runs[..10]);
    let mut c = Counting {
        inner: &mut f,
        singles: 0,
        bulk_calls: 0,
        bulk_urls: 0,
    };
    Runs::read(&mut Client::new(&mut c, "https://gitea.invalid", "decryp7/paddock", "t"), "ci.yml").expect("the list");
    assert_eq!((c.singles, c.bulk_calls), (1, 0));
}

/// The run list of `runs` served in pages of 50 with the server's `total_count` given as `total` (`None`: the key is missing).
fn serve_list(f: &mut Fake, runs: &[Run], total: Option<u64>) {
    for (i, chunk) in runs.chunks(50).enumerate() {
        let mut body = json!({"workflow_runs": chunk.iter().map(Run::json).collect::<Vec<_>>()});
        if let Some(t) = total {
            body["total_count"] = json!(t);
        }
        f.json(&format!("{API}/runs?limit=50&page={}", i + 1), body);
    }
}

fn many_runs(n: u32) -> Vec<Run> {
    (0..n).map(|k| Run::push(9000 - u64::from(k), &sha(k + 1), "success")).collect()
}

#[test]
fn a_total_count_that_is_too_low_or_missing_loses_no_run() {
    // Review P2-1/P2-2: the count only says how many pages to ask for together; a full last page means more may follow.
    let runs = many_runs(120);
    for (label, total) in [("too low", Some(50)), ("missing", None), ("zero", Some(0))] {
        let mut f = server(&runs);
        serve_list(&mut f, &runs, total);
        let read = Runs::read(&mut client(&mut f), "ci.yml").expect("the list");
        assert_eq!(read.main_tips().len(), 120, "a count that is {label} still reads every run");
    }
    // The page limit still holds: 400 runs are read as MAX_PAGES pages, whatever the count says.
    let runs = many_runs(400);
    let mut f = server(&runs);
    serve_list(&mut f, &runs, Some(50));
    let read = Runs::read(&mut client(&mut f), "ci.yml").expect("the list");
    assert_eq!(read.main_tips().len(), 50 * MAX_PAGES as usize);
}

#[test]
fn a_page_that_cannot_be_read_fails_the_list_instead_of_dropping_its_runs() {
    // Review P2-2: a newer red run on the missing page could be what makes an older green run of the same commit the base. Page 2 of
    // three fails: the read is an error naming it, with the count right and with the count missing.
    let runs = many_runs(120);
    for total in [Some(120), None] {
        let mut f = server(&runs);
        serve_list(&mut f, &runs, total);
        f.error(
            &format!("{API}/runs?limit=50&page=2"),
            "curl exited with 22: The requested URL returned error: 500",
        );
        let err = Runs::read(&mut client(&mut f), "ci.yml").err().expect("a failed page is an error");
        assert!(err.contains("could not be listed") && err.contains("500"), "total={total:?}: {err}");
    }
    // Positive control: the same list with page 2 served reads all 120.
    let mut f = server(&runs);
    assert_eq!(Runs::read(&mut client(&mut f), "ci.yml").expect("the list").main_tips().len(), 120);
}

#[test]
fn the_base_search_costs_two_requests_at_most_for_each_landing_run_it_passes_over() {
    // Rule 85, review P2-4: a landing run costs its job list and its plan log and nothing else. 10 and 20 landing runs between the
    // newest commit and the base: the difference of the two searches is at most 2 requests a run.
    let calls = |landing_runs: u32| {
        let total = landing_runs + 1;
        let commits: Vec<String> = (1..=total).rev().map(sha).collect();
        let mut runs: Vec<Run> = Vec::new();
        for i in 0..landing_runs {
            let line = landing_line(&commits[landing_runs as usize], &["tools"], &[]);
            runs.push(Run::landing(9000 - u64::from(i), &commits[i as usize], "success").partial(&line));
        }
        runs.push(Run::push(8000, &commits[landing_runs as usize], "success"));
        let mut f = server(&runs);
        let b = find_base(&mut client(&mut f), "ci.yml", &commits, &mut |_, _| Some(touched(&[])))
            .unwrap()
            .expect("a base");
        assert_eq!(b.run, 8000);
        f.requested().len()
    };
    let (ten, twenty) = (calls(10), calls(20));
    assert!(
        twenty - ten <= 2 * 10,
        "10 runs cost {ten} requests, 20 cost {twenty}: more than 2 for each added run"
    );
    assert!(
        twenty > ten,
        "positive control: the extra runs are read (their plan log says what scope they ran)"
    );
}

// ---- Decision 863 of 2026-12-22: a landing's FLAKY tests are graded on the landing's own diff ----

/// A commit id whose first characters differ from every other's, so that a reason naming it can be told from one naming another.
fn tip(n: u32) -> String {
    format!("{n:x}").repeat(40)
}

/// The repository of a landing test: `line` is main's history, newest first; `plans` says what each range `(base, head)` touched; `foreign`
/// are commits of main that are no ancestor of the landing. It keeps the ranges it was asked to plan.
#[derive(Default)]
struct Landings {
    line: Vec<String>,
    foreign: Vec<String>,
    plans: BTreeMap<(String, String), Touched>,
    /// What any diff not in `plans` touches.
    plan_all: Option<Touched>,
    planned: std::cell::RefCell<Vec<(String, String)>>,
}

impl LandingRepo for Landings {
    fn line(&self, sha: &str) -> Vec<String> {
        let at = self.line.iter().position(|s| s == sha).map_or(0, |i| i + 1);
        self.line[at..].to_vec()
    }
    fn is_ancestor(&self, base: &str, _: &str) -> Result<bool, String> {
        Ok(!self.foreign.iter().any(|s| s == base))
    }
    fn plan(&self, base: &str, head: &str) -> Option<Touched> {
        let range = (base.to_string(), head.to_string());
        self.planned.borrow_mut().push(range.clone());
        self.plans.get(&range).cloned().or_else(|| self.plan_all.clone())
    }
}

/// A landing run of `sha` that ran its own diff from `from` ([`Scope::Landing`]).
fn landing_run(id: u64, sha: &str, from: &str) -> Run {
    Run::landing(id, sha, "success").partial(&landing_line(from, &["tools"], &[]))
}

/// The same, red with one FLAKY crate test.
fn flaky_landing_run(id: u64, sha: &str, from: &str) -> Run {
    let r = Run::landing(id, sha, "failure").failing(CRATE, CRATE_FLAKY);
    r.partial(&landing_line(from, &["tools"], &[]))
}

/// The push of `sha` to main that reused its landing run.
fn reused_push(id: u64, sha: &str) -> Run {
    Run::push(id, sha, "success").partial(run_scope::TEST_PARTIAL)
}

fn landing_verdict_over(f: &mut Fake, repo: &Landings, sha: &str) -> verdict::Verdict {
    verdict::landing_verdict_with(&mut client(f), "ci.yml", sha, None, &mut |c, s| {
        let runs = Runs::read(c, "ci.yml").ok()?;
        touched_by_landing(c, &runs, repo, s)
    })
    .0
}

/// Run 11612's case: `old` is main's last complete run, then `base` landed on a green landing run, and `head` lands on `base` with one
/// FLAKY crate test. The diff from `old` reaches the crates; `own` is what the diff from `base` reaches.
fn landing_case(base_runs: Vec<Run>, own: Option<Touched>) -> (Fake, Landings, [String; 3]) {
    let (old, base, head) = (tip(1), tip(2), tip(3));
    let mut runs = vec![flaky_landing_run(9300, &head, &old)];
    runs.extend(base_runs);
    runs.push(Run::push(9100, &old, "success"));
    let mut plans = BTreeMap::from([((old.clone(), head.clone()), reached())]);
    if let Some(t) = own {
        plans.insert((base.clone(), head.clone()), t);
    }
    let repo = Landings {
        line: vec![base.clone(), old.clone()],
        plans,
        ..Landings::default()
    };
    (server_by_sha(&runs), repo, [old, base, head])
}

fn green_base() -> Vec<Run> {
    vec![reused_push(9201, &tip(2)), landing_run(9200, &tip(2), &tip(1))]
}

fn landing_text(v: &verdict::Verdict, sha: &str) -> String {
    struct Knows;
    impl paddock_cli::outcome::LiveRepo for Knows {
        fn tree_of(&self, _: &paddock_cli::outcome::Sha) -> Option<paddock_cli::outcome::TreeId> {
            Some(paddock_cli::outcome::TreeId::new("t"))
        }
    }
    verdict::report_for(v, "ci.yml", sha, &Knows, true).text
}

#[test]
fn a_flaky_test_the_landed_diff_does_not_reach_is_a_fix_item_although_an_older_landing_reaches_it() {
    let (mut f, repo, [_, base, head]) = landing_case(green_base(), Some(touched(&["debrief"])));
    let v = landing_verdict_over(&mut f, &repo, &head);
    assert!(
        matches!(&v, verdict::Verdict::GreenWithFixItems { run: 9300, items } if items.len() == 1),
        "{v:?}"
    );
    assert_eq!(
        *repo.planned.borrow(),
        vec![(base.clone(), head.clone())],
        "only the landing's own diff"
    );
    // The verdict line names the base and why it was taken.
    let text = landing_text(&v, &head);
    assert!(
        text.contains(crate::git::short(&base)) && text.contains("run 9200") && text.contains("green"),
        "{text}"
    );
}

#[test]
fn a_flaky_test_the_landed_diff_reaches_still_blocks_and_names_the_base() {
    let (mut f, repo, [_, base, head]) = landing_case(green_base(), Some(reached()));
    match landing_verdict_over(&mut f, &repo, &head) {
        verdict::Verdict::Red { run: Some(9300), reason } => assert!(
            reason.contains("touched code") && reason.contains(crate::git::short(&base)) && reason.contains("run 9200"),
            "{reason}"
        ),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_base_without_its_own_green_landing_run_keeps_the_wide_base() {
    // Each case has the own diff planned as reaching nothing: only the refusal of the base makes the FLAKY test block.
    let (old, base) = (tip(1), tip(2));
    let none = || Some(touched(&[]));
    let going = || {
        let mut r = landing_run(9200, &base, &old);
        (r.status, r.conclusion) = ("in_progress", "");
        r
    };
    let red = || {
        let r = Run::landing(9200, &base, "failure").failing(CRATE, BOTH_TRIES);
        r.partial(&landing_line(&old, &["tools"], &[]))
    };
    let push = || reused_push(9201, &base);
    let cases: Vec<(&str, Vec<Run>)> = vec![
        ("a red run", vec![push(), red()]),
        ("a cancelled run", vec![push(), Run::landing(9200, &base, "cancelled")]),
        ("a run still going", vec![push(), going()]),
        ("no landing run, only a push that ran nothing", vec![push()]),
        (
            "a newer red run over a green one",
            vec![push(), clone_with_id(&red(), 9202), landing_run(9200, &base, &old)],
        ),
    ];
    for (what, runs) in cases {
        let (mut f, repo, [old, _, head]) = landing_case(runs, none());
        let v = landing_verdict_over(&mut f, &repo, &head);
        let verdict::Verdict::Red { reason, .. } = &v else {
            panic!("{what}: {v:?}");
        };
        assert!(reason.contains("touched code"), "{what}: {reason}");
        assert!(
            reason.contains(crate::git::short(&old)) && reason.contains(crate::git::short(&base)),
            "{what}: names the base used and the one refused: {reason}"
        );
        assert_eq!(repo.planned.borrow().last(), Some(&(old, head)), "{what}: today's base");
    }
    // The base's run whose log cannot be read.
    let (mut f, repo, [_, _, head]) = landing_case(green_base(), none());
    f.fail(920000, "curl exited with 22: 500");
    let v = landing_verdict_over(&mut f, &repo, &head);
    assert!(
        matches!(&v, verdict::Verdict::Red { reason, .. } if reason.contains("touched code")),
        "unreadable: {v:?}"
    );
    // Main's commit is no ancestor of the landing (main moved on, or the branch was cut elsewhere).
    let (mut f, mut repo, [_, base, head]) = landing_case(green_base(), none());
    repo.foreign.push(base);
    let v = landing_verdict_over(&mut f, &repo, &head);
    assert!(
        matches!(&v, verdict::Verdict::Red { reason, .. } if reason.contains("not an ancestor")),
        "{v:?}"
    );
    // Its diff cannot be planned.
    let (mut f, repo, [_, _, head]) = landing_case(green_base(), None);
    let v = landing_verdict_over(&mut f, &repo, &head);
    assert!(
        matches!(&v, verdict::Verdict::Red { reason, .. } if reason.contains("cannot be planned")),
        "{v:?}"
    );
}

fn clone_with_id(r: &Run, id: u64) -> Run {
    // The jobs keep their ids: the logs stay the ones the server holds.
    Run { id, ..clone_run(r) }
}

#[test]
fn a_green_run_of_a_commit_main_was_never_at_is_no_base() {
    // The branch's own parent has a green landing run of its own, but no push of main names it: its author chose it.
    let (old, own, head) = (tip(1), tip(2), tip(3));
    let runs = [
        flaky_landing_run(9300, &head, &old),
        landing_run(9200, &own, &old),
        Run::push(9100, &old, "success"),
    ];
    let repo = Landings {
        line: vec![own.clone(), old.clone()],
        plans: BTreeMap::from([((own, head.clone()), touched(&[])), ((old.clone(), head.clone()), reached())]),
        ..Landings::default()
    };
    let v = landing_verdict_over(&mut server_by_sha(&runs), &repo, &head);
    assert!(matches!(v, verdict::Verdict::Red { .. }), "{v:?}");
    assert_eq!(*repo.planned.borrow(), vec![(old, head)]);
}

#[test]
fn a_landed_commit_is_measured_from_the_commit_main_was_at_before_it() {
    // The push's reuse asks after main moved to `head`, and a later landing is on main by then: the same base as before the landing.
    let (_, mut repo, [old, base, head]) = landing_case(green_base(), Some(touched(&[])));
    let later = tip(4);
    let mut runs = vec![
        Run::push(9400, &later, "success"),
        reused_push(9301, &head),
        flaky_landing_run(9300, &head, &old),
    ];
    runs.extend(green_base());
    runs.push(Run::push(9100, &old, "success"));
    repo.line.splice(0..0, [later.clone(), head.clone()]);
    repo.foreign.push(later);
    let v = landing_verdict_over(&mut server_by_sha(&runs), &repo, &head);
    assert!(matches!(v, verdict::Verdict::GreenWithFixItems { run: 9300, .. }), "{v:?}");
    assert_eq!(*repo.planned.borrow(), vec![(base, head)]);
}

#[test]
fn a_base_that_landed_green_with_fix_items_counts_and_one_whose_flaky_test_blocked_does_not() {
    // Green with fix items is landable (`Outcome::lands`), so such a commit had its green landing run. Its own FLAKY test is graded on
    // its own diff, from `old`.
    let (old, base, head) = (tip(1), tip(2), tip(3));
    for (base_reach, counts) in [(touched(&["debrief"]), true), (reached(), false)] {
        let runs = vec![reused_push(9201, &base), flaky_landing_run(9200, &base, &old)];
        let (mut f, mut repo, _) = landing_case(runs, Some(touched(&[])));
        repo.plans.insert((old.clone(), base.clone()), base_reach);
        let v = landing_verdict_over(&mut f, &repo, &head);
        assert_eq!(
            matches!(v, verdict::Verdict::GreenWithFixItems { run: 9300, .. }),
            counts,
            "base landable: {counts}: {v:?}"
        );
    }
}

#[test]
fn a_line_of_landings_with_fix_items_costs_a_bounded_number_of_requests() {
    // Rule 85: the base's grade reads the runs of the one commit before the landing. When that landed with fix items the one before it is
    // read too, up to LANDING_LEVELS commits, then today's wide base decides. 6 and 30 such landings: the same grades of runs; what grows
    // is only the wide search's two requests a run (`the_base_search_costs_two_requests_at_most_...`), once for the landing and at most
    // once below it.
    let cost = |landings: u32| {
        let old = sha(1);
        let mut runs = Vec::new();
        for n in (2..=landings + 1).rev() {
            let (id, s) = (9000 + u64::from(n) * 10, sha(n));
            runs.push(reused_push(id + 1, &s));
            runs.push(flaky_landing_run(id, &s, &old));
        }
        runs.push(Run::push(8000, &old, "success"));
        let line: Vec<String> = (1..=landings + 1).rev().map(sha).collect();
        let mut plans = BTreeMap::new();
        for n in 2..=landings + 1 {
            plans.insert((sha(n - 1), sha(n)), touched(&[]));
            plans.insert((old.clone(), sha(n)), touched(&[]));
        }
        let repo = Landings {
            line: line.clone(),
            plans,
            ..Landings::default()
        };
        let mut f = server_by_sha(&runs);
        let v = landing_verdict_over(&mut f, &repo, &line[0]);
        assert!(matches!(v, verdict::Verdict::GreenWithFixItems { .. }), "{v:?}");
        (f.requested().len(), logs_read(&f).len())
    };
    let ((few, few_logs), (many, many_logs)) = (cost(6), cost(30));
    let runs_added = 2 * 24;
    assert!(many - few <= 2 * 2 * runs_added, "{few} requests for 6 landings, {many} for 30");
    assert!(many_logs - few_logs <= 2 * runs_added, "{few_logs} logs, then {many_logs}");
}

#[test]
fn a_green_base_costs_one_commits_runs_and_saves_the_search_of_the_older_landings() {
    // 11612 in small: 20 landings between main's last complete run and the base. The own diff reads the base's two runs only.
    let (old, base, head) = (sha(1), sha(90), sha(91));
    let mut runs = vec![
        flaky_landing_run(9900, &head, &old),
        reused_push(9801, &base),
        landing_run(9800, &base, &old),
    ];
    let mut line = vec![base.clone()];
    for n in (2..=21u32).rev() {
        runs.push(landing_run(9000 + u64::from(n), &sha(n), &old));
        line.push(sha(n));
    }
    runs.push(Run::push(8000, &old, "success"));
    line.push(old.clone());
    let repo = Landings {
        line,
        plans: BTreeMap::from([((base, head.clone()), touched(&[])), ((old, head.clone()), reached())]),
        ..Landings::default()
    };
    let mut f = server_by_sha(&runs);
    let v = landing_verdict_over(&mut f, &repo, &head);
    assert!(matches!(v, verdict::Verdict::GreenWithFixItems { .. }), "{v:?}");
    // The run list of the commit and of main, the landing run (jobs, plan log, failed job's log, its record and results), and the base's
    // push (jobs, plan log) and landing run (jobs, plan log, a log for each of its two jobs).
    let calls = f.requested().len();
    // Measured 2026-12-22: 22 requests, of which about 6 are the base's own base (the complete run it was diffed from): graded by the search
    // when it checks that the landing base stands, and listed and graded once more by the verdict's last look before the push (the same
    // decision asked a second time, ER-22: not a second reader of red).
    assert!(calls <= 24, "{calls} requests: {:#?}", f.requested());
}

/// A landing reader looks at the landing run of main's commit in full (its jobs' logs show it finished); no other reader does: the base
/// search reads its plan log only. So the log of its conformance job tells which measure a reader took.
#[test]
fn every_landing_reader_measures_from_mains_commit_and_no_other_reader_does() {
    let s = train_g_shape(false);
    let root = s.dir.path();
    let serve = || {
        server_by_sha(&[
            flaky_landing_run(9300, &s.y, &s.b),
            reused_push(9201, &s.x),
            landing_run(9200, &s.x, &s.b),
            Run::push(9100, &s.b, "success"),
        ])
    };
    type Ask<'a> = &'a dyn Fn(&mut Client);
    let reads_base = |ask: Ask| {
        let mut f = serve();
        ask(&mut client(&mut f));
        logs_read(&f).contains(&920001)
    };
    let landing: [(&str, Ask); 5] = [
        ("the planner's base and a landing dispatch's (decision 884)", &|c| {
            crate::plan_cmd::green_base_over(c, root, &s.y, true, None, &mut |_| {}).unwrap();
        }),
        ("ci verdict --landing, ./dev land, landing-held, the queue", &|c| {
            verdict::verdict_landing_at(c, "ci.yml", &s.y, root);
        }),
        ("ci fix-items --run", &|c| {
            verdict::verdict_landing_of_run(c, "ci.yml", &s.y, 9300, root);
        }),
        ("the verdict of a push's reuse", &|c| {
            verdict::landing_verdict_in(c, "ci.yml", &s.y, None, root);
        }),
        ("ci reuse", &|c| {
            crate::ci_runs::reuse::decide_with(c, "ci.yml", &s.y, None, root, Some(&s.x));
        }),
    ];
    for (reader, ask) in landing {
        assert!(reads_base(ask), "{reader} takes the shared measure");
    }
    let others: [(&str, Ask); 2] = [
        ("ci verdict", &|c| {
            verdict::verdict_at(c, "ci.yml", &s.y, root);
        }),
        ("the plain measure", &|c| {
            touched_in(c, "ci.yml", root, &s.y, None);
        }),
    ];
    for (reader, ask) in others {
        assert!(!reads_base(ask), "{reader} is as it was");
    }
}

#[test]
fn the_readers_that_are_not_a_landings_grade_as_before() {
    // The plain verdict, a tag and the nightly's reader take `touched_since_base`: the wide base, which reaches the crates, and no words
    // about a landing's base in the reason.
    let (mut f, repo, [old, _, head]) = landing_case(green_base(), Some(touched(&[])));
    let t = {
        let mut c = client(&mut f);
        let runs = Runs::read(&mut c, "ci.yml").unwrap();
        touched_since_base(&mut c, &runs, &repo.line(&head), &head, &mut |b, h| repo.plan(b, h)).expect("planned")
    };
    assert_eq!(t, reached());
    assert_eq!(*repo.planned.borrow(), vec![(old, head)]);
    let why = grade_flaky(&t, CRATE, "paddock-chromium::it real_browser::a_test").unwrap_err();
    assert!(!why.contains("measured"), "{why}");
}

// ---- Decision 884 of 2026-12-22: a green landing run of its own diff is the base of the next landing ----

/// The base a landing or a push to main takes ([`find_landing_base_in`]) over the runs `f` serves, with what it passed over.
fn landing_search(f: &mut Fake, line: &[String], t: Touched) -> BaseSearch {
    let runs = Runs::read(&mut client(f), "ci.yml").unwrap();
    find_landing_base_in(&mut client(f), &runs, line, &mut |_, _, _| Some(t.clone()))
}

/// The same search under the old rule: only a complete run is a base (what the tag and the hint still read).
fn complete_search(f: &mut Fake, line: &[String], t: Touched) -> BaseSearch {
    let runs = Runs::read(&mut client(f), "ci.yml").unwrap();
    super::complete_search(&mut client(f), &runs, line, false, &mut |_, _, _| Some(t.clone()))
}

/// The landing run `id` of commit `at` that ran its own diff from `from`, the tools smoke set only, and the push of main that reused it.
fn landed(id: u64, at: &str, from: &str) -> [Run; 2] {
    [
        Run::push(id + 1, at, "success").partial(run_scope::TEST_PARTIAL),
        Run::landing(id, at, "success").partial(&landing_line(from, &["tools"], &[])),
    ]
}

#[test]
fn a_green_landing_run_of_its_own_diff_is_the_base_of_the_next_landing() {
    // Run 11526's shape: shared CI actions changed, so some projects ran a smoke set. The next landing took the run before it and
    // diffed 189 files; now it starts where the landing ended.
    let (b, l1) = (sha(1), sha(2));
    let mut runs = vec![Run::push(8800, &b, "success").for_a_tag()];
    runs.extend(landed(8900, &l1, &b));
    let mut f = server(&runs);
    let found = landing_search(&mut f, &[l1.clone(), b.clone()], touched(&[]));
    let base = found.base.clone().expect("a base");
    assert_eq!((base.sha.as_str(), base.run, base.kind()), (l1.as_str(), 8900, BaseKind::Landing));
    assert!(found.refused.is_empty() && found.stale_warning().is_none(), "{found:?}");
    // The strict answer is unchanged: a tag, a release and the hint still need the complete run.
    let strict = complete_search(&mut f, &[l1.clone(), b.clone()], touched(&[]));
    assert_eq!(strict.base.map(|x| x.sha), Some(b.clone()));
    let tag = find_base_for(&mut client(&mut f), "ci.yml", &[l1, b.clone()], true, &mut |_, _| {
        Some(touched(&[]))
    });
    assert_eq!(tag.unwrap().map(|x| x.sha), Some(b), "a tag never takes a landing run");
}

#[test]
fn a_chain_of_landings_moves_the_base_with_each_landing_and_the_complete_run_stays_behind() {
    let (b, l1, l2, l3) = (sha(1), sha(2), sha(3), sha(4));
    let mut runs = vec![Run::push(8800, &b, "success")];
    runs.extend(landed(8900, &l1, &b));
    runs.extend(landed(8910, &l2, &l1));
    runs.extend(landed(8920, &l3, &l2));
    let mut f = server(&runs);
    let line = [l3.clone(), l2.clone(), l1.clone(), b.clone()];
    assert_eq!(landing_search(&mut f, &line, touched(&[])).base.map(|x| x.sha), Some(l3.clone()));
    // The push after the third landing asks before its own head: the base is the one before it.
    assert_eq!(landing_search(&mut f, &line[1..], touched(&[])).base.map(|x| x.sha), Some(l2));
    assert_eq!(
        complete_search(&mut f, &line, touched(&[])).base.map(|x| x.sha),
        Some(b),
        "the strict search stays on the complete run"
    );
}

#[test]
fn a_landing_run_that_did_not_run_its_own_diff_is_never_a_base() {
    // Each case is a newer landing whose run must not start the next one; the search falls to the complete commit before it, never past it
    // to a wider answer, and names the refusal (ER-33).
    let (b, l1) = (sha(1), sha(2));
    let own = landing_line(&b, &["tools"], &[]);
    let rerun = own.replace("\"rerun\":false", "\"rerun\":true");
    let one_os = own.replace("\"rerun\":false", "\"rerun\":false,\"os\":\"linux\"");
    let whole = own.replace("\"need_whole\":false", "\"need_whole\":true");
    let nothing = own.replace("\"jobs\":[\"conformance\"],\"engines\"", "\"jobs\":[],\"engines\"");
    let cases: Vec<(&str, Run)> = vec![
        ("a rerun of failures", Run::landing(8900, &l1, "success").partial(&rerun)),
        ("one operating system's part", Run::landing(8900, &l1, "success").partial(&one_os)),
        ("planned for the whole tree", Run::landing(8900, &l1, "success").partial(&whole)),
        (
            "a declared job that was skipped",
            Run::landing(8900, &l1, "success")
                .edit("conformance", |j| j["conclusion"] = json!("skipped"))
                .partial(&own),
        ),
        (
            "a manual dispatch of another role",
            Run {
                branch: "feature/x",
                ..Run::landing(8900, &l1, "success").partial(&own)
            },
        ),
        (
            "a manual dispatch on main itself",
            Run {
                branch: "main",
                ..Run::landing(8900, &l1, "success").partial(&own)
            },
        ),
        ("a red run", Run::landing(8900, &l1, "failure").partial(&own)),
        ("a cancelled run", Run::landing(8900, &l1, "cancelled").partial(&own)),
        (
            "a run with no scope line",
            Run::landing(8900, &l1, "success").partial("plan verdict: complete=false\n"),
        ),
        (
            "a scope line that needs nothing",
            Run::landing(8900, &l1, "success").partial(&nothing),
        ),
    ];
    for (name, run) in cases {
        let mut runs = vec![
            Run::push(8800, &b, "success"),
            Run::push(8901, &l1, "success").partial(run_scope::TEST_PARTIAL),
            run,
        ];
        runs.sort_by_key(|r| std::cmp::Reverse(r.id));
        let mut f = server(&runs);
        let found = landing_search(&mut f, &[l1.clone(), b.clone()], touched(&[]));
        assert_eq!(found.base.map(|x| x.sha), Some(b.clone()), "{name}: the landing is no base");
        assert_eq!(found.refused.len(), 1, "{name}: the refusal is named: {:?}", found.refused);
    }
}

#[test]
fn a_newer_run_whose_scope_line_cannot_be_read_blocks_an_older_green_landing_run_of_the_same_commit() {
    // The newer run might be a complete one (or a red one): it is never passed over for the older green run (ER-15, ER-33).
    let (b, l1) = (sha(1), sha(2));
    let own = landing_line(&b, &["tools"], &[]);
    let mut runs = vec![
        Run::push(8800, &b, "success"),
        Run::push(8901, &l1, "success").partial(run_scope::TEST_PARTIAL),
        Run::landing(8900, &l1, "success").partial(&own),
        Run::landing(8950, &l1, "success").partial("plan scope: {broken\n"),
    ];
    runs.sort_by_key(|r| std::cmp::Reverse(r.id));
    let found = landing_search(&mut server(&runs), &[l1.clone(), b.clone()], touched(&[]));
    assert_eq!(found.base.map(|x| x.sha), Some(b), "the unreadable run blocks the landing run");
    assert_eq!(found.refused.len(), 1, "{:?}", found.refused);
}

#[test]
fn an_unfinished_dispatch_is_passed_over_for_an_older_green_run_and_an_unfinished_push_is_not() {
    let (b, l1) = (sha(1), sha(2));
    let own = landing_line(&b, &["tools"], &[]);
    let going = |r: Run| Run {
        status: "in_progress",
        conclusion: "",
        ..r
    };
    // A manual dispatch still running above the landing run of the commit: the finished green run is the evidence.
    let mut f = server(&[
        Run::push(8800, &b, "success"),
        going(Run::landing(8950, &l1, "success").partial(&own)),
        Run::landing(8900, &l1, "success").partial(&own),
        Run::push(8901, &l1, "cancelled"),
    ]);
    let found = landing_search(&mut f, &[l1.clone(), b.clone()], touched(&[]));
    assert_eq!(found.base.map(|x| x.sha), Some(l1.clone()));
    // Positive control: with no finished green run under it, the dispatch decides (no base here), and an unfinished push over the landing
    // run keeps blocking: it may run because the landing did not cover the commit.
    let mut f = server(&[
        Run::push(8800, &b, "success"),
        going(Run::landing(8950, &l1, "success").partial(&own)),
    ]);
    let found = landing_search(&mut f, &[l1.clone(), b.clone()], touched(&[]));
    assert_eq!(found.base.map(|x| x.sha), Some(b.clone()));
    let mut f = server(&[
        Run::push(8800, &b, "success"),
        going(Run::push(8960, &l1, "success").partial(&own)),
        Run::landing(8900, &l1, "success").partial(&own),
    ]);
    let found = landing_search(&mut f, &[l1.clone(), b.clone()], touched(&[]));
    assert_eq!(
        found.base.map(|x| x.sha),
        Some(b),
        "an unfinished push over the landing run blocks it"
    );
}

#[test]
fn a_landing_base_whose_own_base_turned_red_is_refused_with_the_base_it_rests_on() {
    // L2 was diffed from L1 and stayed green, its push cancelled; L1's run has been red since. L2 proves only its own diff, so it is no
    // base, and neither is L1: the search falls to the complete commit below both.
    let (b, l1, l2) = (sha(1), sha(2), sha(3));
    let mut runs = vec![Run::push(8800, &b, "success")];
    runs.push(Run::landing(8900, &l1, "failure").partial(&landing_line(&b, &["tools"], &[])));
    runs.push(Run::push(8901, &l1, "cancelled"));
    runs.push(Run::landing(9000, &l2, "success").partial(&landing_line(&l1, &["tools"], &[])));
    runs.push(Run::push(9001, &l2, "cancelled"));
    runs.sort_by_key(|r| std::cmp::Reverse(r.id));
    let found = landing_search(&mut server(&runs), &[l2.clone(), l1.clone(), b.clone()], touched(&[]));
    assert_eq!(found.base.map(|x| x.sha), Some(b.clone()));
    let first = &found.refused[0];
    assert!(
        first.sha == l2 && first.why.contains("which is no base now") && first.why.contains("run 8900: red"),
        "{:?}",
        found.refused
    );
    // A landing stands on the decision of the commit it was diffed from, not on that commit's own base: L3 rests on L2, whose run is green, so L3
    // stands although L2 is refused for resting on the red L1. The red L1 is a red run of main that nothing hides; the red-nightly hold that
    // would stop the line only reports today (the guards block, decision 932 of 2026-12-23).
    let l3 = sha(4);
    let mut deep: Vec<Run> = runs.iter().map(clone_run).collect();
    deep.extend(landed(9100, &l3, &l2));
    deep.sort_by_key(|r| std::cmp::Reverse(r.id));
    let found = landing_search(&mut server(&deep), &[l3.clone(), l2.clone(), l1.clone(), b.clone()], touched(&[]));
    assert_eq!(found.base.map(|x| x.sha), Some(l3.clone()), "the documented limit of one level");
    // Positive control: with L1's run green, L2 is the base.
    let mut ok = vec![Run::push(8800, &b, "success")];
    ok.extend(landed(8900, &l1, &b));
    ok.extend(landed(9000, &l2, &l1));
    ok.sort_by_key(|r| std::cmp::Reverse(r.id));
    let found = landing_search(&mut server(&ok), &[l2.clone(), l1.clone(), b.clone()], touched(&[]));
    assert_eq!(found.base.map(|x| x.sha), Some(l2.clone()));
}

#[test]
fn a_push_to_main_that_ran_its_own_selection_may_be_a_base_and_a_trial_may_not() {
    let (b, l1) = (sha(1), sha(2));
    let own = landing_line(&b, &["tools"], &[]);
    let mut f = server(&[Run::push(8800, &b, "success"), Run::push(8900, &l1, "success").partial(&own)]);
    assert_eq!(
        landing_search(&mut f, &[l1.clone(), b.clone()], touched(&[])).base.map(|x| x.sha),
        Some(l1.clone())
    );
    let trial = Run {
        branch: "trial/x",
        ..Run::landing(8900, &l1, "success").partial(&own)
    };
    let mut f = server(&[
        Run::push(8800, &b, "success"),
        Run::push(8901, &l1, "success").partial(run_scope::TEST_PARTIAL),
        trial,
    ]);
    assert_eq!(landing_search(&mut f, &[l1, b.clone()], touched(&[])).base.map(|x| x.sha), Some(b));
}

#[test]
fn a_landing_base_with_a_flaky_test_in_code_its_own_diff_reached_is_refused() {
    // A landing that was green with fix items is a base only while the FLAKY test is in code it did not reach (ER-12, decision 863).
    let (b, l1) = (sha(1), sha(2));
    let flaky = |t: Touched| {
        let own = Run::landing(8900, &l1, "failure")
            .failing(CRATE, CRATE_FLAKY)
            .partial(&landing_line(&b, &["tools"], &[]));
        let runs = vec![
            Run::push(8800, &b, "success"),
            Run::push(8901, &l1, "success").partial(run_scope::TEST_PARTIAL),
            own,
        ];
        let mut f = server(&runs);
        landing_search(&mut f, &[l1.clone(), b.clone()], t).base.map(|x| x.sha)
    };
    assert_eq!(
        flaky(touched(&["debrief"])),
        Some(l1.clone()),
        "untouched code: fix items, still a base"
    );
    assert_eq!(flaky(reached()), Some(b.clone()), "touched code: refused, the older base");
}

#[test]
fn the_landing_search_proves_the_run_it_takes_finished_and_reads_nothing_of_the_ones_it_passes_over() {
    let (b, l1) = (sha(1), sha(2));
    let mut runs = vec![Run::push(8800, &b, "success")];
    runs.extend(landed(8900, &l1, &b));
    let mut f = server_by_sha(&runs);
    let _ = landing_search(&mut f, &[l1, b], touched(&[]));
    let read = logs_read(&f);
    assert!(
        read.contains(&890001),
        "the landing run it takes is proven finished like any run: {read:?}"
    );
    // The commit the landing was diffed from is decided by the same grader (it must still be a base), once.
    assert_eq!(
        read.iter().filter(|j| **j == 880001).count(),
        1,
        "the landing's own base is graded once: {read:?}"
    );
}

#[test]
fn a_base_that_stops_moving_is_warned_about_with_its_age_and_every_refusal() {
    // The stuck base of 2026-12-21: landings in a row, the newest taking a base as old as the first of them. Under the old rule the
    // first landing on top of a refused one already warns; under the new one no landing does.
    let (b, l1, l2, l3) = (sha(1), sha(2), sha(3), sha(4));
    let mut runs = vec![Run::push(8800, &b, "success")];
    runs.extend(landed(8900, &l1, &b));
    runs.extend(landed(8910, &l2, &l1));
    runs.extend(landed(8920, &l3, &l2));
    let mut f = server(&runs);
    let line = [l3.clone(), l2.clone(), l1.clone(), b.clone()];
    let old = complete_search(&mut f, &line, touched(&[]));
    let w = old.stale_warning().expect("a stale base warns");
    assert!(w.starts_with("::warning::the landing base is 3 landings old"), "{w}");
    assert!(
        w.contains("8920 (a landing run") && w.contains("8900 (a landing run") && w.contains("smoke set") && w.contains("Next step"),
        "{w}"
    );
    assert!(
        complete_search(&mut f, &line[1..], touched(&[]))
            .stale_warning()
            .expect("warns")
            .contains("2 landings old")
    );
    assert!(
        complete_search(&mut f, &line[2..], touched(&[]))
            .stale_warning()
            .expect("warns")
            .contains("1 landing old")
    );
    assert!(
        complete_search(&mut f, &line[3..], touched(&[])).stale_warning().is_none(),
        "on the complete run itself: nothing to say"
    );
    assert!(
        landing_search(&mut f, &line, touched(&[])).stale_warning().is_none(),
        "the new rule: the base is the newest commit"
    );
    // No base at all is stale too.
    let mut f = server(&[Run::push(8801, &l1, "failure")]);
    let none = landing_search(&mut f, std::slice::from_ref(&l1), touched(&[]));
    assert!(
        none.base.is_none() && none.stale_warning().expect("warns").contains("no base at all"),
        "{none:?}"
    );
}

#[test]
fn a_push_reuses_the_landing_run_that_started_from_the_landing_before_it() {
    // The chain of decision 884: landing 2 ran its own diff from landing 1's commit (not from the complete run below it). The push's own
    // base is the same commit, so the push reuses it; a push that still looked for a complete base would take B, find that the landing's
    // diff does not cover it, and run everything again.
    let (b, l1, l2) = (sha(1), sha(2), sha(3));
    let mut asking = Run::push(8911, &l2, "success");
    asking.status = "in_progress";
    asking.conclusion = "";
    let mut second = Run::landing(8910, &l2, "success").partial(&landing_line(&l1, &["tools"], &[]));
    second.logs.push((second.jobs[1]["id"].as_u64().unwrap(), "ok\n".into()));
    let mut runs = vec![Run::push(8800, &b, "success")];
    runs.extend(landed(8900, &l1, &b));
    runs.push(second);
    runs.push(asking);
    let mut f = server_by_sha(&runs);
    let got = crate::ci_runs::reuse::decide_with_touched(
        &mut client(&mut f),
        "ci.yml",
        &l2,
        Some(8911),
        &mut |_| vec![l1.clone(), b.clone()],
        &mut |_, _| Some(touched(&[])),
        &mut |_, _| false,
    );
    assert!(matches!(got, crate::ci_runs::reuse::Reuse::Skip { run: 8910, .. }), "{got:?}");
}

#[test]
fn a_landing_candidate_with_a_flaky_test_is_graded_on_its_own_diff_not_on_the_wide_range() {
    // Decision 863 for the base search: the candidate that landed on a green landing run with one FLAKY test is a base when its own diff
    // does not reach the test, although the diff from the last complete run (the wide range) does.
    let mut with_push = green_base();
    with_push.push(reused_push(9301, &tip(3)));
    let (mut f, repo, [old, base, head]) = landing_case(with_push, Some(touched(&["debrief"])));
    let line = [head.clone(), base.clone(), old.clone()];
    let runs = Runs::read(&mut client(&mut f), "ci.yml").unwrap();
    let found = find_landing_base_with(&mut client(&mut f), &runs, &repo, &line);
    assert_eq!(found.base.map(|b| (b.sha, b.run)), Some((head, 9300)), "{:?}", found.refused);
    assert!(
        repo.planned.borrow().iter().all(|(from, _)| *from == base),
        "{:?}",
        repo.planned.borrow()
    );
}

// ---- One decision of a commit for the length of a search (rebuild of the landing base's check, review of 15fdcada22) ----

#[test]
fn a_complete_run_diffed_from_a_commit_that_turned_red_is_no_base_whatever_its_scope() {
    // P1-1: the base was only looked at for a run of landing scope; a diffed run that ran everything it needed rests on its base just as well.
    let (b, l1, l2) = (sha(1), sha(2), sha(3));
    let mk = |l1_conclusion: &'static str| {
        let mut runs = vec![Run::push(8800, &b, "success")];
        runs.push(Run::push(8900, &l1, l1_conclusion).partial(&landing_line(&b, &[], &[])));
        runs.push(Run::push(9000, &l2, "success").partial(&landing_line(&l1, &[], &[])));
        runs
    };
    let line = [l2.clone(), l1.clone(), b.clone()];
    let found = landing_search(&mut server(&mk("success")), &line, touched(&[]));
    assert_eq!(found.base.map(|x| x.sha), Some(l2.clone()), "control: its base is green");
    let found = landing_search(&mut server(&mk("failure")), &line, touched(&[]));
    assert_eq!(
        found.base.map(|x| x.sha),
        Some(b),
        "its base is red now: the search falls to the commit below both"
    );
}

#[test]
fn a_base_whose_only_failure_is_an_unrelated_flaky_test_is_still_a_base_for_the_landing_on_it() {
    // P1-2: L1 is green with a fix item for the grader; the raw conclusion is `failure`. L2 was diffed from L1 and stands.
    let (b, l1, l2) = (sha(1), sha(2), sha(3));
    let mut runs = vec![Run::push(8800, &b, "success")];
    runs.push(flaky_landing_run(8900, &l1, &b));
    runs.push(Run::push(8901, &l1, "cancelled"));
    runs.extend(landed(9000, &l2, &l1));
    let found = landing_search(&mut server_by_sha(&runs), &[l2.clone(), l1, b], touched(&["debrief"]));
    assert_eq!(found.base.map(|x| x.sha), Some(l2), "{:?}", found.refused);
}

#[test]
fn a_finished_red_complete_run_stays_decisive_when_a_narrow_push_went_green_after_it_started() {
    // P2-1: landing green (8900), a manual full run starts (8950), a narrow push goes green (8960), the full run ends red.
    let (b, l1) = (sha(1), sha(2));
    let mut full = Run::landing(8950, &l1, "failure")
        .failing(CRATE, BOTH_TRIES)
        .partial(run_scope::TEST_COMPLETE);
    full.event = "workflow_dispatch";
    full.branch = "main";
    let mut runs = vec![Run::push(8800, &b, "success")];
    runs.push(Run::landing(8900, &l1, "success").partial(&landing_line(&b, &["tools"], &[])));
    runs.push(full);
    runs.push(Run::push(8960, &l1, "success").partial(run_scope::TEST_PARTIAL));
    let found = landing_search(&mut server_by_sha(&runs), &[l1.clone(), b.clone()], touched(&[]));
    assert_eq!(
        found.base.map(|x| x.sha),
        Some(b),
        "the finished red full run decides: {:?}",
        found.refused
    );
}

#[test]
fn a_landing_with_a_wide_diff_that_reaches_a_flaky_test_costs_requests_in_step_with_the_landings_not_their_square() {
    // P1-3 (rule 85): each landing is FLAKY, so each candidate is measured from the landings below it. Before the shared decision this
    // started a whole search per candidate, four levels deep (2,858 requests for 9 landings, 8,021 for 11).
    let cost = |n: u32| {
        let b = sha(1);
        let mut runs = vec![Run::push(8000, &b, "success")];
        let mut line = Vec::new();
        let mut from = b.clone();
        for i in 0..n {
            let at = sha(10 + i);
            runs.push(flaky_landing_run(9000 + u64::from(i) * 10, &at, &from));
            runs.push(Run::push(9001 + u64::from(i) * 10, &at, "cancelled"));
            line.insert(0, at.clone());
            from = at;
        }
        line.push(b);
        let mut f = server_by_sha(&runs);
        let repo = Landings {
            line: line.clone(),
            plan_all: Some(reached()),
            ..Landings::default()
        };
        let found = {
            let runs = Runs::read(&mut client(&mut f), "ci.yml").unwrap();
            find_landing_base_with(&mut client(&mut f), &runs, &repo, &line)
        };
        let _ = found;
        f.requested().len()
    };
    let (nine, eleven) = (cost(9), cost(11));
    assert!(eleven - nine <= 2 * 60, "{nine} requests for 9 landings, {eleven} for 11");
    assert!(eleven <= 11 * 60, "{eleven}");
}

#[test]
fn a_landing_base_that_turns_red_while_its_landing_is_in_ci_stops_the_landing_just_before_the_push() {
    // X was tested from L1; L1 turned red while X was in CI. The verdict that lets X go asks the base's decision once more.
    let (b, l1, x) = (sha(1), sha(2), sha(3));
    let mk = |l1_conclusion: &'static str| {
        let mut runs = vec![Run::push(8800, &b, "success")];
        runs.push(Run::push(8900, &l1, l1_conclusion).partial(&landing_line(&b, &[], &[])));
        runs.push(Run::landing(9000, &x, "success").partial(&landing_line(&l1, &["tools"], &[])));
        runs
    };
    let verdict_of = |l1_conclusion| {
        let mut f = server_by_sha(&mk(l1_conclusion));
        verdict::landing_verdict_with(&mut client(&mut f), "ci.yml", &x, None, &mut |_, _| Some(touched(&[]))).0
    };
    assert_eq!(verdict_of("success"), verdict::Verdict::Green { run: 9000 });
    assert!(
        matches!(verdict_of("failure"), verdict::Verdict::Red { run: Some(9000), .. }),
        "{:?}",
        verdict_of("failure")
    );
}

#[test]
fn a_landing_run_that_names_no_base_is_refused_and_a_dispatch_over_an_older_red_run_is_not_passed_over() {
    let (b, l1) = (sha(1), sha(2));
    // P2-3: a green landing run with no base it was diffed from proves nothing about what it rests on.
    let mut runs = vec![Run::push(8800, &b, "success")];
    runs.push(Run::landing(8900, &l1, "success").partial(&landing_line_from(None, &["tools"], &[])));
    runs.push(Run::push(8901, &l1, "cancelled"));
    let found = landing_search(&mut server_by_sha(&runs), &[l1.clone(), b.clone()], touched(&[]));
    assert_eq!(found.base.map(|x| x.sha), Some(b.clone()));
    assert!(found.refused[0].why.contains("names no base"), "{:?}", found.refused);
    // A dispatch still running over an older run that finished RED is not passed over: only a finished green run is the evidence.
    let own = landing_line(&b, &["tools"], &[]);
    let going = Run {
        status: "in_progress",
        conclusion: "",
        ..Run::landing(8950, &l1, "success").partial(&own)
    };
    let mut f = server_by_sha(&[
        Run::push(8800, &b, "success"),
        going,
        Run::landing(8900, &l1, "failure").failing(CRATE, BOTH_TRIES).partial(&own),
        Run::push(8901, &l1, "cancelled"),
    ]);
    let found = landing_search(&mut f, &[l1, b.clone()], touched(&[]));
    assert_eq!(found.base.map(|x| x.sha), Some(b), "{:?}", found.refused);
    assert!(
        found.refused[0].why.contains("8950"),
        "the dispatch decides, not the older red run: {:?}",
        found.refused
    );
}

#[test]
fn a_finished_red_complete_run_older_than_a_green_landing_run_of_the_commit_still_decides() {
    // P2-1: run ids order the starts; the full run (8850) ended red after the landing run (8900) went green. Only a newer complete green
    // run would clear it.
    let (b, l1) = (sha(1), sha(2));
    let mut full = Run::landing(8850, &l1, "failure")
        .failing(CRATE, BOTH_TRIES)
        .partial(run_scope::TEST_COMPLETE);
    full.branch = "main";
    let mk = |extra: Vec<Run>| {
        let mut runs = vec![Run::push(8800, &b, "success"), clone_run(&full)];
        runs.push(Run::landing(8900, &l1, "success").partial(&landing_line(&b, &["tools"], &[])));
        runs.push(Run::push(8901, &l1, "cancelled"));
        runs.extend(extra);
        landing_search(&mut server_by_sha(&runs), &[l1.clone(), b.clone()], touched(&[]))
    };
    assert_eq!(mk(vec![]).base.map(|x| x.sha), Some(b.clone()), "the finished red full run decides");
    let newer_green = Run::push(9100, &l1, "success").partial(run_scope::TEST_COMPLETE);
    assert_eq!(
        mk(vec![newer_green]).base.map(|x| x.sha),
        Some(l1.clone()),
        "a newer complete green run clears it"
    );
}

// ---- The last look at a landing's base before the push (follow-up of the review of 3377e5e34d) ----

/// The runs of `sha`, as the last look lists them.
fn runs_of_url(sha: &str) -> String {
    format!("https://gitea.invalid/api/v1/repos/decryp7/paddock/actions/runs?head_sha={sha}&limit=50&page=1")
}

/// A landing run 9000 of X from L1, whose own landing run (8900) went green from B, and B's push.
fn x_from_l1() -> (Vec<Run>, [String; 3]) {
    let (b, l1, x) = (sha(1), sha(2), sha(3));
    let mut runs = vec![Run::push(8800, &b, "success")];
    runs.extend(landed(8900, &l1, &b));
    runs.push(Run::landing(9000, &x, "success").partial(&landing_line(&l1, &["tools"], &[])));
    (runs, [b, l1, x])
}

#[test]
fn a_base_the_last_look_cannot_read_is_not_measured_never_green_and_never_red() {
    let (runs, [_, l1, x]) = x_from_l1();
    let verdict_of = |f: &mut Fake| verdict::landing_verdict_with(&mut client(f), "ci.yml", &x, None, &mut |_, _| Some(touched(&[]))).0;
    assert_eq!(
        verdict_of(&mut server_by_sha(&runs)),
        verdict::Verdict::Green { run: 9000 },
        "control"
    );
    // Its run list cannot be listed (HTTP 500).
    let mut f = server_by_sha(&runs);
    f.error(&runs_of_url(&l1), "HTTP 500");
    assert!(
        matches!(verdict_of(&mut f), verdict::Verdict::NotMeasured(_)),
        "{:?}",
        verdict_of(&mut f)
    );
    // Its log cannot be read.
    let mut f = server_by_sha(&runs);
    f.fail(890001, "curl exited with 22: 500");
    assert!(
        matches!(verdict_of(&mut f), verdict::Verdict::NotMeasured(_)),
        "{:?}",
        verdict_of(&mut f)
    );
}

#[test]
fn a_run_diffed_from_a_base_with_an_unreadable_log_is_refused_by_the_search_not_taken_as_standing() {
    let (runs, [b, l1, x]) = x_from_l1();
    let mut with_push = runs;
    with_push.push(Run::push(9001, &x, "cancelled"));
    let mut f2 = server_by_sha(&with_push);
    f2.fail(890001, "curl exited with 22: 500");
    let found = landing_search(&mut f2, &[x.clone(), l1, b.clone()], touched(&[]));
    assert_eq!(found.base.map(|y| y.sha), Some(b));
    assert!(
        found.refused.iter().any(|r| r.sha == x && r.why.contains("no base now")),
        "{:?}",
        found.refused
    );
}

#[test]
fn the_verdict_hands_over_the_base_of_a_complete_diffed_run_too() {
    // The push's reuse compares it with its own base, whatever the scope of the run (P1-1 of the review of 15fdcada22).
    let (b, l1, x) = (sha(1), sha(2), sha(3));
    let mut runs = vec![Run::push(8800, &b, "success")];
    runs.push(Run::push(8900, &l1, "success").partial(run_scope::TEST_COMPLETE));
    runs.push(Run::landing(9000, &x, "success").partial(&landing_line(&l1, &[], &[])));
    let mut f = server_by_sha(&runs);
    let (v, from) = verdict::landing_verdict_with(&mut client(&mut f), "ci.yml", &x, None, &mut |_, _| Some(touched(&[])));
    assert_eq!(v, verdict::Verdict::Green { run: 9000 }, "{v:?}");
    assert_eq!(from, Some(l1));
}

/// Run 10237 lost its runner. When the list of runners cannot be read, its verdict is as strict as without a list, and the reason is told.
#[test]
fn a_run_whose_lost_runner_cannot_be_looked_up_is_never_green_and_says_why() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/runs/runner-lost");
    let graded = |change: &dyn Fn(&mut Fake)| {
        let mut f = Fake::from_dir(&dir, "example/paddock");
        change(&mut f);
        let mut c = Client::new(&mut f, "https://gitea.invalid", "example/paddock", "t");
        let run = c.run(10237).unwrap().unwrap();
        let jobs = c.all_jobs(10237).unwrap().unwrap();
        take_notices();
        let result = read_failures(&mut c, &run, &jobs, &ExpectedMap::new(), &mut |_| None);
        (result, take_notices().join("\n"))
    };
    let runners = "https://gitea.invalid/api/v1/admin/actions/runners?limit=50&page=1";
    let (known, said) = graded(&|_| {});
    assert!(
        matches!(&known, GradedResult::Red(why) if why.contains("runner runner-3 lost")),
        "{known:?}"
    );
    assert!(!said.contains("not known"), "{said}");
    let (unread, said) = graded(&|f| f.error(runners, "HTTP 403: no right to read the runners"));
    assert!(matches!(unread, GradedResult::Red(_) | GradedResult::NotMeasured(_)), "{unread:?}");
    assert!(said.contains("whether its runner was lost is not known: HTTP 403"), "{said}");
}
