// ci-runs-reader: the one definition of green (ADR 0117 WP-4)
//! The one definition of "green" (ER-15, ADR 0117 section 6, WP-4), read by `ci verdict`, `ci reuse`, the landing queue and the
//! planner's base for a push to main.
//!
//! An outcome is a scope times a result:
//! - [`Scope`]: `Complete` when the run's declared scope covers a push to main's (ADR 0113, `Declared::complete`, read by
//!   `verdict::read_mode`) and every job it declared ran, else `Partial`. A run's base is complete by construction: the base of a
//!   push is picked by [`find_base`], which takes only complete runs, and a run with an explicit base declares less than it needs.
//! - [`GradedResult`]: `Green`; `GreenWithFixItems` when the only failures are FLAKY tests (failed, then passed on the one retry) in
//!   code the change did not touch (each a fix item, recorded in docs/lessons.md by `ci fix-items`); `Red` when a test failed both
//!   tries, a FLAKY test is in touched code or cannot be placed (fail closed), or a step that is not a test failed; `NotMeasured` when
//!   a test report cannot be read (ER-33). "Touched" is the Cargo package that holds the test, judged by the Cargo graph of what
//!   changed, a lockfile change counting for the packages whose resolved dependencies it changed ([`Touched`], [`grade_flaky`]; user
//!   decisions 2026-11-24 and 2026-11-26, decision 95: ER-12 again, the interim strict reading of 2026-11-23 is gone). For a landing the
//!   change is the landing's own diff ([`touched_by_landing`], decision 863 of 2026-12-22); for every other reader it is what changed
//!   since the last complete green commit ([`touched_in`]).
//!
//! A skipped or cancelled job is never a pass and never a failure: a declared job that did not run makes the scope `Partial`
//! (`run_scope::check_ran`), and a cancelled run is `Partial` times `NotMeasured` (ER-33); an unfinished run is no evidence.
//!
//! A whole-tree run (a nightly, a tag, a plan of `all`) declares a scope that covers what a push needs without any base, so it is
//! `Complete` whatever its base was: the "complete base" chain of a push ends there. Runs with a base declare less and are `Partial`.
//!
//! The test report is the job log: CI uploads no JUnit or Playwright JSON today, and the nextest and Playwright summaries of the
//! log are read through the one reader, [`super::logfind`] (ER-42).
//!
//! [`find_base`] reads the run list once, in pages, and matches runs to commits in memory: no call per commit (ER-20); a run's jobs
//! and logs are read only for a run that is a candidate.

use super::client::{Client, RunInfo, TimedJob};
use super::job_record::{self, Lost};
use super::results;
use super::verdict::{self, Earlier, Mode};
use crate::job_outcome::JobOutcome;
use crate::plan_since::workflow_file;
use crate::run_scope::{ExpectedMap, lookup};
use paddock_ci_config::jobs::{self, PROJECT_OUTPUTS};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Pages of 50 runs the base search reads at most (all branches and events: a train's dispatch run names the commit that lands).
/// Measured 2026-11-23: 37 runs a day on average, 44 at most, so 6 pages (300 runs) reach back about a week (docs/benchmarks.md, "The base
/// search reads the run list in pages"). A base older than that plans everything.
pub const MAX_PAGES: u32 = 6;

/// First-parent commits of main the base search looks at, newest first.
pub const MAX_COMMITS: usize = 200;

/// How much of what a push to main needs the run covered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// The declared scope covers a push to main's and every declared job ran.
    Complete,
    /// Less than that.
    Partial,
    /// Not complete, but it ran exactly its own diff's selection (some projects their smoke set or affected tests only) and every job
    /// it declared: a landing may rest on it, it is the base of the next landing and of a push to main (decision 884 of 2026-12-22), and never a tag
    /// or a base of the strict readers (`find_base_in`).
    Landing,
}

/// A FLAKY test of a run that landed or may land: what ER-12 asks to record as a fix item, with where to read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixItem {
    /// The job's display name.
    pub job: String,
    /// The job's id (its log is `GET .../jobs/<id>/logs`).
    pub job_id: u64,
    /// The test, as nextest or Playwright names it.
    pub test: String,
    /// The job's page, from the jobs API's `html_url`.
    pub url: String,
    /// For a landing: which commit the change was measured from, and why ([`Touched::measured`]); empty for every other reader.
    pub measured: String,
}

impl FixItem {
    /// One line for a comment: the job, the test and the link.
    pub fn line(&self, run: u64) -> String {
        format!("run {run}, job {} (id {}): {} ({})", self.job, self.job_id, self.test, self.url)
    }
}

/// What the run's jobs say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GradedResult {
    /// Nothing failed.
    Green,
    /// Only FLAKY tests in untouched targets failed; each is a fix item.
    GreenWithFixItems(Vec<FixItem>),
    /// What to fix.
    Red(String),
    /// What could not be read.
    NotMeasured(String),
}

/// The scope and the result of one run, or of the commit it decides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// How much it covered.
    pub scope: Scope,
    /// What it found.
    pub result: GradedResult,
    /// Why the scope is partial, or what was not read (empty for a complete scope that was read).
    pub note: String,
    /// Set when the run's mode could not be read: it might be a newer complete run, so it blocks the commit's decision.
    pub unreadable: bool,
    /// For a [`Scope::Landing`] run: the commit its need was diffed from (a push to main reuses it only for the same diff).
    pub landing_base: Option<String>,
    /// Set when the run is graded but not granted: the newest attempt at a full run that did less than it declared, or whose fix
    /// items were refused. It is no base, and it decides the commit anyway: a newer full run is never passed over for an older green
    /// one (ER-15, "the newest full run decides"). A smaller run (`Partial` without this) is passed over.
    pub blocking: bool,
}

impl Outcome {
    fn of(scope: Scope, result: GradedResult) -> Outcome {
        Outcome {
            scope,
            result,
            note: String::new(),
            unreadable: false,
            blocking: false,
            landing_base: None,
        }
    }
    fn blocking(mut self) -> Outcome {
        self.blocking = true;
        self
    }
    fn noted(mut self, note: impl Into<String>) -> Outcome {
        self.note = note.into();
        self
    }
}

impl Outcome {
    /// Whether the commit may be a base for planning and may land: complete (it ran everything its own plan needed, which for a landing or a
    /// push after a smoke landing is its diff, [`crate::run_scope::Declared::complete`]), and green with or without fix items.
    pub fn is_base(&self) -> bool {
        self.scope == Scope::Complete && matches!(self.result, GradedResult::Green | GradedResult::GreenWithFixItems(_))
    }

    /// Whether a tag may be cut from it: complete and plainly green (a tag on fix items takes the one allowed retry, ER-49).
    pub fn is_tag_green(&self) -> bool {
        self.scope == Scope::Complete && self.result == GradedResult::Green
    }

    /// Whether a train may land on it: complete, or a landing run ([`Scope::Landing`]), and green with or without fix items.
    pub fn lands(&self) -> bool {
        matches!(self.scope, Scope::Complete | Scope::Landing)
            && matches!(self.result, GradedResult::Green | GradedResult::GreenWithFixItems(_))
    }
}

/// The targets a change touched, read from the plan of the change.
///
/// ER-12 (user decisions 2026-11-24 and 2026-11-26, decision 95: Google TAP's and Chromium's practice, graded by the reader). Two
/// levels, both read, the narrower one decides:
/// - the job level ([`Touched::reaches`]): a crate workspace or app the plan reached. A test of a project the plan did not reach is
///   untouched;
/// - the package level ([`Touched::reaches_test`]): the Cargo package that holds the test, the narrowest level the planner's graph has.
///   A test exercises its own package and what that package depends on, so the package is touched when it changed or depends on a
///   changed crate (the plan's `packages`, the reverse-dependency closure; a lockfile change names the packages whose resolved
///   dependencies it changed, `plan_cargo_lock`). Only a project the plan reached through Cargo alone (`cargoOnly`) narrows: a UI
///   file, an installer file or a script reaches tests no package list names, so every test of it is touched. A Playwright or vitest
///   test has no package level: its job's project decides. A test the graph cannot place (a crate that is no package of its job's
///   workspace, a workspace whose packages were not read) is [`Reach::Unknown`]: it blocks (fail closed).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Touched {
    /// The project flags that were true (`crates`, `ui`, `paddockDev`...).
    pub flags: BTreeSet<String>,
    /// The apps the plan reached.
    pub apps: BTreeSet<String>,
    /// The change cannot be bounded (no base to measure it from): every target counts as reached.
    pub all: bool,
    /// The reached packages of each Cargo workspace folder (`packages` of the plan: the changed crates and their dependents).
    pub packages: BTreeMap<String, BTreeSet<String>>,
    /// The projects the plan reached through Cargo alone (`cargoOnly`: `crates`, `paddock-dev`, `app:<name>`); only these narrow.
    pub cargo_only: BTreeSet<String>,
    /// Every package of each Cargo workspace folder, from the graph; a workspace missing here cannot place a test (fail closed).
    pub members: BTreeMap<String, BTreeSet<String>>,
    /// Each app's Cargo workspace folder ([`crate::plan_ci::app_cargo_dir`]).
    pub app_cargo: BTreeMap<String, String>,
    /// The graded run's `expected` map (its scope line): what a job display name is (its job id, app and projects). Set by the grading
    /// from the run it reads; a name it does not hold is placed on the safe side (reached).
    pub expected: ExpectedMap,
    /// Which commit a landing's change was measured from, and why, in words for the verdict line ([`touched_by_landing`]); empty for
    /// every other reader.
    pub measured: String,
}

