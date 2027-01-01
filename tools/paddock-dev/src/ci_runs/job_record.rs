//! The job result record (user decision 172, 2026-11-29): a backstop for a d-gtr9 job whose work finished but whose result or log was
//! lost (run 9501's `ui`: every step green, marked failed after its log ended; run 9502's `quick checks`: every step failed in one
//! second and the server had no log). Every graded job of ci.yml ends with the `job-record` action (`if: always()`), which writes a
//! small record of the job (name, run, attempt, the job's status, every step by its number with its outcome, the end time) and uploads it as the
//! artifact [`artifact_name`] through the pinned v4 fork the plan job's `plan-record` uses (docs/research/2026-11-ci-artifacts-v4.md).
//!
//! The readers ([`super::verdict`], [`super::green`], the trial reader) ask [`lost_report`] for a failed job whose log is missing or
//! shows no failure: a record whose job status and every recorded step are `success` (or `skipped`) is a proven lost report (decision
//! 137's rule, extended: its proof came from the server's own records; this one comes from the job); a record with a failing step is
//! red; a record that is missing, expired, for another job or unreadable stays not measured (ER-33). A log that shows a failure is never
//! overridden by a record.
//!
//! The record is written by `./dev ci job-record write` ([`write`]) and read back here ([`fetch`]); both sides use the one schema
//! ([`JobRecord`]) and the one name ([`artifact_name`]) (ER-22).

use super::client::{Client, RunInfo, TimedJob};
use super::logfind;
use crate::ci_host::node_caches::CACHES_FILE;
use crate::ci_runs::artifact::unzip_one;
use crate::job_end::{self, End};
use crate::log_text::plain;
use clap::{Args, Subcommand};
use paddock_cli::{CliError, Report};
use paddock_env::{There, there};
use paddock_run::programs::{Event, Line, Span, read};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The artifact name's prefix.
pub const ARTIFACT_PREFIX: &str = "job-record";
/// The file inside the artifact.
pub const RECORD_FILE: &str = "record.json";
/// The record's schema version.
pub const VERSION: u64 = 1;
/// The largest record the reader takes: a record is a few KiB; this bounds a wrong or hostile artifact.
pub const MAX_RECORD_BYTES: u64 = 1 << 20;
/// The largest artifact it takes: beside the record lie the program records of the job's steps (`ci_run::step`), text that packs well.
pub(crate) const MAX_ARTIFACT_BYTES: u64 = 16 << 20;
/// How long the server keeps a record (`retention-days` of the action's upload step; a test ties them).
pub const RETENTION_DAYS: u32 = 14;

/// One recorded step: the step's `id` and its `outcome` (`success`, `failure`, `cancelled`, `skipped`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepResult {
    /// The step's id.
    pub name: String,
    /// Its outcome before `continue-on-error`.
    pub outcome: String,
}

/// What a job writes about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobRecord {
    /// The job's display name (the `name:` of ci.yml with its matrix filled in).
    pub job: String,
    /// The run.
    pub run: u64,
    /// The run attempt.
    pub attempt: u64,
    /// `job.status` when the record step ran: `success` while no earlier step failed.
    pub status: String,
    /// Every step by its number (the runner's `steps` context), with its outcome.
    pub steps: Vec<StepResult>,
    /// When the record was written, RFC 3339 UTC.
    pub ended: String,
    /// Whether the job was ended early, so that its later steps did nothing ([`job_end`]); `None` in a record from before it was written.
    pub ended_early: Option<bool>,
    /// The numbers the job kept (`sccache-stats`: memory peak, `oom_kill`, cache hits), when it kept any.
    pub metrics: Option<Value>,
}

/// What the record says about the job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Proof {
    /// The job's status and every recorded step are success (a skipped step ran nothing): the report was lost.
    AllPassed,
    /// A step or the job's status shows a failure: the reason.
    Failing(String),
}

/// What reading a job's record found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// The record.
    Record(JobRecord),
    /// The run has no record of this job (no artifact, or expired).
    Missing(String),
    /// A record that cannot be read or is for another job.
    Unreadable(String),
}

/// What a reader makes of a failed job whose log shows no failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lost {
    /// A proven lost report: the notice line.
    Proven(String),
    /// The record shows a failing step: the reason.
    Failing(String),
    /// No proof either way: why (ER-33).
    NotMeasured(String),
}

impl JobRecord {
    /// The record as JSON.
    pub fn to_json(&self) -> Value {
        let mut v = json!({
            "version": VERSION,
            "job": self.job,
            "run": self.run,
            "attempt": self.attempt,
            "status": self.status,
            "steps": self.steps.iter().map(|s| json!({"name": s.name, "outcome": s.outcome})).collect::<Vec<_>>(),
            "ended": self.ended,
        });
        if let Some(early) = self.ended_early {
            v["ended_early"] = early.into();
        }
        if let Some(m) = &self.metrics {
            v["metrics"] = m.clone();
        }
        v
    }

