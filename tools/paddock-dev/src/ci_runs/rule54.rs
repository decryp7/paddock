//! `ci rule54`: rule 54 in one command (user decision 271, 2026-12-05). A change that touches an app's release path or the shared
//! crates builds that app's installers before it lands, once per train. An integrator did this by hand: push a throwaway ref (the train
//! tip plus one commit that makes every app active, because `docs/ci-active-apps.toml` has `active = []`), dispatch each
//! `<app>-release.yml` on it with gates on and the bundle built, Pitcrew last, wait on each run id and read the verdicts.
//!
//! The pieces already existed and are reused, never copied (ER-22): the planner names the reached apps (`./dev plan`,
//! [`crate::queue::real::run_planner`]), the throwaway is made and pushed in the tool's own clone as a trial ref is
//! ([`crate::queue::real::GitTrain`], hooks off), the dispatch is [`crate::queue::real::dispatch_held`] (runner-busy guard, dispatch
//! token, the run found by that token: the handle held, ER-51), the wait is [`crate::wait::CiRunProbe`] and the jobs and logs are
//! read through [`super::client::Client`].
//!
//! One run at a time, in the declared order (`last` in the register; Pitcrew), so one integration CI holds a runner class at a time
//! (ER-24). A run that fails only in jobs whose log shows the artifact upload timing out ([`classify`]) is an infra fault: its failed
//! jobs are rerun once (`rerun-failed-jobs` on the same run), never more. Every other red stays red. A red the register accepts
//! ([`REGISTER`], ER-46) reads `accepted:` with its user decision. One line per app: `green`, `red: <job>: <first error>`,
//! `accepted: <reason>`, `not measured: <why>` (never a pass, ER-33). Exit 5 on a red, 6 on a not-measured, else 0. The throwaway ref
//! is never deleted here: it is listed at the end and the user removes it.
//!
//! It runs inside the integrator's train sequence, which holds the train's CI reservation, so it does not wait on that reservation
//! itself (user, 2026-12-05). It starts no dispatch in the quiet window of the nightly ([`QUIET_WINDOW`]), and it records its result
//! for `./dev ci landing-held` ([`record`], keyed by the train tip): a landing needs rule 54 green or accepted when it applies.
//!
//! This is a tool, not a check: it has no report-only phase (ER-41).

pub mod member;
mod real;
pub mod record;
#[cfg(test)]
mod tests;

use super::client::{Client, TimedJob};
use super::job_record::{LogShows, log_shows};
use crate::job_outcome::JobOutcome;
use crate::log_text::plain;
use crate::queue::ports::Sent;
use clap::Args;
use paddock_ci_config::jobs::triggers;
use paddock_cli::{CliError, Exit, Report};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::PathBuf;

pub use crate::registers::RULE54 as REGISTER;

/// Failed jobs whose log is read for their first error; a run that fails in more reads this many (the others are counted).
pub const MAX_LOGS: usize = 5;

/// The nightly's quiet window in local time, `((hour, minute) from, (hour, minute) to)`, start included and end excluded (the nightly runs at
/// 05:03): no dispatch of this command starts inside it.
pub const QUIET_WINDOW: ((u32, u32), (u32, u32)) = ((4, 30), (6, 30));

/// Whether local `hour:minute` is inside [`QUIET_WINDOW`].
pub fn in_quiet_window(hour: u32, minute: u32) -> bool {
    let at = hour * 60 + minute;
    let ((fh, fm), (th, tm)) = QUIET_WINDOW;
    at >= fh * 60 + fm && at < th * 60 + tm
}

/// The text that refuses a dispatch at local `hour:minute`, or `None` outside the window.
pub fn window_refusal(hour: u32, minute: u32) -> Option<String> {
    in_quiet_window(hour, minute).then(|| {
        let ((fh, fm), (th, tm)) = QUIET_WINDOW;
        format!(
            "it is {hour:02}:{minute:02} local, inside the nightly's quiet window {fh:02}:{fm:02} to {th:02}:{tm:02}: no dispatch starts now; run it again after {th:02}:{tm:02}"
        )
    })
}

/// What the artifact upload prints when the server does not answer (`@actions/artifact` v2 through the runner): both parts must be
/// in the log, and the failed step must be an upload step ([`classify`]).
const UPLOAD_TIMEOUT: [&str; 2] = ["Failed to CreateArtifact", "Request timeout"];

// ---- the register ----

/// A red the user accepted (ER-46: the register only shrinks; each entry names its user decision and a review date). It is matched on
/// the failing TEST read from the job's log, never on job or step words: the job must have exactly one failing test, that test must be
/// in a binary whose id holds `binary` and its name must start with `test_prefix`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accepted {
    /// The app.
    pub app: String,
    /// A word of the nextest binary id of the test (`endings`).
    pub binary: String,
    /// The start of the test's name (`the_act_gate_sees_`).
    pub test_prefix: String,
    /// The user decision number.
    pub decision: u32,
    /// The day it was decided.
    pub decided: String,
    /// The day it is reviewed again (ER-41): past it, the line says so.
    pub review: String,
    /// When the acceptance ends.
    pub ends: String,
    /// Why.
    pub reason: String,
}