thread_local! {
    static NOTICES: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The name of the workflow step that marks a job whose test cache was not held (user decision 287, 2026-12-06): it runs only when a
/// test-cache step wrote `held=false` ([`crate::test_cache::held`]), so a job that has it ran and passed it is one whose cache did not hold.
pub const CACHE_NOT_HELD_STEP: &str = "Test cache not held";

/// The jobs of a run whose test cache was not held: those that ran a step named [`CACHE_NOT_HELD_STEP`] (or starting with it) to the end.
/// It says nothing about the run's grade: the tests ran (user decision 287), so it is shown and never counted as a failure.
pub fn cache_not_held(jobs: &[TimedJob]) -> Vec<String> {
    jobs.iter()
        .filter(|j| {
            j.steps
                .iter()
                .any(|(n, _)| n.starts_with(CACHE_NOT_HELD_STEP) && !j.unpassed_steps.iter().any(|u| u == n))
        })
        .map(|j| j.name.clone())
        .collect()
}

/// Prints one grade as a `::notice::` line and keeps it for the job summary ([`take_notices`]).
pub fn notice(line: &str) {
    eprintln!("::notice::{line}");
    NOTICES.with(|n| n.borrow_mut().push(line.to_string()));
}

/// The notices printed since the last call; a command appends them to its job summary ([`write_summary`]).
pub fn take_notices() -> Vec<String> {
    NOTICES.with(|n| std::mem::take(&mut *n.borrow_mut()))
}

/// Appends `lines` to `$GITHUB_STEP_SUMMARY` when it is set (a CI step); an unwritable file is a warning, never an error.
pub fn write_summary(heading: &str, lines: &[String]) {
    if lines.is_empty() {
        return;
    }
    let Some(path) = std::env::var_os("GITHUB_STEP_SUMMARY").filter(|p| !p.is_empty()) else {
        return;
    };
    let mut text = format!("\n### {heading}\n\n");
    for l in lines {
        text.push_str(&format!("- {l}\n"));
    }
    let res = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(&path)
        .and_then(|mut f| std::io::Write::write_all(&mut f, text.as_bytes()));
    if let Err(e) = res {
        eprintln!("::warning::the job summary cannot be written ({e}); the notices above are the record");
    }
}

/// Where a FLAKY test stands against a change, with the reason in words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach {
    /// The change touched the test or what it exercises: a FLAKY test blocks.
    Touched(String),
    /// It did not: a FLAKY test is a fix item and does not block.
    Untouched(String),
    /// The graph cannot place the test: it blocks (fail closed).
    Unknown(String),
}

/// `(binary id, test name)` of a nextest test as the log reader names it (`paddock-chromium::it real_browser::a_test`); `None` for a
/// Playwright or vitest name (`[chromium] › e2e/x.spec.ts:3:5 › title`).
pub fn nextest_parts(test: &str) -> Option<(&str, &str)> {
    if test.contains(" › ") {
        return None;
    }
    test.split_once(' ').filter(|(b, n)| !b.is_empty() && !n.is_empty())
}

impl Touched {
    /// From a plan (`./dev plan` JSON).
    pub fn from_plan(plan: &Value) -> Touched {
        let flags = plan
            .as_object()
            .map(|o| {
                o.iter()
                    .filter(|(_, v)| v.as_bool() == Some(true))
                    .map(|(k, _)| k.clone())
                    .collect()
            })
            .unwrap_or_default();
        let strings = |v: &Value| -> BTreeSet<String> {
            v.as_array()
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default()
        };
        // `gradePackages`: the changed packages without the crates whose only change is manifest metadata (cargo ignores it); a plan
        // without it (an older recording) is read as `packages`.
        let packages = match plan.get("gradePackages").filter(|v| v.is_object()) {
            Some(grade) => grade
                .as_object()
                .map(|o| o.iter().map(|(w, l)| (w.clone(), strings(l))).collect())
                .unwrap_or_default(),
            None => crate::plan::recorded_packages(plan).unwrap_or_default(),
        };
        Touched {
            flags,
            apps: strings(&plan["apps"]),
            all: false,
            packages,
            // A reason that cannot alter a test, or only the named packages' (`packageGraded`: a lockfile whose changed packages the plan
            // read, a ci.yml change that runs no test), narrows the grade like a Cargo reach.
            cargo_only: strings(&plan["cargoOnly"])
                .union(&strings(&plan["packageGraded"]))
                .cloned()
                .collect(),
            ..Touched::default()
        }
    }

    /// With the packages of every Cargo workspace and each app's workspace folder, read from the graph the plan was made on.
    pub fn with_graph(mut self, graph: &crate::plan::RepoGraph) -> Touched {
        for (_, n) in graph.cargo.iter() {
            self.members.entry(n.workspace.clone()).or_default().insert(n.name.clone());
        }
        for (app, config) in &graph.configs {
            let dir = crate::plan_ci::app_cargo_dir(config);
            if !dir.is_empty() {
                self.app_cargo.insert(app.clone(), dir);
            }
        }
        self
    }

    /// Where the FLAKY test `test` of CI job `job` stands (the package level, see [`Touched`]).
    pub fn reaches_test(&self, job: &str, test: &str) -> Reach {
        if self.all {
            return Reach::Touched("the change cannot be bounded (no good base to measure it from)".into());
        }
        if !self.reaches(job) {
            return Reach::Untouched(format!("the plan did not reach the project of job {job:?}"));
        }
        let Some((binary, _)) = nextest_parts(test) else {
            return Reach::Touched(format!(
                "{test:?} is not a nextest test: its job's project is the narrowest level, and it was reached"
            ));
        };
        let found = lookup(&self.expected, job, None);
        let leg_app = found.as_ref().and_then(|f| f.leg).and_then(|l| l.get("app")).cloned();
        let (project, workspace) = match (found.as_ref().map(|f| f.job.as_str()), leg_app) {
            (Some("crate" | "crates"), _) => ("crates".to_string(), "crates".to_string()),
            (Some("paddock-dev"), _) => ("paddock-dev".to_string(), "tools/paddock-dev".to_string()),
            (Some("app"), Some(app)) => match self.app_cargo.get(&app) {
                Some(dir) => (format!("app:{app}"), dir.clone()),
                None if self.members.is_empty() => {
                    return Reach::Unknown(format!("the Cargo workspace of app {app} was not read"));
                }
                None => return Reach::Touched(format!("app {app} has no Cargo workspace: the app is the narrowest level")),
            },
            _ => return Reach::Touched(format!("job {job:?} has no package level and its project was reached")),
        };
        self.reaches_package(&project, &workspace, binary.split("::").next().unwrap_or(binary))
    }

    /// Where a FLAKY test of a push or member gate's `tests <workspace>` row stands (user decision 292, ER-12): the same package level
    /// as CI's ([`Touched::reaches_package`], one definition, ER-22), the project taken from the workspace folder. `test` is
    /// `binary test` as the log reader names it; one that is not a nextest name has no package level and is touched.
    pub fn reaches_workspace_test(&self, workspace: &str, test: &str) -> Reach {
        if self.all {
            return Reach::Touched("the change cannot be bounded (no good base to measure it from)".into());
        }
        let Some((binary, _)) = nextest_parts(test) else {
            return Reach::Touched(format!("{test:?} is not a nextest test: it has no package level"));
        };
        let Some(project) = crate::plan::project_of_dir(workspace) else {
            return Reach::Unknown(format!("{workspace} is no project of the repository graph"));
        };
        self.reaches_package(&project, workspace, binary.split("::").next().unwrap_or(binary))
    }

    /// The package level of one Cargo package of `workspace`, the workspace of `project`: touched when the plan reached the project
    /// for a reason that is not a Cargo reach (every test of it), or the package changed or depends on a changed crate; unknown when
    /// the graph cannot place the package (fail closed).
    fn reaches_package(&self, project: &str, workspace: &str, krate: &str) -> Reach {
        if !self.cargo_only.contains(project) {
            return Reach::Touched(format!(
                "the plan reached {project} for a reason that is not a Cargo reach (a UI file, a lockfile, a script): every test of it"
            ));
        }
        let Some(members) = self.members.get(workspace) else {
            return Reach::Unknown(format!("the packages of the Cargo workspace {workspace} were not read"));
        };
        if !members.contains(krate) {
            return Reach::Unknown(format!("{krate} is not a package of the Cargo workspace {workspace}"));
        }
        if self.packages.get(workspace).is_some_and(|p| p.contains(krate)) {
            Reach::Touched(format!("package {krate} changed or depends on a changed crate"))
        } else {
            Reach::Untouched(format!(
                "package {krate} of {workspace} neither changed nor depends on a changed crate"
            ))
        }
    }

    /// Whether the change reached what a CI job tests. A job this cannot place counts as touched: the safe side is red.
    pub fn reaches(&self, job: &str) -> bool {
        if self.all {
            return true;
        }
        // A name the run's line does not hold, or a job it gives no project, cannot be placed: reached, the safe side.
        let Some(found) = lookup(&self.expected, job, None) else {
            return true;
        };
        if let Some(app) = found.leg.and_then(|l| l.get("app")) {
            return self.apps.contains(app);
        }
        let projects = match found.projects {
            Some(p) if !p.is_empty() => p,
            _ => return true,
        };
        projects.iter().any(|p| {
            self.flags.contains(p.as_str())
                || (p == jobs::APPS_PROJECT && !self.apps.is_empty())
                || PROJECT_OUTPUTS.iter().any(|(_, id, key)| id == p && self.flags.contains(*key))
        })
    }
}

