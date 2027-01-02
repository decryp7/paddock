// ci-runs-reader: the verdict reader itself
//! `ci verdict`: is there a full green run of workflow W on commit S? The one reader of the Actions runs for a pass/fail answer
//! about a commit (the tag workflow asks it; `conformance/test/ci-verdict-reader.test.mjs` keeps it the only one).
//!
//! Rules (the user, 2026-11-12; ER-33):
//! - A run counts only if its plan job declared a scope that covers a push to main's (ADR 0113): the line
//!   `plan scope: {json}` ([`SCOPE_LINE`], read by [`run_scope::read`]) holds what the run did (`ran`: jobs, engines, apps, whole
//!   tests) and what a push to main does for the same tree (`need`), both written by the planner, and [`Declared::complete`] compares
//!   them: `ran` covers `need`, the run is not a rerun of failures, and `need` is not empty. No workflow decides "complete" with
//!   a line of its own, so a smaller scope (a skipped or reused run that ran nothing, a `since_run` dispatch, a base dispatch, a
//!   an app-only dispatch) is never written as complete (the schedule-skipped and rerun-only runs counted green on 2026-11-12;
//!   the WebKit hole of the D4 reuse, before a push to main's scope dropped WebKit on 2026-11-24). A line of another workflow, two lines, an unreadable one
//!   or another version is not measured, never a pass. "Ran means ran" (as GitHub's required checks: a skipped one blocks): every job
//!   the run declared has a job of its name in the run, and none was skipped or cancelled ([`run_scope::check_ran`]: a skipped or
//!   cancelled one makes it partial, a missing one not measured; a failed one is the run's own red).
//! - The declared scope decides for every producer (decision 932 of 2026-12-23: the report-only phase and its register of first green scope
//!   runs are gone). The line of before (`plan mode: full=`) is written by nobody any more; in an old run it proves nothing.
//! - Gitea's in-place "rerun failed jobs" keeps the run id: a deciding run with `run_attempt > 1` reads its earlier attempts,
//!   and any failed job there is red (an unreadable attempt is not measured). One exception (user decision 137, 2026-11-28): a job of an
//!   earlier attempt that is a proven lost report does not count. The proof is read from that attempt, never assumed: the job's own step
//!   records list steps and every one ended `success`, and its own log shows no failure line and ends with the job's container
//!   clean-up, yet the job was marked failed (the runner's final report was lost; run 9388's `ui` job). One `::notice::` line names each
//!   such job. A failing, cancelled, skipped or missing step, a failure line, an unfinished or empty log is red; a log that cannot be
//!   read is not measured ([`read_earlier`], [`lost_report_proof`]). FLAKY grading is unchanged.
//! - The job's own result record (user decision 172, 2026-11-29, [`super::job_record`]): a failed job whose log is missing or shows every
//!   step passed (run 9502's `quick checks`: no log; run 9501's `ui`: a clean log) is read through the artifact its last step uploaded.
//!   A record whose job status and every recorded step are success is a proven lost report (decision 137's rule, extended), for an
//!   earlier attempt, for the deciding run and for a trial alike; a record with a failing step is red; a missing, expired or unreadable
//!   record stays not measured; a log that shows a failure is never overridden by a record.
//! - One definition of green (ADR 0117 WP-4, [`super::green`]): a full run whose only failures are FLAKY tests of targets the change
//!   did not touch is [`Verdict::GreenWithFixItems`] (a landing and a push reuse accept it; a tag needs [`Verdict::Green`], exit 5),
//!   a FLAKY test in a touched target, a test that failed both tries or a failed step that is no test is red, an unreadable test
//!   report is not measured. The hint "last commit with a complete green run of its own diff" is [`green::find_base`] over main's first-parent commits, whatever their
//!   push runs concluded: the last commit with a complete green run. Complete means the run ran everything its own plan needed
//!   ([`crate::run_scope::Declared::complete`]), so after decision 884 that commit may have been planned from a smoke landing and be the
//!   whole tree only through its bases; the hint's advice stays true because a tag and a dispatch with no base plan the whole tree. The
//!   planner's base for a push to main is the wider [`green::find_landing_base_in`], which also accepts a green landing run.
//! - The newest full run decides (a green old run does not cover a newer red one).
//! - Unknown or unreadable is not measured, never a pass: the run list or a newer run's log cannot be read, no run is listed,
//!   or the deciding run has not finished.
//!
//! - `--landing` ([`report_for`]): green with fix items (FLAKY tests in untouched code, [`Verdict::GreenWithFixItems`]) is landable,
//!   exit 0, and lists them; the untouched code is measured from the commit of main the landing goes on, when that commit had its own
//!   green landing run ([`green::touched_by_landing`]; the line names the commit used and why); `--tag` and the default stay strict (ER-15). The grades are printed as `::notice::` lines and to the job
//!   summary ([`green::notice`]).
//!
//! Exit codes: 0 full green (with `--landing` also green with fix items), 5 red, green with fix items (for a tag or without
//! `--landing`), or only partial runs exist, 6 not measured.

use super::client::{Client, RunInfo, TimedJob};
use super::green::{self, GradedResult, Touched};
use super::job_record::{self, LogShows, Lost, steps_proof};
use crate::job_outcome::JobOutcome;
use crate::plan_since::workflow_file;
use crate::run_scope::{self, SCOPE_LINE};
use paddock_cli::outcome::{
    CheckId, Evidence, Finding, LiveRepo, Outcome, Reason, RunId, Sha, Subject, ToolVersion, TreeId, UnixSeconds, measure,
};
use paddock_cli::{Exit, Report};

/// What the check found.
#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    /// The newest full run finished and succeeded.
    Green {
        /// Its id.
        run: u64,
    },
    /// The newest complete run failed only in FLAKY tests of targets the change did not touch (ADR 0117 WP-4, ER-12): a commit that
    /// may be a base and may land, each item recorded as a fix item. A tag needs [`Verdict::Green`] and takes the one allowed retry.
    GreenWithFixItems {
        /// Its id.
        run: u64,
        /// The FLAKY tests, with the job and where to read them (recorded by the landing).
        items: Vec<green::FixItem>,
    },
    /// The newest full run finished and did not succeed, or only partial runs exist.
    Red {
        /// The deciding run, when a full run exists.
        run: Option<u64>,
        /// What to fix.
        reason: String,
    },
    /// Nothing was measured (no run, an unreadable list or log, a full run still going).
    NotMeasured(String),
}

impl Verdict {
    /// The run that decided a green verdict (a complete run, with or without fix items); `None` for red and not measured.
    pub fn counting_run(&self) -> Option<u64> {
        match self {
            Verdict::Green { run } | Verdict::GreenWithFixItems { run, .. } => Some(*run),
            Verdict::Red { .. } | Verdict::NotMeasured(_) => None,
        }
    }
}

/// Whether one run was full, as far as it could be read.
#[derive(Debug, Clone, PartialEq)]
pub enum Mode {
    /// A full run.
    Full,
    /// Not a full run (the plan job says so, or has no marker).
    Partial(String),
    /// A full run that did not finish what it declared: a declared job was skipped or cancelled (usually after a failure). It is the
    /// newest attempt at a full run, not a smaller run, so it blocks an older green run from deciding the commit.
    Incomplete(String),
    /// Could not be told (an unreadable job list or log): it might be a newer full run.
    Unknown(String),
}

fn short(sha: &str) -> &str {
    sha.get(..10).unwrap_or(sha)
}

/// What the earlier attempts of a run (a rerun of failed jobs keeps the run id) hold.
#[derive(Debug, Clone, PartialEq)]
pub enum Earlier {
    /// No failed job in any earlier attempt (or no earlier attempt).
    Clean,
    /// An earlier attempt had a failed job.
    Failed(String),
    /// An earlier attempt could not be read.
    Unknown(String),
}

/// Whether a job of an earlier attempt makes the run's green a retry: it failed, was cancelled, never finished or ended in an
/// unknown word. A skipped job does not: it never ran in that attempt (a job after a failed one is skipped, and the failed one
/// already counts).
fn earlier_failed(o: &JobOutcome) -> bool {
    match o {
        JobOutcome::Failed | JobOutcome::Cancelled | JobOutcome::Unfinished | JobOutcome::Unknown(_) => true,
        JobOutcome::Passed | JobOutcome::Skipped => false,
    }
}

/// Whether the first attempt's failed `job` is a proven lost report (user decision 137, 2026-11-28): the runner's own record lists
/// steps and every one of them ended `success`, and `log` (the attempt's own log) shows the job ran to its end with no failure marker,
/// yet the job was marked failed, so the runner's final report was lost. `Err` says what is missing: anything short of proof blocks.
///
/// The raw Gitea log has no per-step result line for a main step (only `Success - Post ...` for the post steps), so the per-step
/// result is the job's own step records and the log is read for what contradicts them: a `Failure - ` line, an `##[error]` or
/// a `Job failed` line, a log without the job's final container clean-up (it ended in the middle), or an empty log.
fn lost_report_proof(job: &TimedJob, log: &str) -> Result<(), String> {
    steps_proof(job)?;
    // The one reading of a job's log for this (`job_record::log_shows`, ER-22): not `##[error]` or `::error::`, which a passing job's
    // tests print (run 9388's svg-drift test).
    match job_record::log_shows(Some(log)) {
        LogShows::Passed => Ok(()),
        LogShows::Failure(l) => Err(format!("its log has a failure line ({l})")),
        LogShows::Unfinished(why) => Err(why),
        LogShows::Missing => Err("its log is empty".into()),
    }
}

/// Whether the job `name` passed in the deciding attempt of `run`, the run's own job list (read once into `latest`).
fn passed_later(client: &mut Client, run: &RunInfo, name: &str, latest: &mut Option<Vec<TimedJob>>) -> Result<bool, String> {
    if latest.is_none() {
        // The run's own job list is its last attempt's.
        let jobs = client
            .all_jobs(run.id)?
            .ok_or_else(|| format!("the server has no job list for run {}", run.id))?;
        *latest = Some(jobs);
    }
    Ok(latest
        .as_ref()
        .is_some_and(|jobs| jobs.iter().any(|j| j.name == name && j.outcome == JobOutcome::Passed)))
}

/// The notice for a job of an earlier attempt that a passed rerun settled (`what`: its shape in [`super::infra::rerun_accepts`]).
fn rerun_note(run: &RunInfo, j: &TimedJob, attempt: u64, what: &str) -> String {
    format!(
        "run {}: job {:?}, attempt {attempt}: {what}; its rerun in attempt {} passed",
        run.id, j.name, run.run_attempt
    )
}

/// The failed jobs of the earlier attempts of a run (1 up to `run_attempt - 1`). A job that failed in an attempt but is a proven lost
/// report ([`lost_report_proof`], read from that attempt's own log) is not a failure: one `::notice::` line names it. A failed job
/// whose log cannot be read makes the answer unknown, never clean (ER-33).
pub(super) fn read_earlier(client: &mut Client, run: &RunInfo) -> Earlier {
    let mut accepted = Vec::new();
    // The deciding attempt's jobs, read once and only when a state mismatch asks for them.
    let mut latest: Option<Vec<TimedJob>> = None;
    for n in 1..run.run_attempt {
        match client.attempt_jobs(run.id, Some(n)) {
            Ok(Some(jobs)) => {
                for j in jobs.iter().filter(|j| earlier_failed(&j.outcome)) {
                    let was = |why: &str| Earlier::Failed(format!("attempt {n}: job {:?} was {}{why}", j.name, j.outcome));
                    if j.outcome != JobOutcome::Failed {
                        return was("");
                    }
                    let (steps, log) = (steps_proof(j), client.log(j.id));
                    // The server's own step records and the attempt's own log both say every step passed: decision 137's proof.
                    if let (Ok(()), Ok(Some(log))) = (&steps, &log) {
                        match lost_report_proof(j, log) {
                            Ok(()) => accepted.push(format!(
                                "run {}: job {:?}, attempt {n}: every step passed in its log; report lost",
                                run.id, j.name
                            )),
                            Err(why) => return was(&format!(" ({why})")),
                        }
                        continue;
                    }
                    let log = match &log {
                        Ok(l) => l.as_deref(),
                        Err(e) => match &steps {
                            Ok(()) => {
                                return Earlier::Unknown(format!(
                                    "attempt {n}: job {:?} was failure and its log cannot be read: {e}",
                                    j.name
                                ));
                            }
                            Err(why) => return was(&format!(" ({why})")),
                        },
                    };
                    // The log is missing, or shows every step passed against the server's records (run 9502's `quick checks`): the job's own
                    // result record decides (user decision 172). A log that shows a failure is red whatever a record says.
                    match job_record::lost_report(client, run, n, j, log) {
                        Some(Lost::Proven(note)) => accepted.push(note),
                        Some(Lost::Failing(why)) => return was(&format!(" ({why})")),
                        // Gitea's state disagreed with the job's log and no record proves it (user decision 388): the rerun of that job
                        // decides. It passed in the deciding attempt: accepted, named once.
                        Some(Lost::NotMeasured(why)) => match passed_later(client, run, &j.name, &mut latest) {
                            Ok(true) => match super::infra::rerun_accepts(j, log) {
                                Some(what) => accepted.push(rerun_note(run, j, n, what)),
                                None => return Earlier::Unknown(format!("attempt {n}: {why}")),
                            },
                            Ok(false) => return Earlier::Unknown(format!("attempt {n}: {why}")),
                            Err(e) => return Earlier::Unknown(format!("attempt {n}: {why}; the deciding attempt cannot be read: {e}")),
                        },
                        // A job the start check stopped has a failed step and no record that says otherwise: the one table says which
                        // shapes a passed rerun settles, and every shape of it but a state mismatch is read here (a failing record above stays red).
                        None => {
                            if let Some(what) = super::infra::rerun_accepts(j, log)
                                && what != super::infra::STATE_MISMATCH_WHAT
                            {
                                match passed_later(client, run, &j.name, &mut latest) {
                                    Ok(true) => {
                                        accepted.push(rerun_note(run, j, n, what));
                                        continue;
                                    }
                                    Ok(false) => {}
                                    Err(e) => {
                                        return Earlier::Unknown(format!(
                                            "attempt {n}: job {:?}: {what}; whether its rerun passed is not known, the deciding attempt cannot be read: {e}",
                                            j.name
                                        ));
                                    }
                                }
                            }
                            let why = steps.err().unwrap_or_else(|| "its log shows a failure".into());
                            return was(&format!(" ({why})"));
                        }
                    }
                }
            }
            Ok(None) => return Earlier::Unknown(format!("the server has no job list for attempt {n}")),
            Err(e) => return Earlier::Unknown(format!("attempt {n}: {e}")),
        }
    }
    accepted.iter().for_each(|l| super::green::notice(l));
    Earlier::Clean
}

/// The mode a plan job's log gives on the new basis (ADR 0113): the declared scope covers a push to main's, and the jobs it declared ran
/// ("ran means ran": a declared job that was skipped or cancelled makes it partial, one with no job of its name is not measured). A
/// run that has not finished is not checked for its jobs: the decision waits for it.
fn scope_mode(run: &RunInfo, jobs: &[super::client::TimedJob], log: &str) -> Mode {
    match run_scope::read(log) {
        Some(Ok(d)) if d.workflow != run.workflow() => {
            Mode::Partial(format!("its plan job declared the scope of {}, not of this workflow", d.workflow))
        }
        Some(Ok(d)) => match d.complete().inspect(|()| {
            d.reuse_notes()
                .iter()
                .for_each(|n| super::green::notice(&format!("run {}: {n}", run.id)));
        }) {
            Err(why) => Mode::Partial(format!("its declared scope is not complete: {why}")),
            // A verdict that rests on reused passes names each one (ADR 0116 §6, ER-49: the run it relied on).
            Ok(()) if !run.finished() => Mode::Full,
            Ok(()) => {
                let pairs: Vec<(String, JobOutcome)> = jobs.iter().map(|j| (j.name.clone(), j.outcome.clone())).collect();
                match run_scope::check_ran(&d, &pairs) {
                    Ok(()) => Mode::Full,
                    Err(run_scope::RanProblem::NotRun(why)) => Mode::Incomplete(format!("its declared scope was not run: {why}")),
                    Err(run_scope::RanProblem::Missing(why)) => {
                        Mode::Unknown(format!("its declared scope cannot be checked against its jobs: {why}"))
                    }
                }
            }
        },
        Some(Err(e)) => Mode::Unknown(e),
        None => Mode::Partial(format!("its plan job logged no \"{SCOPE_LINE}\" line")),
    }
}

/// What reading a run's plan job gave: the mode on the basis that decides, the mode the declared scope gives whatever the basis (the
/// report-only phase decides on the old line, but fix items need the declared scope to have run), and the jobs it read.
pub(super) struct ModeRead {
    /// The mode on the basis that decides.
    pub mode: Mode,
    /// The mode on the declared scope (`plan scope:` and the jobs that ran).
    pub scope_view: Mode,
    /// The run's jobs (empty when they could not be listed).
    pub jobs: Vec<super::client::TimedJob>,
    /// What a tag asks: the scope the run declared, or why its line can't be read. `None`: there was no line.
    declared: Option<Result<run_scope::Declared, String>>,
    /// `Some(base)` when the run is not complete but a landing may rest on it: it ran exactly its own diff's narrowed selection and
    /// every job it declared ran (`Declared::lands`, review round 2 P1-A); `base` is the commit its need was diffed from.
    pub landing: Option<Option<String>>,
    /// The commit the run's declared need was diffed from, whatever its scope (a landing's complete run has one as well); `None` for a run
    /// of the whole tree or one whose scope line cannot be read.
    pub base: Option<String>,
    /// The run's `expected` map (display name to job, leg and projects) from its scope line; empty when the line could not be read.
    pub expected: run_scope::ExpectedMap,
}

/// [`read_mode`] with the run's jobs it read for it (the failed ones are graded by [`super::green`]), and the tag rule: for a tag
/// (`tag`) a run counts only when it tested every package on every OS, so an OS-scoped one (hostTests, `os_full` false in its
/// declared scope) is partial whichever basis decided (ER-15, ADR 0113).
///
/// What a full run may leave out on a host is read from the run's own commit, in the checkout of the current folder.
pub(super) fn read_mode_jobs_for(client: &mut Client, run: &RunInfo, tag: bool) -> ModeRead {
    read_mode_with(client, run, tag, &|| {
        let root = std::env::current_dir().map_err(|e| format!("the current folder is not known: {e}"))?;
        crate::plan_cmd::parts_at(&root, &run.head_sha)
    })
}

/// [`read_mode_jobs_for`] with what the commit allows given (tests).
fn read_mode_with(
    client: &mut Client,
    run: &RunInfo,
    tag: bool,
    allowed: &dyn Fn() -> Result<Vec<crate::host_tests::PartOnHost>, String>,
) -> ModeRead {
    let mut read = read_mode_plain(client, run);
    let refusal = match &read.declared {
        _ if !tag || !matches!(read.mode, Mode::Full) => None,
        Some(Ok(d)) => d.complete_for_tag(allowed).err(),
        Some(Err(e)) => Some(format!("its plan job's scope line cannot be read ({e})")),
        None => None,
    };
    if let Some(why) = refusal {
        read.mode = Mode::Partial(format!("not a run a tag can rest on: {why}"));
    }
    read
}