/// `docs/ci-rule54.toml`, parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Register {
    /// The policy sentence (one place, ER-46).
    pub policy: String,
    /// The apps dispatched after all others, in this order.
    pub last: Vec<String>,
    /// The accepted reds.
    pub accepted: Vec<Accepted>,
}

fn day(t: &toml::Table, key: &str, what: &str) -> Result<String, String> {
    let s = t
        .get(key)
        .and_then(toml::Value::as_str)
        .ok_or_else(|| format!("{REGISTER}: {what} has no `{key}`"))?;
    s.parse::<jiff::civil::Date>()
        .map_err(|e| format!("{REGISTER}: {what}: `{key}` {s:?} is not a day (YYYY-MM-DD): {e}"))?;
    Ok(s.to_string())
}

fn words(t: &toml::Table, key: &str, what: &str, required: bool) -> Result<Vec<String>, String> {
    let Some(v) = t.get(key) else {
        return if required {
            Err(format!("{REGISTER}: {what} has no `{key}`"))
        } else {
            Ok(Vec::new())
        };
    };
    let list = v
        .as_array()
        .ok_or_else(|| format!("{REGISTER}: {what}: `{key}` is not a list of words"))?;
    let out: Vec<String> = list
        .iter()
        .map(|w| w.as_str().filter(|w| !w.trim().is_empty()).map(|w| w.to_ascii_lowercase()))
        .collect::<Option<_>>()
        .ok_or_else(|| format!("{REGISTER}: {what}: `{key}` holds something that is not a word"))?;
    if required && out.is_empty() {
        return Err(format!("{REGISTER}: {what}: `{key}` is empty"));
    }
    Ok(out)
}

impl Register {
    /// Parses the register; an unknown key, a missing field or a bad day is an error, never "nothing accepted" by accident (ER-33).
    pub fn parse(text: &str) -> Result<Register, String> {
        let t: toml::Table = text.parse().map_err(|e| format!("{REGISTER} is not TOML: {e}"))?;
        if let Some(k) = t.keys().find(|k| !["policy", "last", "accepted"].contains(&k.as_str())) {
            return Err(format!("{REGISTER}: unknown key {k:?} (keys: policy, last, accepted)"));
        }
        let policy = t
            .get("policy")
            .and_then(toml::Value::as_str)
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .ok_or_else(|| format!("{REGISTER}: `policy` is missing or empty"))?
            .to_string();
        let last = words(&t, "last", "the register", true)?;
        let mut accepted = Vec::new();
        for (i, entry) in t
            .get("accepted")
            .map(|a| {
                a.as_array()
                    .ok_or_else(|| format!("{REGISTER}: `accepted` is not a list of tables"))
            })
            .transpose()?
            .into_iter()
            .flatten()
            .enumerate()
        {
            let what = format!("accepted entry {}", i + 1);
            let e = entry.as_table().ok_or_else(|| format!("{REGISTER}: {what} is not a table"))?;
            if let Some(k) = e
                .keys()
                .find(|k| !["app", "binary", "test_prefix", "decision", "decided", "review", "ends", "reason"].contains(&k.as_str()))
            {
                return Err(format!("{REGISTER}: {what}: unknown key {k:?}"));
            }
            let text_of = |k: &str| {
                e.get(k)
                    .and_then(toml::Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .ok_or_else(|| format!("{REGISTER}: {what} has no `{k}`"))
            };
            let decision = e
                .get("decision")
                .and_then(toml::Value::as_integer)
                .and_then(|n| u32::try_from(n).ok())
                .filter(|n| *n > 0)
                .ok_or_else(|| format!("{REGISTER}: {what} has no `decision` (the user decision number)"))?;
            accepted.push(Accepted {
                app: text_of("app")?,
                binary: text_of("binary")?,
                test_prefix: text_of("test_prefix")?,
                decision,
                decided: day(e, "decided", &what)?,
                review: day(e, "review", &what)?,
                ends: text_of("ends")?,
                reason: text_of("reason")?,
            });
        }
        Ok(Register { policy, last, accepted })
    }

    /// The register of the checkout at `root`.
    pub fn load(root: &std::path::Path) -> Result<Register, String> {
        let text = std::fs::read_to_string(root.join(REGISTER)).map_err(|e| format!("{REGISTER} cannot be read ({e})"))?;
        Register::parse(&text)
    }

    /// The entry that accepts a red of `app`'s job whose log names `tests` as its failing tests, if any: `tests` is `None` when the log
    /// has no whole nextest run (then nothing is accepted), and the job must have exactly one failing test.
    pub fn accepts(&self, app: &str, tests: Option<&[(String, String)]>) -> Option<&Accepted> {
        let [(binary, test)] = tests? else { return None };
        self.accepted
            .iter()
            .find(|a| a.app == app && binary.contains(a.binary.as_str()) && test.starts_with(a.test_prefix.as_str()))
    }
}

// ---- which apps, in which order ----

/// One release workflow to dispatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// The app (`apps/<app>`).
    pub app: String,
    /// Its release workflow file (`dyno-release.yml`).
    pub workflow: String,
    /// Whether the workflow declares the `gates` input (the demos' do not: their gates job always runs).
    pub takes_gates: bool,
    /// Whether it declares the `bundles` input (Debrief's way to ask for the installers on a manual run).
    pub takes_bundles: bool,
}