/// A failed job of a finished complete run, as the grading reads it.
pub struct FailedJob {
    /// Its display name.
    pub name: String,
    /// Its id.
    pub id: u64,
    /// Its page (`html_url`).
    pub url: String,
    /// The names of its failed steps (the jobs API's step conclusions).
    pub failed_steps: Vec<String>,
    /// Its log, `None` when it could not be read.
    pub log: Option<String>,
    /// Its test results ([`results::fetch`], user decision 398): the reading of its tests; the log is read only for a tool with none.
    pub results: results::Fetched,
}

/// Grades the failed jobs of a finished complete run of `workflow`. A job is test-only when every failed step is a test step
/// ([`crate::plan_since::failure_is_tests`]) and its log shows only FLAKY tests; any other failed step is red. `touched` is
/// asked at most once, and only when a FLAKY test needs it.
pub fn grade_failures(
    workflow: &str,
    jobs: &[FailedJob],
    expected: &ExpectedMap,
    touched: &mut dyn FnMut() -> Option<Touched>,
) -> GradedResult {
    use crate::plan_since::{StepProblem, failure_is_tests, job_key};
    let mut red = Vec::new();
    let mut unread = Vec::new();
    let mut items = Vec::new();
    let mut touch: Option<Option<Touched>> = None;
    for job in jobs {
        let FailedJob {
            name,
            failed_steps,
            log,
            results,
            ..
        } = job;
        let Some(log) = log else {
            unread.push(format!("job {name:?} has no log"));
            continue;
        };
        let read = results::read_job(results, Some(log));
        for note in &read.notes {
            notice(&format!("test results of job {name:?}: {note}"));
        }
        let f = read.findings;
        if let Some(why) = f.broken {
            unread.push(format!("the test report of job {name:?} cannot be read: {why}"));
            continue;
        }
        if !f.failed.is_empty() || !f.vitest_failed.is_empty() {
            let t = f.failed.iter().chain(f.vitest_failed.iter()).next().cloned().unwrap_or_default();
            red.push(format!("job {name:?}: a test failed both tries ({t})"));
            continue;
        }
        if f.flaky.is_empty() {
            red.push(format!("job {name:?} failed in a step that is not a test"));
            continue;
        }
        // The log shows only FLAKY tests: the job is test-only only when no other step failed (ER-33).
        match job_key(log)
            .ok_or_else(|| StepProblem::Unknown(format!("the log of job {name:?} names no workflow job")))
            .and_then(|key| failure_is_tests(workflow, &key, failed_steps, log))
        {
            Ok(()) => {}
            Err(StepProblem::Other(step)) => {
                red.push(format!("job {name:?}: {step:?} failed and is not a test step or test command"));
                continue;
            }
            Err(StepProblem::Unknown(why)) => {
                unread.push(format!("job {name:?}: {why}"));
                continue;
            }
        }
        let t = touch.get_or_insert_with(|| {
            touched().map(|t| Touched {
                expected: expected.clone(),
                ..t
            })
        });
        let Some(t) = t else {
            unread.push(format!(
                "the targets the change touched cannot be read (job {name:?} has a FLAKY test)"
            ));
            continue;
        };
        for test in &f.flaky {
            match grade_flaky(t, name, test) {
                Ok(()) => items.push(FixItem {
                    job: name.clone(),
                    job_id: job.id,
                    test: test.clone(),
                    url: job.url.clone(),
                    measured: t.measured.clone(),
                }),
                Err(why) => red.push(why),
            }
        }
    }
    if let Some(r) = red.into_iter().next() {
        GradedResult::Red(r)
    } else if let Some(u) = unread.into_iter().next() {
        GradedResult::NotMeasured(u)
    } else {
        GradedResult::GreenWithFixItems(items)
    }
}

/// The grade of one FLAKY test of job `job`: `Ok` makes it a fix item that does not block, `Err` blocks with the reason. The package
/// level decides ([`Touched::reaches_test`], ER-12). The grade is printed as a `::notice::` line and to the job summary.
pub fn grade_flaky(t: &Touched, job: &str, test: &str) -> Result<(), String> {
    let package = t.reaches_test(job, test);
    let (word, why) = match &package {
        Reach::Touched(w) => ("blocks (touched)", w),
        Reach::Untouched(w) => ("fix item (untouched)", w),
        Reach::Unknown(w) => ("blocks (cannot be placed)", w),
    };
    let measured = if t.measured.is_empty() {
        String::new()
    } else {
        format!("; {}", t.measured)
    };
    notice(&format!("flaky grade: job {job:?}, {test}: {word}: {why}{measured}"));
    match package {
        Reach::Untouched(_) => Ok(()),
        Reach::Touched(w) => Err(format!("job {job:?}: a FLAKY test in touched code ({test}): {w}{measured}")),
        Reach::Unknown(w) => Err(format!(
            "job {job:?}: a FLAKY test the graph cannot place ({test}): {w}; it blocks (fail closed){measured}"
        )),
    }
}

/// Reads the logs of the failed jobs of a run of `workflow` and grades them. `touched` is given the client, because what a change
/// touched can need the runs again (the last good commit it is measured from).
///
/// A failed job whose log is missing or shows every step passed is first asked for its own result record ([`job_record::lost_report`],
/// user decision 172): a record that shows every step passed makes it a proven lost report, which is no failure (one `::notice::` line
/// names it); a record with a failing step is red; no record is not measured. A run whose every failed job is a proven lost report is
/// green. A log that shows a failure is graded as before, whatever a record says.
pub fn read_failures(
    client: &mut Client,
    run: &RunInfo,
    jobs: &[TimedJob],
    expected: &ExpectedMap,
    touched: &mut dyn FnMut(&mut Client) -> Option<Touched>,
) -> GradedResult {
    let attempt = run.run_attempt.max(1);
    let (mut failed, mut red, mut unread, mut lost) = (Vec::new(), Vec::new(), Vec::new(), 0usize);
    let mut classifier = super::infra::Classifier::default();
    for j in jobs.iter().filter(|j| j.outcome == JobOutcome::Failed && !j.is_caller()) {
        let read = client.log(j.id);
        // A log that could not be read is not a missing one: no record is asked for it (ER-33).
        let by_record = match &read {
            Ok(log) => job_record::lost_report(client, run, attempt, j, log.as_deref()),
            Err(_) => None,
        };
        match by_record {
            Some(Lost::Proven(note)) => {
                notice(&note);
                lost += 1;
            }
            Some(Lost::Failing(why)) => red.push(why),
            Some(Lost::NotMeasured(why)) => unread.push(why),
            // A job cut short on a runner the server lists as offline, or on a runner that lost its disk access (user decision 421): the red says so,
            // "infra: runner <name> lost" or "infra: runner lost disk access" (it is still red;
            // the train tools rerun it alone once, `ci rule54`). The one classifier decides (`infra::Classifier`).
            None => {
                let log = read.as_ref().ok().and_then(|l| l.as_deref());
                match classifier.classify(client, j, log) {
                    fault @ (super::infra::Fault::RunnerLost(_)
                    | super::infra::Fault::Infra(super::infra::DISK_ACCESS_WHAT | super::infra::START_CHECK_WHAT)) => {
                        red.push(format!("job {:?}: {fault}", j.name))
                    }
                    _ => failed.push(FailedJob {
                        name: j.name.clone(),
                        id: j.id,
                        url: j.html_url.clone(),
                        failed_steps: j.failed_steps.clone(),
                        log: read.ok().flatten(),
                        // per-item: the server has no bulk artifact call; one list per failed job, which is a few a run.
                        results: results::fetch(client, run.id, attempt, &j.name),
                    }),
                }
            }
        }
    }
    let graded = (!failed.is_empty()).then(|| grade_failures(run.workflow(), &failed, expected, &mut || touched(&mut *client)));
    if let Some(r) = red.into_iter().next() {
        return GradedResult::Red(r);
    }
    match graded {
        Some(GradedResult::Red(r)) => GradedResult::Red(r),
        Some(GradedResult::NotMeasured(w)) => GradedResult::NotMeasured(w),
        other => match (unread.into_iter().next(), other) {
            (Some(u), _) => GradedResult::NotMeasured(u),
            (None, Some(g)) => g,
            (None, None) if lost > 0 => GradedResult::Green,
            (None, None) => GradedResult::Red("the run failed and no job names a failure".into()),
        },
    }
}

/// Whether every job of a run the server marks success finished ([`job_record::finished`]): the first job that did not decides, red when
/// its record shows a failure, not measured when its log is cut or missing and nothing else shows it finished (ER-33, ER-49).
fn all_finished(client: &mut Client, run: &RunInfo, jobs: &[TimedJob]) -> Result<(), GradedResult> {
    let attempt = run.run_attempt.max(1);
    for j in jobs
        .iter()
        .filter(|j| j.outcome == JobOutcome::Passed && !j.is_caller() && !j.never_ran())
    {
        match job_record::finished(client, run.id, attempt, j) {
            job_record::Finish::Finished(Some(note)) => notice(&note),
            job_record::Finish::Finished(None) => {}
            // The CI verdict is nearly the only evidence a landing has (decision 550): a job the server marks success with neither a log nor a
            // result record shows nothing of what ran (review P2-1, ER-33).
            job_record::Finish::NoLog(why) | job_record::Finish::Cut(why) | job_record::Finish::Unread(why) => {
                return Err(GradedResult::NotMeasured(why));
            }
            job_record::Finish::Failing(why) => return Err(GradedResult::Red(why)),
        }
    }
    Ok(())
}