/// [`read_mode_jobs_for`] without the tag rule; it keeps what the tag rule asks (`declared`).
fn read_mode_plain(client: &mut Client, run: &RunInfo) -> ModeRead {
    let same = |m: Mode, jobs| ModeRead {
        scope_view: m.clone(),
        mode: m,
        jobs,
        declared: None,
        landing: None,
        base: None,
        expected: run_scope::ExpectedMap::new(),
    };
    let jobs = match client.all_jobs(run.id) {
        Ok(Some(j)) => j,
        Ok(None) => return same(Mode::Unknown("the server has no job list for the run".into()), Vec::new()),
        Err(e) => return same(Mode::Unknown(format!("the jobs could not be listed: {e}")), Vec::new()),
    };
    let Some(plan) = jobs.iter().find(|j| j.name == "plan" || j.name.starts_with("plan ")) else {
        return same(Mode::Partial("no plan job".into()), jobs);
    };
    let log = match client.log(plan.id) {
        Ok(Some(log)) => log,
        Ok(None) => return same(Mode::Unknown("the plan job has no log".into()), jobs),
        Err(e) => return same(Mode::Unknown(format!("the plan job's log could not be read: {e}")), jobs),
    };
    // A plan job the start check stopped declared no scope: say what stopped it, not "no scope line" (the one name, infra.rs).
    if plan.outcome == JobOutcome::Failed && super::infra::start_check_failed(plan, Some(&log)) {
        return same(
            Mode::Unknown(format!("its plan job failed: {}", super::infra::START_CHECK_WHAT)),
            jobs,
        );
    }
    let scope = scope_mode(run, &jobs, &log);
    // A scope line that cannot be read refuses a tag on either basis (final review P2-2): a tag rests only on a run whose declared
    // scope was read and covers every OS (ER-15).
    let read = run_scope::read(&log);
    if let Some(Err(e)) = &read {
        eprintln!(
            "::warning::run {}: its plan job's scope line cannot be read ({e}): a tag cannot rest on it",
            run.id
        );
    }
    let declared = read.as_ref().and_then(|r| r.as_ref().ok());
    // The active apps (crate::active_apps): a run that left apps out says which, so its verdict never reads as theirs.
    if let Some(d) = declared
        && !d.inactive.is_empty()
    {
        eprintln!(
            "::notice::run {}: its declared scope leaves out the inactive apps {} ({}): complete for the rest, never for them",
            run.id,
            d.inactive.iter().cloned().collect::<Vec<_>>().join(", "),
            crate::active_apps::FILE
        );
    }
    let landing = declared.and_then(|d| landing_of(run, &jobs, d));
    let base = declared.filter(|d| d.workflow == run.workflow()).and_then(|d| d.base.clone());
    let expected = declared.map(|d| d.expected.clone()).unwrap_or_default();
    ModeRead {
        declared: read,
        landing,
        base,
        expected,
        ..same(scope, jobs)
    }
}

/// The run's `expected` map (its plan job's scope line, ADR 0123 §3), read once per run from the plan job's log. Empty when the run has
/// no plan job or its line cannot be read: a reader then cannot place a job by name and reports it as not measured.
pub(super) fn run_expected(client: &mut Client, jobs: &[super::client::TimedJob]) -> run_scope::ExpectedMap {
    let not_known = "which jobs the run expected is not known";
    jobs.iter()
        .find(|j| crate::plan_since::is_plan_name(&j.name))
        .and_then(|plan| crate::log_text::or_warn(client.log(plan.id), not_known).flatten())
        .and_then(|log| run_scope::read(&log))
        .and_then(|scope| crate::log_text::or_warn(scope, not_known))
        .map(|d| d.expected)
        .unwrap_or_default()
}

/// `Some(base)` when the run's declared scope is not complete but a landing may rest on it (`Declared::lands`) and every job it
/// declared ran (a run still going is not checked yet: the decision waits for it).
fn landing_of(run: &RunInfo, jobs: &[super::client::TimedJob], d: &run_scope::Declared) -> Option<Option<String>> {
    if d.workflow != run.workflow() || d.complete().is_ok() || d.lands().is_err() {
        return None;
    }
    if run.finished() {
        let pairs: Vec<(String, JobOutcome)> = jobs.iter().map(|j| (j.name.clone(), j.outcome.clone())).collect();
        let ran = run_scope::check_ran(d, &pairs);
        crate::log_text::or_warn(ran, &format!("no landing may rest on run {}", run.id))?;
    }
    Some(d.base.clone())
}

/// Reads the runs listed for `sha` (up to four pages of 50) and decides.
pub fn verdict(client: &mut Client, workflow: &str, sha: &str) -> Verdict {
    verdict_excluding(client, workflow, sha, None)
}

/// What a member's own trial run (`ci dispatch --trial`, `trial/<branch>`) says. A trial is the member's narrowed run on the merge with its target, not
/// a full run: green here is "this member passed its own affected jobs", never a landing proof (that is [`verdict`]). Only a finished
/// run is green or red; one that is still going is [`Trial::Running`], which is not a pass (ER-33).
#[derive(Debug, Clone, PartialEq)]
pub enum Trial {
    /// The newest trial run of this member's head finished and succeeded.
    Green {
        /// Its id.
        run: u64,
    },
    /// It finished and did not succeed (a failed job, or an earlier attempt that failed).
    Red {
        /// Its id.
        run: u64,
        /// What to fix.
        reason: String,
    },
    /// It has not finished.
    Running {
        /// Its id.
        run: u64,
    },
    /// No trial run of this member's head is listed (never dispatched, or the trial is of an older head).
    NoRun,
    /// Nothing was measured: the list or the commit cannot be read, or the run ended cancelled.
    NotMeasured(String),
    /// Apps whose CI is their own workflow (Debrief's `debrief.yml`), so no `ci.yml` trial has a leg of them, and that workflow's trial
    /// of this head is still running (`run`) or was never made (`None`): not a pass (decision 405). Its wire state is `running` or
    /// `no-run`; its words name the workflow and the run that covers the apps, never "no trial run" once one is dispatched.
    OwnLeg {
        /// The apps, comma separated.
        apps: String,
        /// Their workflow file.
        workflow: String,
        /// Its trial run of this head, when one is listed.
        run: Option<u64>,
    },
}

/// The newest `workflow` run on `trial/<branch>` whose trial merge has `member_sha` as its second parent (the trial merge is
/// `-p <target> -p <branch>`, [`super::trial::prepare`]): a trial of an older head of the branch is not this member's.
pub fn trial(client: &mut Client, workflow: &str, branch: &str, member_sha: &str) -> Trial {
    trial_needing(client, workflow, branch, member_sha, &[])
}

/// [`trial`] for a branch whose trial switched apps on, each because its turn comes (roadmap 2060): a green trial counts only when its declared scope
/// holds a leg of each of `needs` ([`apps_in_scope`]), i.e. the trial ran with those apps switched on, never a plain trial of the same head.
pub fn trial_needing(client: &mut Client, workflow: &str, branch: &str, member_sha: &str, needs: &[String]) -> Trial {
    trial_run(client, workflow, branch, member_sha, needs, None)
}

/// [`trial_needing`] for one run (`only_run`) or the newest of this head, the change it carries read from the plan of its trial commit
/// against that commit's first parent in the current clone: a commit this clone does not hold is not measured, never untouched.
pub fn trial_run(client: &mut Client, workflow: &str, branch: &str, member_sha: &str, needs: &[String], only_run: Option<u64>) -> Trial {
    let root = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    trial_with_own_workflows(
        client,
        workflow,
        branch,
        member_sha,
        needs,
        only_run,
        &|app| own_workflow(&root, app),
        &mut |client, run| {
            let parents = client.commit_parents(&run.head_sha);
            let not_known = format!("the parents of {} are not known", crate::git::short(&run.head_sha));
            let parents = crate::log_text::or_warn(parents, &not_known).flatten()?;
            green::plan_touched_range(&root, parents.first()?, &run.head_sha)
        },
    )
}

/// The workflow that carries an app's whole CI when it is not a leg of ci.yml: `workflow` of `apps/<app>/paddock.ci.json` read from `root`
/// (Debrief's `debrief.yml`; ADR 0014's last amendment). `None` for an app that is a leg of ci.yml, or whose contract cannot be read.
pub fn own_workflow(root: &std::path::Path, app: &str) -> Option<String> {
    let not_known = format!("whether {app} has a workflow of its own is not known, so its leg is looked for in the shared one");
    let contract = crate::log_text::or_warn(crate::ci_run::contract::load(root, app), &not_known)?;
    contract["workflow"]
        .as_str()
        .filter(|w| !w.is_empty() && w.ends_with(".yml") && !w.contains('/'))
        .map(str::to_string)
}

/// [`trial_touching`] for a member that needs apps: an app whose CI is its own workflow ([`own_workflow`]) has its leg there, so the
/// trial of the same member in that workflow stands for it; the rest are legs of `workflow`. The answer is the worst of
/// the parts (red, not measured, running, no run, green), and green names the run of `workflow`.
#[allow(clippy::too_many_arguments)]
pub fn trial_with_own_workflows(
    client: &mut Client,
    workflow: &str,
    branch: &str,
    member_sha: &str,
    needs: &[String],
    only_run: Option<u64>,
    own: &dyn Fn(&str) -> Option<String>,
    touched: &mut dyn FnMut(&mut Client, &RunInfo) -> Option<Touched>,
) -> Trial {
    let (own_apps, ci_needs): (Vec<&String>, Vec<&String>) = needs.iter().partition(|a| own(a).is_some_and(|w| w != workflow));
    let ci_needs: Vec<String> = ci_needs.into_iter().cloned().collect();
    // Every needed app has its own workflow: `workflow` holds no leg of them, so its trial of this head is not asked for (decision 405).
    let mut parts = Vec::new();
    if !ci_needs.is_empty() || own_apps.is_empty() {
        parts.push(trial_touching(client, workflow, branch, member_sha, &ci_needs, only_run, touched));
    }
    let mut done = std::collections::BTreeSet::new();
    for app in &own_apps {
        let Some(wf) = own(app) else { continue };
        if done.insert(wf.clone()) {
            // Each own workflow's trial of this member stands for the apps whose CI it is: its own plan job declares what it ran.
            let covered: Vec<&str> = own_apps
                .iter()
                .filter(|a| own(a).as_deref() == Some(wf.as_str()))
                .map(|a| a.as_str())
                .collect();
            let part = trial_touching(client, &wf, branch, member_sha, &[], None, touched);
            parts.push(match part {
                Trial::Running { run } => Trial::OwnLeg {
                    apps: covered.join(", "),
                    workflow: wf,
                    run: Some(run),
                },
                Trial::NoRun => Trial::OwnLeg {
                    apps: covered.join(", "),
                    workflow: wf,
                    run: None,
                },
                other => other,
            });
        }
    }
    worst_of(parts)
}

/// The least good of several trial answers (red, not measured, running, no run, green); the first part, `ci.yml`'s, names a green run.
fn worst_of(parts: Vec<Trial>) -> Trial {
    let rank = |t: &Trial| match t {
        Trial::Red { .. } => 0,
        Trial::NotMeasured(_) => 1,
        Trial::Running { .. } | Trial::OwnLeg { run: Some(_), .. } => 2,
        Trial::NoRun | Trial::OwnLeg { run: None, .. } => 3,
        Trial::Green { .. } => 4,
    };
    let first_green = parts.iter().find(|t| matches!(t, Trial::Green { .. })).cloned();
    match parts.into_iter().min_by_key(rank) {
        Some(Trial::Green { .. }) | None => first_green.unwrap_or(Trial::NoRun),
        Some(worst) => worst,
    }
}

/// [`trial_needing`] reading one run (`only_run`, `ci trial-verdict --run`) or the newest of this head, with the change the trial
/// carries given by `touched` (the plan of the trial commit against its first parent): a FLAKY test blocks only where the plan reaches
/// it, the way the landing verdict grades (ER-12, [`green::read_failures`]); a test that fails every attempt always blocks.
pub fn trial_touching(
    client: &mut Client,
    workflow: &str,
    branch: &str,
    member_sha: &str,
    needs: &[String],
    only_run: Option<u64>,
    touched: &mut dyn FnMut(&mut Client, &RunInfo) -> Option<Touched>,
) -> Trial {
    let want_branch = format!("trial/{branch}");
    for page in 1..=2u32 {
        let runs = match client.runs_page_where(page, "event=workflow_dispatch") {
            Ok(p) => p.runs,
            Err(e) => return Trial::NotMeasured(format!("the run list cannot be read: {e}")),
        };
        if runs.is_empty() {
            break;
        }
        for run in runs
            .iter()
            .filter(|r| r.workflow() == workflow && r.head_branch == want_branch && only_run.is_none_or(|id| r.id == id))
        {
            match client.commit_parents(&run.head_sha) {
                Err(e) => return Trial::NotMeasured(format!("the trial commit {} cannot be read: {e}", short(&run.head_sha))),
                Ok(Some(parents)) if parents.get(1).is_some_and(|p| p == member_sha) => return state_of(client, run, needs, touched),
                // Another head of the branch, or a commit the server no longer has: look at the older runs.
                Ok(_) => {}
            }
        }
    }
    Trial::NoRun
}

/// The scope plan job `plan` of run `run_id` recorded; `Err` says what could not be read. `sole`: it is the run's only plan job, so the run's
/// one `plan-record` artifact is its own.
pub(super) fn scope_of_plan(client: &mut Client, run_id: u64, plan: u64, sole: bool) -> Result<run_scope::Declared, String> {
    // The scope line is in the plan job's log and, from the same plan, in its `plan-record` artifact: a log the server lost or cut short
    // (run 10253 kept 7.8 KB) is read from the artifact before the scope is given up (ER-33: not measured only when both fail).
    let from_log = match client.log(plan) {
        Ok(Some(log)) => run_scope::read(&log).ok_or_else(|| format!("its plan job logged no \"{SCOPE_LINE}\" line")),
        Ok(None) => Err("the plan job has no log".to_string()),
        Err(e) => Err(format!("the plan job's log could not be read: {e}")),
    };
    match from_log {
        Ok(read) => read,
        Err(why) if !sole => Err(why),
        Err(why) => match crate::ci_runs::artifact::scope_of_run(client, run_id) {
            Ok(Some(line)) => run_scope::read(&line).ok_or_else(|| format!("{why}; and its plan record's scope is no scope line"))?,
            Ok(None) => Err(format!("{why}; and its plan record keeps no scope")),
            Err(e) => Err(format!("{why}; and its plan record could not be read: {e}")),
        },
    }
}

/// The declared scope of run `run_id` of `workflow` and its jobs, read from its plan job's log; `Err` says what could not be read.
fn declared_of_run(
    client: &mut Client,
    run_id: u64,
    workflow: &str,
) -> Result<(run_scope::Declared, Vec<crate::ci_runs::client::TimedJob>), String> {
    let jobs = match client.all_jobs(run_id) {
        Ok(Some(j)) => j,
        Ok(None) => return Err("the server has no job list for the run".into()),
        Err(e) => return Err(format!("the jobs could not be listed: {e}")),
    };
    let Some(plan) = jobs.iter().find(|j| crate::plan_since::is_plan_name(&j.name)) else {
        return Err("no plan job".into());
    };
    let d = match scope_of_plan(client, run_id, plan.id, true) {
        Ok(d) if d.workflow == workflow => d,
        Ok(d) => return Err(format!("its plan job declared the scope of {}", d.workflow)),
        Err(e) => return Err(e),
    };
    Ok((d, jobs))
}

/// The apps whose `app <app> (...)` legs the declared scope of run `run_id` expects: the apps a run that ended green tested (the
/// landing verdict has already checked that every expected job ran). `Err` when the scope cannot be read (ER-33: nothing is assumed).
pub fn apps_tested_by(client: &mut Client, workflow: &str, run_id: u64) -> Result<std::collections::BTreeSet<String>, String> {
    let (d, _) =
        declared_of_run(client, run_id, workflow).map_err(|why| format!("run {run_id}: its declared scope cannot be read ({why})"))?;
    Ok(apps_of(&d))
}

/// The apps with a leg (`app <app> (<os>)`) in a declared scope.
pub fn apps_of(d: &run_scope::Declared) -> std::collections::BTreeSet<String> {
    d.expected
        .keys()
        .filter_map(|name| {
            name.strip_prefix("app ")
                .and_then(|rest| rest.split_once(" ("))
                .map(|(app, _)| app.to_string())
        })
        .collect()
}

/// A trial run that ended green counts when its OWN declared scope ran: the trial is narrowed by design (only the member's affected
/// jobs), so every job its scope line expects must have run and passed (a skipped or missing one is red), never a full scope: that
/// belongs to the landing verdict ([`verdict`]). A plan job with no readable scope line, or the scope of another workflow, is not
/// measured (ER-33).
fn declared_scope_of_trial(client: &mut Client, run: &RunInfo, needs: &[String]) -> Trial {
    let not_measured = |why: String| Trial::NotMeasured(format!("run {}: its declared scope cannot be read ({why})", run.id));
    let (d, jobs) = match declared_of_run(client, run.id, run.workflow()) {
        Ok(x) => x,
        Err(why) => return not_measured(why),
    };
    if d.expected.is_empty() {
        return not_measured("its scope line expects no job, so nothing was measured".into());
    }
    // The landing verdict's own reading of a job the server calls green.
    match green::all_finished(client, run, &jobs) {
        Ok(()) => {}
        Err(GradedResult::Red(reason)) => return Trial::Red { run: run.id, reason },
        Err(GradedResult::NotMeasured(why)) => return Trial::NotMeasured(format!("run {}: {why}", run.id)),
        Err(other) => return Trial::NotMeasured(format!("run {}: its jobs cannot be graded: {other:?}", run.id)),
    }
    let pairs: Vec<(String, JobOutcome)> = jobs.iter().map(|j| (j.name.clone(), j.outcome.clone())).collect();
    match run_scope::check_ran(&d, &pairs) {
        Ok(()) => match apps_in_scope(&d, needs) {
            Ok(()) => Trial::Green { run: run.id },
            Err(why) => Trial::NotMeasured(format!("run {}: {why}", run.id)),
        },
        Err(run_scope::RanProblem::NotRun(why)) => Trial::Red {
            run: run.id,
            reason: format!("the run is green but its declared scope was not run ({why})"),
        },
        Err(run_scope::RanProblem::Missing(why)) => Trial::NotMeasured(format!(
            "run {}: its declared scope cannot be checked against its jobs ({why})",
            run.id
        )),
    }
}

/// `Err` when the trial's declared scope has no leg of one of `needs` (an `app <app> (...)` job it expected): the apps were not switched
/// on in that trial, so it proves nothing about them (ER-33).
pub fn apps_in_scope(d: &run_scope::Declared, needs: &[String]) -> Result<(), String> {
    let missing: Vec<&str> = needs
        .iter()
        .filter(|app| {
            let leg = format!("app {app} (");
            !d.expected.keys().any(|name| name.starts_with(&leg))
        })
        .map(String::as_str)
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "its declared scope has no leg of {} (they were not switched on in this trial; start one with them on: `./dev ci dispatch ci.yml --trial <branch> --onto origin/main --activate {} --max 2h`)",
            missing.join(", "),
            missing.join(",")
        ))
    }
}

/// A finished trial run that counts as success: no earlier attempt failed for real, and its own declared scope ran.
fn green_trial(client: &mut Client, run: &RunInfo, needs: &[String]) -> Trial {
    match read_earlier(client, run) {
        Earlier::Clean => declared_scope_of_trial(client, run, needs),
        Earlier::Failed(why) => Trial::Red {
            run: run.id,
            reason: format!("the run is green only after a retry ({why})"),
        },
        Earlier::Unknown(why) => Trial::NotMeasured(format!("run {}: {why}", run.id)),
    }
}

