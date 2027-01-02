// ci-runs-reader: ci triage: names the failed tests of one run and compares with main's last run
//! `ci triage <run>`: for each test that failed in a CI run, is the failure NEW, ALREADY FAILING ON MAIN, or FLAKY?
//!
//! It reads, and never writes: the failed jobs of the run and their logs (through [`logfind`], the reader the flake history uses, which
//! sits on the nextest, Playwright and vitest readers of `plan --since-run`), the last finished run of the same workflow on
//! `refs/heads/main` (or the run named with `--against`), and the flake history ([`flakes`]). It never quarantines a test and
//! never turns a red run green (ER-12): it only says what the evidence is.
//!
//! The order of the answer for one failed test:
//!
//! 1. **FLAKY (n of m runs)**: it passed on its retry in this run and the flake history lists it as flaky or as failed-then-passed in
//!    the window; **FLAKY (passed on its retry in this run)** when the history does not list it (shared jobs have none). If it also
//!    failed on the baseline run the row says so.
//! 2. **ALREADY FAILING ON MAIN**: the job of the same name failed in the baseline run and its log names this test (or, for a job
//!    that failed outside any test runner, the job failed there too).
//! 3. **NEW**: the job of the same name passed in the baseline run, or failed there without this test.
//! 4. **UNKNOWN**: nothing proves either way (no baseline run, the job did not run or its log cannot be read, a log the reader
//!    cannot account for). Never "new" and never "old" (ER-33).
//!
//! A job the last main run did not run (skipped, as a nightly whose gate found main unchanged skips every job, cancelled before
//! it ran, or absent) is compared with the newest older main run of the workflow that ran it; when none did, the answer is
//! UNKNOWN with that reason, never NEW (run 9021 against nightly 8284). A run named with `--against` is never replaced.
//!
//! The flake history reads one app at a time, so the history covers the app of the run's workflow and of its `app <name>` jobs. Failures
//! of shared jobs (`crate`, `paddock-dev`) have no flake history; the report says so.
//!
//! The classification ([`status_of`]) is pure; [`collect`] reads the server. For each NEW failure, [`breaking::find`] names the last
//! green and first red run on the run's ref and the commits between them (user decision 753).

use super::client::{Client, RunInfo, TimedJob};
use super::flakes::{self, Kind};
use super::infra::{self, Fault};
use super::job_record;
use super::logfind;
use super::results;
use crate::job_outcome::JobOutcome;

pub mod breaking;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// The most pages of the run list read to find the last main run (50 runs a page).
const BASELINE_PAGES: u32 = 10;
/// Rows printed in the text report; `--json` has all.
const TEXT_ROWS: usize = 200;

/// What one failure of the run is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Test {
    /// A test as its runner names it (`binary test`, a Playwright title, a vitest spec file).
    Named(String),
    /// The job failed outside any test runner (a build, a lint, a step) or its log names no test.
    WholeJob,
    /// The job's log could not prove which tests failed (unreadable, or a runner that did not finish).
    Unread(String),
}

impl Test {
    fn label(&self) -> String {
        match self {
            Test::Named(n) => n.clone(),
            Test::WholeJob => "(the job failed outside any test)".into(),
            Test::Unread(_) => "(failing tests not readable)".into(),
        }
    }
}

/// What a job did in the baseline run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobState {
    /// It passed (or was skipped by design).
    Passed,
    /// It failed; the tests its log names (empty set: it failed outside any test runner), or why they are unknown.
    Failed(Result<BTreeSet<String>, String>),
    /// It has no result to compare with: the baseline has no job of that name, or it never ran or was cancelled.
    NoResult(String),
}

/// The run the failures are compared with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Baseline {
    /// Its id.
    pub run: u64,
    /// The commit it tested.
    pub head: String,
    /// Whether it ran on main (the last main run, or a main run named with `--against`).
    pub main: bool,
    /// Its jobs by display name, those the triaged run failed in.
    pub jobs: BTreeMap<String, JobState>,
    /// The jobs this run did not run that were compared with an older main run instead: the job, why, and that run's id and commit.
    pub older: Older,
}

/// The answer for one failed test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// Not on the baseline and not known flaky.
    New,
    /// It failed on the baseline run too.
    OnBaseline,
    /// The flake history lists it: `count` of `runs` runs in the window.
    Flaky {
        /// Runs it was listed in.
        count: usize,
        /// Runs of the app in the window.
        runs: usize,
        /// Whether it also failed on the baseline run, or why that is not known.
        also_on_baseline: Result<bool, String>,
    },
    /// It passed on its retry in this run and the flake history does not list it (a shared job has none): the run's own outcome.
    FlakyThisRun {
        /// Whether it also failed on the baseline run, or why that is not known.
        also_on_baseline: Result<bool, String>,
    },
    /// It failed on every attempt in this run. The flake history, when the flake history lists the test, is shown beside it and never
    /// turns the failure into FLAKY: only a pass on a retry in this run does.
    Failed {
        /// Flake history: runs it was listed in and runs examined.
        history: Option<(usize, usize)>,
        /// Whether it also failed on the baseline run, or why that is not known.
        also_on_baseline: Result<bool, String>,
    },
    /// Nothing proves new or old, with the reason.
    Unknown(String),
    /// The job failed because of the infrastructure, not the code ([`super::infra::classify`]: an upload timeout or the runner's
    /// teardown stall, user decision 289): rerun its failed jobs once. Its tests are not judged.
    Infra(Fault),
}

/// Flake evidence by test name: runs listed, runs examined.
pub type Flaky = BTreeMap<String, (usize, usize)>;

/// Classifies one failure; pure.
///
/// `passed_on_retry` is this run's own outcome for the test: it passed on a retry (the runner marked it flaky). The history alone
/// never makes a test FLAKY.
pub fn status_of(job: &str, test: &Test, baseline: Option<&Baseline>, flaky: &Flaky, passed_on_retry: bool) -> Status {
    let name = match test {
        Test::Unread(why) => return Status::Unknown(why.clone()),
        Test::Named(n) => Some(n),
        Test::WholeJob => None,
    };
    let on_baseline = match baseline.map(|b| b.jobs.get(job)) {
        None => Err("there is no finished run of this workflow on main to compare with".to_string()),
        Some(None) => Err("the baseline run has no result for this job".to_string()),
        Some(Some(JobState::NoResult(why))) => Err(why.clone()),
        Some(Some(JobState::Passed)) => Ok(false),
        Some(Some(JobState::Failed(Err(why)))) => Err(why.clone()),
        // The baseline job failed before any test ran (a build, a lint): it says nothing about one test.
        Some(Some(JobState::Failed(Ok(names)))) if names.is_empty() && name.is_some() => {
            Err("the baseline job failed before any test ran, so it cannot say whether this test failed there".to_string())
        }
        // This job failed outside any test, but the baseline job failed in tests: not the same failure.
        Some(Some(JobState::Failed(Ok(names)))) if !names.is_empty() && name.is_none() => {
            Err("this job failed outside any test, but the baseline job failed in tests: not the same failure".to_string())
        }
        Some(Some(JobState::Failed(Ok(names)))) => Ok(name.is_none_or(|n| names.contains(n))),
    };
    if let Some((count, runs)) = name.and_then(|n| flaky.get(n)) {
        let also_on_baseline = on_baseline;
        return if passed_on_retry {
            Status::Flaky {
                count: *count,
                runs: *runs,
                also_on_baseline,
            }
        } else {
            Status::Failed {
                history: Some((*count, *runs)),
                also_on_baseline,
            }
        };
    }
    // The run's own outcome: a pass on the retry is FLAKY even where no flake history exists (shared jobs, run 9001).
    if passed_on_retry && name.is_some() {
        return Status::FlakyThisRun {
            also_on_baseline: on_baseline,
        };
    }
    match on_baseline {
        Ok(true) => Status::OnBaseline,
        Ok(false) => Status::New,
        Err(why) => Status::Unknown(why),
    }
}

/// What stands behind a result about the baseline run.
fn there_too(also_on_baseline: &Result<bool, String>) -> String {
    match also_on_baseline {
        Ok(true) => ", also failed on the baseline".into(),
        Ok(false) => String::new(),
        Err(why) => format!(", whether it failed on the baseline is not known: {why}"),
    }
}

/// One line of the report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The failed job's display name.
    pub job: String,
    /// The failure.
    pub test: Test,
    /// The answer.
    pub status: Status,
}

/// The report of a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// The run triaged.
    pub run: u64,
    /// Its workflow file and ref (`debrief.yml@refs/heads/train/x`).
    pub path: String,
    /// The commit it tested.
    pub head: String,
    /// The comparison run, when one was found.
    pub baseline: Option<(u64, String, bool)>,
    /// Jobs the comparison run did not run, compared with an older main run: job, why, that run's id and commit.
    pub older: Older,
    /// How the server says the run ended.
    pub conclusion: String,
    /// Jobs that did not pass and never ran a step (cancelled while queued): nothing to read.
    pub never_ran: usize,
    /// Jobs that did not pass and only call a reusable workflow: the called jobs are judged, not these.
    pub callers: usize,
    /// One row per failed test (or per failed job with no named test).
    pub rows: Vec<Row>,
    /// What the history could not cover, and why.
    pub gaps: Vec<String>,
}