/// The outcome of one run. A cancelled or skipped run is `Partial` times `NotMeasured`, and one still going is `NotMeasured` on
/// the scope it declared: never a pass and never a failure (ER-33). The one function that grades a run: `ci verdict`, `ci reuse`,
/// the landing queue and the planner's base all read its answer.
pub fn grade_run(
    client: &mut Client,
    run: &RunInfo,
    scope_decisive: bool,
    touched: &mut dyn FnMut(&mut Client) -> Option<Touched>,
) -> Outcome {
    grade_run_for(client, run, scope_decisive, false, touched)
}

/// [`grade_run`] with the tag rule given: for a tag an OS-scoped run is partial (`verdict::read_mode_jobs_for`).
pub fn grade_run_for(
    client: &mut Client,
    run: &RunInfo,
    scope_decisive: bool,
    tag: bool,
    touched: &mut dyn FnMut(&mut Client) -> Option<Touched>,
) -> Outcome {
    grade_run_with(client, run, scope_decisive, tag, false, touched)
}

/// [`grade_run_for`] with `base_search` given: the search for a base ([`find_base_in_for`]) only ever takes a [`Scope::Complete`] run
/// ([`Outcome::is_base`]), so a run whose declared scope is a landing's is left unproven there: its jobs' logs (about 11 a run, 487 of
/// the 541 requests of a 190 s landing dispatch) are not read to show it finished, and its outcome is `NotMeasured` with the reason,
/// never a pass. Every other reader (a verdict, a tag, the landing queue, a push's reuse) passes `false` and grades in full.
pub fn grade_run_with(
    client: &mut Client,
    run: &RunInfo,
    scope_decisive: bool,
    tag: bool,
    base_search: bool,
    touched: &mut dyn FnMut(&mut Client) -> Option<Touched>,
) -> Outcome {
    let mut landing_base = None;
    let mut o = grade_run_inner(client, run, scope_decisive, tag, base_search, touched, &mut landing_base);
    if o.scope == Scope::Landing {
        o.landing_base = landing_base;
    }
    o
}

fn grade_run_inner(
    client: &mut Client,
    run: &RunInfo,
    scope_decisive: bool,
    tag: bool,
    base_search: bool,
    touched: &mut dyn FnMut(&mut Client) -> Option<Touched>,
    landing_base: &mut Option<String>,
) -> Outcome {
    if matches!(run.conclusion.as_str(), "cancelled" | "skipped") {
        let why = format!("run {} was {}", run.id, run.conclusion);
        return Outcome::of(Scope::Partial, GradedResult::NotMeasured(why.clone())).noted(why);
    }
    let read = verdict::read_mode_jobs_for(client, run, scope_decisive, tag);
    if let Some(b) = &read.landing {
        landing_base.clone_from(b);
    }
    let (scope, why) = match read.mode {
        Mode::Full => (Scope::Complete, String::new()),
        // A narrowed run of its own diff's selection: graded in full, for a landing only.
        Mode::Partial(why) if read.landing.is_some() => (Scope::Landing, why),
        Mode::Partial(why) => (Scope::Partial, why),
        Mode::Incomplete(why) => {
            let state = if run.conclusion.is_empty() {
                run.status.as_str()
            } else {
                run.conclusion.as_str()
            };
            let result = if run.finished() {
                GradedResult::Red(format!("{state}; {why}"))
            } else {
                GradedResult::NotMeasured(format!("run {} is {}", run.id, run.status))
            };
            return Outcome::of(Scope::Partial, result).noted(why).blocking();
        }
        Mode::Unknown(why) => {
            let mut o = Outcome::of(Scope::Partial, GradedResult::NotMeasured(why.clone())).noted(why);
            o.unreadable = true;
            return o;
        }
    };
    if base_search && scope == Scope::Landing {
        let w = format!(
            "run {} ran a landing's own diff: not read further, only a complete run can be a base",
            run.id
        );
        return Outcome::of(scope, GradedResult::NotMeasured(w)).noted(why);
    }
    if !run.finished() {
        let w = format!("run {} is {}", run.id, run.status);
        return Outcome::of(scope, GradedResult::NotMeasured(w)).noted(why);
    }
    let state = if run.conclusion.is_empty() {
        run.status.as_str()
    } else {
        run.conclusion.as_str()
    };
    if scope == Scope::Partial {
        let result = if state == "success" {
            GradedResult::Green
        } else {
            GradedResult::Red(format!("{state}; {why}"))
        };
        return Outcome::of(scope, result).noted(why);
    }
    // A rerun in place keeps the run id: an earlier attempt's failed job makes it red, an unreadable one not measured.
    if run.run_attempt > 1 {
        match verdict::read_earlier(client, run) {
            Earlier::Clean => {}
            Earlier::Failed(w) => {
                let r = GradedResult::Red(format!("it ended {state} after a rerun of failed jobs ({w})"));
                return Outcome::of(scope, r).noted(why);
            }
            Earlier::Unknown(w) => return Outcome::of(scope, GradedResult::NotMeasured(w)).noted(why),
        }
    }
    for job in cache_not_held(&read.jobs) {
        notice(&format!(
            "test cache not held on job {job:?} of run {}: its tests ran, so the grade is unchanged (user decision 287)",
            run.id
        ));
    }
    if state == "success" {
        // A job the server marks success is complete only when its log, or its own result record, shows the finished run (the one
        // definition, `job_record::finished`: run 9510's `crate (ubuntu-latest, 2/3)` ended success with a log cut at test 659 of 2691).
        return match all_finished(client, run, &read.jobs) {
            Ok(()) => Outcome::of(scope, GradedResult::Green).noted(why),
            Err(result) => Outcome::of(scope, result).noted(why),
        };
    }
    // A job that was cancelled (or ended in no state) is neither a pass nor a failure; one the plan declared and that was skipped
    // is caught by the declared scope below, and one it did not declare is off.
    let unmeasured = |o: &JobOutcome| match o {
        JobOutcome::Passed | JobOutcome::Failed | JobOutcome::Skipped => None,
        JobOutcome::Unfinished => Some("in no state".to_string()),
        JobOutcome::Cancelled | JobOutcome::Unknown(_) => Some(o.to_string()),
    };
    if let Some((j, ended)) = read
        .jobs
        .iter()
        .filter(|j| !j.is_caller())
        .find_map(|j| unmeasured(&j.outcome).map(|e| (j, e)))
    {
        let w = format!("job {:?} ended {ended}", j.name);
        return Outcome::of(scope, GradedResult::NotMeasured(w)).noted(why);
    }
    let result = read_failures(client, run, &read.jobs, &read.expected, touched);
    // Fix items are granted only on the declared scope that ran, whichever basis decides "complete" (ER-41's report-only phase).
    if matches!(result, GradedResult::GreenWithFixItems(_)) {
        match read.scope_view {
            Mode::Full => {}
            // A landing run's declared scope ran (read.landing checked every declared job).
            Mode::Partial(_) if scope == Scope::Landing => {}
            Mode::Partial(w) => {
                let n = GradedResult::NotMeasured(format!("fix items need the declared scope to have run: {w}"));
                return Outcome::of(Scope::Partial, n).noted(w).blocking();
            }
            Mode::Incomplete(w) => {
                let n = GradedResult::NotMeasured(format!("fix items need the declared scope to have run: {w}"));
                return Outcome::of(Scope::Partial, n).noted(w).blocking();
            }
            Mode::Unknown(w) => {
                return Outcome::of(scope, GradedResult::NotMeasured(format!("the declared scope cannot be read: {w}"))).noted(why);
            }
        }
    }
    // A landing run keeps why it is not complete (`note`), so a reader that passes it over says why (run 8983: "8983 ()").
    Outcome::of(scope, result).noted(why)
}

/// What decides a commit: its deciding run and outcome, and the runs that were partial on the way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitOutcome {
    /// The run that decides.
    pub run: u64,
    /// Its outcome.
    pub outcome: Outcome,
    /// The partial runs met before it, `id (why)`, newest first.
    pub partial: Vec<String>,
}

/// The outcome of a commit from its runs: the newest run of the workflow that is complete decides (a newer red one beats an older
/// green one; a newer cancelled run, or a push that only reused another run and so declared less, does not), and a run whose mode
/// cannot be read, or that was graded but not granted (`Outcome::blocking`), blocks it. Without a complete run, the newest partial one. `None`: no run.
pub fn commit_outcome(
    client: &mut Client,
    runs: &[&RunInfo],
    scope_decisive: bool,
    touched: &mut dyn FnMut(&mut Client) -> Option<Touched>,
) -> Option<CommitOutcome> {
    commit_outcome_for(client, runs, scope_decisive, false, false, touched)
}