/// The release workflow of each app, from the app's declared contract: `workflow` in `apps/<app>/paddock.ci.json` (Debrief's
/// `debrief.yml`) or else the app's own `<app>-release.yml` (AGENTS.md, "Workflows are named after their app": an app whose gates
/// fit one Linux job, or that is a leg of ci.yml, releases through it). An app with neither has no release workflow. The inputs it
/// takes are read through the job model's trigger reader, never by matching text (ER-42).
pub fn release_workflows(root: &std::path::Path) -> Result<BTreeMap<String, Target>, String> {
    let mut out = BTreeMap::new();
    let apps = root.join("apps");
    for e in std::fs::read_dir(&apps).map_err(|e| format!("{} cannot be read ({e})", apps.display()))? {
        let app = e.map_err(|e| e.to_string())?.file_name().to_string_lossy().into_owned();
        let contract = apps.join(&app).join("paddock.ci.json");
        let Ok(text) = std::fs::read_to_string(&contract) else { continue };
        let declared =
            serde_json::from_str::<Value>(&text).map_err(|e| format!("apps/{app}/paddock.ci.json is not JSON: {e}"))?["workflow"]
                .as_str()
                .filter(|w| !w.is_empty() && w.ends_with(".yml") && !w.contains('/'))
                .map(str::to_string);
        let own = format!("{app}-release.yml");
        let workflow = match declared {
            Some(w) => w,
            None if root.join(".gitea/workflows").join(&own).is_file() => own,
            None => continue,
        };
        let path = root.join(".gitea/workflows").join(&workflow);
        let wf = std::fs::read_to_string(&path).map_err(|e| format!("{workflow} (the release workflow of {app}) cannot be read ({e})"))?;
        let t = triggers(&wf).map_err(|_| format!("workflow file {workflow} is not read by the CI job model"))?;
        out.insert(
            app.clone(),
            Target {
                app,
                takes_gates: t.takes_input("gates"),
                takes_bundles: t.takes_input("bundles"),
                workflow,
            },
        );
    }
    Ok(out)
}

/// The apps the planner's answer (`dev plan <base> <head>`) reaches: its `apps`, or every release app when it runs everything.
pub fn reached_apps(plan: &Value, release: &BTreeMap<String, Target>) -> BTreeSet<String> {
    if plan["all"] == Value::Bool(true) {
        return release.keys().cloned().collect();
    }
    plan["apps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| a.as_str().map(str::to_string))
        .collect()
}

/// The targets for the reached apps in dispatch order (alphabetical, then the register's `last` apps at the end in its order), and the
/// reached apps that have no release workflow, each with why (they are shown, never silently dropped).
pub fn select(reached: &BTreeSet<String>, release: &BTreeMap<String, Target>, register: &Register) -> (Vec<Target>, Vec<(String, String)>) {
    let mut first = Vec::new();
    let mut skipped = Vec::new();
    for app in reached {
        match release.get(app) {
            Some(t) if !register.last.contains(app) => first.push(t.clone()),
            Some(_) => {}
            None => skipped.push((
                app.clone(),
                format!("no release workflow declared (no `workflow` in apps/{app}/paddock.ci.json and no {app}-release.yml): nothing to dispatch"),
            )),
        }
    }
    for app in &register.last {
        if reached.contains(app)
            && let Some(t) = release.get(app)
        {
            first.push(t.clone());
        }
    }
    (first, skipped)
}

// ---- reading a run ----

/// Why a failed job failed, as far as its own log says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// The infrastructure, not the code: the artifact upload timed out. Holds what was seen.
    Infra(&'static str),
    /// Anything else, or nothing recognised: a real red.
    Real,
}

/// An infra fault only when the log shows the upload timing out AND every failed step is an upload step; a log that shows another
/// error, no log, or a step that is not an upload is a real red (an unrecognised red is never rerun and never green, ER-33).
pub fn classify(failed_steps: &[String], log: Option<&str>) -> Fault {
    let upload = |s: &String| {
        let s = s.to_ascii_lowercase();
        s.contains("upload") || s.contains("artifact")
    };
    match log {
        Some(l) if !failed_steps.is_empty() && failed_steps.iter().all(upload) && UPLOAD_TIMEOUT.iter().all(|p| l.contains(p)) => {
            Fault::Infra("the artifact upload timed out (CreateArtifact: Request timeout)")
        }
        _ => Fault::Real,
    }
}

/// What a log line that starts with an error says: an annotation (`::error::`, `##[error]`) or a rustc error (`error[E0433]: ...`).
/// A line that only mentions an annotation, such as a script's `echo "::error::rustup is not installed"` that the runner prints as
/// the step's source, is not an error of the job (run 9846).
fn error_text(line: &str) -> Option<&str> {
    let l = line.trim_start();
    if let Some(rest) = l.strip_prefix("::error::").or_else(|| l.strip_prefix("##[error]")) {
        return Some(rest);
    }
    let code = l.strip_prefix("error[E")?;
    let digits = code.bytes().take_while(u8::is_ascii_digit).count();
    (digits > 0 && code[digits..].starts_with("]:")).then_some(l)
}

/// The first error of a failed job: the first line that is an error ([`error_text`]), else the runner's own failure line, else the
/// failed step.
pub fn first_error(log: Option<&str>, failed_steps: &[String]) -> String {
    let clip = |s: &str| -> String { s.trim().chars().take(160).collect() };
    if let Some(log) = log {
        for l in log.lines() {
            if let Some(rest) = error_text(&plain(l)) {
                return clip(rest);
            }
        }
        if let LogShows::Failure(m) = log_shows(Some(log)) {
            return clip(&m);
        }
    }
    match failed_steps.first() {
        Some(s) => format!("step {s:?} failed (no error line in its log)"),
        None => "no error line and no failed step found".to_string(),
    }
}

/// A failed job, read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedJob {
    /// The job's name.
    pub name: String,
    /// Its failed steps.
    pub steps: Vec<String>,
    /// Its fault class.
    pub fault: Fault,
    /// Its first error.
    pub error: String,
    /// The tests its nextest log shows failed, `None` when the log has no whole nextest run (or no log): nothing is accepted then.
    pub tests: Option<Vec<(String, String)>>,
}