impl Status {
    fn word(&self, baseline_main: bool, baseline_run: Option<u64>) -> String {
        match self {
            Status::New => "NEW".into(),
            Status::OnBaseline if baseline_main => "ALREADY FAILING ON MAIN".into(),
            Status::OnBaseline => format!("ALREADY FAILING ON RUN {}", baseline_run.unwrap_or(0)),
            Status::Flaky {
                count,
                runs,
                also_on_baseline,
            } => {
                format!("FLAKY ({count} of {runs} runs){}", there_too(also_on_baseline))
            }
            Status::FlakyThisRun { also_on_baseline } => format!(
                "FLAKY (passed on its retry in this run; no flake history){}",
                there_too(also_on_baseline)
            ),
            Status::Failed { history, also_on_baseline } => {
                let hist = history.map_or(String::new(), |(c, r)| format!(" (flaky history: {c} of {r} runs)"));
                format!("FAILED{hist}{}", there_too(also_on_baseline))
            }
            Status::Unknown(_) => "UNKNOWN".into(),
            Status::Infra(_) => "INFRA".into(),
        }
    }

    fn kind(&self) -> &'static str {
        match self {
            Status::New => "new",
            Status::OnBaseline => "already-failing",
            Status::Flaky { .. } | Status::FlakyThisRun { .. } => "flaky",
            Status::Failed { .. } => "failed",
            Status::Unknown(_) => "unknown",
            Status::Infra(_) => "infra",
        }
    }
}

impl Report {
    fn count(&self, kind: &str) -> usize {
        self.rows.iter().filter(|r| r.status.kind() == kind).count()
    }

    /// Whether every failure got an answer other than UNKNOWN and nothing the report relies on is missing (ER-33).
    pub fn complete(&self) -> bool {
        self.count("unknown") == 0 && self.gaps.is_empty() && !self.shows_nothing()
    }

    /// The run did not succeed, and no job of it ran and failed: there is nothing to triage, and that is no clean answer.
    fn shows_nothing(&self) -> bool {
        self.rows.is_empty() && self.conclusion == "never said"
    }

    /// 0 for a complete answer, 5 when a row is UNKNOWN or something is missing, 6 when the run shows no failure to judge.
    pub fn exit(&self) -> paddock_cli::Exit {
        if self.shows_nothing() {
            paddock_cli::Exit::NotMeasured
        } else if self.complete() {
            paddock_cli::Exit::Ok
        } else {
            paddock_cli::Exit::Findings
        }
    }

    /// The report as a short table.
    pub fn text(&self) -> String {
        if self.rows.is_empty() {
            return self.text_without_rows();
        }
        let (main, brun) = self.baseline.as_ref().map_or((false, None), |b| (b.2, Some(b.0)));
        let mut out = format!(
            "run {} {} at {}: {} failing test(s) or job(s): {} new, {} already failing, {} flaky, {} failed every attempt, {} unknown, {} infra\n",
            self.run,
            self.path,
            self.head.chars().take(9).collect::<String>(),
            self.rows.len(),
            self.count("new"),
            self.count("already-failing"),
            self.count("flaky"),
            self.count("failed"),
            self.count("unknown"),
            self.count("infra")
        );
        match &self.baseline {
            Some((id, head, true)) => out.push_str(&format!("compared with the last main run {id} ({})\n", &head[..head.len().min(9)])),
            Some((id, head, false)) => out.push_str(&format!("compared with run {id} ({})\n", &head[..head.len().min(9)])),
            None => out.push_str("no run to compare with was found\n"),
        }
        for (job, (why, id, head)) in &self.older {
            out.push_str(&format!(
                "job \"{job}\": {why}; compared with run {id} ({})\n",
                &head[..head.len().min(9)]
            ));
        }
        let words: Vec<String> = self.rows.iter().map(|r| r.status.word(main, brun)).collect();
        let w = words.iter().map(String::len).max().unwrap_or(6).max(6);
        let jw = self.rows.iter().map(|r| r.job.chars().count()).max().unwrap_or(3).clamp(3, 40);
        out.push_str(&format!("{:<w$}  {:<jw$}  TEST\n", "STATUS", "JOB"));
        for (r, word) in self.rows.iter().zip(&words).take(TEXT_ROWS) {
            out.push_str(&format!("{word:<w$}  {:<jw$}  {}\n", r.job, r.test.label()));
        }
        if self.rows.len() > TEXT_ROWS {
            out.push_str(&format!("... {} more (use --json)\n", self.rows.len() - TEXT_ROWS));
        }
        let mut why: BTreeSet<&str> = BTreeSet::new();
        for r in &self.rows {
            match (&r.status, &r.test) {
                (Status::Unknown(w), _) => {
                    why.insert(w);
                }
                (_, Test::Unread(w)) => {
                    why.insert(w);
                }
                _ => {}
            }
        }
        for w in why {
            out.push_str(&format!("unknown: {w}\n"));
        }
        // One line per distinct fault, worded by the one place that knows what is rerun (`Fault::next_step`).
        let infra: BTreeSet<String> = self
            .rows
            .iter()
            .filter_map(|r| match &r.status {
                Status::Infra(f) => f.next_step(),
                _ => None,
            })
            .collect();
        for line in infra {
            out.push_str(&line);
            out.push('\n');
        }
        for g in &self.gaps {
            out.push_str(&format!("note: {g}\n"));
        }
        out.push_str(&self.not_listed());
        out
    }

    /// The jobs that did not pass and have no row, one line for each kind.
    fn not_listed(&self) -> String {
        let mut out = String::new();
        if self.never_ran > 0 {
            out.push_str(&format!("note: {} job(s) never ran a step and are not listed\n", self.never_ran));
        }
        if self.callers > 0 {
            out.push_str(&format!(
                "note: {} job(s) only call another workflow and are not listed; the called jobs are\n",
                self.callers
            ));
        }
        out
    }

    /// The report of a run without a failure to judge: how it ended, and what did not run.
    fn text_without_rows(&self) -> String {
        let ended = if self.conclusion.is_empty() {
            "the server does not say how it ended".to_string()
        } else {
            format!("it ended as {}", self.conclusion)
        };
        let head: String = self.head.chars().take(9).collect();
        let said = if self.shows_nothing() {
            "NOT MEASURED: no job of it ran and failed, so there is no failure to compare"
        } else {
            "no job of it failed"
        };
        format!("run {} {} at {head}: {ended}; {said}\n{}", self.run, self.path, self.not_listed())
    }

    /// The report as JSON.
    pub fn json(&self) -> Value {
        json!({
            "run": self.run,
            "path": self.path,
            "head": self.head,
            "baseline": self.baseline.as_ref().map(|(id, head, main)| json!({"run": id, "head": head, "main": main})),
            "older_baselines": self.older.iter().map(|(job, (why, id, head))| json!({"job": job, "why": why, "run": id, "head": head})).collect::<Vec<_>>(),
            "counts": {
                "new": self.count("new"),
                "already_failing": self.count("already-failing"),
                "flaky": self.count("flaky"),
                "failed": self.count("failed"),
                "unknown": self.count("unknown"),
                "infra": self.count("infra"),
            },
            "complete": self.complete(),
            "conclusion": self.conclusion,
            "never_ran": self.never_ran,
            "callers": self.callers,
            "gaps": self.gaps,
            "rows": self.rows.iter().map(|r| {
                let mut v = json!({
                    "job": r.job,
                    "test": match &r.test { Test::Named(n) => json!(n), _ => Value::Null },
                    "whole_job": r.test == Test::WholeJob,
                    "status": r.status.kind(),
                    "baseline_run": self.older.get(&r.job).map(|o| o.1).or(self.baseline.as_ref().map(|b| b.0)),
                });
                if let Status::Flaky { count, runs, also_on_baseline } = &r.status {
                    v["flaky"] = json!({"count": count, "runs": runs, "also_on_baseline": also_on_baseline.as_ref().ok()});
                }
                if let Status::FlakyThisRun { also_on_baseline } = &r.status {
                    v["flaky"] = json!({"this_run": true, "also_on_baseline": also_on_baseline.as_ref().ok()});
                }
                if let Status::Failed { history: Some((count, runs)), also_on_baseline } = &r.status {
                    v["flaky_history"] = json!({"count": count, "runs": runs, "also_on_baseline": also_on_baseline.as_ref().ok()});
                }
                match (&r.status, &r.test) {
                    (Status::Unknown(w), _) | (_, Test::Unread(w)) => v["why"] = json!(w),
                    (Status::Infra(f), _) => v["why"] = json!(f.to_string()),
                    _ => {}
                }
                v
            }).collect::<Vec<_>>(),
        })
    }
}

/// What to triage.
pub struct Request {
    /// The run.
    pub run: u64,
    /// Compare with this run instead of the last main run.
    pub against: Option<u64>,
    /// The app whose flake history is read (default: from the run's workflow and its `app <name>` jobs).
    pub app: Option<String>,
    /// The apps of this repository, or why they are not known.
    pub apps: Result<BTreeSet<String>, String>,
    /// The window of the flake history, days.
    pub days: u32,
    /// Skip the flake history.
    pub history: bool,
    /// The repository.
    pub repo: String,
    /// The clock, seconds since the epoch.
    pub now_secs: i64,
}