/// [`commit_outcome`] with the tag rule given (`tag`: an OS-scoped run is partial, so an older every-OS run may decide).
/// With `landing` a [`Scope::Landing`] run decides like a complete one (the landing queue and a push's reuse); without it, it is
/// passed over like any partial run (a base, a tag).
pub fn commit_outcome_for(
    client: &mut Client,
    runs: &[&RunInfo],
    scope_decisive: bool,
    tag: bool,
    landing: bool,
    touched: &mut dyn FnMut(&mut Client) -> Option<Touched>,
) -> Option<CommitOutcome> {
    let take = if landing { Take::Landing } else { Take::Complete };
    commit_outcome_in(client, runs, scope_decisive, tag, take, touched)
}

/// Which of a commit's runs may decide it (the one place that says it, decision 884 of 2026-12-22). `Complete` is the strict answer: only
/// a run whose declared scope covers a push to main's. The others are named for who asks, so a reader cannot take the wider answer by
/// accident: a landing's verdict, the base search that proves a commit complete, and the base search of a landing or a push to main.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Take {
    /// A complete run only (a verdict, a tag).
    Complete,
    /// A complete run only, and a landing-scope run is left unread (its ~11 job logs would prove nothing this search can take).
    CompleteBase,
    /// A complete run or a landing-scope run (the landing queue's verdict and a push's reuse of the landing run).
    Landing,
    /// A complete run, or the landing-scope run of a landing or of main itself ([`landing_role`]): a base for the next landing.
    LandingBase,
}

/// Whether a run may start the next landing: a landing's own counting run, or a push to main that tested its own diff. A run of any other
/// role (a trial, a rule 54 throwaway, a manual dispatch, a scheduled run) never does, whatever its scope line says.
fn landing_role(r: &RunInfo) -> bool {
    match super::role::of_run(r) {
        super::role::Role::Landing => true,
        // A push to main only: a manual dispatch on main has the main role too, and ran what its typed inputs said.
        super::role::Role::Main => r.event == "push",
        _ => false,
    }
}

/// [`commit_outcome_for`] with the [`Take`] given.
fn commit_outcome_in(
    client: &mut Client,
    runs: &[&RunInfo],
    scope_decisive: bool,
    tag: bool,
    take: Take,
    touched: &mut dyn FnMut(&mut Client) -> Option<Touched>,
) -> Option<CommitOutcome> {
    let mut newest = runs.to_vec();
    newest.sort_by_key(|r| std::cmp::Reverse(r.id));
    let mut partial = Vec::new();
    let mut fallback: Option<(u64, Outcome)> = None;
    for r in newest {
        // An unfinished manual dispatch is passed over while an older, finished run of the commit is green: it says nothing yet, and the
        // finished one is the evidence (run 11651, a manual full run of f6d835f0d, hid its green landing run 11644 while it ran). A
        // finished red run of any role decides, so a red commit is never a base, and an unfinished push keeps deciding: it may run
        // precisely because the landing did not cover the commit.
        if take == Take::LandingBase
            && r.event == "workflow_dispatch"
            && !r.finished()
            && runs.iter().any(|o| o.id < r.id && o.finished() && o.conclusion == "success")
        {
            partial.push(format!(
                "{} (a dispatch still {}: passed over while an older run of the commit is green)",
                r.id, r.status
            ));
            continue;
        }
        let o = grade_run_with(client, r, scope_decisive, tag, take == Take::CompleteBase, touched);
        let landing_decides = o.scope == Scope::Landing
            && match take {
                Take::Landing => true,
                Take::LandingBase => landing_role(r),
                Take::Complete | Take::CompleteBase => false,
            };
        if o.unreadable || o.blocking || o.scope == Scope::Complete || landing_decides {
            return Some(CommitOutcome {
                run: r.id,
                outcome: o,
                partial,
            });
        }
        partial.push(if o.scope == Scope::Landing {
            format!(
                "{} (a landing run: it ran its own diff's selection, which counts for its landing and the push to main after it, never as a full run: {})",
                r.id, o.note
            )
        } else {
            format!("{} ({})", r.id, o.note)
        });
        fallback.get_or_insert((r.id, o));
    }
    fallback.map(|(run, outcome)| CommitOutcome { run, outcome, partial })
}

/// The commit a plan or a landing is based on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Base {
    /// The commit.
    pub sha: String,
    /// The run that decided it.
    pub run: u64,
    /// Its outcome (always a base outcome).
    pub outcome: Outcome,
}

impl Base {
    /// What the base rests on: a complete run, or the landing run of a change that ran everything its own diff needed (decision 884).
    pub fn kind(&self) -> BaseKind {
        if self.outcome.scope == Scope::Landing {
            BaseKind::Landing
        } else {
            BaseKind::Complete
        }
    }
}

/// What a [`Base`] rests on, in the words of the plan log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BaseKind {
    /// A run that covered everything a push to main does for its tree.
    Complete,
    /// A green landing run that ran everything its own change needed (some projects their smoke set): never complete, never for a tag,
    /// a release or the nightly's judgement (decision 884 of 2026-12-22).
    Landing,
}

impl BaseKind {
    /// The words the plan and the dispatch log use.
    pub fn words(self) -> &'static str {
        match self {
            BaseKind::Complete => "a complete green ci run on main",
            BaseKind::Landing => "a green landing run of its own diff on main",
        }
    }
}

/// A commit of main the base search passed over, and why: what makes the base older than main's tip (decision 884).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// The commit main was at.
    pub sha: String,
    /// What its runs said (the deciding run and its outcome, or that it has none).
    pub why: String,
}

/// What a base search found, and every landing it passed over on the way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseSearch {
    /// The newest commit a run accepts.
    pub base: Option<Base>,
    /// The commits main was at (landings: the push runs of main name them) that are newer than `base` and were refused, newest first.
    pub refused: Vec<Refusal>,
}

/// What every stale-base warning starts with ([`BaseSearch::stale_warning`]): `./dev land` finds the line in a dispatch's output by it.
pub const STALE_BASE_MARK: &str = "::warning::the landing base is ";

impl BaseSearch {
    /// One `::warning::` when the base is not main's newest commit: how many landings old it is, why each newer one was refused and the
    /// next step. `None` when the base is main's newest commit (or none was asked). Printed by the plan and the dispatch, never decided on.
    pub fn stale_warning(&self) -> Option<String> {
        let n = self.refused.len();
        if n == 0 {
            return None;
        }
        let shown = self
            .refused
            .iter()
            .take(5)
            .map(|r| format!("{}: {}", crate::git::short(&r.sha), r.why))
            .collect::<Vec<_>>()
            .join("; ");
        let more = if n > 5 { format!("; and {} more", n - 5) } else { String::new() };
        let from = match &self.base {
            Some(b) => format!("the base {} ({}, run {})", crate::git::short(&b.sha), b.kind().words(), b.run),
            None => "no base at all (the run tests everything)".to_string(),
        };
        Some(format!(
            "{STALE_BASE_MARK}{n} landing{} old: {from}; refused newer commits of main: {shown}{more}. The diff and the jobs \
             of every landing grow until the base moves. Next step: read the first refused run named above, and if its refusal is a \
             fault (a missing scope line, an unreadable log, a wrong role), fix that; if it is a red or partial run, land a green one",
            if n == 1 { "" } else { "s" },
        ))
    }
}

/// The runs of one workflow, by the commit they tested: the run list read once (up to [`MAX_PAGES`] pages, all branches and events),
/// so a search matches runs to commits in memory and never asks the server per commit.
pub struct Runs(BTreeMap<String, Vec<RunInfo>>);

impl Runs {
    /// Reads the list.
    pub fn read(client: &mut Client, workflow: &str) -> Result<Runs, String> {
        let mut by_sha: BTreeMap<String, Vec<RunInfo>> = BTreeMap::new();
        let listed = |e: String| format!("the runs of {workflow} could not be listed: {e}");
        // Page 1 alone first: it says how many runs there are (`total_count`), so the other pages that exist go in one bulk call: two
        // round trips, not six, and never a request for a page past the end. The count is only a hint to how many pages to ask for
        // together: while the last page read is full and the limit is not reached, the list is read on page by page (a count that is
        // too low, or none at all, loses no run).
        let first = client.runs_page(1).map_err(listed)?;
        let total = first.total;
        let mut pages = vec![first];
        if pages[0].runs.len() >= 50 && total > 0 {
            let last = u32::try_from(total.div_ceil(50)).unwrap_or(MAX_PAGES).min(MAX_PAGES);
            let rest: Vec<u32> = (2..=last).collect();
            for p in client.runs_pages(&rest) {
                // A page that cannot be read fails the whole list: a newer red run could be the one that is missing.
                pages.push(p.map_err(listed)?);
            }
        }
        while pages.last().is_some_and(|p| p.runs.len() >= 50) && pages.len() < MAX_PAGES as usize {
            let page = u32::try_from(pages.len() + 1).unwrap_or(MAX_PAGES);
            pages.push(client.runs_page(page).map_err(listed)?);
        }
        for p in pages {
            let n = p.runs.len();
            for r in p.runs.into_iter().filter(|r| workflow_file(&r.path) == workflow) {
                by_sha.entry(r.head_sha.clone()).or_default().push(r);
            }
            if n < 50 {
                break;
            }
        }
        Ok(Runs(by_sha))
    }

