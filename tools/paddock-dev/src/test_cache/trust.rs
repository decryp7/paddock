// ci-runs-reader: test-cache trust: is the run a cached pass rests on a main or landing run whose job ended success (not a verdict on a commit)
//! The reader side of trust (ADR 0116 §7, amended by user decision 97), independent of who wrote a record. Before a record is counted, the
//! run it names is asked of the Gitea API (through [`crate::ci_runs::client`], the one run reader): the run's role must be main or landing
//! ([`crate::ci_runs::role`]: a dispatch that declared a landing, or a train), and the record's own job (its display name, in the attempt it ran in) must have ended `success`. The run's other jobs
//! do not matter: a red or flaky job of the run never takes the passing jobs' records with it. Fail closed: a record that names no job or
//! no attempt, a job the attempt does not have, or two jobs of one name is untrusted. One call per distinct run attempt, remembered for the
//! plan job. A record that fails is ignored and reported by the caller. A record of a local run (a non-numeric run id) is never trusted
//! in CI.
//!
//! Not checked here, and said so: the third check of the ADR (the target's key recomputed at the run's head commit equals the
//! record's key) is not built; the key is content-addressed and the writer guard keeps non-trusted refs from writing, so this check
//! closes the forged-record gap only for the run and the job, not for a record whose key was made up.

use super::store::Record;
use crate::ci_runs::client::{Client, RunInfo, TimedJob};
use crate::job_outcome::JobOutcome;
use std::cell::RefCell;
use std::collections::HashMap;

/// What one run attempt is, as far as the check needs it: the ref and the jobs' outcomes.
#[derive(Debug, Clone, PartialEq)]
pub struct RunFacts {
    /// The ref the workflow ran on (`refs/heads/main`).
    pub git_ref: String,
    /// What the run is for, read by [`crate::ci_runs::role`] from its ref, event and dispatch token.
    pub role: crate::ci_runs::role::Role,
    /// Each job of the attempt: its display name and its outcome (a job still running is [`JobOutcome::Unfinished`]).
    pub jobs: Vec<(String, JobOutcome)>,
}

/// The facts of attempt `attempt` of a run from the API: `Ok(None)` when the server has no such run. The run's last attempt is read
/// through the job list, an earlier one through its own attempt list.
pub fn facts(client: &mut Client, id: u64, attempt: u64) -> Result<Option<RunFacts>, String> {
    let Some(run): Option<RunInfo> = client.run(id)? else {
        return Ok(None);
    };
    let jobs: Option<Vec<TimedJob>> = if attempt == run.run_attempt {
        client.timed_jobs(id)?
    } else {
        client.attempt_jobs(id, Some(attempt))?
    };
    let jobs = jobs.ok_or_else(|| format!("run {id} has no job list for attempt {attempt}"))?;
    let mut role = crate::ci_runs::role::of_run(&run);
    let git_ref = if run.git_ref().is_empty() {
        // A run with no ref in its path: its branch names it, and the role is read again from that.
        let git_ref = format!("refs/heads/{}", run.head_branch);
        role = crate::ci_runs::role::of_facts(
            &git_ref,
            &run.event,
            crate::ci_runs::dispatch::DispatchTag::of_title(&run.title).as_ref(),
        );
        git_ref
    } else {
        run.git_ref().to_string()
    };
    Ok(Some(RunFacts {
        git_ref,
        role,
        jobs: jobs.iter().map(|j| (j.name.clone(), j.outcome.clone())).collect(),
    }))
}

/// What a fetch answered for one run attempt.
type Fetched = Result<Option<RunFacts>, String>;

/// How a run attempt's facts are fetched (run, attempt); `Ok(None)` is a run the server does not have.
type Fetch<'a> = Box<dyn FnMut(u64, u64) -> Result<Option<RunFacts>, String> + 'a>;

/// A reader-side check with its per-run-attempt memory. `fetch` asks for facts; an unknown run refuses the record, and a fetch error (the
/// API failed, no token) leaves it undecided ([`Distrust::Unknown`]).
pub struct Provenance<'a> {
    fetch: RefCell<Fetch<'a>>,
    seen: RefCell<HashMap<(u64, u64), Fetched>>,
}