/// The names a log lists as failed in this run: failed tests, failed vitest specs and flaky tests (flaky fails the step).
fn names_of(f: &logfind::Findings) -> BTreeSet<String> {
    f.failed.iter().chain(&f.vitest_failed).chain(&f.flaky).cloned().collect()
}

/// The tests of a log that passed on a retry in this run: flaky, and not also failed.
fn retried_ok(f: &logfind::Findings) -> BTreeSet<String> {
    f.flaky.difference(&f.failed).cloned().collect()
}

/// A failed job's tests: the names, `WholeJob` when the log has none, or why it cannot be said.
fn read_job(client: &mut Client, run: &RunInfo, job: &TimedJob) -> Result<BTreeSet<String>, String> {
    // A baseline job's fault is not used: a fresh classifier asks the runners only for the rare job cut short with no record.
    read_job_ends(client, &mut infra::Classifier::default(), run, job).map(|(names, _, _)| names)
}

/// A failed job's tests, of them those that passed on a retry in this run (the runner marked them flaky), and whether the job failed
/// because of the infrastructure ([`infra::Classifier`] over the same log).
fn read_job_ends(
    client: &mut Client,
    classifier: &mut infra::Classifier,
    run: &RunInfo,
    job: &TimedJob,
) -> Result<(BTreeSet<String>, BTreeSet<String>, Fault), String> {
    let not_read = |why: String, fault: &Fault| match fault {
        Fault::RunnerNotKnown(_) => format!("job \"{}\": {why}; {fault}", job.name),
        _ => format!("job \"{}\": {why}", job.name),
    };
    match client.log(job.id) {
        Ok(Some(t)) if !t.trim().is_empty() => {
            let fault = classifier.classify(client, job, Some(&t));
            // The job's results file first, its log for a tool with no lines ([`results::of_job`], user decision 398).
            // per-item: one named artifact lookup per failed job; a run has a few failed jobs.
            let f = results::of_job(client, run.id, run.run_attempt.max(1), &job.name, &t).findings;
            match f.broken {
                Some(_) if fault.is_infra() => Ok((BTreeSet::new(), BTreeSet::new(), fault)),
                Some(why) => Err(not_read(why, &fault)),
                None => Ok((names_of(&f), retried_ok(&f), fault)),
            }
        }
        // No log at all: the job's own records may still say it never ran (user decision 388, run 10144), which is infra.
        Ok(None) => match classifier.classify(client, job, None) {
            fault if fault.is_infra() => Ok((BTreeSet::new(), BTreeSet::new(), fault)),
            fault => Err(not_read("the server has no log for it".into(), &fault)),
        },
        Ok(Some(_)) => Err(format!("job \"{}\": the server has no log for it", job.name)),
        Err(e) => Err(format!("job \"{}\": its log could not be read ({e})", job.name)),
    }
}

/// The note for a job whose record counts an out-of-memory kill (`oom_kill` above 0 in its `metrics`), with its memory peak when it has one.
fn oom_note(job: &str, metrics: Option<&Value>) -> Option<String> {
    let n = metrics?.get("oom_kill")?.as_u64().filter(|n| *n > 0)?;
    let peak = metrics?
        .get("memory_peak_mb")
        .and_then(Value::as_u64)
        .map_or_else(String::new, |p| format!(", peak {p} MB"));
    Some(format!(
        "job {job:?}: {n} process(es) were killed for lack of memory (oom_kill in its result record{peak}); a failure with exit 137 or \"Killed\" is this, not a failed test"
    ))
}

/// The finished runs of a workflow on main other than the triaged one, newest first, read a page of the run list at a time as they
/// are needed (at most [`BASELINE_PAGES`] pages).
struct MainRuns<'a> {
    workflow: &'a str,
    not: u64,
    pages: u32,
    exhausted: bool,
    runs: Vec<RunInfo>,
}

impl<'a> MainRuns<'a> {
    fn new(workflow: &'a str, not: u64) -> Self {
        MainRuns {
            workflow,
            not,
            pages: 0,
            exhausted: false,
            runs: Vec::new(),
        }
    }

    /// The `i`th newest such run, if the pages read hold one.
    fn get(&mut self, client: &mut Client, i: usize) -> Result<Option<RunInfo>, String> {
        while self.runs.len() <= i && !self.exhausted {
            if self.pages >= BASELINE_PAGES {
                self.exhausted = true;
                break;
            }
            self.pages += 1;
            let runs = client.runs_page(self.pages)?.runs;
            if runs.is_empty() {
                self.exhausted = true;
            }
            self.runs.extend(runs.into_iter().filter(|r| {
                r.id != self.not
                    && r.workflow() == self.workflow
                    && r.git_ref() == "refs/heads/main"
                    && matches!(r.conclusion.as_str(), "success" | "failure")
            }));
        }
        Ok(self.runs.get(i).cloned())
    }
}

/// Jobs compared with an older main run: job, why the first run has no result, that run's id and commit.
pub type Older = BTreeMap<String, (String, u64, String)>;

/// What a run did with one job: a result to compare with, or why it has none because it did not run the job.
enum InRun {
    Result(JobState),
    NotRun(String),
}

fn job_in(client: &mut Client, run: &RunInfo, jobs: &[TimedJob], name: &str, log: &mut dyn FnMut(&str)) -> InRun {
    let Some(j) = jobs.iter().find(|j| j.name == name) else {
        return InRun::NotRun(format!("run {} has no job of that name", run.id));
    };
    match &j.outcome {
        JobOutcome::Skipped => return InRun::NotRun(format!("run {} skipped it", run.id)),
        JobOutcome::Passed => return InRun::Result(JobState::Passed),
        JobOutcome::Failed | JobOutcome::Cancelled | JobOutcome::Unfinished | JobOutcome::Unknown(_) => {}
    }
    if j.is_caller() {
        InRun::Result(JobState::NoResult(format!(
            "run {}: \"{name}\" only calls a reusable workflow",
            run.id
        )))
    } else if j.never_ran() || j.outcome == JobOutcome::Cancelled {
        InRun::NotRun(format!("run {} ended it {} before it ran", run.id, j.outcome))
    } else {
        log(&format!("baseline run {} job {}: reading the log", run.id, j.id));
        InRun::Result(JobState::Failed(read_job(client, run, j)))
    }
}

/// The baseline's state of each failed job. A job `run` did not run is looked up in the older main runs of `older` (none when
/// the run was named with `--against`): the newest one that ran it answers, and `older` records which one.
fn baseline_jobs(
    client: &mut Client,
    run: &RunInfo,
    mut older: Option<&mut MainRuns<'_>>,
    failed: &BTreeSet<String>,
    log: &mut dyn FnMut(&str),
) -> Result<(BTreeMap<String, JobState>, Older), String> {
    let jobs = client
        .all_jobs(run.id)?
        .ok_or_else(|| format!("the server has no job list for run {}", run.id))?;
    let mut listed: BTreeMap<u64, Vec<TimedJob>> = BTreeMap::new();
    let mut out = BTreeMap::new();
    let mut from_older = BTreeMap::new();
    for name in failed {
        let why = match job_in(client, run, &jobs, name, log) {
            InRun::Result(state) => {
                out.insert(name.clone(), state);
                continue;
            }
            InRun::NotRun(why) => why,
        };
        let Some(runs) = older.as_deref_mut() else {
            out.insert(
                name.clone(),
                JobState::NoResult(format!(
                    "job \"{name}\": {why}; --against names that run, so no other run is compared"
                )),
            );
            continue;
        };
        let mut state = None;
        // Index 0 is `run` itself, the newest main run.
        let mut i = 1;
        while let Some(r) = runs.get(client, i)? {
            i += 1;
            if let std::collections::btree_map::Entry::Vacant(e) = listed.entry(r.id) {
                log(&format!("job \"{name}\": {why}; reading the jobs of main run {}", r.id));
                let Some(js) = client.all_jobs(r.id)? else { continue };
                e.insert(js);
            }
            if let InRun::Result(s) = job_in(client, &r, &listed[&r.id], name, log) {
                from_older.insert(name.clone(), (why.clone(), r.id, r.head_sha.clone()));
                state = Some(s);
                break;
            }
        }
        out.insert(
            name.clone(),
            state.unwrap_or_else(|| {
                JobState::NoResult(format!(
                    "job \"{name}\": {why}; no older finished run of {} on main in the newest {} runs ran it",
                    runs.workflow,
                    BASELINE_PAGES * 50
                ))
            }),
        );
    }
    Ok((out, from_older))
}

/// Apps whose flake history covers this run: the one named, else the workflow's own and every `app <name>` job; and the failed
/// jobs of shared code that no history covers. Which words of a workflow's name are an app says `req.apps` alone: `windows-main.yml` is
/// the history of no app "windows".
fn history_apps(
    req: &Request,
    workflow: &str,
    failed_jobs: &[String],
    expected: &crate::run_scope::ExpectedMap,
) -> Result<(Vec<String>, Vec<String>), String> {
    if let Some(a) = &req.app {
        return Ok((vec![a.clone()], Vec::new()));
    }
    let known = req.apps.as_ref().map_err(Clone::clone)?;
    let own = crate::plan::app_of_workflow(&format!(".gitea/workflows/{workflow}"), known).map(str::to_string);
    let mut apps: BTreeSet<String> = own.iter().cloned().collect();
    let mut shared = BTreeSet::new();
    for j in failed_jobs {
        // An app's job is the one the run's scope line gives an `app` leg; any other, or one the line does not hold, is shared.
        match crate::run_scope::lookup_entry(expected, j).and_then(|e| e.leg.get("app")) {
            Some(a) if !a.is_empty() => {
                apps.insert(a.clone());
            }
            _ if own.is_none() => {
                shared.insert(j.clone());
            }
            _ => {}
        }
    }
    Ok((apps.into_iter().collect(), shared.into_iter().collect()))
}