/// A failed trial run graded like the landing verdict ([`green::read_failures`]): `Ok` when every failed job is a proven lost report
/// (user decision 172) or holds only FLAKY tests of code the trial's plan did not reach (each a fix item, shown as a notice); red when
/// a job's log or record shows a failure that counts; not measured when a record is missing or the plan cannot be read (ER-33).
fn graded_failures(
    client: &mut Client,
    run: &RunInfo,
    touched: &mut dyn FnMut(&mut Client, &RunInfo) -> Option<Touched>,
) -> Result<(), Trial> {
    let red = |why: String| Trial::Red { run: run.id, reason: why };
    let jobs = match client.all_jobs(run.id) {
        Ok(Some(jobs)) => jobs,
        Ok(None) => return Err(red("a job of the run failed".into())),
        Err(e) => {
            return Err(Trial::NotMeasured(format!(
                "run {}: a job failed; which one is not known: {e}",
                run.id
            )));
        }
    };
    let expected = run_expected(client, &jobs);
    match green::read_failures(client, run, &jobs, &expected, &mut |c| touched(c, run)) {
        GradedResult::Green => Ok(()),
        GradedResult::GreenWithFixItems(items) => {
            items.iter().for_each(|i| {
                green::notice(&format!(
                    "run {}: a FLAKY test outside what the trial reaches, a fix item: {i:?}",
                    run.id
                ))
            });
            Ok(())
        }
        GradedResult::Red(why) => Err(red(format!("a job of the run failed ({why})"))),
        GradedResult::NotMeasured(why) => Err(Trial::NotMeasured(format!("run {}: {why}", run.id))),
    }
}

fn state_of(
    client: &mut Client,
    run: &RunInfo,
    needs: &[String],
    touched: &mut dyn FnMut(&mut Client, &RunInfo) -> Option<Touched>,
) -> Trial {
    if !run.finished() {
        return Trial::Running { run: run.id };
    }
    match run.conclusion.as_str() {
        "success" => green_trial(client, run, needs),
        // A run the server marks failed is still green when every failed job is a proven lost report by its own result record (user
        // decision 172); a failure its log shows, or a record that shows one, is red; no proof is not measured.
        // A FLAKY test (failed once, passed its retry) blocks only where the plan reaches its test or source, and a failure on every
        // attempt always does: the grading of the landing verdict (ER-12, decision 96), through `green::read_failures`.
        "failure" => match graded_failures(client, run, touched) {
            Ok(()) => green_trial(client, run, needs),
            Err(t) => t,
        },
        // A cancelled run is never a pass. A red that one of its jobs had shown before stays a red (the next push of a trial cancels the old run).
        "cancelled" => match super::first_red::shown(client, run) {
            Ok(look) => match look.red {
                Some(red) => Trial::Red {
                    run: run.id,
                    reason: red.line(),
                },
                None => Trial::NotMeasured(format!(
                    "run {} was cancelled, and none of its jobs had shown a real red: it proves nothing",
                    run.id
                )),
            },
            Err(why) => Trial::NotMeasured(format!(
                "run {} was cancelled; whether it had shown a red is not known: {why}",
                run.id
            )),
        },
        other => Trial::NotMeasured(format!("run {} ended {:?}: such a run proves nothing", run.id, other)),
    }
}

/// [`verdict`] without one run of the list: the run that is asking (a push to main asking whether an earlier full green run
/// already tested its commit, `ci reuse`). That run is still going, so its plan log is not final and it is never evidence for
/// itself.
pub fn verdict_excluding(client: &mut Client, workflow: &str, sha: &str, exclude: Option<u64>) -> Verdict {
    verdict_with(client, workflow, sha, exclude)
}

/// [`verdict_excluding`] over the current folder's checkout.
pub fn verdict_with(client: &mut Client, workflow: &str, sha: &str, exclude: Option<u64>) -> Verdict {
    let root = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    verdict_in(client, workflow, sha, exclude, &root)
}

/// A verdict for an app (`ci verdict --app`): a green verdict stands only when its deciding run planned `app`; a run whose declared
/// scope lists the app as inactive (docs/ci-active-apps.toml) is red for it, with the next step. A run whose plan log cannot be read
/// is not measured. Any other verdict is returned as it is.
pub fn for_app(client: &mut Client, v: Verdict, app: &str) -> Verdict {
    let run = match &v {
        Verdict::Green { run } | Verdict::GreenWithFixItems { run, .. } => *run,
        _ => return v,
    };
    match plan_scope_of(client, run) {
        Err(why) => Verdict::NotMeasured(format!("run {run}: whether it planned {app} cannot be read ({why})")),
        Ok(None) => v,
        Ok(Some(d)) => match d.covers_app(app) {
            Ok(()) => v,
            Err(why) => Verdict::Red {
                run: Some(run),
                reason: format!(
                    "run {run} is green but not {app}'s: {why}. Next: make {app} active ({}) and land it, or give the exact commit the app's own full run (the nightly and the weekly run are not it)",
                    crate::active_apps::FILE
                ),
            },
        },
    }
}

/// The declared scope of a run's plan job: `Ok(None)` when it logged no scope line (an older run: every app was planned then).
fn plan_scope_of(client: &mut Client, run: u64) -> Result<Option<run_scope::Declared>, String> {
    let jobs = client
        .all_jobs(run)
        .map_err(|e| format!("the jobs could not be listed: {e}"))?
        .ok_or("the server has no job list for the run")?;
    let plan = jobs
        .iter()
        .find(|j| j.name == "plan" || j.name.starts_with("plan "))
        .ok_or("the run has no plan job")?;
    let log = client
        .log(plan.id)
        .map_err(|e| format!("the plan job's log could not be read: {e}"))?
        .ok_or("the plan job has no log")?;
    run_scope::read(&log).transpose()
}

/// [`verdict`] for a tag (`ci verdict --tag`): a run counts only when it tested every package on every OS, never an OS-scoped one.
pub fn verdict_tag(client: &mut Client, workflow: &str, sha: &str) -> Verdict {
    verdict_for(client, workflow, sha, None, true)
}

/// [`verdict_with`] with the tag rule given, over the current folder's checkout.
pub fn verdict_for(client: &mut Client, workflow: &str, sha: &str, exclude: Option<u64>, tag: bool) -> Verdict {
    let root = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    verdict_with_touched_for(
        client,
        workflow,
        sha,
        exclude,
        tag,
        &mut |c| green::candidate_line_of(c, workflow, &root, sha),
        &mut |c, s| green::touched_in(c, workflow, &root, s, None),
    )
}

/// The verdict of the repository at `root`: `git` and the planner read that checkout (the queue's clone), the basis is the one
/// recorded in its register.
pub fn verdict_at(client: &mut Client, workflow: &str, sha: &str, root: &std::path::Path) -> Verdict {
    verdict_in(client, workflow, sha, None, root)
}

/// The verdict a landing reads (the queue, review round 2 P1-A): a run that ran exactly its own diff's narrowed selection (smoke or
/// affected tests, `green::Scope::Landing`) counts for a landing too. It is never complete and never for a tag (those read [`verdict_at`] and
/// [`verdict_tag`]); it is the base of the next landing and of a push to main (decision 884 of 2026-12-22).
pub fn verdict_landing_at(client: &mut Client, workflow: &str, sha: &str, root: &std::path::Path) -> Verdict {
    landing_verdict_in(client, workflow, sha, None, root).0
}

/// [`verdict_landing_at`] without the asking run, with the commit a deciding landing run's need was diffed from (`None` when a complete
/// run decided): `ci reuse` skips a push only when that is the push's own base.
pub fn landing_verdict_in(
    client: &mut Client,
    workflow: &str,
    sha: &str,
    exclude: Option<u64>,
    root: &std::path::Path,
) -> (Verdict, Option<String>) {
    landing_verdict_with(client, workflow, sha, exclude, &mut |c, s| {
        green::landing_touched_in(c, workflow, root, s)
    })
}

/// [`landing_verdict_in`] with what a commit's change touched given.
pub fn landing_verdict_with(
    client: &mut Client,
    workflow: &str,
    sha: &str,
    exclude: Option<u64>,
    touched: &mut dyn FnMut(&mut Client, &str) -> Option<Touched>,
) -> (Verdict, Option<String>) {
    verdict_core_for(client, workflow, sha, exclude, None, false, true, touched)
}

/// [`verdict_landing_at`] judged on run `run` alone: the counting run a landing waited on decides, never a newer run of the same commit
/// (a push to main that ended early on reuse, which cannot decide). `ci fix-items --run` and `./dev land` read it (user decision 758).
pub fn verdict_landing_of_run(client: &mut Client, workflow: &str, sha: &str, run: u64, root: &std::path::Path) -> Verdict {
    verdict_core_for(client, workflow, sha, None, Some(run), false, true, &mut |c, s| {
        green::landing_touched_in(c, workflow, root, s)
    })
    .0
}

/// [`verdict_with`] over the checkout at `root`. The first-parent history is read only when a verdict needs its hint, and what a
/// change touched only when a FLAKY test needs it ([`green::touched_in`]).
pub fn verdict_in(client: &mut Client, workflow: &str, sha: &str, exclude: Option<u64>, root: &std::path::Path) -> Verdict {
    verdict_with_touched(
        client,
        workflow,
        sha,
        exclude,
        &mut |c| green::candidate_line_of(c, workflow, root, sha),
        &mut |c, s| green::touched_in(c, workflow, root, s, None),
    )
}

/// [`verdict_with`] with the way to read the first-parent commits before `sha` (newest first, asked only for the hint) and what a
/// commit's change touched given.
pub fn verdict_with_touched(
    client: &mut Client,
    workflow: &str,
    sha: &str,
    exclude: Option<u64>,
    first_parent: &mut dyn FnMut(&mut Client) -> Vec<String>,
    touched: &mut dyn FnMut(&mut Client, &str) -> Option<Touched>,
) -> Verdict {
    verdict_with_touched_for(client, workflow, sha, exclude, false, first_parent, touched)
}

/// [`verdict_with_touched`] with the tag rule given (`tag`: an OS-scoped run is partial, [`read_mode_jobs_for`]).
#[allow(clippy::too_many_arguments)]
pub fn verdict_with_touched_for(
    client: &mut Client,
    workflow: &str,
    sha: &str,
    exclude: Option<u64>,
    tag: bool,
    first_parent: &mut dyn FnMut(&mut Client) -> Vec<String>,
    touched: &mut dyn FnMut(&mut Client, &str) -> Option<Touched>,
) -> Verdict {
    match verdict_core(client, workflow, sha, exclude, tag, touched) {
        Verdict::Red { run: None, reason } => {
            let line = first_parent(client);
            let next = match last_full(client, workflow, tag, &line, touched) {
                Some(last) => {
                    format!(
                        "the last commit of main with a complete green run of its own diff is {last} (a tag plans the whole tree itself): tag that one, or dispatch a full run on this commit"
                    )
                }
                None => {
                    "no commit with a complete green run was found among the newest runs of main: dispatch a full run on this commit".into()
                }
            };
            Verdict::Red {
                run: None,
                reason: format!("{reason}. Next: {next}"),
            }
        }
        other => other,
    }
}

/// The decision over the runs listed for `sha`, without the hint of the last commit with a complete green run: the outcome the one definition of
/// green gives ([`green::commit_outcome`]) as a verdict.
fn verdict_core(
    client: &mut Client,
    workflow: &str,
    sha: &str,
    exclude: Option<u64>,
    tag: bool,
    touched: &mut dyn FnMut(&mut Client, &str) -> Option<Touched>,
) -> Verdict {
    verdict_core_for(client, workflow, sha, exclude, None, tag, false, touched).0
}

/// [`verdict_core`] with `landing`: a run that ran exactly its own diff's narrowed selection (`green::Scope::Landing`) decides too,
/// and the second value is the commit its need was diffed from when such a run decided.
#[allow(clippy::too_many_arguments)]
fn verdict_core_for(
    client: &mut Client,
    workflow: &str,
    sha: &str,
    exclude: Option<u64>,
    only: Option<u64>,
    tag: bool,
    landing: bool,
    touched: &mut dyn FnMut(&mut Client, &str) -> Option<Touched>,
) -> (Verdict, Option<String>) {
    let mut base = None;
    let v = verdict_decide(client, workflow, sha, exclude, only, tag, landing, touched, &mut base);
    (v, base)
}

#[allow(clippy::too_many_arguments)]
fn verdict_decide(
    client: &mut Client,
    workflow: &str,
    sha: &str,
    exclude: Option<u64>,
    only: Option<u64>,
    tag: bool,
    landing: bool,
    touched: &mut dyn FnMut(&mut Client, &str) -> Option<Touched>,
    landing_base: &mut Option<String>,
) -> Verdict {
    let query = format!("head_sha={sha}");
    let mut runs = Vec::new();
    for page in 1..=4 {
        match client.runs_page_where(page, &query) {
            Ok(p) => {
                let n = p.runs.len();
                runs.extend(p.runs);
                if n < 50 {
                    break;
                }
                if page == 4 {
                    return Verdict::NotMeasured(format!("{} has more than 200 runs; the list was cut at four pages", short(sha)));
                }
            }
            Err(e) => return Verdict::NotMeasured(format!("the runs of {} could not be listed: {e}", short(sha))),
        }
    }
    runs.retain(|r| Some(r.id) != exclude && only.is_none_or(|o| r.id == o));
    let mine: Vec<&RunInfo> = runs
        .iter()
        .filter(|r| r.head_sha == sha && workflow_file(&r.path) == workflow)
        .collect();
    if mine.is_empty() {
        return Verdict::NotMeasured(format!(
            "the Actions API lists no {workflow} run for {}: push the commit and let {workflow} finish green on it",
            short(sha)
        ));
    }
    let Some(decided) = green::commit_outcome_for(client, &mine, tag, landing, &mut |c| touched(c, sha)) else {
        return Verdict::NotMeasured(format!("no {workflow} run for {} could be graded", short(sha)));
    };
    let id = decided.run;
    if decided.outcome.unreadable {
        return Verdict::NotMeasured(format!(
            "run {id} of {workflow} for {} might be a full run but its mode could not be read ({}): check GITEA_TOKEN can read the Actions logs, then ask again",
            short(sha),
            decided.outcome.note
        ));
    }
    if landing {
        landing_base.clone_from(&decided.outcome.landing_base);
    }
    let counts = decided.outcome.scope == green::Scope::Complete || (landing && decided.outcome.scope == green::Scope::Landing);
    if !counts && !decided.outcome.blocking {
        return Verdict::Red {
            run: None,
            reason: format!(
                "no {workflow} run for {} is a full run (a push to main, or a plan job that declared a complete scope (\"{SCOPE_LINE}\")); only partial: {}. Run it in full on this commit",
                short(sha),
                decided.partial.join(", ")
            ),
        };
    }
    // Just before the landing goes: the commit its run was diffed from may have turned red while it ran (one call of the base search's
    // own decision, `green::base_standing`).
    if landing
        && matches!(decided.outcome.result, GradedResult::Green | GradedResult::GreenWithFixItems(_))
        && let Some(from) = decided.outcome.landing_base.as_deref()
    {
        match green::base_standing(client, workflow, from, &mut |c| touched(c, from)) {
            green::Standing::Stands => {}
            green::Standing::Refused(why) => return landing_base_refused(id, from, &why, workflow),
            green::Standing::NotMeasured(why) => {
                return Verdict::NotMeasured(format!("run {id}: its base {} cannot be looked at ({why})", short(from)));
            }
        }
    }
    match decided.outcome.result {
        GradedResult::Green => Verdict::Green { run: id },
        GradedResult::GreenWithFixItems(items) => Verdict::GreenWithFixItems { run: id, items },
        GradedResult::Red(why) => Verdict::Red {
            run: Some(id),
            reason: format!(
                "the newest full {workflow} run ({id}) for {} did not pass ({why}): fix it, get a full run green on this commit",
                short(sha)
            ),
        },
        GradedResult::NotMeasured(why) => {
            let going = mine.iter().any(|r| r.id == id && !r.finished());
            if going {
                Verdict::NotMeasured(format!(
                    "the newest full {workflow} run ({id}) for {} is not finished ({why}): wait for it (`./dev wait --ci-run {id} --to-end --max 2h`), then ask again",
                    short(sha)
                ))
            } else {
                Verdict::NotMeasured(format!(
                    "the newest full {workflow} run ({id}) for {} cannot be graded ({why}): check GITEA_TOKEN can read the Actions logs and runs, then ask again",
                    short(sha)
                ))
            }
        }
    }
}

/// The last of `first_parent` that the one definition of green accepts ([`green::find_base`]): complete, and
/// green or green with fix items, whatever the conclusion of its push run (a landing's dispatch run names the commit that lands, and
/// the pushes after it were cancelled or reused it). For a tag (`tag`) the tag rule: complete on every OS and green without fix items
/// ([`green::find_base_for`]), so the hint never names a commit a tag would refuse (brief item 4(d)).
fn last_full(
    client: &mut Client,
    workflow: &str,
    tag: bool,
    first_parent: &[String],
    touched: &mut dyn FnMut(&mut Client, &str) -> Option<Touched>,
) -> Option<String> {
    crate::log_text::or_warn(
        green::find_base_for(client, workflow, first_parent, tag, touched),
        "the last commit of main with a complete green run is not known",
    )
    .flatten()
    .map(|b| b.sha)
}

/// The verdict as the shared outcome (ADR 0089 amendment, WP-T4): a green full run is [`Outcome::KnownCommit`] with the run as its
/// evidence, made only by `Evidence::adopt` after `live` has re-read the commit (the one caller of `Evidence::ci_run`);
/// red is failing findings; anything else is not measured. The exit comes from this outcome, never from the enum.
pub fn outcome(v: &Verdict, workflow: &str, sha: &str, live: &dyn LiveRepo) -> Outcome {
    outcome_for(v, workflow, sha, live, false)
}

/// [`outcome`] for a landing (`landing`, `ci verdict --landing`): a run green with fix items (FLAKY tests in untouched code,
/// [`Verdict::GreenWithFixItems`]) is landable evidence too, adopted like a green one. Never for a tag: `--tag` and the default stay
/// strict (ER-15).
pub fn outcome_for(v: &Verdict, workflow: &str, sha: &str, live: &dyn LiveRepo, landing: bool) -> Outcome {
    let tool = || ToolVersion::new(concat!("paddock-dev ci verdict ", env!("CARGO_PKG_VERSION")));
    let check = || CheckId::new(format!("ci-verdict:{workflow}"));
    let landable = match v {
        Verdict::Green { run } => Some(*run),
        Verdict::GreenWithFixItems { run, .. } if landing => Some(*run),
        _ => None,
    };
    if let Some(run) = landable {
        let evidence = Evidence::ci_run(check(), workflow, RunId(run), Sha::new(sha), tool(), UnixSeconds::now());
        return Evidence::adopt(evidence, live);
    }
    match v {
        // Always landable, adopted above.
        Verdict::Green { .. } => Outcome::NotMeasured(Reason::new("a green verdict that was not adopted".to_string())),
        Verdict::Red { run, reason } => {
            let subject = match run {
                Some(run) => Subject::CiRun {
                    workflow: workflow.to_string(),
                    run: RunId(*run),
                    sha: Sha::new(sha),
                },
                None => Subject::Commit {
                    sha: Sha::new(sha),
                    tree: live.tree_of(&Sha::new(sha)).unwrap_or_else(|| TreeId::new("unknown")),
                },
            };
            measure(check(), subject, tool(), UnixSeconds::now(), || {
                Ok(vec![Finding::failing(reason.clone())])
            })
        }
        Verdict::GreenWithFixItems { run, items } => measure(
            check(),
            Subject::CiRun {
                workflow: workflow.to_string(),
                run: RunId(*run),
                sha: Sha::new(sha),
            },
            tool(),
            UnixSeconds::now(),
            || {
                Ok(vec![Finding::failing(format!(
                    "run {run} is green with fix items ({}): a landing accepts it (`ci verdict --landing`), a tag needs a run without them: run ci.yml once more on this commit",
                    items.iter().map(|i| i.line(*run)).collect::<Vec<_>>().join("; ")
                ))])
            },
        ),
        Verdict::NotMeasured(why) => Outcome::NotMeasured(Reason::new(why.clone())),
    }
}

/// The report of a verdict: data, one line, and the exit code, all read from its shared [`outcome`].
pub fn report(v: &Verdict, workflow: &str, sha: &str, live: &dyn LiveRepo) -> Report {
    report_for(v, workflow, sha, live, false)
}