/// A finished run, read once: its conclusion, its failed jobs and whether a bundle job passed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunRead {
    /// The run.
    pub run: u64,
    /// Its attempt (a rerun is the next attempt of the same run).
    pub attempt: u64,
    /// `success`, `failure`, `cancelled`... (the status when the server gave no conclusion).
    pub conclusion: String,
    /// Failed jobs (the jobs that ran a step; a caller of a reusable workflow only when no job under it failed).
    pub failed: Vec<FailedJob>,
    /// How many failed jobs there were beyond [`MAX_LOGS`] (their logs were not read).
    pub unread: usize,
    /// Jobs that were cancelled, unfinished or ended in a word this reader does not know.
    pub unsettled: Vec<String>,
    /// A bundle job ran and passed: the installers were built (a green run with none proves nothing, ER-33).
    pub bundle_passed: bool,
}

/// Reads run `run`: one call for the run and one for its jobs, then one log per failed job, at most [`MAX_LOGS`] (the budget a test
/// holds: a green run costs two calls).
pub fn read_run(client: &mut Client, run: u64) -> Result<RunRead, String> {
    let info = client.run(run)?.ok_or_else(|| format!("the server has no run {run}"))?;
    let conclusion = if info.conclusion.is_empty() {
        info.status.clone()
    } else {
        info.conclusion.clone()
    };
    let jobs = client
        .timed_jobs(run)?
        .ok_or_else(|| format!("the server has no job list for run {run}"))?;
    let mut failed_jobs: Vec<&TimedJob> = jobs.iter().filter(|j| j.outcome == JobOutcome::Failed && !j.is_caller()).collect();
    if failed_jobs.is_empty() {
        failed_jobs = jobs.iter().filter(|j| j.outcome == JobOutcome::Failed).collect();
    }
    let unread = failed_jobs.len().saturating_sub(MAX_LOGS);
    let mut failed = Vec::new();
    // per-item: the server has no bulk log call; at most MAX_LOGS failed jobs are read, none for a green run
    for j in failed_jobs.into_iter().take(MAX_LOGS) {
        let (log, note) = match client.log(j.id) {
            Ok(l) => (l, None),
            Err(e) => (None, Some(format!("its log could not be read: {e}"))),
        };
        let tests = log
            .as_deref()
            .and_then(|l| crate::nextest_log::read(l).ok())
            .map(|n| n.failed.into_iter().collect::<Vec<_>>());
        failed.push(FailedJob {
            name: j.name.clone(),
            steps: j.failed_steps.clone(),
            tests,
            fault: classify(&j.failed_steps, log.as_deref()),
            error: note.unwrap_or_else(|| first_error(log.as_deref(), &j.failed_steps)),
        });
    }
    let unsettled = jobs
        .iter()
        .filter(|j| matches!(j.outcome, JobOutcome::Cancelled | JobOutcome::Unfinished | JobOutcome::Unknown(_)))
        .map(|j| {
            format!(
                "{} ({})",
                j.name,
                if j.outcome == JobOutcome::Unfinished {
                    "unfinished"
                } else {
                    j.outcome.as_api()
                }
            )
        })
        .collect();
    let bundle_passed = jobs
        .iter()
        .any(|j| !j.is_caller() && j.outcome == JobOutcome::Passed && j.name.to_ascii_lowercase().contains("bundle"));
    Ok(RunRead {
        run,
        attempt: info.run_attempt,
        conclusion,
        failed,
        unread,
        unsettled,
        bundle_passed,
    })
}