    /// The commits main has been at, newest first: those of push runs on main (a train lands by fast-forward, so each landing is one push
    /// of main's branch). Main's first-parent line does not hold them ([`main_line`]).
    pub fn main_tips(&self) -> Vec<String> {
        let mut pushes: Vec<(u64, &str)> = self
            .0
            .values()
            .flatten()
            .filter(|r| r.event == "push" && r.head_branch == "main")
            .map(|r| (r.id, r.head_sha.as_str()))
            .collect();
        pushes.sort_by_key(|(id, _)| std::cmp::Reverse(*id));
        let mut seen = BTreeSet::new();
        pushes
            .into_iter()
            .filter(|(_, sha)| seen.insert(*sha))
            .map(|(_, sha)| sha.to_string())
            .collect()
    }

    /// The commit main was at before `sha` landed, or is at now when `sha` has not landed: read from main's own push runs
    /// ([`Runs::main_tips`]), which the server writes when main moves, so a branch's author cannot name another. A commit pushed to main
    /// with no run of the workflow is not in the list: the one before it is taken, whose diff to `sha` holds that commit's change too.
    pub fn main_before(&self, sha: &str) -> Option<String> {
        let mut tips = self.main_tips();
        let before = tips.iter().position(|t| t == sha).map_or(0, |landed| landed + 1);
        (before < tips.len()).then(|| tips.swap_remove(before))
    }
}

/// The last first-parent commit (`first_parent`: newest first, the asking commit itself left out) whose outcome is complete and green
/// with or without fix items. The runs are read once ([`Runs`]); `touched(client, sha)` is asked only for a commit with a FLAKY-only
/// failure. `Ok(None)`: no such commit among them.
pub fn find_base(
    client: &mut Client,
    workflow: &str,
    first_parent: &[String],
    scope_decisive: bool,
    touched: &mut dyn FnMut(&mut Client, &str) -> Option<Touched>,
) -> Result<Option<Base>, String> {
    find_base_for(client, workflow, first_parent, scope_decisive, false, touched)
}

/// [`find_base`] with the tag rule given (`tag`): a commit counts only when a run of it is complete on every OS and green without fix
/// items ([`commit_outcome_for`] with `tag`; a tag needs a run without them), the rule `ci verdict --tag` applies to the commit itself.
pub fn find_base_for(
    client: &mut Client,
    workflow: &str,
    first_parent: &[String],
    scope_decisive: bool,
    tag: bool,
    touched: &mut dyn FnMut(&mut Client, &str) -> Option<Touched>,
) -> Result<Option<Base>, String> {
    let runs = Runs::read(client, workflow)?;
    Ok(find_base_in_for(
        client,
        &runs,
        first_parent,
        scope_decisive,
        tag,
        &mut |c, _, s| touched(c, s),
    ))
}

/// [`find_base`] over runs already read; `touched` is given them too, so a measure of what a change touched searches the same list
/// instead of reading it again ([`touched_since_base`]).
pub fn find_base_in(
    client: &mut Client,
    runs: &Runs,
    first_parent: &[String],
    scope_decisive: bool,
    touched: &mut dyn FnMut(&mut Client, &Runs, &str) -> Option<Touched>,
) -> Option<Base> {
    find_base_in_for(client, runs, first_parent, scope_decisive, false, touched)
}

/// [`find_base_in`] with the tag rule given (see [`find_base_for`]).
fn find_base_in_for(
    client: &mut Client,
    runs: &Runs,
    first_parent: &[String],
    scope_decisive: bool,
    tag: bool,
    touched: &mut dyn FnMut(&mut Client, &Runs, &str) -> Option<Touched>,
) -> Option<Base> {
    search_base(client, runs, first_parent, scope_decisive, tag, Take::CompleteBase, touched).base
}

/// The base of a landing or of a push to main (decision 884 of 2026-12-22): the newest commit of `first_parent` (newest first) whose
/// run is complete, or is the green landing run of a change that ran everything its own diff needed, with or without fix items. This
/// is the only search that takes a landing run, and only the landing dispatch, the push's plan and the push's reuse call it
/// (`tests/it/landing_base_single_reader.rs`): a tag, a release, the nightly and the "last fully tested commit" hint stay on
/// [`find_base_in`], which takes complete runs only. What a smoke set left out is not lost: the nightly plans the whole tree, so it
/// runs it. A base nothing proves (no run, an unreadable scope line, a rerun, an `os` part, a run of another role, a red or unfinished
/// one) is passed over to the next older commit, never to a wider pass (ER-33); [`BaseSearch::refused`] names each such landing.
pub fn find_landing_base_in(
    client: &mut Client,
    runs: &Runs,
    first_parent: &[String],
    scope_decisive: bool,
    touched: &mut dyn FnMut(&mut Client, &Runs, &str) -> Option<Touched>,
) -> BaseSearch {
    search_base(client, runs, first_parent, scope_decisive, false, Take::LandingBase, touched)
}

/// [`find_landing_base_in`] with the measure of what a candidate touched that every landing reader takes ([`touched_by_landing`], decision
/// 863): the candidate's own diff, so a FLAKY test of an earlier landing in code this one does not reach is not held against it.
pub fn find_landing_base_over(
    client: &mut Client,
    runs: &Runs,
    root: &std::path::Path,
    first_parent: &[String],
    scope_decisive: bool,
) -> BaseSearch {
    find_landing_base_with(client, runs, &Checkout { root, runs }, first_parent, scope_decisive)
}

/// [`find_landing_base_over`] over any [`LandingRepo`] (a test gives its own).
fn find_landing_base_with(
    client: &mut Client,
    runs: &Runs,
    repo: &dyn LandingRepo,
    first_parent: &[String],
    scope_decisive: bool,
) -> BaseSearch {
    find_landing_base_in(client, runs, first_parent, scope_decisive, &mut |c, runs, s| {
        touched_by_landing(c, runs, repo, s, scope_decisive)
    })
}

/// The one search: `take` says which runs may decide a commit.
fn search_base(
    client: &mut Client,
    runs: &Runs,
    first_parent: &[String],
    scope_decisive: bool,
    tag: bool,
    take: Take,
    touched: &mut dyn FnMut(&mut Client, &Runs, &str) -> Option<Touched>,
) -> BaseSearch {
    let landings: BTreeSet<String> = runs.main_tips().into_iter().collect();
    let mut refused = Vec::new();
    let mut proof = BTreeMap::new();
    for sha in first_parent.iter().take(MAX_COMMITS) {
        // A commit of main the list names has runs: a tip is one because a push run of it is in the list, so `None` is only a commit of
        // the first-parent line below the tips that no run tested.
        let Some(of_sha) = runs.0.get(sha) else { continue };
        let refs: Vec<&RunInfo> = of_sha.iter().collect();
        let mut t = |c: &mut Client| touched(c, runs, sha);
        let decided = commit_outcome_in(client, &refs, scope_decisive, tag, take, &mut t);
        // A landing base proves only its own diff, from the base it was diffed from; when that one has turned red since (a manual full run of
        // it, a rerun), or cannot be shown green, the landing rests on nothing proven, and a cancelled push of the landing gave no second
        // look (P2-3 of the review). The chain is followed down to a complete run, each commit graded once per search.
        let unproven = match &decided {
            Some(CommitOutcome { outcome, .. })
                if take == Take::LandingBase && outcome.scope == Scope::Landing && accepted(take, outcome) =>
            {
                match outcome.landing_base.as_deref() {
                    Some(b) => unproven_below(client, runs, scope_decisive, b, touched, &mut proof),
                    None => Some("its landing run names no base it was diffed from".to_string()),
                }
            }
            _ => None,
        };
        if let Some(why) = unproven {
            if landings.contains(sha) {
                refused.push(Refusal {
                    sha: sha.clone(),
                    why: format!("its landing run rests on a base that is not proven: {why}"),
                });
            }
            continue;
        }
        if let Some(CommitOutcome { run, outcome, .. }) = &decided
            && accepted(take, outcome)
            && (!tag || outcome.result == GradedResult::Green)
        {
            return BaseSearch {
                base: Some(Base {
                    sha: sha.clone(),
                    run: *run,
                    outcome: outcome.clone(),
                }),
                refused,
            };
        }
        if landings.contains(sha) {
            refused.push(Refusal {
                sha: sha.clone(),
                why: decided.as_ref().map_or_else(|| "not decided".into(), refusal_why),
            });
        }
    }
    BaseSearch { base: None, refused }
}

/// Why `base`, the commit a landing run was diffed from, is not proven (`None`: it is). It is proven when its deciding run is green and
/// either complete, or a landing run whose own base is proven in turn: a chain of landings stands on a complete run. A red run, a run
/// that cannot be graded or read, a commit with no run in the list and a landing that names no base are all unproven (ER-33: what cannot be
/// shown is not a pass). `proof` keeps each commit's answer, so a search grades a commit once however many landings rest on it.
fn unproven_below(
    client: &mut Client,
    runs: &Runs,
    scope_decisive: bool,
    base: &str,
    touched: &mut dyn FnMut(&mut Client, &Runs, &str) -> Option<Touched>,
    proof: &mut BTreeMap<String, Option<String>>,
) -> Option<String> {
    let mut path: Vec<String> = Vec::new();
    let mut cur = base.to_string();
    let answer = loop {
        if let Some(known) = proof.get(&cur) {
            break known.clone();
        }
        if path.contains(&cur) {
            break Some(format!("the landing runs lead back to {}", crate::git::short(&cur)));
        }
        path.push(cur.clone());
        let short = crate::git::short(&cur).to_string();
        let Some(of) = runs.0.get(&cur) else {
            break Some(format!("no run of {short} is in the list"));
        };
        let refs: Vec<&RunInfo> = of.iter().collect();
        let mut t = |c: &mut Client| touched(c, runs, &cur);
        let Some(d) = commit_outcome_in(client, &refs, scope_decisive, false, Take::LandingBase, &mut t) else {
            break Some(format!("{short} has no run to grade"));
        };
        match (&d.outcome.result, d.outcome.scope) {
            (GradedResult::Red(w), _) => break Some(format!("run {} of {short} is red ({w})", d.run)),
            (GradedResult::NotMeasured(w), _) => break Some(format!("run {} of {short} is not measured ({w})", d.run)),
            (_, Scope::Complete) => break None,
            (_, Scope::Landing) => match d.outcome.landing_base.clone() {
                Some(next) => cur = next,
                None => break Some(format!("the landing run {} of {short} names no base", d.run)),
            },
            (_, Scope::Partial) => break Some(format!("run {} of {short} is partial", d.run)),
        }
    };
    for p in path {
        proof.entry(p).or_insert_with(|| answer.clone());
    }
    answer
}