/// [`report`] for a landing (`landing`): green with fix items is landable (exit 0) and lists them ([`outcome_for`]).
pub fn report_for(v: &Verdict, workflow: &str, sha: &str, live: &dyn LiveRepo, landing: bool) -> Report {
    let head = format!("{workflow} on {}", short(sha));
    let o = outcome_for(v, workflow, sha, live, landing);
    let listed = |run: u64, items: &[green::FixItem]| items.iter().map(|i| i.line(run)).collect::<Vec<_>>().join("; ");
    let (kind, run, text, exit) = match (&o, v) {
        (Outcome::KnownCommit(_), Verdict::Green { run }) => ("green", Some(*run), format!("{head}: full green (run {run})"), Exit::Ok),
        (Outcome::KnownCommit(_), Verdict::GreenWithFixItems { run, items }) => (
            "green_with_fix_items_landable",
            Some(*run),
            format!(
                "{head}: landable: green with {} fix items (run {run}; FLAKY tests in untouched code{}): {}. A tag needs a run without them",
                items.len(),
                // Every item of one verdict was measured from the same commit.
                items
                    .iter()
                    .find(|i| !i.measured.is_empty())
                    .map(|i| format!("; {}", i.measured))
                    .unwrap_or_default(),
                listed(*run, items)
            ),
            Exit::Ok,
        ),
        (Outcome::Clean(_) | Outcome::KnownCommit(_), _) => (
            "not_measured",
            None,
            format!("{head}: not measured. a pass without a matching run"),
            Exit::NotMeasured,
        ),
        (Outcome::Findings(_), Verdict::Red { run, reason }) => ("red", *run, format!("{head}: red or partial. {reason}"), Exit::Findings),
        (Outcome::Findings(_), Verdict::GreenWithFixItems { run, items }) => (
            "green_with_fix_items",
            Some(*run),
            format!(
                "{head}: green with {} fix items (run {run}): {}; a tag needs none, a landing asks `--landing`",
                items.len(),
                listed(*run, items)
            ),
            Exit::Findings,
        ),
        (other, _) => (
            "not_measured",
            None,
            format!("{head}: not measured. {}", other.detail()),
            Exit::NotMeasured,
        ),
    };
    let fix_items: Vec<serde_json::Value> = match v {
        Verdict::GreenWithFixItems { items, .. } => items
            .iter()
            .map(|i| serde_json::json!({"job": i.job, "job_id": i.job_id, "test": i.test, "url": i.url}))
            .collect(),
        _ => Vec::new(),
    };
    let data = serde_json::json!({"verdict": kind, "workflow": workflow, "sha": sha, "run": run, "landing": landing, "fix_items": fix_items, "detail": text, "outcome": o.json()});
    Report::new(data, text).with_exit(exit)
}