/// The flake evidence of a flake-history report: the tests listed as flaky or as failed-then-passed (a test that only failed is not
/// flaky).
pub fn flaky_from(r: &flakes::Report) -> Flaky {
    r.rows
        .iter()
        .filter(|x| x.kinds.contains(&Kind::Flaky) || x.kinds.contains(&Kind::FailedThenPassed))
        .map(|x| (x.name.clone(), (x.count, x.runs)))
        .collect()
}

/// A failed job read from its log: the job, its failing tests (or why the log could not be read) and those of them a retry passed.
type FailedJob<'a> = (&'a TimedJob, Result<BTreeSet<String>, String>, BTreeSet<String>, Fault);

/// Triages a run: reads the run, its failed jobs, the baseline and the history.
pub fn collect(client: &mut Client, req: &Request, log: &mut dyn FnMut(&str)) -> Result<Report, String> {
    let run = client
        .run(req.run)?
        .ok_or_else(|| format!("run {} does not exist on this server", req.run))?;
    if !run.finished() {
        return Err(format!(
            "run {} is {}: wait until it finishes (`./dev wait --ci-run {} --to-end --max 2h`), then triage it",
            run.id, run.status, run.id
        ));
    }
    let jobs = client
        .all_jobs(run.id)?
        .ok_or_else(|| format!("the server has no job list for run {}", run.id))?;
    let (mut never_ran, mut callers) = (0, 0);
    // Jobs whose own result record counts an out-of-memory kill: a failure of exit 137 or "Killed" there is this, not a failed test.
    let mut oom_notes: Vec<String> = Vec::new();
    let mut classifier = infra::Classifier::default();
    let mut failed: Vec<FailedJob<'_>> = Vec::new();
    // The jobs to triage: failures, cancels, jobs that never finished or ended in an unknown word. A pass and a skip have
    // nothing to triage.
    let to_triage = |o: &JobOutcome| match o {
        JobOutcome::Failed | JobOutcome::Cancelled | JobOutcome::Unfinished | JobOutcome::Unknown(_) => true,
        JobOutcome::Passed | JobOutcome::Skipped => false,
    };
    for j in jobs.iter().filter(|j| to_triage(&j.outcome)) {
        if j.is_caller() {
            callers += 1;
            continue;
        }
        if j.never_ran() {
            // A job marked failed that never ran is Gitea's state disagreeing with the log when it has none (user decision 388, run
            // 10144): one INFRA row. Any other job that never ran has nothing to triage.
            match (j.outcome == JobOutcome::Failed).then(|| read_job_ends(client, &mut classifier, &run, j)) {
                Some(Ok((n, r, f))) if f.is_infra() => failed.push((j, Ok(n), r, f)),
                Some(Err(why)) => failed.push((j, Err(why), BTreeSet::new(), Fault::Real)),
                Some(Ok(_)) | None => never_ran += 1,
            }
            continue;
        }
        log(&format!("run {} job {} \"{}\": reading the log", run.id, j.id, j.name));
        let (names, retried, fault) = match read_job_ends(client, &mut classifier, &run, j) {
            Ok((n, r, f)) => (Ok(n), r, f),
            Err(why) => (Err(why), BTreeSet::new(), Fault::Real),
        };
        // per-item: one named record lookup per failed job; a run has a few failed jobs.
        if let job_record::Found::Record(rec) = job_record::fetch(client, run.id, run.run_attempt.max(1), &j.name)
            && let Some(note) = oom_note(&j.name, rec.metrics.as_ref())
        {
            oom_notes.push(note);
        }
        failed.push((j, names, retried, fault));
    }
    if failed.is_empty() {
        // Without a failure there is nothing to compare: no run of main and no history is read.
        return Ok(Report {
            run: run.id,
            path: run.path.clone(),
            head: run.head_sha.clone(),
            baseline: None,
            older: BTreeMap::new(),
            conclusion: run.conclusion.clone(),
            never_ran,
            callers,
            rows: Vec::new(),
            gaps: Vec::new(),
        });
    }
    let failed_names: BTreeSet<String> = failed.iter().map(|(j, _, _, _)| j.name.clone()).collect();
    let mut gaps = oom_notes;
    // A failed test explains its job, and a job that could not be read says it in its own row.
    gaps.extend(
        failed
            .iter()
            .filter(|(_, names, _, fault)| matches!(fault, Fault::RunnerNotKnown(_)) && names.as_ref().is_ok_and(BTreeSet::is_empty))
            .map(|(j, _, _, fault)| format!("job \"{}\": {fault}", j.name)),
    );
    // The baseline.
    let mut main_runs = MainRuns::new(run.workflow(), run.id);
    let base_run = match req.against {
        Some(id) => Some(
            client
                .run(id)?
                .map(|r| {
                    let main = r.git_ref() == "refs/heads/main";
                    (r, main)
                })
                .ok_or_else(|| format!("--against {id}: no such run"))?,
        ),
        None => main_runs.get(client, 0)?.map(|r| (r, true)),
    };
    let baseline = match base_run {
        None => {
            gaps.push(format!(
                "no finished run of {} on main was found in the newest {} runs",
                run.workflow(),
                BASELINE_PAGES * 50
            ));
            None
        }
        Some((b, main)) => {
            let older = req.against.is_none().then_some(&mut main_runs);
            let (jobs, older) = baseline_jobs(client, &b, older, &failed_names, log)?;
            Some(Baseline {
                run: b.id,
                head: b.head_sha.clone(),
                main,
                jobs,
                older,
            })
        }
    };
    // The history.
    let mut flaky: Flaky = BTreeMap::new();
    if req.history {
        let names: Vec<String> = failed.iter().map(|(j, _, _, _)| j.name.clone()).collect();
        let expected = super::verdict::run_expected(client, &jobs);
        let (apps, shared) = history_apps(req, run.workflow(), &names, &expected).unwrap_or_else(|why| {
            gaps.push(format!(
                "flake history: not read, because the apps of this repository are not known: {why}; pass --app to choose one"
            ));
            (Vec::new(), Vec::new())
        });
        if apps.is_empty() && req.apps.is_ok() {
            gaps.push("flake history: none (the flake history reads one app at a time, and this run's failures belong to no app); pass --app to choose one".into());
        } else if !shared.is_empty() {
            gaps.push(format!(
                "flake history covers {}; shared jobs ({}) have none, so their NEW is not checked against it",
                apps.join(", "),
                shared.iter().take(3).cloned().collect::<Vec<_>>().join(", ")
            ));
        }
        for app in &apps {
            let freq = flakes::Request {
                app: app.clone(),
                days: req.days,
                until: flakes::Until::Now,
                repo: req.repo.clone(),
                now_secs: req.now_secs,
                preconditions: Vec::new(),
                config_source: "ci triage".into(),
            };
            log(&format!("flake history of {app}, {} days", req.days));
            match flakes::collect(client, &freq, log) {
                Ok(r) => {
                    if !r.complete() {
                        gaps.push(format!("flake history of {app} is incomplete: {}", r.error_line()));
                    }
                    flaky.extend(flaky_from(&r));
                }
                Err(e) => gaps.push(format!("flake history of {app} could not be read: {e}")),
            }
        }
    }
    let mut rows = Vec::new();
    for (j, tests, retried, fault) in &failed {
        // An infra fault is one row for the job: its tests are not judged, the job is rerun.
        if fault.is_infra() {
            rows.push(Row {
                job: j.name.clone(),
                test: Test::WholeJob,
                status: Status::Infra(fault.clone()),
            });
            continue;
        }
        let tests: Vec<Test> = match tests {
            Err(why) => vec![Test::Unread(why.clone())],
            Ok(names) if names.is_empty() => vec![Test::WholeJob],
            Ok(names) => names.iter().cloned().map(Test::Named).collect(),
        };
        for t in tests {
            let on_retry = matches!(&t, Test::Named(n) if retried.contains(n));
            let status = status_of(&j.name, &t, baseline.as_ref(), &flaky, on_retry);
            rows.push(Row {
                job: j.name.clone(),
                test: t,
                status,
            });
        }
    }
    Ok(Report {
        run: run.id,
        path: run.path.clone(),
        head: run.head_sha.clone(),
        older: baseline.as_ref().map(|b| b.older.clone()).unwrap_or_default(),
        baseline: baseline.map(|b| (b.run, b.head, b.main)),
        conclusion: run.conclusion.clone(),
        never_ran,
        callers,
        rows,
        gaps,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ci_runs::testutil::Fake;
    use std::path::Path;

    /// The apps as the command reads them from the folder, in their state of the recorded runs.
    fn the_apps() -> BTreeSet<String> {
        ["debrief", "dyno", "pacenotes", "pitcrew", "pitwall", "sighter", "spotter"]
            .map(str::to_string)
            .into()
    }

    const MAC: &str = "rust tests (macOS)";
    const LINUX: &str = "rust tests";
    /// Failing in run 7963 (macOS) and in main run 7941 (macOS).
    const CHALLENGE: &str =
        "debrief-app browser::renderer::tests::a_challenge_page_comes_to_the_front_and_the_work_continues_when_it_is_solved";
    /// Failing in run 7963 (macOS) only.
    const SCRIPTED: &str = "debrief-app browser::renderer::tests::reads_a_scripted_page_through_the_ports_with_nothing_of_ours_in_it";
    /// Failing in run 7963 (Linux) only.
    const TICKER: &str = "debrief-app jobs::service::tests::probes_and_reports_reach_the_snapshot_through_the_ticker";

    fn fake() -> Fake {
        // Recorded from the real server with a read token (runs 7941, 7961, 7963, 7965 of debrief.yml; the logs keep only the
        // lines of the nextest reader).
        Fake::from_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ci-triage"), "example/paddock")
    }

    fn triage(run: u64, against: Option<u64>) -> Report {
        triage_with(fake(), run, against)
    }

    fn triage_with(mut f: Fake, run: u64, against: Option<u64>) -> Report {
        let mut c = Client::new(&mut f, "https://gitea.invalid", "example/paddock", "t");
        let req = Request {
            run,
            against,
            app: None,
            apps: Ok(the_apps()),
            days: 14,
            history: false,
            repo: "example/paddock".into(),
            now_secs: 0,
        };
        collect(&mut c, &req, &mut |_| {}).unwrap()
    }

    fn row<'a>(r: &'a Report, job: &str, test: &str) -> &'a Row {
        r.rows
            .iter()
            .find(|x| x.job == job && x.test == Test::Named(test.into()))
            .unwrap_or_else(|| panic!("no row {job} {test}: {:?}", r.rows))
    }

    fn base(jobs: &[(&str, JobState)]) -> Baseline {
        Baseline {
            run: 9,
            head: "abc".into(),
            main: true,
            jobs: jobs.iter().map(|(n, s)| (n.to_string(), s.clone())).collect(),
            older: BTreeMap::new(),
        }
    }

    fn names(n: &[&str]) -> JobState {
        JobState::Failed(Ok(n.iter().map(|s| s.to_string()).collect()))
    }

    fn named(n: &str) -> Test {
        Test::Named(n.into())
    }

    // The classification.

    #[test]
    fn a_test_whose_job_passed_on_the_baseline_is_new() {
        let b = base(&[("j", JobState::Passed)]);
        assert_eq!(status_of("j", &named("t"), Some(&b), &Flaky::new(), false), Status::New);
    }

    #[test]
    fn a_test_the_baseline_job_also_failed_is_already_failing_and_another_failure_in_that_job_is_new() {
        let b = base(&[("j", names(&["t"]))]);
        assert_eq!(status_of("j", &named("t"), Some(&b), &Flaky::new(), false), Status::OnBaseline);
        assert_eq!(status_of("j", &named("u"), Some(&b), &Flaky::new(), false), Status::New);
    }

    #[test]
    fn flaky_history_wins_and_says_when_the_test_also_failed_on_the_baseline() {
        let flaky: Flaky = [("t".to_string(), (3, 40))].into();
        let b = base(&[("j", JobState::Passed)]);
        assert_eq!(
            status_of("j", &named("t"), Some(&b), &flaky, true),
            Status::Flaky {
                count: 3,
                runs: 40,
                also_on_baseline: Ok(false)
            }
        );
        let b = base(&[("j", names(&["t"]))]);
        assert_eq!(
            status_of("j", &named("t"), Some(&b), &flaky, true),
            Status::Flaky {
                count: 3,
                runs: 40,
                also_on_baseline: Ok(true)
            }
        );
    }

    /// "Not on the baseline" and "the baseline can't tell" are two answers.
    #[test]
    fn a_flaky_test_says_when_its_baseline_is_not_known() {
        let flaky: Flaky = [("t".to_string(), (3, 40))].into();
        for retried in [true, false] {
            let b = base(&[("j", JobState::Failed(Err("its log is gone".into())))]);
            let s = status_of("j", &named("t"), Some(&b), &flaky, retried);
            assert!(
                s.word(true, Some(9)).contains("is not known: its log is gone"),
                "{}",
                s.word(true, Some(9))
            );
            let b = base(&[("j", JobState::Passed)]);
            let s = status_of("j", &named("t"), Some(&b), &flaky, retried);
            assert!(!s.word(true, Some(9)).contains("baseline"), "{}", s.word(true, Some(9)));
        }
    }

    #[test]
    fn a_test_that_failed_on_every_attempt_is_failed_and_its_flake_history_is_shown_beside_it() {
        // Run 8056, job 37699 (shard 4/4) failed on every attempt and was labelled "FLAKY (3 of 154 runs)" from the history alone.
        let flaky: Flaky = [("t".to_string(), (3, 154))].into();
        let b = base(&[("j", JobState::Passed)]);
        let s = status_of("j", &named("t"), Some(&b), &flaky, false);
        assert_eq!(
            s,
            Status::Failed {
                history: Some((3, 154)),
                also_on_baseline: Ok(false)
            }
        );
        assert_eq!(s.word(true, Some(9)), "FAILED (flaky history: 3 of 154 runs)");
        assert_eq!(s.kind(), "failed");
    }

    /// User decision 398: a failed job's tests come from its results file; the log only for a tool with no lines in it.
    #[test]
    fn a_failed_jobs_results_file_names_its_tests_and_its_retries_whatever_its_log_shows() {
        let lines = "{\"v\":1,\"kind\":\"test\",\"tool\":\"nextest\",\"id\":\"bin t::fails\",\"outcome\":\"failed\"}\n\
                     {\"v\":1,\"kind\":\"test\",\"tool\":\"nextest\",\"id\":\"bin t::flaky\",\"outcome\":\"flaky\"}\n\
                     {\"v\":1,\"kind\":\"end\",\"tool\":\"nextest\",\"tests\":2}\n";
        let mut f = Fake::default();
        f.log(5, "Job: x\nthe log of a job whose tests it no longer shows\n");
        crate::ci_runs::testutil::serve_results(
            &mut f,
            "https://gitea.invalid/api/v1/repos/example/paddock/actions",
            3,
            "job x",
            991,
            lines,
        );
        let job = TimedJob::from_json(&json!({"id": 5, "name": "job x", "conclusion": "failure", "runner_id": 1, "steps": []}));
        let mut c = Client::new(&mut f, "https://gitea.invalid", "example/paddock", "t");
        let (names, retried, _) = read_job_ends(
            &mut c,
            &mut infra::Classifier::default(),
            &RunInfo {
                id: 3,
                ..Default::default()
            },
            &job,
        )
        .unwrap();
        assert_eq!(
            names.iter().map(String::as_str).collect::<Vec<_>>(),
            ["bin t::fails", "bin t::flaky"]
        );
        assert_eq!(retried.iter().map(String::as_str).collect::<Vec<_>>(), ["bin t::flaky"]);
    }

    #[test]
    fn the_runs_own_log_tells_a_retry_that_passed_from_a_failure_on_every_attempt() {
        // Captured nextest log with retries: `flaky_once` passed on a retry, `always_fails` failed on every attempt.
        for log in [
            include_str!("../../tests/ci-runs/nextest-r1-pass.log"),
            include_str!("../../tests/ci-runs/nextest-r1-fail.log"),
        ] {
            let f = logfind::read(log);
            assert_eq!(retried_ok(&f), BTreeSet::from(["nxflaky t::flaky_once".to_string()]));
        }
    }

    #[test]
    fn a_test_that_passed_on_a_retry_stays_flaky() {
        let flaky: Flaky = [("t".to_string(), (3, 154))].into();
        let b = base(&[("j", JobState::Passed)]);
        assert!(matches!(
            status_of("j", &named("t"), Some(&b), &flaky, true),
            Status::Flaky { count: 3, runs: 154, .. }
        ));
    }

    #[test]
    fn a_test_that_passed_on_its_retry_in_this_run_is_flaky_without_a_flake_history() {
        // Run 9001's crates job: a shared crate has no flake history, and its FLAKY test (FLKY-FL 2/2) was reported NEW.
        let log = include_str!("../../tests/ci-runs/nextest-run9001-crates-coverage-flaky-only.log");
        let f = logfind::read(log);
        let name = "paddock-ipc::it endings::ipc_host_ends_every_connection_right_or_is_in_the_ratchet".to_string();
        assert_eq!(retried_ok(&f), BTreeSet::from([name.clone()]));
        let b = base(&[("j", JobState::Passed)]);
        let s = status_of("j", &named(&name), Some(&b), &Flaky::new(), true);
        assert_eq!(
            s,
            Status::FlakyThisRun {
                also_on_baseline: Ok(false)
            }
        );
        assert_eq!(s.kind(), "flaky");
        assert_eq!(s.word(true, None), "FLAKY (passed on its retry in this run; no flake history)");
        // Positive control: the same test without the passing retry is NEW.
        assert_eq!(status_of("j", &named(&name), Some(&b), &Flaky::new(), false), Status::New);
    }

    #[test]
    fn a_test_that_failed_on_every_attempt_and_has_no_history_is_not_flaky() {
        let b = base(&[("j", JobState::Passed)]);
        assert_eq!(status_of("j", &named("t"), Some(&b), &Flaky::new(), false), Status::New);
    }

    #[test]
    fn a_missing_comparison_is_unknown_never_new() {
        let none = Flaky::new();
        assert!(matches!(status_of("j", &named("t"), None, &none, false), Status::Unknown(_)));
        let b = base(&[]);
        assert!(matches!(status_of("j", &named("t"), Some(&b), &none, false), Status::Unknown(_)));
        let b = base(&[("j", JobState::NoResult("cancelled".into()))]);
        assert!(matches!(status_of("j", &named("t"), Some(&b), &none, false), Status::Unknown(w) if w == "cancelled"));
        // The baseline job failed and its log could not say which tests: not "new".
        let b = base(&[("j", JobState::Failed(Err("log gone".into())))]);
        assert!(matches!(status_of("j", &named("t"), Some(&b), &none, false), Status::Unknown(w) if w == "log gone"));
        assert!(matches!(
            status_of("j", &Test::Unread("broken".into()), Some(&base(&[("j", JobState::Passed)])), &none, false),
            Status::Unknown(w) if w == "broken"
        ));
    }

    #[test]
    fn a_baseline_that_failed_before_any_test_ran_cannot_make_a_named_failure_new() {
        let b = base(&[("j", names(&[]))]);
        assert!(
            matches!(status_of("j", &named("t"), Some(&b), &Flaky::new(), false), Status::Unknown(w) if w.contains("before any test ran"))
        );
    }

    #[test]
    fn a_failure_outside_tests_is_not_the_baselines_failure_in_tests() {
        let b = base(&[("j", names(&["t"]))]);
        assert!(
            matches!(status_of("j", &Test::WholeJob, Some(&b), &Flaky::new(), false), Status::Unknown(w) if w.contains("not the same failure"))
        );
    }

    #[test]
    fn a_job_that_failed_outside_any_test_is_compared_by_job() {
        let none = Flaky::new();
        assert_eq!(
            status_of("build", &Test::WholeJob, Some(&base(&[("build", names(&[]))])), &none, false),
            Status::OnBaseline
        );
        assert_eq!(
            status_of("build", &Test::WholeJob, Some(&base(&[("build", JobState::Passed)])), &none, false),
            Status::New
        );
    }

    #[test]
    fn only_flaky_and_failed_then_passed_count_as_flaky_history() {
        let row = |n: &str, k: &[Kind]| flakes::Row {
            name: n.into(),
            kinds: k.iter().copied().collect(),
            count: 2,
            runs: 10,
            last_seen: "2026-11-11".into(),
        };
        let r = flakes::Report {
            app: "debrief".into(),
            repo: "r".into(),
            days: 14,
            since: String::new(),
            until: String::new(),
            runs: 10,
            logs_read: 0,
            rows: vec![
                row("flaky", &[Kind::Flaky]),
                row("ftp", &[Kind::Failed, Kind::FailedThenPassed]),
                row("only-failed", &[Kind::Failed]),
                row("spec", &[Kind::VitestFailed]),
            ],
            non_test_failures: 0,
            never_ran: 0,
            cancelled_not_read: 0,
            plan_only: 0,
            config_source: String::new(),
            not_measured: Vec::new(),
            gaps: Vec::new(),
        };
        let f = flaky_from(&r);
        assert_eq!(f.keys().cloned().collect::<Vec<_>>(), ["flaky", "ftp"]);
        assert_eq!(f["flaky"], (2, 10));
    }

    #[test]
    fn history_covers_the_workflows_own_app_and_app_jobs_and_names_shared_jobs() {
        let req = |app: Option<&str>| Request {
            run: 1,
            against: None,
            app: app.map(str::to_string),
            apps: Ok(the_apps()),
            days: 14,
            history: true,
            repo: "r".into(),
            now_secs: 0,
        };
        let jobs = vec![LINUX.to_string(), "app dyno (ubuntu-latest, e2e-1)".to_string()];
        let expected = crate::run_scope::ExpectedMap::from([(
            "app dyno (ubuntu-latest, e2e-1)".to_string(),
            crate::run_scope::Expected {
                job: "app".into(),
                leg: BTreeMap::from([("app".to_string(), "dyno".to_string())]),
                ..Default::default()
            },
        )]);
        assert_eq!(
            history_apps(&req(None), "debrief.yml", &jobs, &expected).unwrap(),
            (vec!["debrief".to_string(), "dyno".to_string()], vec![])
        );
        assert_eq!(history_apps(&req(None), "dyno-release.yml", &[], &expected).unwrap().0, ["dyno"]);
        assert_eq!(
            history_apps(&req(None), "ci.yml", &jobs, &expected).unwrap(),
            (vec!["dyno".to_string()], vec![LINUX.to_string()])
        );
        assert_eq!(
            history_apps(&req(Some("pitwall")), "ci.yml", &jobs, &expected).unwrap(),
            (vec!["pitwall".to_string()], vec![])
        );
        // The first word of a shared workflow's name is no app (run 15710 asked for the history of an app "run").
        for shared in [
            "windows-main.yml",
            "weekly-apps.yml",
            "mutants.yml",
            "run-test.yml",
            "app-release.yml",
            "nightly.yml",
        ] {
            assert_eq!(
                history_apps(&req(None), shared, &[], &expected).unwrap().0,
                Vec::<String>::new(),
                "{shared}"
            );
        }
        let unknown = Request {
            apps: Err("apps cannot be read".into()),
            ..req(None)
        };
        assert_eq!(
            history_apps(&unknown, "debrief.yml", &jobs, &expected).unwrap_err(),
            "apps cannot be read"
        );
    }

    // The recorded runs.

    #[test]
    fn run_7963_against_the_last_main_run_is_all_new_because_main_passed_those_jobs() {
        let r = triage(7963, None);
        // The last finished main run of debrief.yml in the recording is 7965; its rust tests passed.
        assert_eq!(r.baseline.as_ref().map(|b| (b.0, b.2)), Some((7965, true)));
        assert_eq!(r.rows.len(), 3, "{:?}", r.rows);
        for (job, test) in [(MAC, CHALLENGE), (MAC, SCRIPTED), (LINUX, TICKER)] {
            assert_eq!(row(&r, job, test).status, Status::New, "{job} {test}");
        }
        assert!(r.complete());
        assert_eq!(r.exit(), paddock_cli::Exit::Ok);
    }

    #[test]
    fn the_baseline_is_the_newest_main_run_even_when_a_newer_run_of_the_workflow_is_on_a_branch() {
        let mut f = fake();
        // A newer, finished run of the same workflow on a train branch: it must not be taken for the baseline (it has no job
        // list in the recording, so taking it would fail the read).
        let mut runs = f.take_runs();
        let mut branch = runs[0].clone();
        branch["id"] = json!(7966);
        branch["path"] = json!("debrief.yml@refs/heads/train/2026-11-12-6");
        branch["conclusion"] = json!("success");
        runs.insert(0, branch);
        f.set_runs(runs);
        let mut c = Client::new(&mut f, "https://gitea.invalid", "example/paddock", "t");
        let req = Request {
            run: 7963,
            against: None,
            app: None,
            apps: Ok(the_apps()),
            days: 14,
            history: false,
            repo: "example/paddock".into(),
            now_secs: 0,
        };
        let r = collect(&mut c, &req, &mut |_| {}).unwrap();
        assert_eq!(r.baseline.as_ref().map(|b| (b.0, b.2)), Some((7965, true)));
    }

    #[test]
    fn an_incomplete_answer_exits_5_even_when_every_row_is_answered() {
        let mut r = triage(7963, None);
        assert_eq!(r.exit(), paddock_cli::Exit::Ok);
        r.gaps.push("flake history of x is incomplete".into());
        assert!(!r.complete());
        assert_eq!(r.exit(), paddock_cli::Exit::Findings);
        assert_eq!(r.json()["complete"], false);
    }

    #[test]
    fn run_7963_against_main_run_7941_finds_the_test_that_main_already_failed() {
        let r = triage(7963, Some(7941));
        assert_eq!(row(&r, MAC, CHALLENGE).status, Status::OnBaseline);
        // 7941's macOS job failed in other tests, so these are new.
        assert_eq!(row(&r, MAC, SCRIPTED).status, Status::New);
        // 7941's Linux job passed.
        assert_eq!(row(&r, LINUX, TICKER).status, Status::New);
        let text = r.text();
        assert!(
            text.contains("ALREADY FAILING ON MAIN") && text.contains("compared with the last main run 7941"),
            "{text}"
        );
        let j = r.json();
        assert_eq!(j["counts"]["already_failing"], 1);
        assert_eq!(j["counts"]["new"], 2);
        assert_eq!(j["baseline"]["run"], 7941);
    }

    #[test]
    fn a_failed_job_whose_record_counts_an_oom_kill_gets_a_note_naming_it_and_one_without_gets_none() {
        let api = "https://gitea.invalid/api/v1/repos/example/paddock/actions";
        let record = |oom: u64| job_record::JobRecord {
            job: MAC.into(),
            run: 7961,
            attempt: 1,
            status: "failure".into(),
            steps: vec![],
            ended: "2026-11-29T10:00:00Z".into(),
            ended_early: None,
            metrics: Some(serde_json::json!({"oom_kill": oom, "memory_peak_mb": 900})),
        };
        for (oom, noted) in [(2, true), (0, false)] {
            let mut f = fake();
            crate::ci_runs::testutil::serve_record(&mut f, api, 9001, &record(oom));
            let r = triage_with(f, 7961, None);
            let note = r.gaps.iter().find(|g| g.contains("oom_kill"));
            assert_eq!(note.is_some(), noted, "{oom}: {:?}", r.gaps);
            if let Some(n) = note {
                assert!(
                    n.contains(MAC) && n.contains("2 process(es)") && n.contains("900 MB") && n.contains("exit 137"),
                    "{n}"
                );
            }
        }
    }

    #[test]
    fn run_7961_has_one_timed_out_test_and_it_is_new_against_main() {
        let r = triage(7961, None);
        assert_eq!(r.rows.len(), 1);
        assert_eq!(
            row(
                &r,
                MAC,
                "debrief-store-duck::it regress_1_2::building_the_catalogue_keeps_its_unsaved_rows_bounded"
            )
            .status,
            Status::New
        );
    }

    #[test]
    fn a_baseline_that_is_not_on_main_is_named_by_its_run() {
        // 7961 is a train run: compared with it, the 7963 failures are failures of another run.
        let r = triage(7963, Some(7961));
        let text = r.text();
        assert!(text.contains("compared with run 7961"), "{text}");
        assert_eq!(row(&r, MAC, CHALLENGE).status, Status::New);
    }

    #[test]
    fn the_text_is_a_short_table_with_the_counts_first() {
        let t = triage(7963, Some(7941)).text();
        let lines: Vec<&str> = t.lines().collect();
        assert!(
            lines[0].starts_with("run 7963 debrief.yml@refs/heads/train/2026-11-11-5 at 607bb7928: 3 failing"),
            "{t}"
        );
        assert!(
            lines[0].contains("2 new, 1 already failing, 0 flaky, 0 failed every attempt, 0 unknown"),
            "{t}"
        );
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("STATUS") && l.contains("JOB") && l.ends_with("TEST")),
            "{t}"
        );
    }

    #[test]
    fn a_run_that_is_still_going_is_refused_with_the_wait_command() {
        let mut f = fake();
        let mut v: Value = serde_json::from_str(include_str!("../../tests/ci-triage/run-7963.json")).unwrap();
        v["status"] = json!("in_progress");
        v["conclusion"] = json!("");
        f.json("https://gitea.invalid/api/v1/repos/example/paddock/actions/runs/7963", v);
        let mut c = Client::new(&mut f, "https://gitea.invalid", "example/paddock", "t");
        let req = Request {
            run: 7963,
            against: None,
            app: None,
            apps: Ok(the_apps()),
            days: 14,
            history: false,
            repo: "example/paddock".into(),
            now_secs: 0,
        };
        let e = collect(&mut c, &req, &mut |_| {}).unwrap_err();
        assert!(e.contains("is in_progress") && e.contains("./dev wait --ci-run 7963"), "{e}");
    }

    #[test]
    fn an_unreadable_failed_log_is_unknown_for_that_job_and_the_others_are_still_answered() {
        let mut f = fake();
        f.fail(36182, "curl exited with 22: 500");
        let mut c = Client::new(&mut f, "https://gitea.invalid", "example/paddock", "t");
        let req = Request {
            run: 7963,
            against: Some(7941),
            app: None,
            apps: Ok(the_apps()),
            days: 14,
            history: false,
            repo: "example/paddock".into(),
            now_secs: 0,
        };
        let r = collect(&mut c, &req, &mut |_| {}).unwrap();
        assert!(!r.complete());
        let mac: Vec<&Row> = r.rows.iter().filter(|x| x.job == MAC).collect();
        assert_eq!(mac.len(), 1);
        assert!(
            matches!(&mac[0].status, Status::Unknown(w) if w.contains("could not be read")),
            "{:?}",
            mac[0]
        );
        assert_eq!(row(&r, LINUX, TICKER).status, Status::New);
        assert_eq!(r.json()["complete"], false);
    }

    /// A failed job that never ran is left out only when its log says nothing went wrong; one that cannot be read is not known.
    #[test]
    fn an_unreadable_log_of_a_failed_job_that_never_ran_is_unknown_and_not_left_out() {
        let recorded = include_str!("../../tests/ci-triage/jobs-7963.json");
        let mut body: serde_json::Value = serde_json::from_str(recorded).unwrap();
        let jobs = body["jobs"].as_array_mut().unwrap();
        jobs.iter_mut().find(|j| j["id"] == 36182).unwrap()["runner_id"] = 0.into();
        let mut f = fake();
        f.json(
            "https://gitea.invalid/api/v1/repos/example/paddock/actions/runs/7963/jobs?limit=50&page=1",
            body,
        );
        f.fail(36182, "curl exited with 22: 500");
        let r = triage_with(f, 7963, Some(7941));
        let mac = r.rows.iter().find(|x| x.job == MAC).unwrap_or_else(|| panic!("{:?}", r.rows));
        assert!(matches!(&mac.status, Status::Unknown(_)), "{mac:?}");
    }

    fn history_request() -> Request {
        Request {
            run: 7963,
            against: None,
            app: None,
            apps: Ok(the_apps()),
            days: 14,
            history: true,
            repo: "example/paddock".into(),
            now_secs: crate::ci_runs::time::ts("2026-11-12T08:00:00Z").map_or(0, |ms| (ms / 1000.0) as i64),
        }
    }

    #[test]
    fn the_history_is_read_and_a_clean_window_leaves_the_answer_complete() {
        let mut f = fake();
        let mut c = Client::new(&mut f, "https://gitea.invalid", "example/paddock", "t");
        let r = collect(&mut c, &history_request(), &mut |_| {}).unwrap();
        assert!(r.gaps.is_empty(), "{:?}", r.gaps);
        assert_eq!(r.rows.len(), 3);
        assert!(r.rows.iter().all(|x| x.status == Status::New), "{:?}", r.rows);
    }

    #[test]
    fn a_history_window_that_cannot_be_read_is_a_gap_not_flaky_or_clean() {
        let mut f = fake();
        // The log of a failed job of run 7941, which is in the window: the history cannot account for it.
        f.fail(35684, "curl exited with 22: 500");
        let mut c = Client::new(&mut f, "https://gitea.invalid", "example/paddock", "t");
        let r = collect(&mut c, &history_request(), &mut |_| {}).unwrap();
        assert!(r.gaps.iter().any(|g| g.contains("flake history of debrief")), "{:?}", r.gaps);
        assert!(!r.complete());
        assert_eq!(r.rows.len(), 3);
    }

    /// User decision 289: run 9837's `ui` job (every step passed, its log ends at the container clean-up, closed as failed) is an
    /// infra fault, never NEW, and the report says to rerun it. Recorded with `./dev ci record-fixture 9795 9837 --name teardown-stall`.
    #[test]
    fn a_teardown_stall_is_one_infra_row_never_new_and_says_to_rerun() {
        let f = Fake::from_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/runs/teardown-stall"),
            "example/paddock",
        );
        let r = triage_with(f, 9837, None);
        assert_eq!(r.rows.len(), 1, "{:?}", r.rows);
        assert_eq!(
            r.rows[0].status,
            Status::Infra(Fault::Infra(super::infra::TEARDOWN_STALL_WHAT)),
            "{:?}",
            r.rows
        );
        assert!(r.rows[0].job.starts_with("ui ("), "{:?}", r.rows);
        let text = r.text();
        assert!(text.contains("0 new") && text.contains("1 infra"), "{text}");
        assert!(text.contains("rerun the run's failed jobs once"), "{text}");
        assert_eq!(r.json()["counts"]["infra"], 1);
    }

    /// User decision 388: run 10144's `app dyno (ubuntu-latest, e2e-1)` (no log, no step that ran) is one INFRA row, never NEW, and the
    /// report says to rerun that job alone. Recorded with `./dev ci record-fixture 10144 --name gitea-state-no-log`.
    #[test]
    fn a_gitea_state_mismatch_is_one_infra_row_never_new_and_says_to_rerun_that_job_alone() {
        let f = Fake::from_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/runs/gitea-state-no-log"),
            "example/paddock",
        );
        let r = triage_with(f, 10144, None);
        assert_eq!(r.rows.len(), 1, "{:?}", r.rows);
        assert_eq!(
            r.rows[0].status,
            Status::Infra(Fault::Infra(super::infra::STATE_MISMATCH_WHAT)),
            "{:?}",
            r.rows
        );
        let text = r.text();
        assert!(text.contains("0 new") && text.contains("1 infra"), "{text}");
        assert!(
            text.contains("infra: Gitea state disagrees with the log; next step: rerun that job alone once"),
            "{text}"
        );
        assert!(!text.contains("infra: infra:"), "{text}");
    }

    /// The same job when the runners cannot be read: it is no INFRA row, and the report says what is not known and why.
    #[test]
    fn a_job_whose_runner_cannot_be_looked_up_is_no_infra_row_and_says_why() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/runs/runner-lost");
        let runners = "https://gitea.invalid/api/v1/admin/actions/runners?limit=50&page=1";
        let mut f = Fake::from_dir(&dir, "example/paddock");
        f.error(runners, "HTTP 403: no right to read the runners");
        let r = triage_with(f, 10237, None);
        let text = r.text();
        assert!(
            !r.rows.is_empty() && r.rows.iter().all(|r| !matches!(r.status, Status::Infra(_))),
            "{:?}",
            r.rows
        );
        assert!(text.contains("whether its runner was lost is not known"), "{text}");
        assert!(text.contains("HTTP 403: no right to read the runners"), "{text}");
    }

    /// User decision 393 (one mechanism with 388): run 10237's `app spotter (windows-latest)` lost its runner (no end line, no result
    /// record, the runners API lists it offline). Triage reports it as one INFRA row, never NEW, like every other reader, and says to
    /// rerun that job alone.
    #[test]
    fn a_job_that_lost_its_runner_is_one_infra_row_never_new() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/runs/runner-lost");
        let r = triage_with(Fake::from_dir(&dir, "example/paddock"), 10237, None);
        assert_eq!(r.rows.len(), 1, "{:?}", r.rows);
        assert_eq!(
            r.rows[0].status,
            Status::Infra(Fault::RunnerLost("runner-3".into())),
            "{:?}",
            r.rows
        );
        let text = r.text();
        assert!(text.contains("0 new") && text.contains("1 infra"), "{text}");
        assert!(
            text.contains("infra: runner runner-3 lost; next step: rerun that job alone once"),
            "{text}"
        );
        assert!(!text.contains("infra: infra:"), "{text}");
    }

    // Nightly 9021 against main (recorded: runs 9021, 8658, 8331, 8284 and 8226 of nightly.yml). The last finished main nightly,
    // 8284, skipped every job (its gate found main unchanged), and 8658 and 8331 were cancelled; 8226 ran the jobs.

    const DIALOG: &str = "dialog commands (declared but never sent)";

    fn skipped() -> Fake {
        Fake::from_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ci-triage-skipped"),
            "example/paddock",
        )
    }

    #[test]
    fn a_job_the_last_main_run_skipped_is_compared_with_the_newest_main_run_that_ran_it() {
        // `ci triage 9021` called the dialog-commands failure NEW because 8284 skipped the job; nightly 8226 had the same failure.
        let r = triage_with(skipped(), 9021, None);
        assert_eq!(r.baseline.as_ref().map(|b| (b.0, b.2)), Some((8284, true)));
        let d = r
            .rows
            .iter()
            .find(|x| x.job == DIALOG)
            .unwrap_or_else(|| panic!("no {DIALOG} row: {:?}", r.rows));
        assert_eq!((&d.test, &d.status), (&Test::WholeJob, &Status::OnBaseline), "{:?}", r.rows);
        let text = r.text();
        assert!(
            text.contains(&format!("job \"{DIALOG}\": run 8284 skipped it; compared with run 8226")),
            "{text}"
        );
        let json = r.json();
        let row = json["rows"].as_array().unwrap().iter().find(|x| x["job"] == DIALOG).unwrap();
        assert_eq!(row["baseline_run"], 8226);
        // No row is NEW against a run that did not run its job.
        for x in &r.rows {
            if x.status == Status::New {
                assert!(
                    json["rows"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|y| y["job"] == x.job.as_str() && y["baseline_run"] == 8226),
                    "{x:?}"
                );
            }
        }
    }

    #[test]
    fn the_red_jobs_behind_the_first_page_of_a_run_are_compared_too() {
        let r = triage_with(skipped(), 9021, None);
        let of = |job: &str| -> Vec<String> {
            let rows = r.rows.iter().filter(|x| x.job == job);
            rows.map(|x| format!("{} {:?}", x.test.label(), x.status)).collect()
        };
        // It passed at its second try, which this test's settings count as failed; in 8226 the job was green.
        assert_eq!(
            of("app spotter (windows-latest)"),
            [
                "spotter-render::real_browser closing_quits_the_browser_by_itself_before_any_kill FlakyThisRun { also_on_baseline: Ok(false) }"
            ]
        );
        // Both failed twice, and the job was green in 8226.
        assert_eq!(
            of("paddock-dev (windows-latest)"),
            [
                "paddock-dev::it plan_graph_ci::the_plan_job_log_and_outputs_under_the_graph_planner New",
                "paddock-dev::it repo_graph_net::graph_train_replay_has_no_unlisted_narrowing New"
            ]
        );
    }

    #[test]
    fn a_job_no_main_run_ran_is_unknown_with_the_reason_never_new() {
        let mut f = skipped();
        let runs = f.take_runs().into_iter().filter(|r| r["id"] != 8226).collect();
        f.set_runs(runs);
        let r = triage_with(f, 9021, None);
        let d = r.rows.iter().find(|x| x.job == DIALOG).unwrap();
        let Status::Unknown(why) = &d.status else {
            panic!("{:?}", d.status)
        };
        assert!(
            why.contains("run 8284 skipped it") && why.contains("no older finished run of nightly.yml on main"),
            "{why}"
        );
        assert!(r.rows.iter().all(|x| x.status != Status::New), "{:?}", r.rows);
        assert_eq!(r.exit(), paddock_cli::Exit::Findings);
    }

    #[test]
    fn a_named_comparison_run_that_skipped_the_job_is_unknown_and_is_not_replaced() {
        let r = triage_with(skipped(), 9021, Some(8284));
        let d = r.rows.iter().find(|x| x.job == DIALOG).unwrap();
        let Status::Unknown(why) = &d.status else {
            panic!("{:?}", d.status)
        };
        assert!(why.contains("run 8284 skipped it") && why.contains("--against"), "{why}");
        assert!(r.rows.iter().all(|x| x.status != Status::New), "{:?}", r.rows);
    }

    /// The requests of a triage of run 7963 when its job list is `jobs` and it ended as `conclusion`, and the report.
    fn without_rows(conclusion: &str, change: impl Fn(&mut Value)) -> (Report, Vec<String>) {
        let mut run: Value = serde_json::from_str(include_str!("../../tests/ci-triage/run-7963.json")).unwrap();
        run["conclusion"] = json!(conclusion);
        let mut body: Value = serde_json::from_str(include_str!("../../tests/ci-triage/jobs-7963.json")).unwrap();
        for j in body["jobs"].as_array_mut().unwrap() {
            change(j);
        }
        let mut f = fake();
        let api = "https://gitea.invalid/api/v1/repos/example/paddock/actions/runs/7963";
        f.json(api, run);
        f.json(&format!("{api}/jobs?limit=50&page=1"), body);
        let mut c = Client::new(&mut f, "https://gitea.invalid", "example/paddock", "t");
        let r = collect(&mut c, &history_request(), &mut |_| {}).unwrap();
        (r, f.requested().to_vec())
    }

    /// Run 15710 was cancelled before a job ran. It read main's runs and a history for minutes, and its answer was "0 failing", exit 5.
    #[test]
    fn a_run_whose_jobs_never_ran_is_not_measured_and_asks_for_nothing_but_itself() {
        let (r, asked) = without_rows("cancelled", |j| {
            j["conclusion"] = json!("cancelled");
            j["runner_id"] = json!(0);
            j["steps"] = json!([]);
        });
        assert!(r.rows.is_empty() && r.never_ran > 0, "{r:?}");
        assert_eq!(r.exit(), paddock_cli::Exit::NotMeasured);
        assert_eq!(r.json()["complete"], false);
        let text = r.text();
        assert!(text.contains("it ended as cancelled; NOT MEASURED"), "{text}");
        assert!(text.contains(&format!("{} job(s) never ran a step", r.never_ran)), "{text}");
        assert!(asked.iter().all(|u| u.contains("/runs/7963")), "{asked:?}");
    }

    #[test]
    fn a_green_run_has_no_failure_and_a_run_with_no_word_of_its_end_is_not_measured() {
        let pass = |j: &mut Value| j["conclusion"] = json!("success");
        let (green, asked) = without_rows("success", pass);
        assert_eq!(green.exit(), paddock_cli::Exit::Ok);
        assert!(
            green.text().contains("it ended as success; no job of it failed"),
            "{}",
            green.text()
        );
        assert!(asked.iter().all(|u| u.contains("/runs/7963")), "{asked:?}");
        let (silent, _) = without_rows("", pass);
        assert_eq!(silent.exit(), paddock_cli::Exit::NotMeasured);
        assert!(silent.text().contains("the server does not say how it ended"), "{}", silent.text());
    }

    #[test]
    fn the_command_is_read_only_it_only_gets() {
        // Every request the recorded fake saw is a GET by construction (the Http trait has no other verb); the client never
        // asks for a rerun, a cancel or a delete URL.
        let mut f = fake();
        let mut c = Client::new(&mut f, "https://gitea.invalid", "example/paddock", "t");
        let req = Request {
            run: 7963,
            against: None,
            app: None,
            apps: Ok(the_apps()),
            days: 14,
            history: false,
            repo: "example/paddock".into(),
            now_secs: 0,
        };
        collect(&mut c, &req, &mut |_| {}).unwrap();
        for u in f.requested() {
            assert!(!u.contains("/rerun") && !u.contains("/cancel") && !u.contains("/delete"), "{u}");
        }
    }
}