// ---- the verdict of one app ----

/// One app's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// The run passed and a bundle job ran.
    Green,
    /// A job failed: its name and first error.
    Red {
        /// The job.
        job: String,
        /// Its first error.
        error: String,
    },
    /// Every failed job is a red the register accepts: its decision and reason.
    Accepted(String),
    /// Nothing proves a pass or a failure.
    NotMeasured(String),
    /// Nothing to dispatch for this app.
    Skipped(String),
}

/// Judges a finished run of `app`. Never green unless the run passed AND a bundle job passed AND nothing is unsettled.
pub fn judge(read: &RunRead, app: &str, register: &Register, today: &str) -> Verdict {
    match read.conclusion.as_str() {
        "success" => {
            if !read.unsettled.is_empty() {
                Verdict::NotMeasured(format!(
                    "run {} is green but these jobs did not settle: {}",
                    read.run,
                    read.unsettled.join(", ")
                ))
            } else if !read.bundle_passed {
                Verdict::NotMeasured(format!(
                    "run {} is green but no bundle job ran, so no installer was built (is {app} active in the throwaway's docs/ci-active-apps.toml?)",
                    read.run
                ))
            } else {
                Verdict::Green
            }
        }
        "failure" => {
            if read.failed.is_empty() {
                return Verdict::NotMeasured(format!("run {} failed but the server lists no failed job", read.run));
            }
            let mut accepted = Vec::new();
            for j in &read.failed {
                match register.accepts(app, j.tests.as_deref()) {
                    Some(a) => accepted.push(format!(
                        "{}: decision {} ({}; review {}{}; {}): {}",
                        j.name,
                        a.decision,
                        a.decided,
                        a.review,
                        if a.review.as_str() < today { ", OVERDUE" } else { "" },
                        a.ends,
                        a.reason
                    )),
                    None => {
                        let more = read.failed.len() - 1 + read.unread;
                        let error = if more > 0 {
                            format!("{} (and {more} more failed job(s))", j.error)
                        } else {
                            j.error.clone()
                        };
                        return Verdict::Red {
                            job: j.name.clone(),
                            error,
                        };
                    }
                }
            }
            if read.unread > 0 {
                return Verdict::NotMeasured(format!(
                    "run {} has {} failed jobs beyond the {MAX_LOGS} read: the accepted ones prove nothing about them",
                    read.run, read.unread
                ));
            }
            Verdict::Accepted(accepted.join("; "))
        }
        "cancelled" => Verdict::NotMeasured(format!("run {} was cancelled: it proves nothing", read.run)),
        other => Verdict::NotMeasured(format!(
            "run {} ended as {other:?}, which is neither a pass nor a failure",
            read.run
        )),
    }
}

/// Whether a red of this read is worth one rerun: it has a failed job no register entry accepts, and every such job is an infra fault.
pub fn infra_only(read: &RunRead, app: &str, register: &Register) -> bool {
    let open: Vec<&FailedJob> = read
        .failed
        .iter()
        .filter(|j| register.accepts(app, j.tests.as_deref()).is_none())
        .collect();
    !open.is_empty() && read.unread == 0 && open.iter().all(|j| matches!(j.fault, Fault::Infra(_)))
}

// ---- the run of the whole command ----

/// One line of the answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The app.
    pub app: String,
    /// Its release workflow, when it has one.
    pub workflow: Option<String>,
    /// The run held for it (ER-51).
    pub run: Option<u64>,
    /// The infra fault that was rerun once, if one was.
    pub reran: Option<String>,
    /// The verdict.
    pub verdict: Verdict,
}

impl Row {
    /// The line printed for the app.
    pub fn line(&self) -> String {
        let run = self.run.map(|r| format!(" [run {r}]")).unwrap_or_default();
        let reran = self.reran.as_ref().map(|w| format!(" [reran once: {w}]")).unwrap_or_default();
        match &self.verdict {
            Verdict::Green => format!("{}: green{run}{reran}", self.app),
            Verdict::Red { job, error } => format!("{}: red: {job}: {error}{run}{reran}", self.app),
            Verdict::Accepted(why) => format!("{}: accepted: {why}{run}{reran}", self.app),
            Verdict::NotMeasured(why) => format!("{}: not measured: {why}{run}{reran}", self.app),
            Verdict::Skipped(why) => format!("{}: skipped: {why}", self.app),
        }
    }

    fn word(&self) -> &'static str {
        match self.verdict {
            Verdict::Green => "green",
            Verdict::Red { .. } => "red",
            Verdict::Accepted(_) => "accepted",
            Verdict::NotMeasured(_) => "not measured",
            Verdict::Skipped(_) => "skipped",
        }
    }
}