impl<'a> Provenance<'a> {
    /// A check over `fetch`.
    pub fn new(fetch: impl FnMut(u64, u64) -> Result<Option<RunFacts>, String> + 'a) -> Provenance<'a> {
        Provenance {
            fetch: RefCell::new(Box::new(fetch)),
            seen: RefCell::new(HashMap::new()),
        }
    }

    /// `Ok` when the record rests on a successful job of a main or train run. [`Distrust::Unknown`] when the run's facts could not be
    /// read (the API failed, no token): nothing is known, so the record is neither trusted nor replaced.
    pub fn check(&self, r: &Record) -> Result<(), Distrust> {
        let run: u64 = r
            .run
            .parse()
            .map_err(|_| Distrust::from(format!("run `{}` is not a CI run id (a local run's record)", r.run)))?;
        if r.job.is_empty() || r.attempt == 0 {
            return Err(format!("the record of run {run} names no job or no attempt, so no job's result can vouch for it").into());
        }
        let facts = self
            .seen
            .borrow_mut()
            .entry((run, r.attempt))
            .or_insert_with(|| (self.fetch.borrow_mut())(run, r.attempt))
            .clone();
        let facts = facts
            .map_err(|e| Distrust::Unknown(format!("run {run} could not be read: {e}")))?
            .ok_or_else(|| Distrust::from(format!("run {run} does not exist")))?;
        if !facts.role.writes_records() {
            return Err(format!(
                "run {run} is on `{}` ({} run), not main or a landing",
                facts.git_ref,
                facts.role.name()
            )
            .into());
        }
        let mut named = facts.jobs.iter().filter(|(name, _)| *name == r.job);
        match (named.next(), named.next()) {
            (Some((_, JobOutcome::Passed)), None) => Ok(()),
            // A job still running (a record step writes before its own job ends) has no answer yet: neither trusted nor replaceable.
            (Some((_, JobOutcome::Unfinished)), None) => Err(Distrust::Unknown(format!(
                "job `{}` of run {run} attempt {} has not finished",
                r.job, r.attempt
            ))),
            (Some(_), None) => Err(format!("job `{}` of run {run} attempt {} did not end success", r.job, r.attempt).into()),
            (None, _) => Err(format!("run {run} attempt {} has no job `{}`", r.attempt, r.job).into()),
            (Some(_), Some(_)) => Err(format!("run {run} attempt {} has several jobs named `{}`", r.attempt, r.job).into()),
        }
    }
}

/// Why a record is not trusted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Distrust {
    /// The check answered no (another branch, a job that did not end success, no such job or run): the record may be replaced.
    Refused(String),
    /// The check could not answer (the API failed, no token): the record is neither trusted nor replaced.
    Unknown(String),
}

impl Distrust {
    /// The words of the reason.
    pub fn reason(&self) -> &str {
        match self {
            Distrust::Refused(w) | Distrust::Unknown(w) => w,
        }
    }
}

impl From<String> for Distrust {
    fn from(w: String) -> Distrust {
        Distrust::Refused(w)
    }
}

impl From<&str> for Distrust {
    fn from(w: &str) -> Distrust {
        Distrust::Refused(w.to_string())
    }
}

/// The host classes are never reused (review of `bbab25824e`, P1-2): only a class whose tools the CI image pins ([`super::key::REUSED_CLASSES`])
/// has a record counted. A macOS or Windows runner is a host whose OS build, compiler and SDK nobody pins, so a pass there says nothing about the
/// next run on it. A half-check (a `uname` that compares only the kernel) would look like a guard and not be one (YAGNI, ER-33).
///
/// What host reuse would need: on macOS the `sw_vers` build and the clang version; on Windows the UBR and the MSVC and SDK versions, each
/// observed on the reading runner and in the key, with a positive control that a changed one misses.
pub fn reusable_class_check(r: &Record) -> Result<(), Distrust> {
    if super::key::REUSED_CLASSES.contains(&r.class.0.as_str()) {
        Ok(())
    } else {
        Err(Distrust::Refused(format!(
            "the {} runner is a host whose tools nobody pins: its records are never reused",
            r.class.0
        )))
    }
}

/// A record counts only when the environment its tests were launched with is the one the reader launches with ([`super::launch_env`]). A record
/// with no digest, or a reader with none (the step that writes it did not run), cannot be compared: refused, never reused (ER-33).
pub fn launch_env_check(r: &Record, launch: &str) -> Result<(), Distrust> {
    if r.launch_env.is_empty() || launch.is_empty() {
        return Err(Distrust::Refused(
            "the environment the tests were launched with is not recorded on one side".into(),
        ));
    }
    if r.launch_env != launch {
        return Err(Distrust::Refused(
            "the tests were launched with another environment than the one recorded".into(),
        ));
    }
    Ok(())
}