/// The old rule's search (a complete run only), for the replay of the stuck base: what a tag and the verdict's hint still read.
#[cfg(test)]
pub(crate) fn search_base_for_test(
    client: &mut Client,
    runs: &Runs,
    first_parent: &[String],
    touched: &mut dyn FnMut(&mut Client, &Runs, &str) -> Option<Touched>,
) -> BaseSearch {
    search_base(client, runs, first_parent, true, false, Take::CompleteBase, touched)
}

/// Whether the search of `take` accepts this outcome as a base.
fn accepted(take: Take, o: &Outcome) -> bool {
    match take {
        Take::LandingBase => o.lands(),
        Take::Complete | Take::CompleteBase | Take::Landing => o.is_base(),
    }
}

/// Why a commit's runs gave no base, in a few words (the deciding run, and what it was).
fn refusal_why(d: &CommitOutcome) -> String {
    // Every run passed over says why (a landing run's own scope note names the smoke set); the deciding one is among them when none was
    // accepted.
    if d.partial.iter().any(|p| p.starts_with(&format!("{} ", d.run))) {
        return format!("runs {}", d.partial.join("; "));
    }
    let what = match &d.outcome.result {
        GradedResult::Red(w) => format!("red ({w})"),
        GradedResult::NotMeasured(w) => format!("not measured ({w})"),
        GradedResult::Green | GradedResult::GreenWithFixItems(_) if d.outcome.note.is_empty() => "green but not accepted".into(),
        GradedResult::Green | GradedResult::GreenWithFixItems(_) => format!("green but {}", d.outcome.note),
    };
    format!("run {}: {what}", d.run)
}

/// What the change since the last good commit touched (ADR 0117 WP-4): the plan from the base the one definition of green finds in
/// `first_parent` (the commits before `sha`, newest first) to `sha`. A train lands by fast-forward, so `sha^1` is only its last
/// member; the last good commit before the whole train is the base of everything it added. With no such commit the change cannot
/// be bounded and every target counts as reached. `plan_of(base, head)` plans a range (`None`: it cannot). The search reads `runs`,
/// the list the caller already has: no second read of the run list.
pub fn touched_since_base(
    client: &mut Client,
    runs: &Runs,
    first_parent: &[String],
    sha: &str,
    scope_decisive: bool,
    plan_of: &mut dyn FnMut(&str, &str) -> Option<Touched>,
) -> Option<Touched> {
    // The candidates are graded without touched targets, so a commit with a FLAKY is not a base here (no recursion): the range only
    // grows, and a larger range reaches more, which is the safe side.
    match find_base_in(client, runs, first_parent, scope_decisive, &mut |_, _, _| None) {
        None => Some(Touched {
            all: true,
            ..Touched::default()
        }),
        Some(base) => plan_of(&base.sha, sha),
    }
}

/// What a landing asks of the repository: the candidate bases before a commit ([`candidate_line`]), whether a commit is an ancestor of
/// another, and what a range touched ([`plan_touched_range`]). A test gives its own.
pub trait LandingRepo {
    /// The candidate bases before `sha`, newest first.
    fn line(&self, sha: &str) -> Vec<String>;
    /// Whether `base` is an ancestor of `sha`; `false` when git cannot say.
    fn is_ancestor(&self, base: &str, sha: &str) -> bool;
    /// What `base..head` touched; `None` when it cannot be planned.
    fn plan(&self, base: &str, head: &str) -> Option<Touched>;
}

/// How many landings in a row that were green with fix items [`touched_by_landing`] follows: each one's FLAKY tests are graded on its
/// own diff, from the landing before it. One further back is graded without what it touched, so a FLAKY test there makes it no base.
pub const LANDING_LEVELS: usize = 4;

/// What the change being landed touched (decision 863 of 2026-12-22; ER-12: a FLAKY test blocks only a change that reaches it): the
/// diff of `sha` from the commit main was at before it ([`Runs::main_before`]), when that commit had its own green landing run, one
/// that `sha` could land on ([`Outcome::lands`]: green, or green with fix items). Every landing reader takes this one measure.
///
/// Fail closed: with no such commit, one that is no ancestor of `sha`, one whose newest deciding run is red, unfinished or cannot be
/// read, or a diff that cannot be planned, it is [`touched_since_base`], main's last complete green commit: a wider range, which holds
/// this one. The run's own `landing_base` is not asked: it is an input of the dispatch, and it names the base the search of that
/// moment found, which this search finds again from the runs.
///
/// [`Touched::measured`] says which commit was used and why.
pub fn touched_by_landing(client: &mut Client, runs: &Runs, repo: &dyn LandingRepo, sha: &str, scope_decisive: bool) -> Option<Touched> {
    let mut m = LandingMeasure {
        runs,
        repo,
        scope_decisive,
        wide_below: true,
    };
    let why = match m.own(client, sha, LANDING_LEVELS) {
        Ok(t) => return Some(t),
        Err(why) => why,
    };
    m.wide(client, sha, &why)
}

/// One measure of a landing's change ([`touched_by_landing`]).
struct LandingMeasure<'a> {
    runs: &'a Runs,
    repo: &'a dyn LandingRepo,
    scope_decisive: bool,
    /// Whether the wide base may still be searched for a landing below the asked one: once, whatever the number of landings (rule 85).
    wide_below: bool,
}

impl LandingMeasure<'_> {
    /// The diff from main's commit before `sha`, or why it cannot be the measure.
    fn own(&mut self, client: &mut Client, sha: &str, levels: usize) -> Result<Touched, String> {
        let runs = self.runs;
        // The one search of the planner and the dispatch ([`find_landing_base_with`]): the landing ran the diff from the base it took, and
        // that is the diff its FLAKY tests are graded on (ER-22).
        let line = self.repo.line(sha);
        let scope = self.scope_decisive;
        let found = search_base(client, runs, &line, scope, false, Take::LandingBase, &mut |c, _, s| {
            self.below(c, s, levels)
        });
        let Some(Base { sha: base, run, .. }) = found.base.clone() else {
            return Err(format!(
                "no commit of main below it has a green landing run ({} refused)",
                found.refused.len()
            ));
        };
        let named = format!("main's commit {}, the base a landing takes,", crate::git::short(&base));
        if !self.repo.is_ancestor(&base, sha) {
            return Err(format!("{named} is not an ancestor of it"));
        }
        let mut t = self
            .repo
            .plan(&base, sha)
            .ok_or_else(|| format!("the diff from {named} cannot be planned"))?;
        t.measured = format!("the change is measured from {named} because its landing run {run} was green");
        if !found.refused.is_empty() {
            let shown: Vec<String> = found
                .refused
                .iter()
                .take(3)
                .map(|r| format!("{}: {}", crate::git::short(&r.sha), r.why))
                .collect();
            t.measured
                .push_str(&format!("; newer commits of main refused as the base: {}", shown.join("; ")));
        }
        Ok(t)
    }

    /// What the landing of `sha`, a commit of main below the asked one, touched: the measure its own landing verdict takes, within the
    /// bounds of one question. `None` past them: a FLAKY test there is not measured, so that commit is no base.
    fn below(&mut self, client: &mut Client, sha: &str, levels: usize) -> Option<Touched> {
        notice(&format!(
            "landing base: main's commit {} has a FLAKY test; grading it on its own diff",
            crate::git::short(sha)
        ));
        let why = match self.own(client, sha, levels.checked_sub(1)?) {
            Ok(t) => return Some(t),
            Err(why) => why,
        };
        if !std::mem::take(&mut self.wide_below) {
            return None;
        }
        self.wide(client, sha, &why)
    }

    /// The diff from main's last complete green commit, because of `why`.
    fn wide(&self, client: &mut Client, sha: &str, why: &str) -> Option<Touched> {
        let mut from = None;
        let mut t = touched_since_base(client, self.runs, &self.repo.line(sha), sha, self.scope_decisive, &mut |b, h| {
            from = Some(crate::git::short(b).to_string());
            self.repo.plan(b, h)
        })?;
        t.measured = match from {
            Some(b) => format!("the change is measured from main's last complete green commit {b}, because {why}"),
            None => format!("the change cannot be bounded: no complete green commit of main was found, and {why}"),
        };
        Some(t)
    }
}