/// The exit of the answer: 5 when an app is red, else 6 when one is not measured, else 0 (green, accepted and skipped pass).
pub fn exit_of(rows: &[Row]) -> Exit {
    if rows.iter().any(|r| matches!(r.verdict, Verdict::Red { .. })) {
        Exit::Findings
    } else if rows.iter().any(|r| matches!(r.verdict, Verdict::NotMeasured(_))) {
        Exit::NotMeasured
    } else {
        Exit::Ok
    }
}

/// How a wait for a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Waited {
    /// The run finished (green or not: [`Ports::read`] says which).
    Finished,
    /// It did not finish within `--max` or the look failed: the last thing seen.
    Unfinished(String),
}

/// The inputs a dispatch of `t` sends: `gates` where the workflow declares it, and `bundles=true` wherever it declares that (Debrief's
/// plan builds the installers only for a manual run with `bundles: true`; run 9840 was sent without it and every bundle job skipped).
pub fn dispatch_inputs(t: &Target, gates: bool) -> Vec<(String, String)> {
    let mut inputs = Vec::new();
    if t.takes_gates {
        inputs.push(("gates".to_string(), gates.to_string()));
    }
    if t.takes_bundles {
        inputs.push(("bundles".to_string(), "true".to_string()));
    }
    inputs
}

/// What [`execute`] needs from the world: the real ones are in `real.rs`, a test's are a script.
pub trait Ports {
    /// Dispatches `t` on `git_ref` (with `gates` when it takes them) and holds the run it started.
    fn dispatch(&mut self, t: &Target, git_ref: &str, gates: bool) -> Sent;
    /// Waits for `run` to finish, bounded.
    fn wait(&mut self, run: u64) -> Waited;
    /// Reads the finished run.
    fn read(&mut self, run: u64) -> Result<RunRead, String>;
    /// `Some(why)` while a dispatch may not start (the quiet window), `Err` when the local time cannot be read (nothing starts then).
    fn window(&mut self) -> Result<Option<String>, String>;
    /// Reruns the failed jobs of `run` (after attempt `after_attempt`) and returns once the next attempt has started.
    fn rerun_failed(&mut self, run: u64, after_attempt: u64) -> Result<(), String>;
}

/// Runs the targets one after the other: dispatch, hold the run id, wait, read, and at most one rerun of an infra fault.
pub fn execute(
    targets: &[Target],
    git_ref: &str,
    gates: bool,
    ports: &mut dyn Ports,
    register: &Register,
    today: &str,
    log: &mut dyn Write,
) -> Vec<Row> {
    let mut rows = Vec::new();
    // per-item: one release run per reached app, one at a time (ER-24); that is the command's job
    for t in targets {
        let mut row = Row {
            app: t.app.clone(),
            workflow: Some(t.workflow.clone()),
            run: None,
            reran: None,
            verdict: Verdict::NotMeasured("not started".into()),
        };
        match ports.window() {
            Ok(None) => {}
            Ok(Some(why)) => {
                row.verdict = Verdict::NotMeasured(format!("not dispatched: {why}"));
                rows.push(row);
                continue;
            }
            Err(e) => {
                row.verdict = Verdict::NotMeasured(format!("not dispatched: the local time could not be read ({e})"));
                rows.push(row);
                continue;
            }
        }
        let _ = writeln!(log, "rule54: {}: dispatching {} on {git_ref}", t.app, t.workflow);
        let run = match ports.dispatch(t, git_ref, gates && t.takes_gates) {
            Sent::Yes { run } => run,
            Sent::Busy(why) => {
                row.verdict = Verdict::NotMeasured(format!("not dispatched: the runner stayed busy ({why})"));
                rows.push(row);
                continue;
            }
            Sent::Refused { why, .. } => {
                row.verdict = Verdict::NotMeasured(format!("not dispatched: {why}"));
                rows.push(row);
                continue;
            }
            Sent::Lost(why) => {
                row.verdict = Verdict::NotMeasured(format!("dispatched but its run was not found ({why}); do not dispatch it again"));
                rows.push(row);
                continue;
            }
        };
        row.run = Some(run);
        let _ = writeln!(log, "rule54: {}: run {run}", t.app);
        let mut rerun_done = false;
        row.verdict = loop {
            if let Waited::Unfinished(last) = ports.wait(run) {
                break Verdict::NotMeasured(format!("run {run} did not finish: {last}"));
            }
            let read = match ports.read(run) {
                Ok(r) => r,
                Err(e) => break Verdict::NotMeasured(format!("run {run} could not be read: {e}")),
            };
            let verdict = judge(&read, &t.app, register, today);
            if matches!(verdict, Verdict::Red { .. }) && !rerun_done && infra_only(&read, &t.app, register) {
                rerun_done = true;
                let why = read
                    .failed
                    .iter()
                    .find_map(|j| match &j.fault {
                        Fault::Infra(w) => Some((*w).to_string()),
                        Fault::Real => None,
                    })
                    .unwrap_or_default();
                let _ = writeln!(
                    log,
                    "rule54: {}: run {run} failed only on an infra fault ({why}); rerunning its failed jobs once",
                    t.app
                );
                if let Err(e) = ports.rerun_failed(run, read.attempt) {
                    break Verdict::NotMeasured(format!(
                        "run {run} hit an infra fault ({why}) and the rerun could not be started: {e}"
                    ));
                }
                row.reran = Some(why);
                continue;
            }
            break verdict;
        };
        let _ = writeln!(log, "rule54: {}", row.line());
        rows.push(row);
    }
    rows
}