    /// A record from its text; anything short of the whole shape is an error.
    pub fn parse(text: &str) -> Result<JobRecord, String> {
        let v: Value = serde_json::from_str(text).map_err(|e| format!("the record is not JSON: {e}"))?;
        let field = |k: &str| v.get(k).ok_or_else(|| format!("the record has no `{k}`"));
        let string = |k: &str| {
            field(k)?
                .as_str()
                .map(str::to_string)
                .ok_or_else(|| format!("`{k}` is not a string"))
        };
        let number = |k: &str| field(k)?.as_u64().ok_or_else(|| format!("`{k}` is not a number"));
        let version = number("version")?;
        if version != VERSION {
            return Err(format!("the record is version {version}, this reader reads version {VERSION}"));
        }
        let steps = field("steps")?
            .as_array()
            .ok_or("`steps` is not a list")?
            .iter()
            .map(|s| {
                let text = |k: &str| {
                    s.get(k)
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .ok_or_else(|| format!("a step has no `{k}`"))
                };
                Ok(StepResult {
                    name: text("name")?,
                    outcome: text("outcome")?,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok(JobRecord {
            job: string("job")?,
            run: number("run")?,
            attempt: number("attempt")?,
            status: string("status")?,
            steps,
            ended: string("ended")?,
            ended_early: match v.get("ended_early") {
                None => None,
                Some(early) => Some(early.as_bool().ok_or("`ended_early` is not true or false")?),
            },
            metrics: v.get("metrics").filter(|m| m.is_object()).cloned(),
        })
    }

    /// What the record says about the job.
    pub fn proof(&self) -> Proof {
        // `job.status` is `failure` once any step failed (a step that `continue-on-error` hides is in `steps` by its outcome).
        if self.status != "success" {
            return Proof::Failing(format!("the job's status was {:?}", self.status));
        }
        // A skipped step ran nothing and hides no failure; anything else but success does not count.
        match self.steps.iter().find(|s| !matches!(s.outcome.as_str(), "success" | "skipped")) {
            Some(s) => Proof::Failing(format!("step {:?} ended {:?}", s.name, s.outcome)),
            None if self.ended_early == Some(true) => Proof::Failing("the job was ended early: its later steps did not run".into()),
            None => Proof::AllPassed,
        }
    }
}

/// The artifact a job's record is uploaded as: the prefix, the job's name as a slug and the attempt. The record carries the exact name,
/// which the reader checks, so two names with one slug can never be mistaken for each other.
pub fn artifact_name(job: &str, attempt: u64) -> String {
    format!("{ARTIFACT_PREFIX}-{}-a{attempt}", slug(job))
}

/// A job's name as the slug of its artifacts' names (`test-results-<slug>-a<attempt>` too, [`super::results`]): lower-case letters
/// and digits, one `-` for each run of other characters, at most 80 characters.
pub fn slug(job: &str) -> String {
    let mut slug = String::new();
    for c in job.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug: String = slug.trim_matches('-').chars().take(80).collect();
    slug.trim_end_matches('-').to_string()
}

/// The steps of the workflow's `steps` context (`toJSON(steps)`): each step by its id or number, with its `outcome`.
pub fn steps_of(json_text: &str) -> Result<Vec<StepResult>, String> {
    let v: Value = serde_json::from_str(json_text).map_err(|e| format!("the steps context is not JSON: {e}"))?;
    if v.is_null() {
        return Ok(Vec::new());
    }
    v.as_object()
        .ok_or("the steps context is not an object")?
        .iter()
        .map(|(name, step)| {
            let outcome = step
                .get("outcome")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("step {name:?} has no `outcome`"))?;
            Ok(StepResult {
                name: name.clone(),
                outcome: outcome.to_string(),
            })
        })
        .collect()
}

/// Reads the record of `job` in `attempt` of `run`.
pub fn fetch(client: &mut Client, run: u64, attempt: u64, job: &str) -> Found {
    let name = artifact_name(job, attempt);
    let list = match client.run_artifacts(run, &name) {
        Ok(Some(l)) => l,
        Ok(None) => return Found::Missing(format!("the server has no artifact list for run {run}")),
        Err(e) => return Found::Unreadable(format!("the artifacts of run {run} cannot be listed: {e}")),
    };
    let Some(a) = list.iter().find(|a| a.name == name && !a.expired) else {
        return Found::Missing(format!("run {run} has no artifact {name}"));
    };
    let zip = match client.artifact_zip(a.id, MAX_ARTIFACT_BYTES) {
        Ok(Some(z)) => z,
        Ok(None) => return Found::Missing(format!("the download of artifact {name} is gone (expired)")),
        Err(e) => return Found::Unreadable(format!("artifact {name} cannot be downloaded: {e}")),
    };
    let record = unzip_one(&zip, RECORD_FILE, MAX_RECORD_BYTES)
        .and_then(|text| JobRecord::parse(&String::from_utf8_lossy(&text)))
        .map_err(|e| Found::Unreadable(format!("artifact {name}: {e}")));
    match record {
        Ok(r) if r.job == job && r.run == run && r.attempt == attempt => Found::Record(r),
        Ok(r) => Found::Unreadable(format!(
            "artifact {name} is not for {job:?} of run {run}, attempt {attempt} (it says {:?}, run {}, attempt {})",
            r.job, r.run, r.attempt
        )),
        Err(f) => f,
    }
}

/// What a failed job's log shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogShows {
    /// The server has no log (or it could not be read).
    Missing,
    /// A failure marker (`Failure - ` or `Job failed`, the runner's own lines): the first one.
    Failure(String),
    /// No failure, but the log is empty or ends before the job's container clean-up: the job did not finish in the log.
    Unfinished(String),
    /// No failure and the log runs to the job's clean-up: every step passed in it.
    Passed,
}

/// What `log` shows about the job.
pub fn log_shows(log: Option<&str>) -> LogShows {
    let Some(log) = log else { return LogShows::Missing };
    let (mut any, mut cleaned_up) = (false, false);
    for l in log.lines() {
        let l = plain(l);
        any |= !l.trim().is_empty();
        // Not `##[error]` or `::error::`: a passing job's tests print them (run 9388's svg-drift test) and its steps all passed.
        if l.starts_with("Failure - ") || l.starts_with("Job failed") {
            return LogShows::Failure(l.chars().take(80).collect());
        }
        cleaned_up |= l.starts_with("Cleaning up container for job");
    }
    if !any {
        LogShows::Unfinished("its log is empty".into())
    } else if !cleaned_up {
        LogShows::Unfinished("its log ends before the job's clean-up".into())
    } else {
        LogShows::Passed
    }
}

/// Every step of the job's own records (the server's) ended `success`, and there is at least one: decision 137's first half of the
/// proof of a lost report.
pub fn steps_proof(job: &TimedJob) -> Result<(), String> {
    if job.steps.is_empty() {
        return Err("it lists no steps".into());
    }
    match job.unpassed_steps.first() {
        Some(s) => Err(format!("step {s:?} did not pass")),
        None => Ok(()),
    }
}

/// What the record of a failed `job` of attempt `attempt` of `run` makes of it, or `None` when no record is to be asked: the log shows a
/// failure or stops early, or the log is there, the server's step records show a failing step and the log does not end `Job succeeded`.
/// The record is asked for when the log is missing (run 9502), when the log and the step records agree that every step passed (run 9501),
/// and when the log runs clean to `Job succeeded` against failing steps in the server's records (runs 10149 and 9280: Gitea's state
/// disagrees with the log, [`super::infra::state_mismatch`]; user decision 388 (2026-12-12) over 137, which had called 9280's failure
/// real). `log` is the job's log, `None` when the server has none.
pub fn lost_report(client: &mut Client, run: &RunInfo, attempt: u64, job: &TimedJob, log: Option<&str>) -> Option<Lost> {
    // Gitea's state disagreeing with the job's log (user decision 388): a log that ends `Job succeeded` with no failed step, a skipped
    // conditional step beside it (run 10149), is asked for its record too, and a job with no record is named as that shape.
    let mismatch = super::infra::state_mismatch(job, log);
    let log_says = match log_shows(log) {
        LogShows::Missing => "it has no log",
        LogShows::Passed if steps_proof(job).is_ok() => "its log and its step records show every step passed",
        LogShows::Passed if mismatch => "its log ends `Job succeeded` with no failure line, against the server's step records",
        LogShows::Passed | LogShows::Failure(_) | LogShows::Unfinished(_) => return None,
    };
    let name = &job.name;
    let unproven = |record: String| {
        if mismatch {
            format!(
                "{}: job {name:?} (job {}) is marked failed and {log_says}, and {record}; next: rerun that job alone once (Gitea's per-job rerun \
                 of run {}: `./dev ci rule54` does it for a release run, whoever lands it for a landing run), then read its new attempt",
                super::infra::STATE_MISMATCH_WHAT,
                job.id,
                run.id
            )
        } else {
            format!("job {name:?} is marked failed and {log_says}, and {record}")
        }
    };
    Some(match fetch(client, run.id, attempt, name) {
        Found::Record(r) => match r.proof() {
            Proof::AllPassed => Lost::Proven(format!(
                "run {}: job {name:?}, attempt {attempt}: its result record shows every step passed ({log_says}); report lost",
                run.id
            )),
            Proof::Failing(why) => Lost::Failing(format!("job {name:?}: its result record shows a failure ({why})")),
        },
        Found::Missing(why) => Lost::NotMeasured(unproven(format!("it has no result record ({why})"))),
        Found::Unreadable(why) => Lost::NotMeasured(unproven(format!("its result record cannot be read ({why})"))),
    })
}

/// Whether a job the server marks success (or any job whose run is graded) really finished: ONE definition of "complete" for every
/// reader (ER-49: the verdict, the landing check, the reuse of a run). A job is finished when its log shows the finished run (no
/// failure marker, the container clean-up reached, and a test runner that started has its summary), or, when the log is missing or
/// cut (run 9510's `crate (ubuntu-latest, 2/3)`: success, a log that stops at test 659 of 2691), when the job's own result record
/// shows it finished green.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Finish {
    /// Finished: the notice line when the record, not the log, shows it.
    Finished(Option<String>),
    /// The log is cut (a test runner started and has no summary, or the log is empty) and no record shows the job finished: not
    /// complete (ER-33).
    Cut(String),
    /// The server has no log and no record shows the job finished. Nothing shows it cut: the verdict leaves the server's success
    /// standing (as before), the reuse of a run, which reads every log, refuses it.
    NoLog(String),
    /// The job's record shows a failing step.
    Failing(String),
    /// The log could not be read: not measured.
    Unread(String),
}

/// [`Finish`] of `job` in attempt `attempt` of `run`, whose log is `log`, as the client read it.
pub fn finished(client: &mut Client, run: u64, attempt: u64, job: &TimedJob, log: &Result<Option<String>, String>) -> Finish {
    let name = &job.name;
    let log = match log {
        Ok(l) => l,
        Err(e) => return Finish::Unread(format!("the log of job {name:?} could not be read: {e}")),
    };
    let missing = log.is_none();
    let why = match log.as_deref() {
        None => "it has no log".to_string(),
        Some(l) if l.trim().is_empty() => "its log is empty".to_string(),
        Some(l) => match (log_shows(Some(l)), logfind::read(l).broken) {
            (LogShows::Failure(m), _) => return Finish::Failing(format!("job {name:?}: its log has a failure line ({m})")),
            _ if job_end::read(l) == End::Early => {
                return Finish::Cut(format!("job {name:?} was ended early: its later steps did not run"));
            }
            (_, None) => return Finish::Finished(None),
            (_, Some(w)) => w,
        },
    };
    match fetch(client, run, attempt, name) {
        Found::Record(r) => match r.proof() {
            Proof::AllPassed => Finish::Finished(Some(format!(
                "run {run}: job {name:?}, attempt {attempt}: {why}; its result record shows it finished and green"
            ))),
            Proof::Failing(w) => Finish::Failing(format!("job {name:?}: its result record shows a failure ({w})")),
        },
        Found::Missing(w) | Found::Unreadable(w) => {
            let text = format!("job {name:?} is not complete: {why}, and it has no readable result record ({w})");
            if missing { Finish::NoLog(text) } else { Finish::Cut(text) }
        }
    }
}

/// Arguments of `dev ci job-record`.
#[derive(Args, Debug)]
pub struct JobRecordArgs {
    /// The command to run.
    #[command(subcommand)]
    pub command: JobRecordCommand,
}

/// The commands of `dev ci job-record`.
#[derive(Subcommand, Debug)]
pub enum JobRecordCommand {
    /// Write this job's result record to a file and name the artifact for the upload step (the `job-record` action runs it).
    Write(WriteArgs),
    /// Print the start and end of each step this job recorded, when its record could not be uploaded: `./dev runs log` reads them from the log.
    Steps(StepsArgs),
}

/// Arguments of `dev ci job-record steps`.
#[derive(Args, Debug)]
pub struct StepsArgs {
    /// The folder the record was written to.
    #[arg(long)]
    pub dir: PathBuf,
}

/// Arguments of `dev ci job-record write`.
#[derive(Args, Debug)]
pub struct WriteArgs {
    /// The job's display name (ci.yml's `name:` with its matrix filled in).
    #[arg(long)]
    pub job_name: String,
    /// `job.status`.
    #[arg(long)]
    pub status: String,
    /// The workflow's `steps` context as JSON (`toJSON(steps)`).
    #[arg(long, default_value = "{}")]
    pub steps: String,
    /// The folder the record is written to (`record.json` inside it).
    #[arg(long)]
    pub dir: PathBuf,
    /// The run id (`github.run_id`).
    #[arg(long)]
    pub run: u64,
    /// The run attempt (`github.run_attempt`).
    #[arg(long)]
    pub attempt: u64,
    /// The step outputs file (`$GITHUB_OUTPUT`): `name` and `path` are appended for the upload step.
    #[arg(long)]
    pub output: Option<PathBuf>,
}

/// `job.status` of a job somebody cancelled.
const CANCELLED: &str = "cancelled";
/// What stands before a line of a program record in a job's log.
const IN_LOG: &str = "job-record: ";
/// What stands, behind it, before something of the record that is not there.
const NOT_IN_LOG: &str = "not measured: ";
/// The most such lines that are taken from one log.
const MOST_MISSING: usize = 100;

/// The recorded steps of a job, their start and end only, and what is not recorded, as lines for its log: the way that is left when its record cannot be uploaded. The
/// server takes no artifact from a job once it is cancelled, but goes on taking its log.
fn steps_for_the_log(dir: &Path, get: &dyn Fn(&str) -> Option<String>) -> String {
    // Outside a job there is no record, and a job without one has nothing to say here. One that cannot be read has.
    // conformance: dropped-error — this is no job, or one whose name makes no id: then each of its steps has said that it is not recorded
    let Ok(trace) = super::step::trace(get) else {
        return String::new();
    };
    if let There::No = there(std::fs::read_dir(dir.join(trace.as_str()))) {
        return String::new();
    }
    let run = read::read_folder(dir, &trace).unwrap_or_else(|why| read::RunRecord::new(Vec::new(), vec![why]));
    let (steps, missing) = run.parts();
    let lines = steps.iter().flat_map(|s| &s.lines);
    let lines = lines
        .filter(|l| matches!(l.event, Event::StepStart(..) | Event::StepEnd(_)))
        .map(|l| l.text());
    // The last of the lines says how many there are no lines for.
    let named = if missing.len() > MOST_MISSING {
        MOST_MISSING - 1
    } else {
        missing.len()
    };
    let rest = missing.len() - named;
    let missing = missing[..named].iter().map(|m| m.split_whitespace().collect::<Vec<_>>().join(" "));
    let missing = missing.chain((rest > 0).then(|| format!("{rest} more things that are not recorded")));
    lines
        .chain(missing.map(|m| format!("{NOT_IN_LOG}{m}")))
        .map(|l| format!("{IN_LOG}{l}\n"))
        .collect()
}

pub use crate::job_end::RECORD_STEP;
/// What [`write_for`] says first; the artifact's name follows.
const WRITTEN: &str = "job result record written: ";

/// The steps the job `name` of the run `run` wrote into its `log`, whose newest attempt is `attempt`. A log holds what every program printed,
/// so a line counts only where the job's own record step wrote it: behind the last line that begins that step (it is the job's last one of the
/// workflow; what a build printed stands before it), behind the line that names this job's artifact, and with the one id its launcher gives to
/// this run, this attempt and one job. `step_ran` is whether the server lists the step as run.
pub fn steps_in_log(log: &str, name: &str, run: u64, attempt: u64, step_ran: bool) -> Result<read::RunRecord, String> {
    if !step_ran {
        return Err("its record step did not run".into());
    }
    let lines: Vec<String> = log.lines().map(crate::log_text::plain).collect();
    let begins = format!("::group::{RECORD_STEP}");
    let from = lines
        .iter()
        .rposition(|l| *l == begins)
        .ok_or("its log does not hold the part of its record step")?;
    let mut lines = lines[from..].iter();
    let written = lines
        .find_map(|l| l.strip_prefix(WRITTEN))
        .ok_or("its record step wrote no record")?;
    let of = (1..=attempt)
        .rev()
        .find(|a| written.contains(&format!("(artifact {}; job ", artifact_name(name, *a))))
        .ok_or("its log names the record of another job")?;
    let ours = format!("ci-{run}-{of}-");
    let mut ids = std::collections::BTreeSet::new();
    let mut of: std::collections::BTreeMap<Span, read::StepRecord> = std::collections::BTreeMap::new();
    let (mut missing, mut damaged) = (Vec::new(), read::Untaken::default());
    for l in lines {
        let Some(text) = l.strip_prefix(IN_LOG) else { continue };
        if let Some(said) = text.strip_prefix(NOT_IN_LOG) {
            if missing.len() < MOST_MISSING {
                missing.push(said.to_string());
            }
            continue;
        }
        let line = match Line::parse(text.as_bytes()) {
            Ok(line) => line,
            Err(why) => {
                damaged.add(&why);
                continue;
            }
        };
        if !line.place.trace.as_str().starts_with(&ours) {
            return Err(format!(
                "its log names steps of {}, which is not this run",
                line.place.trace.as_str()
            ));
        }
        ids.insert(line.place.trace.as_str().to_string());
        if ids.len() > 1 {
            return Err("its log names steps of more than one job".into());
        }
        let step = of.entry(line.place.span.clone()).or_insert_with(|| read::StepRecord {
            why: Some("its record did not arrive, only its steps, through its log".into()),
            ..read::StepRecord::default()
        });
        step.lines.push(line);
    }
    missing.extend(damaged.text("its record in its log"));
    Ok(read::RunRecord::new(of.into_values().collect(), missing))
}

/// Whether the server lists the job's record step as one that ran.
pub fn record_step_ran(steps: &[(String, Option<f64>)], skipped: &[String]) -> bool {
    steps.iter().any(|(n, _)| n == RECORD_STEP) && !skipped.iter().any(|n| n == RECORD_STEP)
}

/// `dev ci job-record steps`.
pub fn steps(a: &StepsArgs) -> Report {
    steps_for(a, &crate::process_env::var)
}

/// [`steps`] in the job that `get` describes.
pub(crate) fn steps_for(a: &StepsArgs, get: &dyn Fn(&str) -> Option<String>) -> Report {
    let text = steps_for_the_log(&a.dir, get);
    Report::new(json!({"lines": text.lines().count()}), text)
}

/// `dev ci job-record write`.
pub fn write(a: &WriteArgs) -> Result<Report, CliError> {
    let get = crate::process_env::var;
    let tools = paddock_run::launch::is_on(get)
        .then(|| tools_at(super::root_here().as_deref()))
        .flatten();
    write_for(a, tools, &get)
}

/// The versions of the tools that the settings at `root` name; null when the settings cannot be read, `None` when they name none.
fn tools_at(root: Option<&Path>) -> Option<Value> {
    let settings = root.and_then(|r| {
        crate::log_text::or_warn(
            crate::run_settings::Settings::read(r),
            "job-record: the versions of the job's tools are not measured",
        )
    });
    settings.map_or(Some(Value::Null), |s| versions(&s.tools))
}

/// How long the versions of the job's tools may take together.
const VERSIONS: Duration = Duration::from_secs(10);

/// What each of `tools` answers to `--version`, all asked at once. One that is not there is left out; one that is there and gives no
/// version is null, which the views show as not measured.
fn versions(tools: &[String]) -> Option<Value> {
    let asked: Vec<_> = tools
        .iter()
        .map(|tool| {
            let asked = tool.clone();
            (tool, std::thread::spawn(move || version(&asked)))
        })
        .collect();
    // One whose thread broke is not measured: the panic's own message says why.
    let all: serde_json::Map<String, Value> = asked
        .into_iter()
        .filter_map(|(tool, answer)| Some((tool.clone(), answer.join().unwrap_or_else(|_| Some(Value::Null))?)))
        .collect();
    (!all.is_empty()).then_some(Value::Object(all))
}

/// The first line that `tool` answers to `--version`: null when it gives none, which a line says; `None` when there is no such tool.
fn version(tool: &str) -> Option<Value> {
    let mut c = paddock_proc::command(tool);
    // rustup would fetch a compiler that this job never needed.
    c.arg("--version").env("RUSTUP_AUTO_INSTALL", "0");
    // clock: matter — a number for a reader; one that is late is shown as not measured
    let text = match paddock_proc::run_bounded(c, paddock_proc::Limits::new(VERSIONS).max_output(1 << 12)) {
        Err(paddock_proc::RunError::NotFound(_)) => return None,
        Err(e) => Err(e.to_string()),
        Ok(out) if !out.success() => Err(format!("{tool} --version ended with {:?}", out.outcome)),
        Ok(out) => out.stdout().text().map(|t| t.to_string()).map_err(|e| e.to_string()),
    };
    let text = crate::log_text::or_warn(text, &format!("job-record: the version of {tool} is not measured"));
    let version = text.as_deref().and_then(|t| t.lines().next()).map(|line| {
        let line = line.trim();
        let line = line.strip_prefix(&format!("{tool} ")).unwrap_or(line);
        line.chars().take(80).collect::<String>()
    });
    Some(Value::from(version))
}

/// What each cache step of the job found, by the cache's name; null for one that was not asked or whose answer is not one we know.
fn caches(dir: &Path) -> Option<Value> {
    let text = match there(std::fs::read_to_string(dir.join(CACHES_FILE))) {
        There::Yes(text) => text,
        There::No => return None,
        // Not the same as a job without caches.
        There::NotKnown(e) => {
            crate::log_text::eline(&format!("::warning::job-record: what the caches found is not measured: {e}"));
            return Some(Value::Null);
        }
    };
    let word = |r: super::cache_audit::Report| match r.outcome.as_str() {
        "exact" if r.key == "kept-folder" => Some((r.name, Some("kept on this machine"))),
        "exact" => Some((r.name, Some("found"))),
        "partial" => Some((r.name, Some("found in part"))),
        "miss" => Some((r.name, Some("not found"))),
        // The result of a save says nothing about what was found.
        "save" => None,
        _ => Some((r.name, None)),
    };
    let (reports, unread) = super::cache_audit::parse(&text);
    let mut all: serde_json::Map<String, Value> = reports.into_iter().filter_map(word).map(|(n, w)| (n, w.into())).collect();
    if !unread.is_empty() {
        all.insert("a cache with a line that cannot be read".into(), Value::Null);
    }
    (!all.is_empty()).then_some(Value::Object(all))
}

/// [`write`] in the job that `get` describes.
pub(crate) fn write_for(a: &WriteArgs, tools: Option<Value>, get: &dyn Fn(&str) -> Option<String>) -> Result<Report, CliError> {
    let fail = |what: String| {
        CliError::failure(format!("job-record write: {what}"))
            .with_hint("The job's result is unaffected; the readers will say not measured for this job if its report is lost.")
    };
    let steps = steps_of(&a.steps).map_err(fail)?;
    if a.run == 0 || a.attempt == 0 {
        return Err(fail(format!(
            "the run ({}) and the attempt ({}) must be at least 1",
            a.run, a.attempt
        )));
    }
    // The numbers this job kept (`sccache-stats`: memory peak, oom kills, cache hits), so the record has them when the log is cut.
    let kept = match there(std::fs::read_to_string(a.dir.join(crate::ci_host::sccache_stats::METRICS_FILE))) {
        There::Yes(text) => serde_json::from_str(&text).map_err(|e| e.to_string()),
        There::No => Ok(serde_json::Map::new()),
        There::NotKnown(e) => Err(e.to_string()),
    };
    let mut kept: serde_json::Map<String, Value> =
        crate::log_text::or_warn(kept, "job-record: the numbers this job kept are not in its record").unwrap_or_default();
    kept.extend(caches(&a.dir).map(|c| ("caches".to_string(), c)));
    kept.extend(tools.map(|t| ("tools".to_string(), t)));
    let metrics = (!kept.is_empty()).then_some(Value::Object(kept));
    let record = JobRecord {
        job: a.job_name.clone(),
        run: a.run,
        attempt: a.attempt,
        status: a.status.clone(),
        steps,
        ended: jiff::Timestamp::try_from(paddock_env::clock::Clock::system_time(&paddock_env::clock::SystemClock))
            .unwrap_or(jiff::Timestamp::UNIX_EPOCH)
            .to_string(),
        ended_early: Some(job_end::is_early(get)),
        metrics,
    };
    let file = a.dir.join(RECORD_FILE);
    let text = serde_json::to_string(&record.to_json()).map_err(|e| fail(e.to_string()))?;
    std::fs::create_dir_all(&a.dir)
        .and_then(|()| std::fs::write(&file, text))
        .map_err(|e| fail(format!("{}: {e}", file.display())))?;
    let name = artifact_name(&record.job, record.attempt);
    if let Some(out) = &a.output {
        use std::io::Write as _;
        // The program records of this job's own steps go up with it; what an earlier job left in the folder does not. The upload keeps the
        // paths below the folder they share, so the record stays at the top.
        let programs = super::step::trace(get)
            // conformance: dropped-error — this is no job, or one whose name makes no id: then each of its steps has said that it is not recorded
            .ok()
            .map(|t| a.dir.join(t.as_str()))
            .filter(|d| match there(d.metadata()) {
                There::Yes(m) => m.is_dir(),
                There::No => false,
                // It is named all the same: the upload says why it cannot read it.
                There::NotKnown(_) => true,
            });
        let paths = match programs {
            Some(folder) => format!("path<<END-OF-PATHS\n{}\n{}\nEND-OF-PATHS\n", file.display(), folder.display()),
            None => format!("path={}\n", file.display()),
        };
        std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(out)
            .and_then(|mut f| f.write_all(format!("name={name}\n{paths}").as_bytes()))
            .map_err(|e| fail(format!("{}: {e}", out.display())))?;
    }
    let mut text = format!(
        "{WRITTEN}{} (artifact {name}; job {:?}, run {}, attempt {}, status {}, {} step(s) with an id)\n",
        file.display(),
        record.job,
        record.run,
        record.attempt,
        record.status,
        record.steps.len()
    );
    text.push_str(&job_end::line(record.ended_early == Some(true)));
    if a.status == CANCELLED {
        text.push_str(&steps_for_the_log(&a.dir, get));
    }
    Ok(Report::new(
        json!({"path": file.display().to_string(), "name": name, "record": record.to_json()}),
        text,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ci_runs::testutil::{Fake, serve_record, zip_of};

    const API: &str = "https://gitea.invalid/api/v1/repos/decryp7/paddock/actions";
    const JOB: &str = "crate (ubuntu-latest, 2/3)";

    fn record(status: &str, steps: &[(&str, &str)]) -> JobRecord {
        JobRecord {
            job: JOB.into(),
            run: 77,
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

    fn run_info() -> RunInfo {
        RunInfo::from_json(
            &json!({"id": 77, "path": "ci.yml@refs/heads/feat/x", "event": "workflow_dispatch", "head_branch": "feat/x",
            "status": "completed", "conclusion": "failure", "head_sha": "a".repeat(40), "created_at": "2026-11-29T00:00:00Z", "run_attempt": 1}),
        )
    }

    /// The failed job as the server lists it: its steps ended as `conclusion` says.
    fn job_with(id: u64, conclusion: &str) -> TimedJob {
        TimedJob::from_json(
            &json!({"id": id, "name": JOB, "conclusion": "failure", "steps": [{"name": "Tests", "number": 1, "conclusion": conclusion}]}),
        )
    }

    fn job(id: u64) -> TimedJob {
        job_with(id, "success")
    }

    /// A server that holds `r` as the artifact of attempt 1 of run 77 (id 5).
    fn server_with(r: &JobRecord) -> Fake {
        let mut f = Fake::default();
        serve_record(&mut f, API, 5, r);
        f
    }

    fn client(f: &mut Fake) -> Client<'_> {
        Client::new(f, "https://gitea.invalid", "decryp7/paddock", "t")
    }

    /// A cancelled job sends only its log: a step it has no record of is in it too (ER-33).
    #[test]
    fn a_step_that_is_not_recorded_is_named_also_when_the_record_comes_through_the_log() {
        let dir = tempfile::tempdir().unwrap();
        let get = |name: &str| match name {
            "GITHUB_RUN_ID" => Some("77".to_string()),
            "GITHUB_JOB" => Some("crate".to_string()),
            _ => None,
        };
        let trace = super::super::step::trace(&get).unwrap();
        paddock_run::launch::not_recorded(dir.path(), &trace, "Test B", "no thread", &Default::default()).unwrap();
        let log = format!(
            "::group::{RECORD_STEP}\n{WRITTEN}x (artifact {}; job y)\n{}",
            artifact_name(JOB, 1),
            steps_for_the_log(dir.path(), &get)
        );
        let run = steps_in_log(&log, JOB, 77, 1, true).unwrap();
        assert_eq!(run.parts().1, ["a step is not recorded: Test B: no thread"]);
        // A line that is damaged on its way, and more of them than are taken.
        let run = steps_in_log(&format!("{log}{IN_LOG}{{\"half\n"), JOB, 77, 1, true).unwrap();
        assert_eq!(run.parts().1[1], "1 lines of its record in its log cannot be read");
        // A line of a newer tool is not damaged.
        let newer = format!("{log}{IN_LOG}{{\"@t\":\"2026-12-28T00:00:00.000000Z\",\"V\":99}}\n");
        let run = steps_in_log(&newer, JOB, 77, 1, true).unwrap();
        assert!(
            run.parts().1[1].contains("(the line has format version 99, this reader knows "),
            "{run:?}"
        );
        for n in 0..MOST_MISSING + 5 {
            paddock_run::launch::not_recorded(dir.path(), &trace, &format!("Test {n}"), "no thread", &Default::default()).unwrap();
        }
        let many = steps_for_the_log(dir.path(), &get);
        assert_eq!(many.lines().count(), MOST_MISSING);
        assert!(many.ends_with("not measured: 7 more things that are not recorded\n"), "{many}");
        // No record is nothing to say; one that cannot be read (here a file stands in the folder's place) is.
        let folder = dir.path().join(trace.as_str());
        std::fs::rename(&folder, dir.path().join("away")).unwrap();
        assert_eq!(steps_for_the_log(dir.path(), &get), "");
        std::fs::write(&folder, "").unwrap();
        let said = steps_for_the_log(dir.path(), &get);
        assert!(
            said.starts_with("job-record: not measured: the run ci-77-1-crate has no record: "),
            "{said}"
        );
    }

    const PASSED_LOG: &str = "2026-11-29T10:00:00Z Job: x\n2026-11-29T10:01:00Z Cleaning up container for job x\n";

    #[test]
    fn a_record_round_trips_and_a_partial_one_is_refused() {
        let r = record("success", &[("tests", "success"), ("lint", "skipped")]);
        assert_eq!(JobRecord::parse(&serde_json::to_string(&r.to_json()).unwrap()), Ok(r.clone()));
        for ended_early in [Some(true), Some(false)] {
            let r = JobRecord { ended_early, ..r.clone() };
            assert_eq!(JobRecord::parse(&serde_json::to_string(&r.to_json()).unwrap()), Ok(r));
        }
        for bad in [
            r#"{"version":1,"job":"a","run":1,"attempt":1,"status":"success","steps":[],"ended":"x","ended_early":"no"}"#,
            "",
            "{}",
            "[]",
            r#"{"version":2,"job":"a","run":1,"attempt":1,"status":"success","steps":[],"ended":"x"}"#,
            r#"{"version":1,"job":"a","run":1,"attempt":1,"status":"success","steps":[{"name":"s"}],"ended":"x"}"#,
            r#"{"version":1,"job":"a","run":"1","attempt":1,"status":"success","steps":[],"ended":"x"}"#,
        ] {
            assert!(JobRecord::parse(bad).is_err(), "{bad:?} must not parse");
        }
    }

    #[test]
    fn the_artifact_name_is_a_slug_of_the_job_with_the_attempt() {
        assert_eq!(artifact_name(JOB, 2), "job-record-crate-ubuntu-latest-2-3-a2");
        assert_eq!(artifact_name("app ${{ x }} (a)", 1), "job-record-app-x-a-a1");
        assert_ne!(
            artifact_name(JOB, 1),
            artifact_name(JOB, 2),
            "a rerun attempt never reuses the name (v4 refuses a second upload)"
        );
    }

    #[test]
    fn the_steps_context_gives_the_steps_with_an_id_in_order() {
        let ctx =
            r#"{"build":{"outcome":"success","conclusion":"success","outputs":{}},"test":{"outcome":"failure","conclusion":"success"}}"#;
        let steps = steps_of(ctx).unwrap();
        assert_eq!(
            steps.iter().map(|s| (s.name.as_str(), s.outcome.as_str())).collect::<Vec<_>>(),
            vec![("build", "success"), ("test", "failure")]
        );
        assert_eq!(steps_of("{}").unwrap(), vec![]);
        assert_eq!(steps_of("null").unwrap(), vec![], "toJSON of no step with an id may be null");
        for bad in ["", "[1]", r#"{"a":{"outcome":3}}"#, r#"{"a":{}}"#] {
            assert!(steps_of(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_record_proves_a_lost_report_only_when_the_job_and_every_step_succeeded() {
        assert_eq!(record("success", &[("a", "success"), ("b", "skipped")]).proof(), Proof::AllPassed);
        assert_eq!(record("success", &[]).proof(), Proof::AllPassed);
        for (status, steps) in [
            ("failure", &[("a", "success")][..]),
            ("cancelled", &[]),
            ("success", &[("a", "success"), ("tests", "failure")]),
            ("success", &[("a", "cancelled")]),
            ("success", &[("a", "")]),
            ("", &[]),
        ] {
            assert!(matches!(record(status, steps).proof(), Proof::Failing(_)), "{status} {steps:?}");
        }
        let early = |ended_early| JobRecord {
            ended_early,
            ..record("success", &[("a", "success")])
        };
        assert!(matches!(early(Some(true)).proof(), Proof::Failing(w) if w.contains("ended early")));
        assert_eq!(early(Some(false)).proof(), Proof::AllPassed);
        let Proof::Failing(why) = record("success", &[("tests", "failure")]).proof() else {
            panic!()
        };
        assert!(why.contains("tests") && why.contains("failure"), "{why}");
    }

    #[test]
    fn the_log_shows_a_failure_an_unfinished_job_a_pass_or_nothing() {
        assert_eq!(log_shows(None), LogShows::Missing);
        assert!(
            matches!(log_shows(Some("Job: x\nFailure - Main tests\nCleaning up container for job x\n")), LogShows::Failure(l) if l.starts_with("Failure - "))
        );
        assert!(matches!(
            log_shows(Some("2026-11-29T10:00:00.1Z Job failed\n")),
            LogShows::Failure(_)
        ));
        assert!(matches!(log_shows(Some("")), LogShows::Unfinished(_)));
        assert!(matches!(log_shows(Some("Job: x\nSuccess - Post a\n")), LogShows::Unfinished(_)));
        assert_eq!(log_shows(Some(PASSED_LOG)), LogShows::Passed);
        // A passing test's own `::error::` output is no failure (run 9388).
        assert_eq!(log_shows(Some(&format!("::error::x: expected\n{PASSED_LOG}"))), LogShows::Passed);
    }

    #[test]
    fn a_record_is_read_back_from_the_run_by_job_and_attempt() {
        let r = record("success", &[("tests", "success")]);
        let mut f = server_with(&r);
        assert_eq!(fetch(&mut client(&mut f), 77, 1, JOB), Found::Record(r.clone()));
        // Another attempt or job has another artifact name: nothing there.
        assert!(matches!(fetch(&mut client(&mut f), 77, 2, JOB), Found::Missing(_)));
        assert!(matches!(fetch(&mut client(&mut f), 77, 1, "other"), Found::Missing(_)));
    }

    #[test]
    fn a_record_that_is_expired_for_another_job_or_unreadable_is_never_taken() {
        let r = record("success", &[]);
        let name = artifact_name(JOB, 1);
        // expired
        let mut f = server_with(&r);
        f.json(
            &format!("{API}/runs/77/artifacts?name={name}&limit=50&page=1"),
            json!({"total_count": 1, "artifacts": [{"id": 5, "name": name, "expired": true}]}),
        );
        assert!(matches!(fetch(&mut client(&mut f), 77, 1, JOB), Found::Missing(_)));
        // a record of another job under this name, another run, another attempt
        for other in [
            JobRecord {
                job: "other".into(),
                ..r.clone()
            },
            JobRecord { run: 78, ..r.clone() },
            JobRecord { attempt: 2, ..r.clone() },
        ] {
            let mut f = server_with(&r);
            f.zip(
                &format!("{API}/artifacts/5/zip"),
                zip_of(RECORD_FILE, serde_json::to_string(&other.to_json()).unwrap().as_bytes(), false),
            );
            assert!(
                matches!(fetch(&mut client(&mut f), 77, 1, JOB), Found::Unreadable(w) if w.contains("not for")),
                "{other:?}"
            );
        }
        // garbage, a zip without the file, a server error
        let mut f = server_with(&r);
        f.zip(&format!("{API}/artifacts/5/zip"), zip_of(RECORD_FILE, b"not json", false));
        assert!(matches!(fetch(&mut client(&mut f), 77, 1, JOB), Found::Unreadable(_)));
        f.zip(&format!("{API}/artifacts/5/zip"), zip_of("other.json", b"{}", false));
        assert!(matches!(fetch(&mut client(&mut f), 77, 1, JOB), Found::Unreadable(_)));
        f.error(
            &format!("{API}/runs/77/artifacts?name={name}&limit=50&page=1"),
            "curl exited with 22: error: 500",
        );
        assert!(matches!(fetch(&mut client(&mut f), 77, 1, JOB), Found::Unreadable(_)));
    }

    #[test]
    fn a_missing_log_or_a_log_that_shows_every_step_passed_asks_the_record() {
        let ok = record("success", &[("tests", "success")]);
        // 9502: no log, and the server's steps all failed; 9501: the log and the server's steps agree that everything passed.
        for (log, job) in [(None, job_with(1, "failure")), (None, job(1)), (Some(PASSED_LOG), job(1))] {
            let mut f = server_with(&ok);
            let l = lost_report(&mut client(&mut f), &run_info(), 1, &job, log);
            assert!(
                matches!(&l, Some(Lost::Proven(n)) if n.contains("report lost") && n.contains(JOB) && n.contains("record")),
                "{log:?}: {l:?}"
            );
            // the record shows a failing step: red
            let bad = record("success", &[("tests", "failure")]);
            let mut f = server_with(&bad);
            let l = lost_report(&mut client(&mut f), &run_info(), 1, &job, log);
            assert!(matches!(&l, Some(Lost::Failing(w)) if w.contains("tests")), "{log:?}: {l:?}");
            // no record: not measured, never a pass
            let mut f = Fake::default();
            let l = lost_report(&mut client(&mut f), &run_info(), 1, &job, log);
            assert!(matches!(&l, Some(Lost::NotMeasured(w)) if w.contains("record")), "{log:?}: {l:?}");
        }
    }

    #[test]
    fn a_log_that_shows_a_failure_or_stops_early_or_disagrees_with_the_servers_steps_is_never_overridden_by_a_record() {
        let ok = record("success", &[("tests", "success")]);
        for (log, job) in [
            ("Job: x\nFailure - Main t\nCleaning up container for job x\n", job(1)),
            ("", job(1)),
            ("Job: x\nSuccess - Post a\n", job(1)),
            // A failing step in the server's records, no step that passed, and a log that does not end `Job succeeded`.
            (PASSED_LOG, job_with(1, "failure")),
        ] {
            let mut f = server_with(&ok);
            assert_eq!(lost_report(&mut client(&mut f), &run_info(), 1, &job, Some(log)), None, "{log:?}");
            assert!(f.requested().is_empty(), "no artifact is read for {log:?}: {:?}", f.requested());
        }
    }

    /// Runs 10149 and 9280 (user decision 388 (2026-12-12) over 137): the log runs clean to `Job succeeded`, the server's records show a
    /// step that passed and later ones `failure`. The record decides: every step passed is green (decision 172), no record is the mismatch,
    /// not measured, with the rerun of that job alone as the next step.
    #[test]
    fn a_clean_log_against_failing_server_steps_is_decided_by_the_record() {
        let job = TimedJob::from_json(&json!({"id": 9, "name": JOB, "conclusion": "failure", "steps": [
            {"name": "Tests", "number": 1, "conclusion": "success"},
            {"name": "Tests with the optional features off", "number": 2, "conclusion": "failure"},
        ]}));
        let log = "2026-12-11T17:17:30Z Job: x\n2026-12-11T17:17:39Z Cleaning up container for job x\n2026-12-11T17:17:39Z Cleaning up network for job x\n2026-12-11T17:17:39Z Job succeeded\n";
        let mut f = server_with(&record("success", &[("tests", "success")]));
        let l = lost_report(&mut client(&mut f), &run_info(), 1, &job, Some(log));
        assert!(matches!(&l, Some(Lost::Proven(n)) if n.contains("report lost")), "{l:?}");
        let mut f = Fake::default();
        let l = lost_report(&mut client(&mut f), &run_info(), 1, &job, Some(log));
        assert!(
            matches!(&l, Some(Lost::NotMeasured(w)) if w.starts_with(super::super::infra::STATE_MISMATCH_WHAT) && w.contains("rerun that job alone")),
            "{l:?}"
        );
    }

    const CUT_LOG: &str = "2026-11-29T10:00:00Z Job: x\n2026-11-29T10:00:01Z Starting 2691 tests across 46 binaries\n2026-11-29T10:00:02Z         PASS [   0.002s] ( 659/2691) a b::c d\n";

    /// Job 1 with the log that the server has of it.
    fn read_and_ask(f: &mut Fake) -> Finish {
        let mut client = client(f);
        let log = client.log(1);
        finished(&mut client, 77, 1, &job(1), &log)
    }

    #[test]
    fn a_job_is_finished_by_its_log_or_by_its_record_and_a_cut_log_alone_is_not_complete() {
        let ok = record("success", &[("tests", "success")]);
        let ask = |log: Option<&str>, rec: Option<&JobRecord>| {
            let mut f = rec.map_or_else(Fake::default, server_with);
            if let Some(l) = log {
                f.log(1, l);
            }
            read_and_ask(&mut f)
        };
        // The log shows the finished run: no record is asked for.
        assert_eq!(ask(Some(PASSED_LOG), None), Finish::Finished(None));
        // Run 9510: a log that stops at test 659 of 2691. No record: not complete.
        assert!(matches!(ask(Some(CUT_LOG), None), Finish::Cut(w) if w.contains("summary") || w.contains("record")));
        // No log at all: not complete either (nothing shows the run finished).
        assert!(matches!(ask(None, None), Finish::NoLog(_)));
        // The cut log with the job's record showing a finished green job: finished, named.
        assert!(matches!(ask(Some(CUT_LOG), Some(&ok)), Finish::Finished(Some(n)) if n.contains("record")));
        assert!(matches!(ask(None, Some(&ok)), Finish::Finished(Some(_))));
        // The record shows a failing step: not finished green.
        let bad = record("failure", &[("tests", "failure")]);
        assert!(matches!(ask(Some(CUT_LOG), Some(&bad)), Finish::Failing(w) if w.contains("tests") || w.contains("failure")));
        // A log with a failure marker is no finished green job whatever a record says.
        assert!(matches!(
            ask(Some("Job: x\nFailure - Main t\nCleaning up container for job x\n"), Some(&ok)),
            Finish::Failing(_)
        ));
        // It left out its later steps: no finished green job for any reader of one, whatever its record says.
        let end = |early| format!("::group::{RECORD_STEP}\n{}{PASSED_LOG}", job_end::line(early));
        assert!(matches!(ask(Some(&end(true)), Some(&ok)), Finish::Cut(w) if w.contains("ended early")));
        assert_eq!(ask(Some(&end(false)), None), Finish::Finished(None));
        // An unreadable log is not measured, and asks no record.
        let mut f = server_with(&ok);
        f.fail(1, "curl exited with 28: timed out");
        assert!(matches!(read_and_ask(&mut f), Finish::Unread(_)));
    }

    #[test]
    fn write_puts_the_record_in_a_file_and_names_the_artifact_for_the_upload_step() {
        let d = tempfile::tempdir().unwrap();
        let out = d.path().join("output");
        let a = WriteArgs {
            job_name: JOB.into(),
            status: "success".into(),
            steps: r#"{"tests":{"outcome":"success","conclusion":"success","outputs":{}}}"#.into(),
            dir: d.path().join("rec"),
            run: 77,
            attempt: 2,
            output: Some(out.clone()),
        };
        let report = write(&a).unwrap();
        assert!(report.text.contains("job result record"), "{}", report.text);
        let written = JobRecord::parse(&std::fs::read_to_string(d.path().join("rec").join(RECORD_FILE)).unwrap()).unwrap();
        assert_eq!(
            (written.job.as_str(), written.run, written.attempt, written.status.as_str()),
            (JOB, 77, 2, "success")
        );
        assert_eq!(
            written.steps,
            vec![StepResult {
                name: "tests".into(),
                outcome: "success".into()
            }]
        );
        let outputs = std::fs::read_to_string(&out).unwrap();
        assert!(outputs.contains(&format!("name={}\n", artifact_name(JOB, 2))), "{outputs}");
        assert!(
            outputs.contains(&format!("path={}", d.path().join("rec").join(RECORD_FILE).display())),
            "{outputs}"
        );
        // a steps context that is not JSON writes nothing and says what to do
        let bad = WriteArgs {
            steps: "nope".into(),
            dir: d.path().join("bad"),
            ..a
        };
        assert!(write(&bad).is_err());
        assert!(!d.path().join("bad").try_exists().unwrap());
    }

    #[test]
    fn the_program_records_of_this_job_go_up_with_its_record() {
        let d = tempfile::tempdir().unwrap();
        let (rec, out) = (d.path().join("rec"), d.path().join("output"));
        for run in ["ci-77-2-quick-checks", "ci-76-1-quick-checks"] {
            std::fs::create_dir_all(rec.join(run)).unwrap();
        }
        let a = WriteArgs {
            job_name: JOB.into(),
            status: "success".into(),
            steps: "{}".into(),
            dir: rec.clone(),
            run: 77,
            attempt: 2,
            output: Some(out.clone()),
        };
        let get = |name: &str| match name {
            "GITHUB_JOB" => Some("Quick checks".to_string()),
            "GITHUB_RUN_ID" => Some("77".to_string()),
            "GITHUB_RUN_ATTEMPT" => Some("2".to_string()),
            _ => None,
        };
        write_for(&a, None, &get).unwrap();
        let own = rec.join("ci-77-2-quick-checks");
        let want = format!(
            "path<<END-OF-PATHS\n{}\n{}\nEND-OF-PATHS\n",
            rec.join(RECORD_FILE).display(),
            own.display()
        );
        let outputs = std::fs::read_to_string(&out).unwrap();
        assert!(outputs.ends_with(&want), "{outputs}");
    }

    #[test]
    fn the_values_the_job_kept_are_in_its_record_and_a_job_with_none_has_no_key() {
        let d = tempfile::tempdir().unwrap();
        let args = |dir: &std::path::Path| WriteArgs {
            job_name: "ui".into(),
            status: "success".into(),
            steps: "{}".into(),
            dir: dir.to_path_buf(),
            run: 5,
            attempt: 1,
            output: None,
        };
        // Not `write`: in a recorded job that adds the versions of the tools.
        write_for(&args(d.path()), None, &|_| None).unwrap();
        // The job's word about its end stands in its log and in its record, as the later steps read it.
        for (set, end) in [(None, End::Whole), (Some("1"), End::Early)] {
            let get = |name: &str| {
                if name == "PADDOCK_JOB_ABORTED" {
                    set.map(String::from)
                } else {
                    None
                }
            };
            let d = tempfile::tempdir().unwrap();
            let said = write_for(&args(d.path()), None, &get).unwrap().text;
            assert_eq!(job_end::read(&format!("::group::{RECORD_STEP}\n{said}")), end, "{said}");
            let kept = JobRecord::parse(&std::fs::read_to_string(d.path().join(RECORD_FILE)).unwrap()).unwrap();
            assert_eq!(kept.ended_early, Some(end == End::Early));
        }
        let bare: Value = serde_json::from_str(&std::fs::read_to_string(d.path().join(RECORD_FILE)).unwrap()).unwrap();
        assert!(bare.get("metrics").is_none(), "{bare}");
        std::fs::write(
            d.path().join(crate::ci_host::sccache_stats::METRICS_FILE),
            r#"{"memory_peak_mb": 500, "oom_kill": 1, "cache_hits": 12}"#,
        )
        .unwrap();
        for (name, held) in [("npm", true), ("browser", false)] {
            crate::ci_host::node_caches::note_cache(d.path(), name, Ok(held)).unwrap();
        }
        // `note_cache` takes the job's temp folder, in which the record's own folder lies.
        let mut said = std::fs::read_to_string(d.path().join(crate::ci_host::sccache_stats::METRICS_DIR).join(CACHES_FILE)).unwrap();
        said += "cache-report: name=dev-tool outcome=partial saved=no key=k\ncache-report: name=dev-tool outcome=save saved=yes key=k\n";
        said += "cache-report: name=tauri-tools outcome=skipped saved=n/a key=none\n";
        std::fs::write(d.path().join(CACHES_FILE), said).unwrap();
        let tools = serde_json::json!({"cargo": "1.100.0"});
        write_for(&args(d.path()), Some(tools.clone()), &|_| None).unwrap();
        let with: Value = serde_json::from_str(&std::fs::read_to_string(d.path().join(RECORD_FILE)).unwrap()).unwrap();
        assert_eq!(
            with["metrics"],
            serde_json::json!({
                "memory_peak_mb": 500, "oom_kill": 1, "cache_hits": 12, "tools": tools,
                // What was not asked is null, which the views show as not measured.
                "caches": {"npm": "kept on this machine", "browser": "not found", "dev-tool": "found in part", "tauri-tools": null},
            })
        );
        assert_eq!(
            versions(&["git".into(), "no-such-program-here".into()])
                .unwrap()
                .as_object()
                .unwrap()
                .len(),
            1
        );
        // One that is there and gives no version is named as such.
        #[cfg(unix)]
        assert_eq!(versions(&["false".into()]), Some(serde_json::json!({"false": null})));
        // A list that is there and cannot be read, or a line of it that cannot, is said: it is not the same as a job without caches.
        std::fs::write(d.path().join(CACHES_FILE), "cache-report: name=half outcome=miss\n").unwrap();
        assert_eq!(
            caches(d.path()),
            Some(serde_json::json!({"a cache with a line that cannot be read": null}))
        );
        std::fs::remove_file(d.path().join(CACHES_FILE)).unwrap();
        assert_eq!(caches(d.path()), None);
        std::fs::create_dir(d.path().join(CACHES_FILE)).unwrap();
        assert_eq!(caches(d.path()), Some(Value::Null));
        // Settings that name the tools and cannot be read.
        assert_eq!(tools_at(Some(d.path())), Some(Value::Null));
        assert_eq!(tools_at(None), Some(Value::Null));
        // The reader still reads it (an unknown key is ignored).
        assert!(JobRecord::parse(&serde_json::to_string(&with).unwrap()).is_ok());
        // The action writes the record into the folder the metrics are kept in.
        let action =
            std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.gitea/actions/job-record/action.yml"))
                .unwrap();
        assert!(
            action.contains(&format!("\"$RUNNER_TEMP/{}\"", crate::ci_host::sccache_stats::METRICS_DIR)),
            "the two folders agree"
        );
    }
}