/// The first-parent commits before `sha`, newest first, at most [`MAX_COMMITS`] (`git rev-list --first-parent`); empty when git cannot
/// say (then no base is found: everything runs, the safe side).
pub fn first_parent_before(root: &std::path::Path, sha: &str) -> Vec<String> {
    let range = format!("{sha}^");
    let n = MAX_COMMITS.to_string();
    crate::git::git_text(root, &["rev-list", "--first-parent", "-n", &n, &range])
        .map(|t| t.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())
        .unwrap_or_default()
}

/// The candidate bases of a push to main that moved it from `before` to `sha`, newest first: main's own first-parent line from `before`
/// (included), at most [`MAX_COMMITS`]. A train lands by fast-forward, so the first-parent line of `sha` is the train's: it holds the
/// train's merges of main but never main's previous tip, and a search over it skipped that tip and found an older base (push run
/// 9056 read b3ad2dd2d, two mains back, while train g's landing run 9054 had tested the diff from 4284e23d5, the main it moved from).
/// Without a usable `before` (none, the zero id of a new branch, not a commit of this clone, or not an ancestor of `sha`: a forced
/// push) it is [`first_parent_before`], whose base is only older: a wider diff, never a missed one.
pub fn push_chain(root: &std::path::Path, sha: &str, before: Option<&str>) -> Vec<String> {
    let usable = before.filter(|b| b.len() == 40 && b.bytes().all(|c| c.is_ascii_hexdigit()) && b.bytes().any(|c| c != b'0') && *b != sha);
    // Exit 0 of `merge-base --is-ancestor` is the only yes; exit 1 (no) and an unknown commit are both a failure here.
    if let Some(b) = usable.filter(|b| crate::git::git_text(root, &["merge-base", "--is-ancestor", b, sha]).is_some()) {
        let n = MAX_COMMITS.to_string();
        let chain: Vec<String> = crate::git::git_text(root, &["rev-list", "--first-parent", "-n", &n, b])
            .map(|t| t.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())
            .unwrap_or_default();
        if !chain.is_empty() {
            return chain;
        }
    }
    first_parent_before(root, sha)
}

/// The candidate bases on main's own line, newest first: the commits main has been at (`tips`, [`Runs::main_tips`]) that are ancestors of
/// `head` (`head` itself only with `include_head`), then the first-parent line (from `head`'s parent for a push, whose `before` is given
/// to [`push_chain`]; from `head` for a landing dispatch). A train lands by fast-forward and merges main's previous tip as a second parent
/// (3258361e7 into train j), so the first-parent line of main's tip never meets it: the push's reuse and the next dispatch both lost the
/// last complete commit that way. The one candidate line of the push's reuse, the planner's base and a landing dispatch's base.
pub fn main_line(root: &std::path::Path, head: &str, include_head: bool, before: Option<&str>, tips: &[String]) -> Vec<String> {
    // Every ancestor, not the newest MAX_COMMITS of them: a train merges many commits, so a tip main has been at can lie far below `head`
    // in the walk (train r's push: 222 commits down, past 200, and the push took an older base than its landing run had). One
    // `rev-list` of hashes, about 30 ms for 10,000 commits; the candidates stay bounded by the tips (at most MAX_PAGES pages of runs)
    // and the first-parent line below.
    let ancestors = |rev: &str| -> Vec<String> {
        crate::git::git_text(root, &["rev-list", rev])
            .map(|t| t.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())
            .unwrap_or_default()
    };
    let Some(head_sha) = crate::git::git_text(root, &["rev-parse", "--verify", "--quiet", &format!("{head}^{{commit}}")])
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
    else {
        return Vec::new();
    };
    let reach: BTreeSet<String> = ancestors(&head_sha).into_iter().collect();
    let below = if include_head {
        let mut line = vec![head_sha.clone()];
        line.extend(first_parent_before(root, &head_sha));
        line
    } else {
        push_chain(root, &head_sha, before)
    };
    let mut seen = BTreeSet::new();
    tips.iter()
        .filter(|t| reach.contains(*t) && (include_head || **t != head_sha))
        .cloned()
        .chain(below)
        .filter(|c| seen.insert(c.clone()))
        .collect()
}

/// Main's tip before this push: `before` of the push event (`GITHUB_EVENT_PATH`, read with serde) when the event is a push; `None`
/// otherwise or when it cannot be read ([`push_chain`] then falls back to the first-parent line, the safe side).
pub fn push_before(env: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    if env("GITHUB_EVENT_NAME").as_deref() != Some("push") {
        return None;
    }
    let text = std::fs::read_to_string(env("GITHUB_EVENT_PATH")?).ok()?;
    let event: serde_json::Value = serde_json::from_str(&text).ok()?;
    event.get("before")?.as_str().map(str::to_string)
}

/// Whether a run that tested the diff `from..head` tested at least what the diff `base..head` holds: `from` is an ancestor of `base`
/// and every path `base..head` changes is changed in `from..head` too (the planner plans from the changed paths). `false` whenever git
/// cannot say: the push then runs its own.
pub fn diff_covers(root: &std::path::Path, from: &str, base: &str, head: &str) -> bool {
    if crate::git::git_text(root, &["merge-base", "--is-ancestor", from, base]).is_none() {
        return false;
    }
    let paths = |a: &str| -> Option<BTreeSet<String>> {
        crate::git::git_text(root, &["diff", "--name-only", "-z", "--no-renames", a, head])
            .map(|t| t.split('\0').filter(|p| !p.is_empty()).map(str::to_string).collect())
    };
    match (paths(from), paths(base)) {
        (Some(wide), Some(push)) => push.is_subset(&wide),
        _ => false,
    }
}

/// What the commits `base..head` touched: the plan of that range. `None` when it cannot be planned (a commit that is not in this
/// clone), which makes a FLAKY test not measured, never untouched.
pub fn plan_touched_range(root: &std::path::Path, base: &str, head: &str) -> Option<Touched> {
    use crate::plan::{Request, planned_with_graph};
    let history = paddock_repo_graph::GitHistory::new(root, std::time::Duration::from_secs(120));
    let req = Request {
        files: Vec::new(),
        all: false,
        explain: false,
        root: None,
        base: Some(base.to_string()),
        head: head.to_string(),
    };
    planned_with_graph(root, &history, &req)
        .ok()
        .map(|(graph, plan)| Touched::from_plan(&plan).with_graph(&graph))
}

/// THE candidate bases of a commit's readers (ER-21, ER-44): main's own line below `sha` (the tips main has been at that are ancestors,
/// newest push run first, then the first-parent line; every ancestor is searched, never the newest N). The push's reuse, the planner,
/// a landing dispatch, the measure of what a commit touched and the verdict's "last fully tested commit" hint all read the base from
/// this one line, so they name the same commit (run 9150: 62049e300 here and 3258361e7 for the landing, and the hint said 62049e300).
/// A push's reuse and planner add the push's `before` through [`main_line`]; this form has none.
pub fn candidate_line(root: &std::path::Path, sha: &str, runs: &Runs) -> Vec<String> {
    main_line(root, sha, false, None, &runs.main_tips())
}

/// [`candidate_line`] with the runs read here, once; empty when they cannot be read (no base is found: the safe side).
pub fn candidate_line_of(client: &mut Client, workflow: &str, root: &std::path::Path, sha: &str) -> Vec<String> {
    Runs::read(client, workflow)
        .map(|runs| candidate_line(root, sha, &runs))
        .unwrap_or_default()
}

/// The touched reader of `ci verdict` without `--landing` and of the planner's base search: [`touched_since_base`] over the
/// first-parent history of `root`, planned by [`plan_touched_range`]; with no good base, everything counts as reached, and a range
/// that cannot be planned is `None` (not measured). `runs` is the list the caller already read (the planner's base search); without
/// it the list is read here, once.
pub fn touched_in(
    client: &mut Client,
    workflow: &str,
    root: &std::path::Path,
    sha: &str,
    scope_decisive: bool,
    runs: Option<&Runs>,
) -> Option<Touched> {
    let own;
    let runs = match runs {
        Some(r) => r,
        None => {
            own = Runs::read(client, workflow).ok()?;
            &own
        }
    };
    let first_parent = candidate_line(root, sha, runs);
    touched_since_base(client, runs, &first_parent, sha, scope_decisive, &mut |b, h| {
        plan_touched_range(root, b, h)
    })
}

/// The [`LandingRepo`] of a checkout, over the runs already read.
struct Checkout<'a> {
    root: &'a std::path::Path,
    runs: &'a Runs,
}

impl LandingRepo for Checkout<'_> {
    fn line(&self, sha: &str) -> Vec<String> {
        candidate_line(self.root, sha, self.runs)
    }
    fn is_ancestor(&self, base: &str, sha: &str) -> bool {
        crate::git::git_text(self.root, &["merge-base", "--is-ancestor", base, sha]).is_some()
    }
    fn plan(&self, base: &str, head: &str) -> Option<Touched> {
        plan_touched_range(self.root, base, head)
    }
}

/// The touched reader of every landing verdict (`ci verdict --landing`, `./dev land`, `ci landing-held`, `ci fix-items`, the queue, a
/// push's reuse): [`touched_by_landing`] over the checkout at `root`. Every other reader keeps [`touched_in`].
pub fn landing_touched_in(client: &mut Client, workflow: &str, root: &std::path::Path, sha: &str, scope_decisive: bool) -> Option<Touched> {
    let runs = Runs::read(client, workflow).ok()?;
    touched_by_landing(client, &runs, &Checkout { root, runs: &runs }, sha, scope_decisive)
}

#[cfg(test)]
mod tests;