/// The red verdict of a landing whose base is no base now: it names what works, since `./dev land` stops the same way while the head is unchanged.
pub(crate) fn landing_base_refused(id: u64, from: &str, why: &str, workflow: &str) -> Verdict {
    Verdict::Red {
        run: Some(id),
        reason: format!(
            "run {id} was diffed from {}, which is no base now ({why}): start a new landing run on a base that still stands with \
             `./dev ci dispatch {workflow} --ref <branch> --landing --max 2h`",
            short(from)
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ci_runs::job_record::{JobRecord, StepResult};
    use crate::ci_runs::testutil::{Fake, serve_record};
    use serde_json::json;

    /// Only a plain workflow file name in the contract is a workflow of the app's own; without one, and with a contract that can't be read,
    /// its leg is looked for in the shared workflow.
    #[test]
    fn an_apps_own_workflow_is_what_its_contract_names() {
        let root = paddock_testkit::tempdir();
        let write = |app: &str, text: &str| {
            let dir = root.path().join("apps").join(app);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("paddock.ci.json"), text).unwrap();
        };
        write("own", r#"{"workflow": "own.yml"}"#);
        write("shared", "{}");
        write("path", r#"{"workflow": "../own.yml"}"#);
        write("broken", "{");
        let of = |app: &str| own_workflow(root.path(), app);
        assert_eq!(of("own").as_deref(), Some("own.yml"));
        for app in ["shared", "path", "broken", "missing"] {
            assert_eq!(of(app), None, "{app}");
        }
    }

    /// A green trial counts for an app only when its declared scope holds that app's leg, i.e. it ran with the app
    /// switched on. A plain trial of the same head, whose scope has no such leg, is not measured for it (ER-33).
    #[test]
    fn a_trial_counts_for_an_app_only_when_its_declared_scope_holds_a_leg_of_it() {
        let leg = |name: &str| {
            (
                name.to_string(),
                crate::run_scope::Expected {
                    job: "app".into(),
                    ..Default::default()
                },
            )
        };
        let d = crate::run_scope::ci_scope(Default::default(), false, Default::default(), false).with_expected(
            [leg("app dyno (ubuntu-latest)"), leg("app dyno (macos-latest)"), leg("ui (tokens)")]
                .into_iter()
                .collect(),
        );
        let need = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            apps_of(&d).into_iter().collect::<Vec<_>>(),
            need(&["dyno"]),
            "one app, however many OS legs; no ui job"
        );
        assert_eq!(apps_in_scope(&d, &need(&["dyno"])), Ok(()));
        assert_eq!(apps_in_scope(&d, &[]), Ok(()), "a plain trial needs no app");
        let e = apps_in_scope(&d, &need(&["dyno", "pitcrew", "pitwall"])).unwrap_err();
        assert!(
            e.contains("no leg of pitcrew, pitwall") && !e.contains("of dyno") && e.contains("--activate pitcrew,pitwall "),
            "{e}"
        );
        // `app dynox (` is not `app dyno (`.
        assert!(apps_in_scope(&d, &need(&["dyn"])).is_err());
    }

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";
    const API: &str = "https://gitea.invalid/api/v1/repos/decryp7/paddock/actions";

    fn run(id: u64, path: &str, event: &str, branch: &str, status: &str, conclusion: &str) -> serde_json::Value {
        json!({"id": id, "path": path, "event": event, "head_branch": branch, "status": status, "conclusion": conclusion, "head_sha": SHA, "created_at": "2026-11-12T00:00:00Z"})
    }

    fn main_push(id: u64, conclusion: &str) -> serde_json::Value {
        run(id, "ci.yml@refs/heads/main", "push", "main", "completed", conclusion)
    }

    fn dispatch(id: u64, conclusion: &str) -> serde_json::Value {
        run(
            id,
            "ci.yml@refs/heads/feat/x",
            "workflow_dispatch",
            "feat/x",
            "completed",
            conclusion,
        )
    }

    /// The job that calls the workflow with the tests of the Windows set-up program: no runner and no steps of its own.
    fn set_up_job(conclusion: &str) -> serde_json::Value {
        json!({"id": 99, "name": "paddock-setup Windows tests", "conclusion": conclusion, "runner_id": 0,
               "started_at": "2026-11-12T00:00:00Z", "completed_at": "2026-11-12T00:06:00Z"})
    }

    /// A fake server: the runs of the sha, and for each (run id, its plan job id, its plan log or None for an unreadable one).
    fn server(runs: Vec<serde_json::Value>, plans: &[(u64, u64, Option<&str>)]) -> Fake {
        let mut f = Fake::default();
        f.json(
            &format!("{API}/runs?head_sha={SHA}&limit=50&page=1"),
            json!({"total_count": runs.len(), "workflow_runs": runs}),
        );
        // A push to main is full only through its plan log too: by default every one declares a complete scope.
        let defaults: Vec<(u64, u64, Option<&str>)> = runs
            .iter()
            .filter(|r| r["event"] == "push" && r["head_branch"] == "main")
            .map(|r| r["id"].as_u64().unwrap())
            .filter(|id| !plans.iter().any(|p| p.0 == *id))
            .map(|id| (id, id + 5000, Some(run_scope::TEST_COMPLETE)))
            .collect();
        for (run, job, log) in plans.iter().chain(defaults.iter()) {
            f.json(
                &format!("{API}/runs/{run}/jobs?limit=50&page=1"),
                json!({"total_count": 3, "jobs": [
                    {"id": job, "name": "plan (affected projects)", "conclusion": "success"},
                    {"id": job + 1000, "name": "conformance (checks, release scripts)", "conclusion": "success"},
                    set_up_job("success")]}),
            );
            if let Some(l) = log {
                f.log(*job, l);
            }
        }
        f
    }

    fn ask(f: &mut Fake) -> Verdict {
        let mut c = Client::new(f, "https://gitea.invalid", "decryp7/paddock", "t");
        let fp = vec!["e".repeat(40)];
        verdict_with_touched(&mut c, "ci.yml", SHA, None, &mut |_| fp.clone(), &mut |_, _| {
            Some(Touched::default())
        })
    }

    /// The job that makes a run's page changes no verdict, whether the page was made, or failed, or its step ran out of time. Only when the job
    /// itself does, the server calls the whole run cancelled, and then it is no verdict: so the steps have limits, well below the job's.
    #[test]
    fn the_verdict_is_the_same_with_and_without_the_job_that_makes_the_page() {
        let red = json!({"id": 11, "name": "ui", "conclusion": "failure", "runner_id": 1,
            "steps": [{"name": "Tests", "number": 1, "conclusion": "failure", "started_at": "2026-12-30T10:00:00Z", "completed_at": "2026-12-30T10:00:09Z"}]});
        let named = |failed: bool, conclusion: &str| {
            let mut f = server(vec![main_push(5, conclusion)], &[]);
            if failed {
                deciding(&mut f, red.clone());
                f.log(11, "2026-12-30T10:00:05Z ::error::the pin is 1.2.3\n");
            }
            f
        };
        let run = |failed: bool| named(failed, if failed { "failure" } else { "success" });
        assert_eq!(ask(&mut run(false)), Verdict::Green { run: 5 }, "the control");
        let red = ask(&mut run(true));
        assert!(matches!(&red, Verdict::Red { .. }), "the control: {red:?}");
        for failed in [false, true] {
            let without = ask(&mut run(failed));
            for page in ["failure", "success"] {
                let mut f = run(failed);
                assert_eq!(f.page_job(&format!("{API}/runs/5"), page), "success");
                assert_eq!(
                    ask(&mut f),
                    without,
                    "another job is red: {failed}; the page's job ended with {page}"
                );
            }
        }
        let called = run(false).page_job(&format!("{API}/runs/5"), "cancelled");
        assert_eq!(called, "cancelled");
        let mut f = named(false, &called);
        f.page_job(&format!("{API}/runs/5"), "cancelled");
        assert!(!matches!(ask(&mut f), Verdict::Green { .. }), "nobody takes such a run for green");
    }

    fn code(v: &Verdict) -> i32 {
        report(v, "ci.yml", SHA, &Knows(true)).exit.code()
    }

    /// A TEST_COMPLETE scope line whose `ran` says it was OS-scoped (the Windows and macOS legs tested only the OS-specific packages).
    fn scoped_line() -> String {
        run_scope::TEST_COMPLETE.replacen("\"os_full\":true", "\"os_full\":false", 1)
    }

    #[test]
    fn a_tag_refuses_an_os_scoped_run_that_a_landing_accepts_and_accepts_a_full_every_os_one() {
        // The scoped line: `ran` has os_full false (the first object), `need` is unchanged.
        let line = scoped_line();
        assert!(line.contains("\"os_full\":false"), "the control line is scoped: {line}");
        let ask_tag = |f: &mut Fake| {
            let mut c = Client::new(f, "https://gitea.invalid", "decryp7/paddock", "t");
            verdict_for(&mut c, "ci.yml", SHA, None, true)
        };
        let mut scoped = server(vec![main_push(5, "success")], &[(5, 50, Some(line.as_str()))]);
        assert_eq!(
            ask(&mut scoped),
            Verdict::Green { run: 5 },
            "a landing may rest on an OS-scoped run"
        );
        let mut scoped = server(vec![main_push(5, "success")], &[(5, 50, Some(line.as_str()))]);
        let refused = ask_tag(&mut scoped);
        assert!(matches!(refused, Verdict::Red { .. }), "a tag refuses it: {refused:?}");
        // Positive control: the same run with a full every-OS scope is accepted for a tag.
        let line = run_scope::test_for_tag().line();
        let full = || server(vec![main_push(5, "success")], &[(5, 50, Some(&line))]);
        assert_eq!(ask_tag(&mut full()), Verdict::Green { run: 5 });
        let mut skipped = full();
        skipped.json(
            &format!("{API}/runs/5/jobs?limit=50&page=1"),
            json!({"total_count": 3, "jobs": [
                {"id": 50, "name": "plan (affected projects)", "conclusion": "success"},
                {"id": 1050, "name": "conformance (checks, release scripts)", "conclusion": "success"},
                set_up_job("skipped")]}),
        );
        // Expected and not run, or not even expected: no run for a tag.
        for mut f in [
            skipped,
            server(vec![main_push(5, "success")], &[(5, 50, Some(run_scope::TEST_COMPLETE))]),
        ] {
            let refused = ask_tag(&mut f);
            assert!(matches!(refused, Verdict::Red { .. }), "{refused:?}");
        }
    }

    /// The commit of the run is asked only for a tag, and only when the run left something out (roadmap 2074).
    #[test]
    fn a_tag_asks_the_commit_what_a_full_run_may_leave_out_and_a_landing_does_not() {
        let part = |tested: &str| crate::host_tests::PartOnHost {
            job: "paddock-dev".into(),
            os: "windows-latest".into(),
            tested: tested.into(),
            left_out: vec!["pure::".into()],
        };
        let mut left_out = run_scope::test_for_tag().with_parts(vec![part("a")]);
        left_out.ran.os_full = false;
        let left_out = left_out.line();
        let ask = |line: &str, tag: bool, allowed: Result<Vec<crate::host_tests::PartOnHost>, String>| {
            let asked = std::cell::Cell::new(0);
            let run = main_push(5, "success");
            let mut f = server(vec![run.clone()], &[(5, 50, Some(line))]);
            let mut c = Client::new(&mut f, "https://gitea.invalid", "decryp7/paddock", "t");
            let read = read_mode_with(&mut c, &RunInfo::from_json(&run), tag, &|| {
                asked.set(asked.get() + 1);
                allowed.clone()
            });
            (matches!(read.mode, Mode::Full), asked.get())
        };
        assert_eq!(ask(&left_out, true, Ok(vec![part("a")])), (true, 1));
        assert_eq!(
            ask(&left_out, true, Ok(vec![part("a | b")])),
            (false, 1),
            "one group more was left out"
        );
        assert_eq!(ask(&left_out, true, Err("no such commit here".into())), (false, 1));
        assert_eq!(ask(&left_out, false, Err("nobody asks".into())), (true, 0), "a landing");
        let whole = run_scope::test_for_tag().line();
        assert_eq!(ask(&whole, true, Err("nobody asks".into())), (true, 0));
        assert_eq!(
            ask(&scoped_line(), true, Ok(vec![part("a")])),
            (false, 0),
            "a run that doesn't say what it left out"
        );
    }

    #[test]
    fn a_tag_of_an_app_refuses_a_green_run_that_left_the_app_inactive_and_accepts_one_that_planned_it() {
        let ask_app = |f: &mut Fake, app: &str| {
            let mut c = Client::new(f, "https://gitea.invalid", "decryp7/paddock", "t");
            let v = verdict_for(&mut c, "ci.yml", SHA, None, true);
            for_app(&mut c, v, app)
        };
        // The foundation-only line: complete, with pitwall inactive (docs/ci-active-apps.toml).
        let line = run_scope::test_for_tag().with_inactive(["pitwall".to_string()].into()).line();
        assert!(line.contains("inactive"), "the control line names pitwall: {line}");
        let mut f = server(vec![main_push(5, "success")], &[(5, 50, Some(line.as_str()))]);
        assert_eq!(ask(&mut f), Verdict::Green { run: 5 }, "the run is complete for the foundation");
        let mut f = server(vec![main_push(5, "success")], &[(5, 50, Some(line.as_str()))]);
        let refused = ask_app(&mut f, "pitwall");
        assert!(
            matches!(&refused, Verdict::Red { run: Some(5), reason } if reason.contains("pitwall was inactive") && reason.contains("make pitwall active")),
            "{refused:?}"
        );
        // Positive controls: an app the run planned is accepted, and so is any app on a run that planned every app (no list).
        let mut f = server(vec![main_push(5, "success")], &[(5, 50, Some(line.as_str()))]);
        assert_eq!(ask_app(&mut f, "dyno"), Verdict::Green { run: 5 });
        let every_app = run_scope::test_for_tag().line();
        let mut f = server(vec![main_push(5, "success")], &[(5, 50, Some(&every_app))]);
        assert_eq!(ask_app(&mut f, "pitwall"), Verdict::Green { run: 5 });
    }

    /// Decision 892 of 2026-12-22: a nightly plans the foundation, the demos and the active apps, so its declared scope names every other app
    /// inactive. Such a run is complete for the rest and is never an inactive app's run (a release tag needs the app's own full run on the exact
    /// commit); the demo, which it planned, is covered. Mutating `covers_app` to ignore the list turns the refusals into passes.
    #[test]
    fn a_nightly_without_the_inactive_apps_is_complete_for_the_rest_and_never_for_them() {
        let ask_app = |f: &mut Fake, app: &str| {
            let mut c = Client::new(f, "https://gitea.invalid", "decryp7/paddock", "t");
            let v = verdict_for(&mut c, "ci.yml", SHA, None, true);
            for_app(&mut c, v, app)
        };
        let inactive = ["dyno", "pacenotes", "pitcrew", "pitwall", "sighter", "spotter"];
        let line = run_scope::test_for_tag().with_inactive(inactive.map(String::from).into()).line();
        let mut f = server(vec![main_push(5, "success")], &[(5, 50, Some(line.as_str()))]);
        assert_eq!(
            ask(&mut f),
            Verdict::Green { run: 5 },
            "complete for the foundation and what it planned"
        );
        for app in inactive {
            let mut f = server(vec![main_push(5, "success")], &[(5, 50, Some(line.as_str()))]);
            let refused = ask_app(&mut f, app);
            assert!(
                matches!(&refused, Verdict::Red { run: Some(5), reason } if reason.contains(&format!("{app} was inactive")) && reason.contains("own full run")),
                "{app}: {refused:?}"
            );
        }
        // Positive control: a demo the nightly planned is covered.
        let mut f = server(vec![main_push(5, "success")], &[(5, 50, Some(line.as_str()))]);
        assert_eq!(ask_app(&mut f, "shell-demo"), Verdict::Green { run: 5 });
    }

    #[test]
    fn a_scope_line_that_cannot_be_read_refuses_a_tag() {
        // Final review P2-2: a tag rests only on a run whose declared scope was read and covers every OS.
        let broken = "plan scope: {not json\nplan verdict: complete=true\n";
        let ask_tag = |f: &mut Fake| {
            let mut c = Client::new(f, "https://gitea.invalid", "decryp7/paddock", "t");
            let fp: Vec<String> = Vec::new();
            verdict_with_touched_for(&mut c, "ci.yml", SHA, None, true, &mut |_| fp.clone(), &mut |_, _| {
                Some(Touched::default())
            })
        };
        let mut f = server(vec![main_push(5, "success")], &[(5, 50, Some(broken))]);
        let v = ask_tag(&mut f);
        // The scope basis cannot read the run's mode at all (not measured): not a tag's run.
        assert!(
            matches!(&v, Verdict::Red { reason, .. } | Verdict::NotMeasured(reason) if reason.contains("scope line")),
            "{v:?}"
        );
        // Positive control: the same run with a readable complete scope is a tag's run.
        let good = format!("{}\nplan verdict: complete=true\n", run_scope::test_for_tag().line());
        let mut f = server(vec![main_push(5, "success")], &[(5, 50, Some(good.as_str()))]);
        assert_eq!(ask_tag(&mut f), Verdict::Green { run: 5 });
    }

    #[test]
    fn for_a_tag_the_last_fully_tested_commit_is_one_a_tag_can_rest_on() {
        // Brief 4(d): the hint used the landing rule, so for a tag it named a commit whose run was OS-scoped. The commit before (e)
        // has an OS-scoped complete run; the one before that (d) a full every-OS one.
        let (e, d) = ("e".repeat(40), "d".repeat(40));
        let run_of = |id: u64, sha: &str| {
            let mut r = main_push(id, "success");
            r["head_sha"] = json!(sha);
            r
        };
        let (scoped, full) = (scoped_line(), run_scope::test_for_tag().line());
        let mut f = server(vec![main_push(8, "success")], &[(8, 80, Some(run_scope::TEST_PARTIAL))]);
        f.json(
            &format!("{API}/runs?limit=50&page=1"),
            json!({"total_count": 3, "workflow_runs": [main_push(8, "success"), run_of(6, &e), run_of(4, &d)]}),
        );
        for (run, sha, job, log) in [(6, &e, 60, scoped.as_str()), (4, &d, 40, full.as_str())] {
            f.json(
                &format!("{API}/runs?head_sha={sha}&limit=50&page=1"),
                json!({"total_count": 1, "workflow_runs": [run_of(run, sha)]}),
            );
            f.json(
                &format!("{API}/runs/{run}/jobs?limit=50&page=1"),
                json!({"total_count": 3, "jobs": [{"id": job, "name": "plan (affected projects)", "conclusion": "success"}, {"id": job + 1, "name": "conformance (checks, release scripts)", "conclusion": "success"}, set_up_job("success")]}),
            );
            f.log(job, log);
        }
        let ask_hint = |f: &mut Fake, tag: bool| {
            let mut c = Client::new(f, "https://gitea.invalid", "decryp7/paddock", "t");
            let fp = vec!["e".repeat(40), "d".repeat(40)];
            verdict_with_touched_for(&mut c, "ci.yml", SHA, None, tag, &mut |_| fp.clone(), &mut |_, _| {
                Some(Touched::default())
            })
        };
        let v = ask_hint(&mut f, true);
        assert!(
            matches!(&v, Verdict::Red { run: None, reason } if reason.contains(&format!("is {d}")) && !reason.contains(&e)),
            "a tag's hint names the every-OS commit: {v:?}"
        );
        // Positive control: for a landing the OS-scoped commit is the last fully tested one.
        let v = ask_hint(&mut f, false);
        assert!(
            matches!(&v, Verdict::Red { run: None, reason } if reason.contains(&format!("is {e}"))),
            "{v:?}"
        );
    }

    #[test]
    fn a_green_push_to_main_is_full_green_when_its_plan_logged_complete_true() {
        let mut f = server(vec![main_push(5, "success")], &[]);
        let v = ask(&mut f);
        assert_eq!(v, Verdict::Green { run: 5 });
        assert_eq!(code(&v), 0);
    }

    #[test]
    fn a_push_to_main_whose_plan_skipped_it_is_not_full_and_names_the_last_fully_tested_commit() {
        // Run 8 (this commit) was skipped by its plan: green, every job skipped. Run 6 (an earlier commit) was complete.
        let skipped = run_scope::TEST_PARTIAL;
        let earlier_run = || {
            let mut r = main_push(6, "success");
            r["head_sha"] = json!("e".repeat(40));
            r
        };
        let earlier = earlier_run();
        let mut f = server(vec![main_push(8, "success")], &[(8, 80, Some(skipped))]);
        f.json(
            &format!("{API}/runs?limit=50&page=1"),
            json!({"total_count": 2, "workflow_runs": [main_push(8, "success"), earlier]}),
        );
        f.json(
            &format!("{API}/runs?head_sha={}&limit=50&page=1", "e".repeat(40)),
            json!({"total_count": 1, "workflow_runs": [earlier_run()]}),
        );
        f.json(
            &format!("{API}/runs/6/jobs?limit=50&page=1"),
            json!({"total_count": 2, "jobs": [{"id": 60, "name": "plan (affected projects)", "conclusion": "success"}, {"id": 61, "name": "conformance (checks, release scripts)", "conclusion": "success"}]}),
        );
        f.log(60, run_scope::TEST_COMPLETE);
        let v = ask(&mut f);
        assert_eq!(code(&v), 5, "{v:?}");
        assert!(
            matches!(&v, Verdict::Red { run: None, reason } if reason.contains(&"e".repeat(40)) && reason.contains("tag that one")),
            "{v:?}"
        );
        // A push run with no verdict line at all (a run from before it existed) is not full either; with no complete commit listed
        // the next step is a full dispatch.
        let v = ask(&mut server(
            vec![main_push(8, "success")],
            &[(8, 80, Some("plan mode: full=true\n"))],
        ));
        assert!(
            matches!(&v, Verdict::Red { run: None, reason } if reason.contains("dispatch a full run")),
            "{v:?}"
        );
    }

    #[test]
    fn the_hint_names_a_commit_tested_by_a_train_run_when_its_own_push_was_reused() {
        // This commit has no full run. The newest commit on main, e, was fast-forwarded from a train: its push run 6 reused the
        // train's run (nothing ran), and its train dispatch run 7 is the full green one that decided it.
        let e = "e".repeat(40);
        let mut push_e = main_push(6, "success");
        push_e["head_sha"] = json!(e);
        let mut train_e = dispatch(7, "success");
        train_e["head_sha"] = json!(e);
        let mut f = server(vec![main_push(8, "success")], &[(8, 80, Some(run_scope::TEST_PARTIAL))]);
        f.json(
            &format!("{API}/runs?limit=50&page=1"),
            json!({"total_count": 3, "workflow_runs": [main_push(8, "success"), push_e.clone(), train_e.clone()]}),
        );
        f.json(
            &format!("{API}/runs?head_sha={e}&limit=50&page=1"),
            json!({"total_count": 2, "workflow_runs": [push_e, train_e]}),
        );
        for (run, job, log) in [(6, 60, run_scope::TEST_PARTIAL), (7, 70, run_scope::TEST_COMPLETE)] {
            f.json(
                &format!("{API}/runs/{run}/jobs?limit=50&page=1"),
                json!({"total_count": 2, "jobs": [{"id": job, "name": "plan (affected projects)", "conclusion": "success"}, {"id": job + 1, "name": "conformance (checks, release scripts)", "conclusion": "success"}]}),
            );
            f.log(job, log);
        }
        let v = ask(&mut f);
        assert!(matches!(&v, Verdict::Red { run: None, reason } if reason.contains(&e)), "{v:?}");
        // Positive control: the train's run partial too, and no commit is named.
        f.log(70, run_scope::TEST_PARTIAL);
        let v = ask(&mut f);
        assert!(
            matches!(&v, Verdict::Red { run: None, reason } if !reason.contains(&e) && reason.contains("dispatch a full run")),
            "{v:?}"
        );
    }

    /// User decision 758: `ci fix-items` after a landing read the newest run of the landed commit, the push to main, and could not decide
    /// when that run's mode could not be read. Pinned to the counting run, that run decides.
    #[test]
    fn a_landing_verdict_pinned_to_the_counting_run_is_not_decided_by_a_newer_partial_run() {
        let ask_only = |f: &mut Fake, only: Option<u64>| {
            let mut c = Client::new(f, "https://gitea.invalid", "decryp7/paddock", "t");
            verdict_core_for(&mut c, "ci.yml", SHA, None, only, false, true, &mut |_, _| Some(Touched::default())).0
        };
        let runs = || vec![dispatch(7, "success"), main_push(8, "success")];
        let plans = [(7, 70, Some(run_scope::TEST_COMPLETE)), (8, 80, None)];
        let newest = ask_only(&mut server(runs(), &plans), None);
        assert!(
            matches!(newest, Verdict::NotMeasured(_)),
            "the newest run, unreadable, decides: {newest:?}"
        );
        assert_eq!(ask_only(&mut server(runs(), &plans), Some(7)), Verdict::Green { run: 7 });
        // A run of another commit (or none listed) is never the answer: not measured.
        assert!(matches!(ask_only(&mut server(runs(), &plans), Some(9)), Verdict::NotMeasured(_)));
    }

    /// Run 11771 (2026-12-23): the branch deleted a register that main's reader opened in the tree it judged, and a full green run was
    /// "not measured". The verdict rests on what the server says: a tree without one register changes no answer, neither way.
    #[test]
    fn a_landing_verdict_needs_no_register_of_the_tree_it_judges() {
        let bare = tempfile::tempdir().unwrap();
        let ask = |conclusion: &str, scope: &str| {
            let mut f = server(vec![dispatch(9, conclusion)], &[(9, 90, Some(scope))]);
            let mut c = Client::new(&mut f, "https://gitea.invalid", "decryp7/paddock", "t");
            verdict_landing_at(&mut c, "ci.yml", SHA, bare.path())
        };
        assert_eq!(ask("success", run_scope::TEST_COMPLETE), Verdict::Green { run: 9 });
        let red = ask("failure", run_scope::TEST_COMPLETE);
        assert!(matches!(red, Verdict::Red { run: Some(9), .. }), "{red:?}");
        let partial = ask("success", run_scope::TEST_PARTIAL);
        assert!(matches!(partial, Verdict::Red { run: None, .. }), "{partial:?}");
    }

    #[test]
    fn a_red_full_run_is_exit_5_and_the_newest_full_run_decides() {
        let v = ask(&mut server(vec![main_push(5, "failure")], &[]));
        assert!(matches!(v, Verdict::Red { run: Some(5), .. }), "{v:?}");
        assert_eq!(code(&v), 5);
        // An old green run does not cover a newer red one, and an old red one does not hide a newer green one.
        assert!(matches!(
            ask(&mut server(vec![main_push(4, "success"), main_push(6, "failure")], &[])),
            Verdict::Red { run: Some(6), .. }
        ));
        assert_eq!(
            ask(&mut server(vec![main_push(4, "failure"), main_push(6, "success")], &[])),
            Verdict::Green { run: 6 }
        );
    }

    #[test]
    fn a_dispatch_run_counts_only_when_its_plan_job_declared_a_complete_scope() {
        let stamped = format!("2026-11-12T00:00:00Z {}", run_scope::TEST_COMPLETE);
        let mut f = server(vec![dispatch(9, "success")], &[(9, 90, Some(stamped.as_str()))]);
        assert_eq!(ask(&mut f), Verdict::Green { run: 9 });
        let mut f = server(vec![dispatch(9, "success")], &[(9, 90, Some(run_scope::TEST_PARTIAL))]);
        let v = ask(&mut f);
        assert!(matches!(v, Verdict::Red { run: None, .. }), "a partial run only is exit 5: {v:?}");
        assert_eq!(code(&v), 5);
        // A log from before the marker existed is not full either.
        let v = ask(&mut server(vec![dispatch(9, "success")], &[(9, 90, Some("no marker here\n"))]));
        assert_eq!(code(&v), 5, "{v:?}");
    }

    #[test]
    fn a_green_partial_rerun_cannot_clear_a_red_full_run() {
        let runs = vec![main_push(5, "failure"), dispatch(9, "success")];
        let v = ask(&mut server(runs, &[(9, 90, Some(run_scope::TEST_PARTIAL))]));
        assert!(matches!(v, Verdict::Red { run: Some(5), .. }), "{v:?}");
    }

    #[test]
    fn a_push_from_another_branch_and_a_pull_request_are_never_full_by_themselves() {
        let feature = run(3, "ci.yml@refs/heads/feature/x", "push", "feature/x", "completed", "success");
        let pr = run(4, "ci.yml@refs/pull/1/head", "pull_request", "feature/x", "completed", "success");
        let f = &mut server(vec![feature, pr], &[(3, 30, Some("")), (4, 40, Some(""))]);
        assert_eq!(code(&ask(f)), 5);
    }

    #[test]
    fn unknown_is_not_measured_never_a_pass() {
        // No run listed for the commit.
        let v = ask(&mut server(vec![], &[]));
        assert!(matches!(v, Verdict::NotMeasured(_)), "{v:?}");
        assert_eq!(code(&v), 6);
        // Another workflow's or another commit's runs do not count.
        let other = run(5, "nightly.yml@refs/heads/main", "push", "main", "completed", "success");
        assert_eq!(code(&ask(&mut server(vec![other], &[]))), 6);
        // The run list is unreadable (a 404 here, the same as any error after the retries).
        assert_eq!(code(&ask(&mut Fake::default())), 6);
        // A newer run whose plan log cannot be read might be the full one.
        let runs = vec![main_push(4, "success"), dispatch(9, "success")];
        assert_eq!(code(&ask(&mut server(runs.clone(), &[(9, 90, None)]))), 6);
        // A log with a mode that is not true or false.
        assert_eq!(code(&ask(&mut server(runs, &[(9, 90, Some("plan scope: nope\n"))]))), 6);
        // The deciding full run has not finished.
        let going = run(5, "ci.yml@refs/heads/main", "push", "main", "in_progress", "");
        assert_eq!(code(&ask(&mut server(vec![going], &[]))), 6);
    }

    #[test]
    fn an_unreadable_older_run_does_not_matter_once_a_newer_full_run_decided() {
        let runs = vec![dispatch(2, "success"), main_push(6, "success")];
        assert_eq!(ask(&mut server(runs, &[(2, 20, None)])), Verdict::Green { run: 6 });
    }

    #[test]
    fn a_schedule_skipped_or_since_run_run_that_only_logged_the_scope_line_is_not_full() {
        // debrief.yml logs `plan mode: full=true` BEFORE it decides: a scheduled run skipped for a train (run=false, every job
        // skipped, conclusion success) and a since_run + bundles dispatch both log it, and only the verdict line tells them apart.
        let scope_only = run_scope::TEST_PARTIAL;
        let v = ask(&mut server(vec![dispatch(9, "success")], &[(9, 90, Some(scope_only))]));
        assert_eq!(code(&v), 5, "{v:?}");
        // The old scope line alone, with no verdict line, is not enough either.
        let v = ask(&mut server(
            vec![dispatch(9, "success")],
            &[(9, 90, Some("plan mode: full=true\n"))],
        ));
        assert!(matches!(v, Verdict::Red { run: None, .. }), "{v:?}");
        // And it cannot clear a red full run.
        let runs = vec![main_push(5, "failure"), dispatch(9, "success")];
        let v = ask(&mut server(runs, &[(9, 90, Some(scope_only))]));
        assert!(matches!(v, Verdict::Red { run: Some(5), .. }), "{v:?}");
    }

    fn rerun(mut r: serde_json::Value, attempt: u64) -> serde_json::Value {
        r["run_attempt"] = json!(attempt);
        r
    }

    fn attempt(f: &mut Fake, run: u64, n: u64, jobs: serde_json::Value) {
        f.json(
            &format!("{API}/runs/{run}/attempts/{n}/jobs?limit=50&page=1"),
            json!({"total_count": jobs.as_array().map_or(0, Vec::len), "jobs": jobs}),
        );
    }

    #[test]
    fn a_run_green_after_a_rerun_of_failed_jobs_is_red_when_an_earlier_attempt_failed() {
        let mut f = server(vec![rerun(main_push(5, "success"), 2)], &[]);
        attempt(&mut f, 5, 1, json!([{"id": 1, "name": "tests", "conclusion": "failure"}]));
        f.log(1, "Job: tests\nFailure - Main tests\nCleaning up container for job tests\n");
        let v = ask(&mut f);
        assert!(
            matches!(v, Verdict::Red { run: Some(5), ref reason } if reason.contains("rerun")),
            "{v:?}"
        );
        // Earlier attempts that only passed or skipped jobs do not matter.
        let mut f = server(vec![rerun(main_push(5, "success"), 3)], &[]);
        for n in [1, 2] {
            attempt(
                &mut f,
                5,
                n,
                json!([{"id": 1, "name": "tests", "conclusion": "success"}, {"id": 2, "name": "x", "conclusion": "skipped"}]),
            );
        }
        assert_eq!(ask(&mut f), Verdict::Green { run: 5 });
        // A first attempt reads no attempt list at all.
        let mut f = server(vec![main_push(5, "success")], &[]);
        ask(&mut f);
        assert!(f.requested().iter().all(|u| !u.contains("/attempts/")), "{:?}", f.requested());
    }

    #[test]
    fn an_unreadable_earlier_attempt_is_not_measured() {
        // Attempt 1 is listed, attempt 2 is a 404.
        let mut f = server(vec![rerun(main_push(5, "success"), 3)], &[]);
        attempt(&mut f, 5, 1, json!([{"id": 1, "name": "tests", "conclusion": "success"}]));
        let v = ask(&mut f);
        assert!(matches!(v, Verdict::NotMeasured(_)), "{v:?}");
        assert_eq!(code(&v), 6);
    }

    /// A job of an earlier attempt that the server marked `failure`, with steps that all ended as `steps` say.
    fn failed_job(id: u64, steps: &[&str]) -> serde_json::Value {
        let steps: Vec<_> = steps
            .iter()
            .enumerate()
            .map(|(i, c)| json!({"name": format!("step {i}"), "number": i, "conclusion": c}))
            .collect();
        json!({"id": id, "name": "ui", "conclusion": "failure", "steps": steps})
    }

    const LOST_LOG: &str = "2026-11-28T06:27:22.6Z Job: ui\n2026-11-28T06:36:13.9Z Success - Post actions/checkout@v4\n2026-11-28T06:36:14.3Z Cleaning up container for job ui\n";

    fn rerun_of_ui(job: serde_json::Value, log: Option<Result<&str, &str>>) -> Fake {
        let mut f = server(vec![rerun(main_push(5, "success"), 2)], &[]);
        attempt(&mut f, 5, 1, json!([job.clone()]));
        match log {
            Some(Ok(t)) => f.log(job["id"].as_u64().unwrap(), t),
            Some(Err(e)) => f.fail(job["id"].as_u64().unwrap(), e),
            None => {}
        }
        f
    }

    #[test]
    fn a_first_attempt_that_is_a_proven_lost_report_is_accepted_and_named_once_per_job() {
        // Decision 137 (user, 2026-11-28): every step passed in the attempt's own log, the job was still marked failed.
        green::take_notices();
        let mut f = rerun_of_ui(failed_job(11, &["success", "success"]), Some(Ok(LOST_LOG)));
        assert_eq!(ask(&mut f), Verdict::Green { run: 5 });
        let notes = green::take_notices();
        assert_eq!(notes.iter().filter(|n| n.contains("report lost")).count(), 1, "{notes:?}");
        assert!(
            notes[0].contains("\"ui\"") && notes[0].contains("attempt 1") && notes[0].contains("every step passed in its log; report lost"),
            "{notes:?}"
        );
    }

    #[test]
    fn a_first_attempt_with_a_failing_cancelled_skipped_or_missing_step_still_blocks() {
        // The attempt's own log shows the failure too (a failure line): a record is never asked for it (user decision 172).
        let failing_log = "Job: ui\nFailure - Main step 1\nCleaning up container for job ui\n";
        for steps in [&["success", "failure"][..], &["success", "cancelled"], &["success", "skipped"], &[]] {
            let mut f = rerun_of_ui(failed_job(11, steps), Some(Ok(failing_log)));
            let v = ask(&mut f);
            assert!(
                matches!(v, Verdict::Red { run: Some(5), ref reason } if reason.contains("rerun")),
                "{steps:?}: {v:?}"
            );
            assert!(
                f.requested().iter().all(|u| !u.contains("/artifacts")),
                "no record is read once the log shows the failure"
            );
        }
    }

    /// Records of the failed job `ui` of run 5, attempt 1 (user decision 172).
    fn ui_record(status: &str, steps: &[(&str, &str)]) -> JobRecord {
        JobRecord {
            job: "ui".into(),
            run: 5,
            attempt: 1,
            status: status.into(),
            steps: steps
                .iter()
                .map(|(n, o)| StepResult {
                    name: n.to_string(),
                    outcome: o.to_string(),
                })
                .collect(),
            ended: "2026-11-29T10:00:00Z".into(),
            ended_early: None,
            metrics: None,
        }
    }

    /// Run 10144's `app dyno (ubuntu-latest, e2e-1)` as an earlier attempt's job `ui`: marked failed, no log, and every step started and
    /// completed in the same second (nothing ran).
    fn never_ran_job(id: u64) -> serde_json::Value {
        let at = "2026-12-11T16:06:06Z";
        let steps: Vec<_> = (0..3)
            .map(|i| json!({"name": format!("step {i}"), "number": i, "conclusion": "failure", "started_at": at, "completed_at": at}))
            .collect();
        json!({"id": id, "name": "ui", "conclusion": "failure", "steps": steps})
    }

    #[test]
    fn a_state_mismatch_shape_with_a_failing_record_stays_red_whatever_the_rerun_did() {
        // The job's own record shows a failing step: the passed rerun hid a failure, so the table's shape alone never accepts it.
        let mut f = rerun_of_ui(never_ran_job(11), None);
        serve_record(&mut f, API, 7, &ui_record("success", &[("tests", "failure")]));
        deciding(&mut f, json!({"id": 12, "name": "ui", "conclusion": "success", "steps": []}));
        let v = ask(&mut f);
        assert!(
            matches!(&v, Verdict::Red { run: Some(5), reason } if reason.contains("rerun") && reason.contains("tests")),
            "{v:?}"
        );
    }

    #[test]
    fn a_plan_job_the_start_check_stopped_is_named_as_the_reason() {
        let mut f = server(vec![main_push(5, "failure")], &[]);
        let at = "2026-12-18T03:10:01Z";
        let step = |n: &str, i: u64, c: &str| json!({"name": n, "number": i, "conclusion": c, "started_at": at, "completed_at": at});
        f.json(
            &format!("{API}/runs/5/jobs?limit=50&page=1"),
            json!({"total_count": 1, "jobs": [{"id": 5005, "name": "plan (affected projects)", "conclusion": "failure",
                "steps": [step("Set up job", 1, "success"), step("Start check", 2, "failure")]}]}),
        );
        f.log(5005, START_CHECK_LOG);
        let v = ask(&mut f);
        assert!(format!("{v:?}").contains(super::super::infra::START_CHECK_WHAT), "{v:?}");
    }

    /// A job the start check stopped: its own step failed, the later ones were skipped.
    fn start_check_job(id: u64) -> serde_json::Value {
        let at = "2026-12-18T03:10:01Z";
        let step = |name: &str, number: u64, conclusion: &str| json!({"name": name, "number": number, "conclusion": conclusion, "started_at": at, "completed_at": at});
        json!({"id": id, "name": "ui", "conclusion": "failure", "steps": [step("Set up job", 1, "success"), step("Start check", 2, "failure"), step("Build", 3, "skipped")]})
    }

    const START_CHECK_LOG: &str = "2026-12-18T03:10:01.0Z start-check: net FAILED (0.0 s): shares the host network\n2026-12-18T03:10:01.1Z ::error::infra: start check failed: net: shares the host network. Next step: recreate the containers\n";

    #[test]
    fn an_earlier_attempts_stopped_start_check_is_accepted_once_that_jobs_rerun_passed_and_not_otherwise() {
        green::take_notices();
        let mut f = rerun_of_ui(start_check_job(11), Some(Ok(START_CHECK_LOG)));
        deciding(&mut f, json!({"id": 12, "name": "ui", "conclusion": "success", "steps": []}));
        assert_eq!(ask(&mut f), Verdict::Green { run: 5 });
        let notes = green::take_notices();
        assert!(
            notes.iter().any(|n| n.contains("\"ui\"")
                && n.contains("attempt 1")
                && n.contains(super::super::infra::START_CHECK_WHAT)
                && n.contains("attempt 2 passed")),
            "{notes:?}"
        );
        // Positive control (ER-33): without that job passing in the later attempt the run is not green.
        for later in [json!(null), json!({"id": 12, "name": "ui", "conclusion": "skipped", "steps": []})] {
            let mut f = rerun_of_ui(start_check_job(11), Some(Ok(START_CHECK_LOG)));
            deciding(&mut f, later.clone());
            assert!(!matches!(ask(&mut f), Verdict::Green { .. }), "{later}");
        }
        // Nor is it red when the server does not say how that attempt ended.
        let mut f = rerun_of_ui(start_check_job(11), Some(Ok(START_CHECK_LOG)));
        f.error(&format!("{API}/runs/5/jobs?limit=50&page=1"), "curl exited with 22: 500");
        let run = RunInfo::from_json(&rerun(main_push(5, "success"), 2));
        let got = read_earlier(&mut Client::new(&mut f, "https://gitea.invalid", "decryp7/paddock", "t"), &run);
        assert!(matches!(&got, Earlier::Unknown(why) if why.contains("500")), "{got:?}");
    }

    /// The same for the audit that did not reach its server (roadmap 1815). Its result record says "failure", which is true and not in the way.
    #[test]
    fn an_earlier_attempts_audit_without_its_server_is_accepted_once_that_jobs_rerun_passed_and_not_otherwise() {
        let audit = super::super::infra::AUDIT_STEP;
        let log = format!(
            "2026-12-26T13:55:15.7Z ::error::{}, and found nothing else.\n",
            crate::audit::NOT_REACHED
        );
        let at = "2026-12-26T13:55:01Z";
        let job = json!({"id": 11, "name": "ui", "conclusion": "failure",
            "steps": [{"name": audit, "number": 1, "conclusion": "failure", "started_at": at, "completed_at": at}]});
        for (later, green) in [("success", true), ("failure", false), ("skipped", false)] {
            let mut f = rerun_of_ui(job.clone(), Some(Ok(&log)));
            serve_record(&mut f, API, 7, &ui_record("failure", &[(audit, "failure")]));
            deciding(&mut f, json!({"id": 12, "name": "ui", "conclusion": later, "steps": []}));
            let v = ask(&mut f);
            assert_eq!(v == Verdict::Green { run: 5 }, green, "{later}: {v:?}");
        }
    }

    /// Run 5's own job list (its deciding attempt): the plan and conformance jobs [`server`] serves, and `ui` when it is not null.
    fn deciding(f: &mut Fake, ui: serde_json::Value) {
        let mut jobs = vec![
            json!({"id": 5005, "name": "plan (affected projects)", "conclusion": "success"}),
            json!({"id": 6005, "name": "conformance (checks, release scripts)", "conclusion": "success"}),
        ];
        if !ui.is_null() {
            jobs.push(ui);
        }
        f.json(
            &format!("{API}/runs/5/jobs?limit=50&page=1"),
            json!({"total_count": jobs.len(), "jobs": jobs}),
        );
    }

    #[test]
    fn an_earlier_attempts_state_mismatch_is_accepted_once_that_jobs_rerun_passed() {
        // User decision 388: Gitea marked the job failed against its own log (here: no log, no step that ran) and no result record proves
        // it, so the first attempt alone proves nothing; the rerun of that job in attempt 2 passed, so the run is green, with one notice.
        green::take_notices();
        let mut f = rerun_of_ui(never_ran_job(11), None);
        deciding(&mut f, json!({"id": 12, "name": "ui", "conclusion": "success", "steps": []}));
        assert_eq!(ask(&mut f), Verdict::Green { run: 5 });
        let notes = green::take_notices();
        assert!(
            notes.iter().any(|n| n.contains("\"ui\"")
                && n.contains("attempt 1")
                && n.contains(super::super::infra::STATE_MISMATCH_WHAT)
                && n.contains("attempt 2 passed")),
            "{notes:?}"
        );
        // Positive control (ER-33): without that job passing in the later attempt it is not measured, named as the mismatch with the
        // rerun of that job alone as the next step, never a pass.
        for later in [json!(null), json!({"id": 12, "name": "ui", "conclusion": "skipped", "steps": []})] {
            let mut f = rerun_of_ui(never_ran_job(11), None);
            deciding(&mut f, later.clone());
            let v = ask(&mut f);
            assert!(
                matches!(&v, Verdict::NotMeasured(w) if w.contains(super::super::infra::STATE_MISMATCH_WHAT) && w.contains("rerun that job alone")),
                "{later}: {v:?}"
            );
        }
        // A real failure in the same attempt stays red, whatever the later attempt shows.
        let failing_log = "Job: ui\nFailure - Main step 1\nCleaning up container for job ui\n";
        let mut f = rerun_of_ui(failed_job(11, &["success", "failure"]), Some(Ok(failing_log)));
        deciding(&mut f, json!({"id": 12, "name": "ui", "conclusion": "success", "steps": []}));
        assert!(matches!(ask(&mut f), Verdict::Red { run: Some(5), .. }));
    }

    #[test]
    fn a_first_attempt_whose_log_is_lost_is_proven_by_the_jobs_own_record_and_a_record_that_fails_is_red() {
        // Run 9502's `quick checks`: every step failed in one second and the server had no log. With the job's own record it is a lost report.
        green::take_notices();
        let mut f = rerun_of_ui(failed_job(11, &["failure", "failure"]), None);
        serve_record(&mut f, API, 7, &ui_record("success", &[("build", "success")]));
        assert_eq!(ask(&mut f), Verdict::Green { run: 5 });
        let notes = green::take_notices();
        assert!(
            notes
                .iter()
                .any(|n| n.contains("\"ui\"") && n.contains("attempt 1") && n.contains("result record") && n.contains("report lost")),
            "{notes:?}"
        );
        // The record shows a failing step: the rerun hid a failure.
        let mut f = rerun_of_ui(failed_job(11, &["failure"]), None);
        serve_record(&mut f, API, 7, &ui_record("success", &[("tests", "failure")]));
        let v = ask(&mut f);
        assert!(
            matches!(&v, Verdict::Red { run: Some(5), reason } if reason.contains("rerun") && reason.contains("tests")),
            "{v:?}"
        );
        // No record, or one that cannot be read: not measured, never a pass (ER-33).
        let v = ask(&mut rerun_of_ui(failed_job(11, &["failure"]), None));
        assert!(matches!(&v, Verdict::NotMeasured(w) if w.contains("result record")), "{v:?}");
        let mut f = rerun_of_ui(failed_job(11, &["failure"]), None);
        f.error(
            &format!("{API}/runs/5/artifacts?name=job-record-ui-a1&limit=50&page=1"),
            "curl exited with 22: error: 500",
        );
        assert!(matches!(ask(&mut f), Verdict::NotMeasured(_)));
        // The server's step records show a failing step and the log stops at the container clean-up without `Job succeeded`: not Gitea's state
        // disagreeing with the log (runs 10149 and 9280 end `Job succeeded`; user decision 388 (2026-12-12) over 137), so the failure is red
        // and a record is not asked.
        let mut f = rerun_of_ui(failed_job(11, &["success", "failure"]), Some(Ok(LOST_LOG)));
        serve_record(&mut f, API, 7, &ui_record("success", &[]));
        let v = ask(&mut f);
        assert!(
            matches!(&v, Verdict::Red { run: Some(5), reason } if reason.contains("rerun")),
            "{v:?}"
        );
        assert!(f.requested().iter().all(|u| !u.contains("/artifacts")), "{:?}", f.requested());
    }

    #[test]
    fn a_log_that_contradicts_the_steps_or_stops_early_still_blocks() {
        for log in [
            "Job: ui\nFailure - Main ./dev ci run ui\nCleaning up container for job ui\n",
            "Job: ui\nJob failed\nCleaning up container for job ui\n",
            "Job: ui\nSuccess - Post actions/checkout@v4\n",
            "",
        ] {
            let v = ask(&mut rerun_of_ui(failed_job(11, &["success"]), Some(Ok(log))));
            assert!(matches!(v, Verdict::Red { run: Some(5), .. }), "{log:?}: {v:?}");
        }
    }

    #[test]
    fn an_error_annotation_printed_by_a_passing_tests_output_does_not_disprove_the_steps() {
        // Run 9388's log holds `::error::ci-image/Dockerfile: svg-drift: ...`, the expected output of a passing test.
        let log = format!("2026-11-28T06:30:00.1Z ::error::ci-image/Dockerfile: svg-drift: draw.io drifted\n{LOST_LOG}");
        assert_eq!(
            ask(&mut rerun_of_ui(failed_job(11, &["success"]), Some(Ok(&log)))),
            Verdict::Green { run: 5 }
        );
    }

    #[test]
    fn an_unreadable_or_missing_first_attempt_log_is_not_measured_never_a_pass() {
        for log in [Some(Err("curl exited with 28: timed out")), None] {
            let v = ask(&mut rerun_of_ui(failed_job(11, &["success"]), log));
            assert!(matches!(v, Verdict::NotMeasured(_)), "{log:?}: {v:?}");
            assert_eq!(code(&v), 6);
        }
    }

    #[test]
    fn one_unproven_job_among_proven_ones_blocks_the_run() {
        let mut f = server(vec![rerun(main_push(5, "success"), 2)], &[]);
        attempt(
            &mut f,
            5,
            1,
            json!([failed_job(11, &["success"]), failed_job(12, &["success", "failure"])]),
        );
        f.log(11, LOST_LOG);
        f.log(12, "Job: ui\nFailure - Main step 1\nCleaning up container for job ui\n");
        assert!(matches!(ask(&mut f), Verdict::Red { run: Some(5), .. }));
    }

    #[test]
    fn only_a_push_event_on_main_is_full_without_a_log_and_only_this_commit_and_workflow_count() {
        // A dispatch whose branch is main is not a push: its plan job decides (here: partial).
        let on_main = run(7, "ci.yml@refs/heads/main", "workflow_dispatch", "main", "completed", "success");
        let v = ask(&mut server(vec![on_main], &[(7, 70, Some(run_scope::TEST_PARTIAL))]));
        assert_eq!(code(&v), 5, "{v:?}");
        // A green run of another commit in the list does not count.
        let mut other = main_push(8, "success");
        other["head_sha"] = json!("f".repeat(40));
        assert_eq!(code(&ask(&mut server(vec![other], &[]))), 6);
    }

    #[test]
    fn a_job_list_error_is_unknown_not_partial_and_no_plan_job_is_never_full() {
        let runs = vec![main_push(4, "success"), dispatch(9, "success")];
        // No job list for the newer run (404): it might be the full one.
        assert_eq!(code(&ask(&mut server(runs.clone(), &[]))), 6);
        // A server error on the job list is the same: not measured, never partial.
        let mut f = server(runs.clone(), &[]);
        f.error(&format!("{API}/runs/9/jobs?limit=50&page=1"), "curl exited with 22: error: 500");
        assert_eq!(code(&ask(&mut f)), 6);
        // A job list without a plan job is partial: the older green main push decides.
        let mut f = server(runs.clone(), &[]);
        f.json(
            &format!("{API}/runs/9/jobs?limit=50&page=1"),
            json!({"total_count": 1, "jobs": [{"id": 1, "name": "tests", "conclusion": "success"}]}),
        );
        assert_eq!(ask(&mut f), Verdict::Green { run: 4 });
        let mut f = server(vec![dispatch(9, "success")], &[]);
        f.json(
            &format!("{API}/runs/9/jobs?limit=50&page=1"),
            json!({"total_count": 1, "jobs": [{"id": 1, "name": "tests", "conclusion": "success"}]}),
        );
        assert_eq!(code(&ask(&mut f)), 5);
    }

    #[test]
    fn a_full_fourth_page_is_not_measured() {
        let mut f = Fake::default();
        for page in 1..=4 {
            let runs: Vec<_> = (0..50)
                .map(|i| {
                    run(
                        page * 100 + i,
                        "nightly.yml@refs/heads/main",
                        "push",
                        "main",
                        "completed",
                        "success",
                    )
                })
                .collect();
            f.json(
                &format!("{API}/runs?head_sha={SHA}&limit=50&page={page}"),
                json!({"total_count": 400, "workflow_runs": runs}),
            );
        }
        let v = ask(&mut f);
        assert!(matches!(&v, Verdict::NotMeasured(w) if w.contains("more than 200")), "{v:?}");
    }

    /// A repository that knows the commit, standing in for the live one.
    struct Knows(bool);
    impl LiveRepo for Knows {
        fn tree_of(&self, _: &Sha) -> Option<TreeId> {
            self.0.then(|| TreeId::new("t1"))
        }
    }

    #[test]
    fn the_report_names_the_run_the_workflow_and_the_next_step() {
        let r = report(&Verdict::Green { run: 5 }, "ci.yml", SHA, &Knows(true));
        assert_eq!(r.data["verdict"], "green");
        assert_eq!(r.data["run"], 5);
        assert_eq!(r.data["outcome"]["status"], "known-commit");
        assert!(r.text.contains("ci.yml") && r.text.contains(&SHA[..10]), "{}", r.text);
        let r = report(&Verdict::NotMeasured("no run".into()), "ci.yml", SHA, &Knows(true));
        assert_eq!(r.data["verdict"], "not_measured");
        assert_eq!(r.exit, Exit::NotMeasured);
        let r = report(
            &Verdict::Red {
                run: None,
                reason: "only partial runs".into(),
            },
            "ci.yml",
            SHA,
            &Knows(true),
        );
        assert_eq!(r.data["verdict"], "red");
        assert_eq!(r.exit, Exit::Findings);
    }

    /// "Delete the check": a green answer for a commit the repository does not have is not measured, never a pass.
    #[test]
    fn a_green_run_for_a_commit_the_repository_lacks_is_not_measured() {
        let r = report(&Verdict::Green { run: 5 }, "ci.yml", SHA, &Knows(false));
        assert_eq!(r.exit, Exit::NotMeasured);
        assert_eq!(r.data["verdict"], "not_measured");
    }

    /// "Skip the gate": a consumer given this command's exit code alone, or JSON without evidence, or evidence for another commit,
    /// reads not measured.
    #[test]
    fn a_consumer_never_reads_the_exit_code_alone_as_a_pass() {
        let asked = Subject::Commit {
            sha: Sha::new(SHA),
            tree: TreeId::new("t1"),
        };
        for wire in [
            serde_json::json!({}),
            serde_json::json!({"status": "known-commit"}),
            serde_json::json!({"status": "clean"}),
        ] {
            assert!(matches!(Outcome::from_wire(&wire, &asked, true), Outcome::NotMeasured(_)), "{wire}");
        }
        let green = report(&Verdict::Green { run: 5 }, "ci.yml", SHA, &Knows(true)).data["outcome"].clone();
        let other = Subject::Commit {
            sha: Sha::new("ffff"),
            tree: TreeId::new("t1"),
        };
        assert!(matches!(Outcome::from_wire(&green, &other, true), Outcome::NotMeasured(_)));
        assert!(matches!(Outcome::from_wire(&green, &asked, false), Outcome::NotMeasured(_)));
        assert!(matches!(Outcome::from_wire(&green, &asked, true), Outcome::KnownCommit(_)));
    }
    /// A ci.yml declaration of a run that ran `jobs` of `need_jobs` with the WebKit engine, as `ci_scope` would write it.
    fn declared_line(ran_jobs: &[&str], need_jobs: &[&str]) -> String {
        let scope = |jobs: &[&str]| run_scope::Scope {
            jobs: jobs.iter().map(|j| j.to_string()).collect(),
            engines: ["chromium", "webkit"].map(String::from).into(),
            apps: Default::default(),
            whole: true,
            os_full: true,
            ..Default::default()
        };
        format!(
            "{}\n",
            run_scope::ci_scope(scope(ran_jobs), false, scope(need_jobs), true)
                .with_expected(run_scope::test_names(ran_jobs))
                .line()
        )
    }

    /// Run 5 (a push to main) with the plan log `log` and these jobs besides its plan job: `(id, name, conclusion)`.
    fn push_with_jobs(log: &str, jobs: &[(u64, &str, &str)]) -> Fake {
        let mut f = server(vec![main_push(5, "success")], &[(5, 50, Some(log))]);
        let mut list = vec![json!({"id": 50, "name": "plan (affected projects)", "conclusion": "success"})];
        list.extend(jobs.iter().map(|(id, n, c)| json!({"id": id, "name": n, "conclusion": c})));
        f.json(
            &format!("{API}/runs/5/jobs?limit=50&page=1"),
            json!({"total_count": list.len(), "jobs": list}),
        );
        f
    }

    #[test]
    fn a_declared_job_that_was_skipped_is_partial_dropping_the_webkit_output_is_not_green() {
        // The run declares WebKit (jobs `e2e` and `e2e-webkit`). With the planner's `webkit` output dropped the e2e-webkit job is
        // skipped, and a green run must not stand for a scope it did not run (as GitHub's required checks: a skipped one blocks).
        let line = declared_line(&["conformance", "e2e", "e2e-webkit"], &["conformance", "e2e", "e2e-webkit"]);
        let jobs = |webkit: &'static str| {
            [
                (51, "conformance (checks, release scripts)", "success"),
                (52, "reference apps (shard 1/2)", "success"),
                (53, "reference apps (shard 2/2)", "success"),
                (54, "reference apps in WebKit (macOS)", webkit),
            ]
        };
        // Positive control: every declared job succeeded.
        assert_eq!(ask(&mut push_with_jobs(&line, &jobs("success"))), Verdict::Green { run: 5 });
        let skipped = ask(&mut push_with_jobs(&line, &jobs("skipped")));
        assert!(
            matches!(&skipped, Verdict::Red { run: Some(5), reason } if reason.contains("e2e-webkit") && reason.contains("skipped")),
            "{skipped:?}"
        );
        assert_eq!(code(&skipped), 5);
        // Cancelled is the same; a failed job is the run's own red, not a partial scope.
        assert!(matches!(
            ask(&mut push_with_jobs(&line, &jobs("cancelled"))),
            Verdict::Red { run: Some(5), .. }
        ));
        let failed_run = {
            let mut f = push_with_jobs(&line, &jobs("failure"));
            f.json(
                &format!("{API}/runs?head_sha={SHA}&limit=50&page=1"),
                json!({"total_count": 1, "workflow_runs": [main_push(5, "failure")]}),
            );
            f
        };
        // The failed job's log is read (green.rs): one that is no test report is a failed step, red; none at all is not measured.
        let mut with_log = failed_run;
        with_log.log(54, "error: the WebKit step failed\n");
        assert!(matches!(ask(&mut with_log), Verdict::Red { run: Some(5), .. }));
        let mut no_log = push_with_jobs(&line, &jobs("failure"));
        no_log.json(
            &format!("{API}/runs?head_sha={SHA}&limit=50&page=1"),
            json!({"total_count": 1, "workflow_runs": [main_push(5, "failure")]}),
        );
        assert!(matches!(ask(&mut no_log), Verdict::NotMeasured(_)));
    }

    #[test]
    fn a_declared_job_with_no_job_of_its_name_is_not_measured() {
        let line = declared_line(&["conformance", "e2e-webkit"], &["conformance", "e2e-webkit"]);
        let v = ask(&mut push_with_jobs(
            &line,
            &[(51, "conformance (checks, release scripts)", "success")],
        ));
        assert!(matches!(&v, Verdict::NotMeasured(why) if why.contains("e2e-webkit")), "{v:?}");
        assert_eq!(code(&v), 6);
    }

    #[test]
    fn a_push_whose_declared_need_is_empty_is_partial_and_names_the_last_fully_tested_commit() {
        // Nothing declared needed nothing proves nothing. It is partial like any other, and the refusal names the commit to tag.
        let e = "e".repeat(40);
        let mut earlier = main_push(6, "success");
        earlier["head_sha"] = json!(e);
        let empty = declared_line(&[], &[]);
        let mut f = push_with_jobs(&empty, &[]);
        f.json(
            &format!("{API}/runs?limit=50&page=1"),
            json!({"total_count": 2, "workflow_runs": [main_push(5, "success"), earlier.clone()]}),
        );
        f.json(
            &format!("{API}/runs?head_sha={e}&limit=50&page=1"),
            json!({"total_count": 1, "workflow_runs": [earlier]}),
        );
        f.json(
            &format!("{API}/runs/6/jobs?limit=50&page=1"),
            json!({"total_count": 2, "jobs": [
                {"id": 60, "name": "plan (affected projects)", "conclusion": "success"},
                {"id": 61, "name": "conformance (checks, release scripts)", "conclusion": "success"}]}),
        );
        f.log(60, run_scope::TEST_COMPLETE);
        let v = ask(&mut f);
        assert!(
            matches!(&v, Verdict::Red { run: None, reason } if reason.contains("empty") && reason.contains("the last commit of main with a complete green run of its own diff is") && reason.contains(&e)),
            "{v:?}"
        );
        assert_eq!(code(&v), 5);
    }

    const JOBS_8610: &str = include_str!("../../tests/ci-runs/run-8610-jobs.json");
    const CRATE_FLAKY: &str = include_str!("../../tests/ci-runs/nextest-run8610-crate-flaky-only.log");

    /// Run 9 of this commit with the real jobs of train 19's run 8610 (scrubbed; ids as in the fixture): the plan job (44709) logs
    /// a complete scope, the crate job (44761) failed with only a FLAKY test.
    fn run_8610(conclusion: &str) -> Fake {
        let plan = run_scope::test_complete_8610();
        let mut f = server(vec![dispatch(9, conclusion)], &[(9, 44709, Some(plan.as_str()))]);
        f.json(
            &format!("{API}/runs/9/jobs?limit=50&page=1"),
            serde_json::from_str(JOBS_8610).unwrap(),
        );
        f.log(44761, CRATE_FLAKY);
        f.log(44768, include_str!("../../tests/ci-runs/nextest-run8610-app-gates-flaky-only.log"));
        f
    }

    fn ask_touching(f: &mut Fake, flags: &[&str]) -> Verdict {
        let t = Touched {
            flags: flags.iter().map(|a| a.to_string()).collect(),
            ..Touched::default()
        };
        let mut c = Client::new(f, "https://gitea.invalid", "decryp7/paddock", "t");
        verdict_with_touched(&mut c, "ci.yml", SHA, None, &mut |_| Vec::new(), &mut |_, _| Some(t.clone()))
    }

    #[test]
    fn a_failed_full_run_with_only_untouched_flaky_failures_is_green_with_fix_items_and_a_tag_gets_exit_5() {
        // The 8610 shape from its real job records and log, read through the verdict.
        let mut f = run_8610("failure");
        let v = ask_touching(&mut f, &[]);
        assert!(
            matches!(&v, Verdict::GreenWithFixItems { run: 9, items } if items.len() == 2 && items.iter().any(|i| i.job_id == 44761) && items.iter().any(|i| i.job_id == 44768)),
            "{v:?}"
        );
        assert_eq!(code(&v), 5, "a tag needs a run without fix items");
        assert!(report(&v, "ci.yml", SHA, &Knows(true)).text.contains("green with 2 fix items"));
        let v = ask_touching(&mut f, &["crates"]);
        assert!(
            matches!(&v, Verdict::Red { run: Some(9), reason } if reason.contains("reached")),
            "{v:?}"
        );
    }

    #[test]
    fn green_with_fix_items_is_landable_for_a_landing_and_never_for_a_tag() {
        let mut f = run_8610("failure");
        let v = ask_touching(&mut f, &[]);
        assert!(matches!(v, Verdict::GreenWithFixItems { .. }), "{v:?}");
        // The landing: exit 0, adopted as evidence of the commit, the FLAKY tests listed.
        let landing = report_for(&v, "ci.yml", SHA, &Knows(true), true);
        assert_eq!(landing.exit, Exit::Ok, "{}", landing.text);
        assert_eq!(landing.data["verdict"], "green_with_fix_items_landable");
        assert_eq!(landing.data["outcome"]["status"], "known-commit");
        assert_eq!(landing.data["fix_items"].as_array().map(Vec::len), Some(2));
        assert!(
            landing.text.contains("landable") && landing.text.contains("44761"),
            "{}",
            landing.text
        );
        // The tag path and the default stay strict (ER-15): exit 5, and a failing finding.
        let strict = report(&v, "ci.yml", SHA, &Knows(true));
        assert_eq!(strict.exit, Exit::Findings, "{}", strict.text);
        assert_eq!(strict.data["outcome"]["status"], "findings");
        assert!(strict.text.contains("a tag needs none"), "{}", strict.text);
        // A landing on a commit the repository lacks is not measured: landable evidence is adopted like green.
        assert_eq!(report_for(&v, "ci.yml", SHA, &Knows(false), true).exit, Exit::NotMeasured);
        // Positive control: red and not measured are never landable.
        let red = Verdict::Red {
            run: Some(9),
            reason: "x".into(),
        };
        assert_eq!(report_for(&red, "ci.yml", SHA, &Knows(true), true).exit, Exit::Findings);
        assert_eq!(
            report_for(&Verdict::NotMeasured("x".into()), "ci.yml", SHA, &Knows(true), true).exit,
            Exit::NotMeasured
        );
    }

    #[test]
    fn a_verdict_reads_a_runs_jobs_once_and_the_first_parent_history_only_for_its_hint() {
        // P2-1 and P2-2: the jobs read to find the mode are the ones graded (no second fetch), and a green or graded verdict starts no
        // git (the history is read only when no run is full and the hint is asked).
        let mut f = run_8610("failure");
        let asked = std::cell::Cell::new(0);
        let v = {
            let mut c = Client::new(&mut f, "https://gitea.invalid", "decryp7/paddock", "t");
            verdict_with_touched(
                &mut c,
                "ci.yml",
                SHA,
                None,
                &mut |_| {
                    asked.set(asked.get() + 1);
                    Vec::new()
                },
                &mut |_, _| Some(Touched::default()),
            )
        };
        assert!(matches!(v, Verdict::GreenWithFixItems { .. }), "{v:?}");
        assert_eq!(asked.get(), 0, "no git for a verdict that is decided");
        let job_lists = f.requested().iter().filter(|u| u.contains("/runs/9/jobs?")).count();
        assert_eq!(job_lists, 1, "{:?}", f.requested());
        // Positive control: a verdict with no full run asks for the hint once.
        let mut f = run_8610("cancelled");
        let mut c = Client::new(&mut f, "https://gitea.invalid", "decryp7/paddock", "t");
        let v = verdict_with_touched(
            &mut c,
            "ci.yml",
            SHA,
            None,
            &mut |_| {
                asked.set(asked.get() + 1);
                Vec::new()
            },
            &mut |_, _| Some(Touched::default()),
        );
        assert!(matches!(v, Verdict::Red { run: None, .. }), "{v:?}");
        assert_eq!(asked.get(), 1);
    }

    #[test]
    fn a_run_whose_plan_logged_only_the_old_line_is_not_green_the_declared_scope_decides() {
        // Decision 932 of 2026-12-23: the declared scope decides for every producer. A run whose plan logged only the old line
        // (`plan verdict: complete=true`) declared no scope, so it is not a complete run; the same run with a complete scope is green.
        let ask = |plan: &str| {
            let mut f = server(vec![main_push(5, "success")], &[(5, 50, Some(plan))]);
            let mut c = Client::new(&mut f, "https://gitea.invalid", "decryp7/paddock", "t");
            verdict_at(&mut c, "ci.yml", SHA, std::path::Path::new("."))
        };
        let v = ask("plan verdict: complete=true\n");
        assert!(
            matches!(v, Verdict::Red { run: None, .. }),
            "the old line alone decides nothing: {v:?}"
        );
        let complete = format!("{}plan verdict: complete=true\n", run_scope::TEST_COMPLETE);
        assert_eq!(
            ask(&complete),
            Verdict::Green { run: 5 },
            "positive control: a declared complete scope"
        );
    }

    #[test]
    fn a_newer_failed_full_run_with_a_skipped_declared_job_is_not_passed_over_for_an_older_green_run() {
        // P1 of review round 2 (ER-15): the older push run is complete and green; the newer train run failed with only a FLAKY test and
        // a declared job (conformance) was skipped. The newest full run decides, so the commit is not green and no tag passes.
        {
            let plan = format!("{}plan verdict: complete=true\n", run_scope::TEST_COMPLETE);
            let mut f = server(
                vec![dispatch(9, "failure"), main_push(4, "success")],
                &[(9, 44709, Some(plan.as_str()))],
            );
            let mut jobs: serde_json::Value = serde_json::from_str(JOBS_8610).unwrap();
            for j in jobs["jobs"].as_array_mut().unwrap() {
                if j["name"].as_str().unwrap().starts_with("conformance") {
                    j["conclusion"] = json!("skipped");
                }
            }
            f.json(&format!("{API}/runs/9/jobs?limit=50&page=1"), jobs);
            f.log(44761, CRATE_FLAKY);
            f.log(44768, include_str!("../../tests/ci-runs/nextest-run8610-app-gates-flaky-only.log"));
            let mut c = Client::new(&mut f, "https://gitea.invalid", "decryp7/paddock", "t");
            let v = verdict_with_touched(&mut c, "ci.yml", SHA, None, &mut |_| Vec::new(), &mut |_, _| {
                Some(Touched::default())
            });
            assert!(!matches!(v, Verdict::Green { .. } | Verdict::GreenWithFixItems { .. }), "{v:?}");
            assert!(matches!(&v, Verdict::Red { run: Some(9), .. }), "{v:?}");
            assert_eq!(code(&v), 5);
        }
    }

    #[test]
    fn a_cancelled_full_run_with_a_flaky_only_failed_job_is_never_green_with_fix_items() {
        // P1-2: the verdict grades through green::grade_run, so a cancelled run (Partial x NotMeasured) cannot reach the failure
        // grading, however its failed job's log reads.
        let mut f = run_8610("cancelled");
        let v = ask_touching(&mut f, &[]);
        assert!(
            matches!(&v, Verdict::Red { run: None, reason } if reason.contains("cancelled")),
            "{v:?}"
        );
        // The same through the push reuse: it runs the commit.
        let mut f = run_8610("cancelled");
        let mut c = Client::new(&mut f, "https://gitea.invalid", "decryp7/paddock", "t");
        let d = crate::ci_runs::reuse::decide_with_touched(
            &mut c,
            "ci.yml",
            SHA,
            None,
            &mut |_| Vec::new(),
            &mut |_, _| Some(Touched::default()),
            &mut |_, _| false,
        );
        assert!(matches!(d, crate::ci_runs::reuse::Reuse::Run(_)), "{d:?}");
    }

    // ---- `trial`: the member's own run on `trial/<branch>` ----

    const MEMBER: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const TRIAL_HEAD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn trial_run(id: u64, head: &str, status: &str, conclusion: &str) -> serde_json::Value {
        json!({"id": id, "path": "ci.yml@refs/heads/trial/feat/x", "event": "workflow_dispatch", "head_branch": "trial/feat/x",
               "status": status, "conclusion": conclusion, "head_sha": head, "created_at": "2026-11-26T00:00:00Z"})
    }

    /// A fake server: the dispatch runs (newest first) and, for each trial commit, its parents.
    fn trial_server(runs: Vec<serde_json::Value>, commits: &[(&str, &str)]) -> Fake {
        let mut f = Fake::default();
        f.json(
            &format!("{API}/runs?event=workflow_dispatch&limit=50&page=1"),
            json!({"total_count": runs.len(), "workflow_runs": runs}),
        );
        for (sha, second) in commits {
            f.json(
                &format!("https://gitea.invalid/api/v1/repos/decryp7/paddock/git/commits/{sha}"),
                json!({"parents": [{"sha": "train-tip"}, {"sha": second}]}),
            );
        }
        f
    }

    /// A cancelled run keeps the red that it had shown (11278). A test that passed its second try is no real red (10276), and neither is a job
    /// that failed because the run was stopped (12992).
    #[test]
    fn a_cancelled_trial_with_a_real_red_job_is_red() {
        let state = |shape: &str, run: u64| {
            let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/runs")
                .join(shape);
            let of: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(dir.join(format!("run-{run}.json"))).unwrap()).unwrap();
            let mut f = Fake::from_dir(&dir, "example/paddock");
            let mut c = Client::new(&mut f, "https://gitea.invalid", "example/paddock", "t");
            state_of(&mut c, &RunInfo::from_json(&of), &[], &mut |_, _| None)
        };
        let red = state("landing-stopped-on-a-red", 11278);
        assert!(
            matches!(&red, Trial::Red { run: 11278, reason } if reason.contains("first real red")),
            "{red:?}"
        );
        for (shape, run) in [("trial-stopped-after-a-flaky-test", 10276), ("stopped-without-a-red", 12992)] {
            let none = state(shape, run);
            assert!(
                matches!(&none, Trial::NotMeasured(why) if why.contains("proves nothing")),
                "{none:?}"
            );
        }
    }

    fn ask_trial(f: &mut Fake) -> Trial {
        let mut c = Client::new(f, "https://gitea.invalid", "decryp7/paddock", "t");
        trial(&mut c, "ci.yml", "feat/x", MEMBER)
    }

    /// The jobs and plan log of trial run `run`: the plan job logs `plan_log`, and the one job the line expects ends `conformance`.
    fn trial_scope(f: &mut Fake, run: u64, plan_log: &str, conformance: &str) {
        f.json(
            &format!("{API}/runs/{run}/jobs?limit=50&page=1"),
            json!({"total_count": 2, "jobs": [
                {"id": run + 100, "name": "plan (affected projects)", "conclusion": "success"},
                {"id": run + 200, "name": "conformance (checks, release scripts)", "conclusion": conformance,
                 "steps": [{"name": "checks", "number": 1, "conclusion": "success"}]}]}),
        );
        f.log(run + 100, plan_log);
    }

    /// A trial run `9` of the 8610 shape (its real job records and flaky-only logs) that the server marks failed: the plan declares the
    /// complete scope, so every job it expects is there, and the failed jobs hold only FLAKY tests (each failed once, passed its retry).
    fn flaky_only_trial() -> Fake {
        let mut f = trial_server(vec![trial_run(9, TRIAL_HEAD, "completed", "failure")], &[(TRIAL_HEAD, MEMBER)]);
        f.json(
            &format!("{API}/runs/9/jobs?limit=50&page=1"),
            serde_json::from_str(JOBS_8610).unwrap(),
        );
        // Each job that the server calls green has a log that ends.
        let jobs: serde_json::Value = serde_json::from_str(JOBS_8610).unwrap();
        for job in jobs["jobs"].as_array().unwrap().iter().filter(|j| j["conclusion"] == "success") {
            f.log(job["id"].as_u64().unwrap(), "Job: x\nCleaning up container for job x\n");
        }
        f.log(
            44709,
            &format!("{}\nCleaning up container for job x\n", run_scope::test_complete_8610()),
        );
        f.log(44761, CRATE_FLAKY);
        f.log(44768, include_str!("../../tests/ci-runs/nextest-run8610-app-gates-flaky-only.log"));
        f
    }

    fn grade_trial(f: &mut Fake, only_run: Option<u64>, t: Option<Touched>) -> Trial {
        let mut c = Client::new(f, "https://gitea.invalid", "decryp7/paddock", "t");
        trial_touching(&mut c, "ci.yml", "feat/x", MEMBER, &[], only_run, &mut |_, _| t.clone())
    }

    #[test]
    fn a_trial_whose_only_failures_are_flaky_tests_blocks_only_where_the_plan_reaches_them() {
        // ER-12 (decision 96): the trial grades like the landing verdict. A FLAKY test of a project the plan did not reach lands.
        let mut f = flaky_only_trial();
        let t = grade_trial(&mut f, None, Some(Touched::default()));
        assert_eq!(
            t,
            Trial::Green { run: 9 },
            "an untouched flaky test must not make the trial red: {t:?}"
        );
        // A job that left out its later steps shows nothing of them (roadmap 1994, review 960).
        let mut f = flaky_only_trial();
        let end = format!(
            "{}\n::group::{}\n{}",
            CRATE_FLAKY.trim_end(),
            crate::job_end::RECORD_STEP,
            crate::job_end::line(true)
        );
        f.log(44761, &end);
        let t = grade_trial(&mut f, None, Some(Touched::default()));
        assert!(matches!(&t, Trial::NotMeasured(w) if w.contains("ended early")), "{t:?}");
        // Nor does a job that the server calls green (the landing verdict's own reading, `job_record::finished`).
        let mut f = flaky_only_trial();
        let jobs: serde_json::Value = serde_json::from_str(JOBS_8610).unwrap();
        let mut all = jobs["jobs"].as_array().unwrap().iter();
        let green = all.find(|j| j["conclusion"] == "success" && j["id"] != 44709).unwrap()["id"]
            .as_u64()
            .unwrap();
        let end = format!(
            "Job: x\n::group::{}\n{}Cleaning up container for job x\n",
            crate::job_end::RECORD_STEP,
            crate::job_end::line(true)
        );
        f.log(green, &end);
        let t = grade_trial(&mut f, None, Some(Touched::default()));
        assert!(matches!(&t, Trial::NotMeasured(w) if w.contains("ended early")), "{t:?}");
        // The same failures in a project the plan reached are the change's own: red.
        let reached = Touched {
            flags: ["crates", "ui"].iter().map(|a| a.to_string()).collect(),
            all: true,
            ..Touched::default()
        };
        let mut f = flaky_only_trial();
        let t = grade_trial(&mut f, None, Some(reached));
        assert!(matches!(t, Trial::Red { run: 9, .. }), "{t:?}");
        // The plan cannot be read: a FLAKY test is not measured, never untouched (ER-33).
        let mut f = flaky_only_trial();
        let t = grade_trial(&mut f, None, None);
        assert!(matches!(t, Trial::NotMeasured(_)), "{t:?}");
    }

    /// A green trial `9` whose plan job's log was cut short by the server (the run 10253 shape: it ends after the checkout step).
    fn green_trial_with_cut_plan_log() -> Fake {
        let mut f = trial_server(vec![trial_run(9, TRIAL_HEAD, "completed", "success")], &[(TRIAL_HEAD, MEMBER)]);
        trial_scope(&mut f, 9, "Fetching the repository\n[command]/usr/bin/git fetch\n", "success");
        f
    }

    #[test]
    fn a_trial_whose_plan_log_was_cut_short_reads_its_scope_from_the_plan_record() {
        // Run 10253: green, 32 jobs, but 7.8 KB of the plan job's log. The plan also keeps its scope line in the `plan-record`
        // artifact (ci_runs::artifact::save_scope); the trial reads it there before giving up.
        let mut f = green_trial_with_cut_plan_log();
        let record = serde_json::json!({"scope": run_scope::TEST_COMPLETE.trim_end()});
        f.json(
            &format!("{API}/runs/9/artifacts?name=plan-record&limit=50&page=1"),
            json!({"total_count": 1, "artifacts": [{"id": 77, "name": "plan-record", "expired": false}]}),
        );
        f.zip(
            &format!("{API}/artifacts/77/zip"),
            crate::ci_runs::testutil::zip_of("record.json", record.to_string().as_bytes(), true),
        );
        assert_eq!(grade_trial(&mut f, None, Some(Touched::default())), Trial::Green { run: 9 });
        // Neither place has it: not measured, never green (ER-33).
        let mut f = green_trial_with_cut_plan_log();
        let t = grade_trial(&mut f, None, Some(Touched::default()));
        assert!(matches!(&t, Trial::NotMeasured(why) if why.contains("logged no")), "{t:?}");
        // A record from before the scope was kept there is the same: not measured.
        let mut f = green_trial_with_cut_plan_log();
        let old = serde_json::json!({"version": 1, "commit": MEMBER, "at": 1, "reach": {}, "selected": {}});
        f.json(
            &format!("{API}/runs/9/artifacts?name=plan-record&limit=50&page=1"),
            json!({"total_count": 1, "artifacts": [{"id": 77, "name": "plan-record", "expired": false}]}),
        );
        f.zip(
            &format!("{API}/artifacts/77/zip"),
            crate::ci_runs::testutil::zip_of("record.json", old.to_string().as_bytes(), true),
        );
        let t = grade_trial(&mut f, None, Some(Touched::default()));
        assert!(matches!(&t, Trial::NotMeasured(_)), "{t:?}");
    }

    #[test]
    fn a_trial_run_is_read_by_its_id_when_a_newer_one_exists() {
        let mut f = trial_server(
            vec![
                trial_run(12, TRIAL_HEAD, "completed", "failure"),
                trial_run(9, TRIAL_HEAD, "completed", "success"),
            ],
            &[(TRIAL_HEAD, MEMBER)],
        );
        trial_scope(&mut f, 9, run_scope::TEST_COMPLETE, "success");
        assert_eq!(grade_trial(&mut f, Some(9), Some(Touched::default())), Trial::Green { run: 9 });
    }

    #[test]
    fn a_green_trial_counts_only_when_its_declared_scope_ran() {
        let green = |plan: &str, conformance: &str| {
            let mut f = trial_server(vec![trial_run(9, TRIAL_HEAD, "completed", "success")], &[(TRIAL_HEAD, MEMBER)]);
            trial_scope(&mut f, 9, plan, conformance);
            ask_trial(&mut f)
        };
        assert_eq!(green(run_scope::TEST_COMPLETE, "success"), Trial::Green { run: 9 });
        // A declared job skipped although the run ended green (the shape of run 9167's e2e): red, not a pass.
        assert!(matches!(green(run_scope::TEST_COMPLETE, "skipped"), Trial::Red { run: 9, .. }));
        // A narrowed run is a trial by design: green when every job its own scope line expects ran and passed.
        assert_eq!(green(run_scope::TEST_PARTIAL, "success"), Trial::Green { run: 9 });
        // The narrowed run with an expected job skipped: red.
        assert!(matches!(green(run_scope::TEST_PARTIAL, "skipped"), Trial::Red { run: 9, .. }));
        // A scope line expecting no job: nothing was measured, never a pass (ER-33).
        let empty = run_scope::TEST_PARTIAL.replace(
            "{\"conformance (checks, release scripts)\":{\"job\":\"conformance\",\"leg\":{},\"projects\":[\"conformance\"]}}",
            "{}",
        );
        // Nothing ran either, so `check_ran` alone would pass it.
        let empty = empty.replacen("\"ran\":{\"jobs\":[\"conformance\"]", "\"ran\":{\"jobs\":[]", 1);
        assert_ne!(empty, run_scope::TEST_PARTIAL);
        assert!(matches!(green(&empty, "success"), Trial::NotMeasured(_)));
        // A plan job with no readable scope line: not measured.
        assert!(matches!(green("plan verdict: complete=true\n", "success"), Trial::NotMeasured(_)));
    }

    #[test]
    fn a_finished_trial_of_this_head_is_green_or_red_by_its_conclusion() {
        let mut f = trial_server(vec![trial_run(9, TRIAL_HEAD, "completed", "success")], &[(TRIAL_HEAD, MEMBER)]);
        trial_scope(&mut f, 9, run_scope::TEST_COMPLETE, "success");
        assert_eq!(ask_trial(&mut f), Trial::Green { run: 9 });
        let mut f = trial_server(vec![trial_run(9, TRIAL_HEAD, "completed", "failure")], &[(TRIAL_HEAD, MEMBER)]);
        assert!(matches!(ask_trial(&mut f), Trial::Red { run: 9, .. }));
    }

    /// Positive control (ER-33): a run that is going, one that was cancelled and an unreadable commit are never green.
    #[test]
    fn a_running_cancelled_or_unreadable_trial_is_never_green() {
        let mut f = trial_server(vec![trial_run(9, TRIAL_HEAD, "in_progress", "")], &[(TRIAL_HEAD, MEMBER)]);
        assert_eq!(ask_trial(&mut f), Trial::Running { run: 9 });
        let mut f = trial_server(vec![trial_run(9, TRIAL_HEAD, "completed", "cancelled")], &[(TRIAL_HEAD, MEMBER)]);
        assert!(matches!(ask_trial(&mut f), Trial::NotMeasured(_)));
        let mut f = trial_server(vec![trial_run(9, TRIAL_HEAD, "completed", "success")], &[]);
        f.error(
            &format!("https://gitea.invalid/api/v1/repos/decryp7/paddock/git/commits/{TRIAL_HEAD}"),
            "HTTP 500",
        );
        assert!(matches!(ask_trial(&mut f), Trial::NotMeasured(_)));
    }

    #[test]
    fn a_trial_of_another_head_or_another_branch_is_no_run_and_the_newest_run_of_this_head_decides() {
        // The run is of an older head of the branch (its second parent is not this member's head).
        let mut f = trial_server(
            vec![trial_run(9, TRIAL_HEAD, "completed", "success")],
            &[(TRIAL_HEAD, "cccccccccccccccccccccccccccccccccccccccc")],
        );
        assert_eq!(ask_trial(&mut f), Trial::NoRun);
        let mut other = trial_run(9, TRIAL_HEAD, "completed", "success");
        other["head_branch"] = json!("trial/feat/y");
        assert_eq!(ask_trial(&mut trial_server(vec![other], &[(TRIAL_HEAD, MEMBER)])), Trial::NoRun);
        assert_eq!(ask_trial(&mut trial_server(vec![], &[])), Trial::NoRun);
        // Newest first: a red rerun of the same head decides over an older green.
        let mut f = trial_server(
            vec![
                trial_run(10, TRIAL_HEAD, "completed", "failure"),
                trial_run(9, TRIAL_HEAD, "completed", "success"),
            ],
            &[(TRIAL_HEAD, MEMBER)],
        );
        assert!(matches!(ask_trial(&mut f), Trial::Red { run: 10, .. }));
    }

    const CONF: &str = "conformance (checks, release scripts)";
    const PASSED_LOG: &str = "2026-11-29T10:00:00Z Job: conformance\n2026-11-29T10:01:00Z Cleaning up container for job conformance\n";

    fn conf_record(run: u64, status: &str, steps: &[(&str, &str)]) -> JobRecord {
        JobRecord {
            job: CONF.into(),
            run,
            attempt: 1,
            status: status.into(),
            steps: steps
                .iter()
                .map(|(n, o)| StepResult {
                    name: n.to_string(),
                    outcome: o.to_string(),
                })
                .collect(),
            ended: "2026-11-29T10:00:00Z".into(),
            ended_early: None,
            metrics: None,
        }
    }

    /// Run 5 (a push to main) ended failure; its declared job `conformance` is the failed one.
    fn failed_conformance(log: Option<&str>, record: Option<JobRecord>) -> Fake {
        let line = declared_line(&["conformance"], &["conformance"]);
        let mut f = push_with_jobs(&line, &[(51, CONF, "failure")]);
        f.json(
            &format!("{API}/runs?head_sha={SHA}&limit=50&page=1"),
            json!({"total_count": 1, "workflow_runs": [main_push(5, "failure")]}),
        );
        // The server's steps: all success next to a log that ran clean (run 9501), all failed in one second with no log (run 9502).
        let step = if log.is_some() { "success" } else { "failure" };
        f.json(
            &format!("{API}/runs/5/jobs?limit=50&page=1"),
            json!({"total_count": 2, "jobs": [
                {"id": 50, "name": "plan (affected projects)", "conclusion": "success"},
                {"id": 51, "name": CONF, "conclusion": "failure", "steps": [{"name": "checks", "number": 1, "conclusion": step}]}]}),
        );
        if let Some(l) = log {
            f.log(51, l);
        }
        if let Some(r) = record {
            serve_record(&mut f, API, 7, &r);
        }
        f
    }

    #[test]
    fn a_failed_run_whose_failed_job_lost_its_report_is_green_on_the_jobs_own_record() {
        // Runs 9501 (`ui`: every step green, marked failed after its log ended) and 9502 (`quick checks`: no log): user decision 172.
        for log in [Some(PASSED_LOG), None] {
            green::take_notices();
            let mut f = failed_conformance(log, Some(conf_record(5, "success", &[("tests", "success")])));
            assert_eq!(ask(&mut f), Verdict::Green { run: 5 }, "{log:?}");
            assert_eq!(code(&ask(&mut f)), 0);
            let notes = green::take_notices();
            assert!(
                notes
                    .iter()
                    .any(|n| n.contains(CONF) && n.contains("result record") && n.contains("report lost")),
                "{notes:?}"
            );
        }
    }

    #[test]
    fn a_failed_job_with_a_failing_record_a_missing_record_or_a_failing_log_is_never_green() {
        // The record shows a failing step: red.
        let v = ask(&mut failed_conformance(
            Some(PASSED_LOG),
            Some(conf_record(5, "success", &[("tests", "failure")])),
        ));
        assert!(
            matches!(&v, Verdict::Red { run: Some(5), reason } if reason.contains("tests")),
            "{v:?}"
        );
        let v = ask(&mut failed_conformance(None, Some(conf_record(5, "failure", &[]))));
        assert!(matches!(&v, Verdict::Red { run: Some(5), .. }), "{v:?}");
        // No record: not measured (ER-33), exit 6; a record of another run is no record.
        for record in [None, Some(conf_record(6, "success", &[]))] {
            for log in [Some(PASSED_LOG), None] {
                let v = ask(&mut failed_conformance(log, record.clone()));
                assert!(
                    matches!(&v, Verdict::NotMeasured(w) if w.contains("result record")),
                    "{log:?} {record:?}: {v:?}"
                );
                assert_eq!(code(&v), 6);
            }
        }
        // A log that shows the failure is never overridden by a record, and no result record is read for it (its test results are, user decision 398).
        let log = "Job: conformance\nFailure - Main checks\nCleaning up container for job conformance\n";
        let mut f = failed_conformance(Some(log), Some(conf_record(5, "success", &[("tests", "success")])));
        let v = ask(&mut f);
        assert!(matches!(v, Verdict::Red { run: Some(5), .. }), "{v:?}");
        assert!(f.requested().iter().all(|u| !u.contains("name=job-record")), "{:?}", f.requested());
    }

    #[test]
    fn a_proven_lost_report_does_not_hide_another_job_that_really_failed() {
        let line = declared_line(&["conformance", "e2e-webkit"], &["conformance", "e2e-webkit"]);
        let mut f = push_with_jobs(&line, &[(51, CONF, "failure"), (52, "reference apps in WebKit (macOS)", "failure")]);
        f.json(
            &format!("{API}/runs?head_sha={SHA}&limit=50&page=1"),
            json!({"total_count": 1, "workflow_runs": [main_push(5, "failure")]}),
        );
        f.json(
            &format!("{API}/runs/5/jobs?limit=50&page=1"),
            json!({"total_count": 3, "jobs": [
                {"id": 50, "name": "plan (affected projects)", "conclusion": "success"},
                {"id": 51, "name": CONF, "conclusion": "failure", "steps": [{"name": "checks", "number": 1, "conclusion": "success"}]},
                {"id": 52, "name": "reference apps in WebKit (macOS)", "conclusion": "failure", "steps": [{"name": "tests", "number": 1, "conclusion": "failure"}]}]}),
        );
        f.log(51, PASSED_LOG);
        f.log(52, "Job: webkit\nFailure - Main tests\nCleaning up container for job webkit\n");
        serve_record(&mut f, API, 7, &conf_record(5, "success", &[]));
        let v = ask(&mut f);
        assert!(
            matches!(&v, Verdict::Red { run: Some(5), reason } if reason.contains("WebKit")),
            "{v:?}"
        );
    }

    #[test]
    fn a_failed_trial_whose_failed_job_lost_its_report_is_green_on_the_jobs_own_record() {
        let trial_with = |log: Option<&str>, record: Option<JobRecord>| {
            let mut f = trial_server(vec![trial_run(9, TRIAL_HEAD, "completed", "failure")], &[(TRIAL_HEAD, MEMBER)]);
            trial_scope(&mut f, 9, run_scope::TEST_COMPLETE, "failure");
            if let Some(l) = log {
                f.log(209, l);
            }
            if let Some(r) = record {
                serve_record(&mut f, API, 7, &r);
            }
            f
        };
        for log in [Some(PASSED_LOG), None] {
            let mut f = trial_with(log, Some(conf_record(9, "success", &[("tests", "success")])));
            assert_eq!(ask_trial(&mut f), Trial::Green { run: 9 }, "{log:?}");
        }
        let mut f = trial_with(Some(PASSED_LOG), Some(conf_record(9, "success", &[("tests", "failure")])));
        assert!(matches!(ask_trial(&mut f), Trial::Red { run: 9, .. }));
        let mut f = trial_with(Some(PASSED_LOG), None);
        assert!(matches!(ask_trial(&mut f), Trial::NotMeasured(w) if w.contains("result record")));
        let log = "Job: c\nFailure - Main checks\nCleaning up container for job c\n";
        let mut f = trial_with(Some(log), Some(conf_record(9, "success", &[])));
        assert!(matches!(ask_trial(&mut f), Trial::Red { run: 9, .. }));
        // A job list that cannot be read now is not measured: asked again, it may say that nothing real failed.
        let mut f = trial_with(None, None);
        f.error(&format!("{API}/runs/9/jobs?limit=50&page=1"), "HTTP 500");
        let t = ask_trial(&mut f);
        assert!(matches!(&t, Trial::NotMeasured(w) if w.contains("HTTP 500")), "{t:?}");
        // Control: a failed trial of which the server has no job list stays red, as before.
        let mut f = trial_server(vec![trial_run(9, TRIAL_HEAD, "completed", "failure")], &[(TRIAL_HEAD, MEMBER)]);
        assert!(matches!(ask_trial(&mut f), Trial::Red { run: 9, .. }));
    }

    #[test]
    fn a_success_run_whose_job_log_is_cut_is_not_complete_unless_the_jobs_record_shows_it_finished() {
        // Run 9510: `crate (ubuntu-latest, 2/3)` was marked success, its log stops at test 659 of 2691 (d-gtr9 cut it): one definition of
        // "complete" for the verdict, the landing check and the reuse of a run (ER-49).
        let cut = "2026-11-29T10:00:01Z Starting 2691 tests across 46 binaries\n2026-11-29T10:00:02Z         PASS [   0.002s] ( 659/2691) a b::c d\n";
        let ok_run = |log: &str, record: Option<JobRecord>| {
            let line = declared_line(&["conformance"], &["conformance"]);
            let mut f = push_with_jobs(&line, &[(51, CONF, "success")]);
            // A job that ran: a runner and a step with a duration (`TimedJob::never_ran` is false).
            f.json(
                &format!("{API}/runs/5/jobs?limit=50&page=1"),
                json!({"total_count": 2, "jobs": [
                    {"id": 50, "name": "plan (affected projects)", "conclusion": "success"},
                    {"id": 51, "name": CONF, "conclusion": "success", "runner_id": 3, "steps": [
                        {"name": "checks", "number": 1, "conclusion": "success",
                         "started_at": "2026-11-29T10:00:00Z", "completed_at": "2026-11-29T10:00:05Z"}]}]}),
            );
            f.log(51, log);
            if let Some(r) = record {
                serve_record(&mut f, API, 7, &r);
            }
            f
        };
        assert_eq!(
            ask(&mut ok_run(PASSED_LOG, None)),
            Verdict::Green { run: 5 },
            "control: a finished log is green"
        );
        let v = ask(&mut ok_run(cut, None));
        assert!(
            matches!(&v, Verdict::NotMeasured(w) if w.contains(CONF) && w.contains("summary")),
            "{v:?}"
        );
        assert_eq!(code(&v), 6);
        green::take_notices();
        let v = ask(&mut ok_run(cut, Some(conf_record(5, "success", &[("tests", "success")]))));
        assert_eq!(
            v,
            Verdict::Green { run: 5 },
            "a cut log plus a record that shows the job finished green"
        );
        assert!(green::take_notices().iter().any(|n| n.contains("result record")));
        let v = ask(&mut ok_run(cut, Some(conf_record(5, "failure", &[("tests", "failure")]))));
        assert!(matches!(v, Verdict::Red { run: Some(5), .. }), "{v:?}");
    }
}