// ---- what a landing asks ----

/// Rule 54's answer for a train tip, for `ci landing-held`: whether it applies (the planner reaches an app that has a release workflow),
/// and if so what the recorded run says ([`record`]). `plan` is the planner's answer for `base..tip`, `Err` when it could not run (not
/// held: nothing is assumed, ER-33).
pub fn landing_state_with(
    state: &std::path::Path,
    tip: &str,
    release: &BTreeMap<String, Target>,
    plan: Result<Value, String>,
) -> record::Rule54State {
    use record::Rule54State;
    let plan = match plan {
        Ok(p) => p,
        Err(e) => return Rule54State::NotHeld(format!("rule 54: the planner could not say whether it applies ({e})")),
    };
    let required: BTreeSet<String> = reached_apps(&plan, release)
        .into_iter()
        .filter(|a| release.contains_key(a))
        .collect();
    if required.is_empty() {
        return Rule54State::NotApplicable;
    }
    record::read(state, tip, &required)
}

/// [`landing_state_with`] for the checkout at `root`: the planner is run for `origin/main..tip` and the record read from its state folder.
pub fn landing_state(root: &std::path::Path, tip: &str) -> record::Rule54State {
    let release = match release_workflows(root) {
        Ok(r) => r,
        Err(e) => return record::Rule54State::NotHeld(format!("rule 54: the release workflows could not be read ({e})")),
    };
    let plan = crate::queue::real::run_planner(root, "origin/main", tip);
    landing_state_with(&crate::git::state_dir(root), tip, &release, plan)
}

// ---- the command ----

/// Arguments of `ci rule54`.
#[derive(Args)]
pub struct Rule54Args {
    /// The train, or a member branch (`--member`, user decision 281): a branch or ref whose tip is what is built (it must be on origin; the
    /// throwaway is made on top of it, and the record is keyed by that tip).
    #[arg(long, visible_alias = "member", value_name = "REF")]
    train: String,
    /// Only these apps (comma separated), instead of the apps the planner says the train reaches.
    #[arg(long, value_name = "APPS", value_delimiter = ',', conflicts_with = "all")]
    apps: Vec<String>,
    /// Every app that has a release workflow.
    #[arg(long)]
    all: bool,
    /// Dispatch with `gates=false` (rule 54 (a3): only when the counting full `ci.yml` run is green on that exact commit). Default: gates on.
    #[arg(long)]
    no_gates: bool,
    /// The longest each wait takes (for a busy runner, and for each run to finish), for example 3h; default 3h. The wait always ends.
    #[arg(long, value_name = "DURATION", default_value = "3h")]
    max: String,
    /// Print the plan (apps, workflows, order, inputs, the throwaway ref) and dispatch nothing; pushes nothing.
    #[arg(long)]
    dry_run: bool,
    /// The base the planner compares the train with.
    #[arg(long, default_value = "origin/main")]
    base: String,
    /// The scratch folder of the tool's own clone, instead of `paddock.trialDir`, PADDOCK_TRIAL_DIR or `<dev-targets>/trials`.
    #[arg(long, value_name = "DIR")]
    trial_dir: Option<PathBuf>,
    /// The repository.
    #[arg(long, default_value = crate::ci_server::REPO)]
    repo: String,
    /// The Gitea server.
    #[arg(long, default_value = super::SERVER)]
    server: String,
    /// The checkout (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
}

/// The ref name of the throwaway of a train tip: one per tip sha, so a train that moved gets a new one and an old one is never reused.
pub fn throwaway_ref(train: &str, tip: &str) -> String {
    let name = train.strip_prefix("origin/").unwrap_or(train);
    let name = name.strip_prefix("refs/heads/").unwrap_or(name);
    // A train's name is its own; a member branch (or a sync ref) is marked, so the two never share a throwaway.
    let (kind, name) = match name.strip_prefix("train/") {
        Some(rest) => ("", rest),
        None => ("member-", name),
    };
    let slug: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || "_-".contains(c) { c } else { '-' })
        .collect();
    format!("throwaway/rule54-{kind}{}-{}", slug.trim_matches('-'), tip.get(..9).unwrap_or(tip))
}

fn usage(msg: impl Into<String>) -> CliError {
    CliError::usage(msg).with_hint("Run `./dev ci rule54 --help`.")
}

/// The plan of one run: what would be dispatched, in order.
fn plan_text(train: &str, tip: &str, git_ref: &str, targets: &[Target], skipped: &[(String, String)], gates: bool) -> String {
    let mut out = format!("rule 54 for {train} ({}): throwaway ref {git_ref}\n", tip.get(..9).unwrap_or(tip));
    for (i, t) in targets.iter().enumerate() {
        let inputs = dispatch_inputs(t, gates);
        let gate = if inputs.is_empty() {
            " (no inputs)".to_string()
        } else {
            inputs.iter().map(|(k, v)| format!(" {k}={v}")).collect::<String>()
        };
        out.push_str(&format!("  {}. {}: {}{gate}\n", i + 1, t.app, t.workflow));
    }
    for (app, why) in skipped {
        out.push_str(&format!("  -  {app}: skipped: {why}\n"));
    }
    out
}

/// `ci rule54`.
pub fn command(a: &Rule54Args) -> Result<Report, CliError> {
    let root = a
        .root
        .clone()
        .or_else(|| std::env::current_dir().ok().and_then(|d| super::find_root(&d)))
        .ok_or_else(|| usage("not inside a repository checkout.").with_hint("Pass --root <checkout>."))?;
    let max = crate::wait::parse_duration(&a.max).map_err(usage)?;
    if max.is_zero() || max > crate::wait::MAX_LIMIT {
        return Err(usage(format!("--max {} is out of range: use 1s to 24h.", a.max)));
    }
    let register = Register::load(&root).map_err(|e| CliError::failure(e).with_hint("Restore docs/ci-rule54.toml."))?;
    let release = release_workflows(&root).map_err(CliError::failure)?;
    let git = crate::git::Git::new(&root);
    let tip = git
        .bytes(&["rev-parse", "--verify", &format!("{}^{{commit}}", a.train)])
        .map(|b| String::from_utf8_lossy(&b).trim().to_string())
        .map_err(|e| {
            CliError::failure(format!("the train {} is not in this checkout: {e}", a.train))
                .with_hint("Run `git fetch origin` in the integrator's worktree, then give the train branch or origin/<train>.")
        })?;
    let reached: BTreeSet<String> = if a.all {
        release.keys().cloned().collect()
    } else if !a.apps.is_empty() {
        a.apps.iter().cloned().collect()
    } else {
        let plan = crate::queue::real::run_planner(&root, &a.base, &tip).map_err(|e| {
            CliError::new(
                Exit::NotMeasured,
                format!("::error::rule54: the planner could not say which apps the train reaches: {e}"),
            )
            .with_hint("Fix the cause the planner printed, or name the apps with --apps; nothing was dispatched.")
        })?;
        reached_apps(&plan, &release)
    };
    if let Some(bad) = reached
        .iter()
        .find(|app| !root.join("apps").join(app).join("paddock.ci.json").is_file())
    {
        return Err(usage(format!("{bad} is not an app (no apps/{bad}/paddock.ci.json).")));
    }
    let (targets, skipped) = select(&reached, &release, &register);
    let git_ref = throwaway_ref(&a.train, &tip);
    let gates = !a.no_gates;
    let plan = plan_text(&a.train, &tip, &git_ref, &targets, &skipped, gates);
    let data = |rows: &[Row], pushed: Option<&str>| {
        json!({
            "train": a.train, "tip": tip, "throwaway": {"ref": git_ref, "sha": pushed},
            "gates": gates, "dryRun": a.dry_run,
            "apps": rows.iter().map(|r| json!({
                "app": r.app, "workflow": r.workflow, "run": r.run, "verdict": r.word(), "line": r.line(), "reran": r.reran,
            })).collect::<Vec<_>>(),
            "policy": register.policy,
        })
    };
    let skipped_rows: Vec<Row> = skipped
        .iter()
        .map(|(app, why)| Row {
            app: app.clone(),
            workflow: None,
            run: None,
            reran: None,
            verdict: Verdict::Skipped(why.clone()),
        })
        .collect();
    if a.dry_run {
        let planned: Vec<Row> = targets
            .iter()
            .map(|t| Row {
                app: t.app.clone(),
                workflow: Some(t.workflow.clone()),
                run: None,
                reran: None,
                verdict: Verdict::NotMeasured("dry run: nothing was dispatched".into()),
            })
            .chain(skipped_rows)
            .collect();
        let mut d = data(&planned, None);
        d["plan"] = json!(plan);
        return Ok(Report::new(d, format!("{plan}dry run: nothing was pushed or dispatched")));
    }
    if targets.is_empty() {
        let rows = skipped_rows;
        let text = format!("{plan}no app of the train has a release workflow to dispatch");
        return Ok(Report::new(data(&rows, None), text).with_exit(Exit::Ok));
    }
    real::run(a, &root, &tip, &git_ref, &targets, gates, max, &register, skipped_rows, &plan)
}
