//! Whether a failed CI job failed because of the infrastructure, not the code: the one classifier (ER-22) that `ci rule54` reruns
//! on (once, never more) and `ci triage` names. Anything it does not recognise is [`Fault::Real`]: an unrecognised red is never rerun
//! and never green (ER-33). Three shapes, each read from the job's own step records and its own log:
//!
//! - **The artifact upload timed out** ([`upload_timeout`]): every failed step is an upload step and the log shows both parts of the
//!   upload's timeout (`Failed to CreateArtifact`, `Request timeout`).
//! - **The runner stalled in its teardown** ([`teardown_stall`], user decision 289, 2026-12-06): the server's records list steps,
//!   every one ended `success` or `skipped` (a step whose `if:` did not hold) and at least one `success`, the log shows no failure line, and its last line is the job's container clean-up (`Cleaning up
//!   container for job ...`), with no `Cleaning up network` and no `Job succeeded` after it; the server closed the job as failed
//!   minutes later. d-gtr9's act_runner, runs 9501 (`ui`), 9795 (`paddock-dev (ubuntu-latest, 2/3)`) and 9837 (`ui`): recorded as the
//!   replay shapes `lost-report-ui-failed` and `teardown-stall`. A green-steps job whose log ends otherwise (`Job succeeded`, the network
//!   clean-up, a step) is not this shape.
//!
//! - **A start check failed** ([`start_check_failed`], user decision 688): a step failed and the log has the one verdict line `./dev start-check`
//!   ends with (`::error::infra: start check failed: <need>: <cause>. Next step: ...`).
//!
//! - **Gitea's state disagrees with the log** ([`state_mismatch`], user decision 388, 2026-12-12): the job is marked failed, but its log
//!   ends `Job succeeded` with no failed step (run 10149), or it has no log and no step that ran (runs 10144 and 9502). The readers keep
//!   decision 172: a result record that shows every step passed proves the job green, with no rerun. Without one they report
//!   [`STATE_MISMATCH_WHAT`] as not measured, never a pass (ER-33), with one rerun of that job alone as the next step; the actors (rule 54,
//!   `./dev land`) rerun it, and the readers judge the rerun's attempt.
//!
//! - **The checkout lost the server** ([`checkout_lost_server`], run 11269): its failed steps are `actions/checkout` and the local actions that always run after it, its log
//!   shows git failing to fetch the missing blobs from the server (`could not fetch <sha> from promisor remote` after an `RPC failed` or
//!   `early EOF`), and no step of ours ran. The same text printed by a step of ours (a test that quotes it) stays [`Fault::Real`].
//!
//! - **The audit did not reach a server it asks** ([`audit_not_reached`], run 12482): the audit's step is the only failed one, and the log has the one line
//!   `./dev audit` ends with when it found nothing and looked at nothing for that reason alone.
//!
//! - **A follow-on of an infra fault** ([`follows`], user decision 305, run 9859): a job that fails only to report that another job of the
//!   run failed. A web app's release run ended (`installers verdict`, the `release-verdict` action, both gone with roadmap 1706) with
//!   `::error::installers: build FAILED (<app>); see the bundle jobs` when the installers job failed, and a caller job (`installers`)
//!   fails with its child. When the run's other failed job is an infra fault (an upload that timed out), these follow it: they carry
//!   the same fault, so the one rerun of its failed jobs applies, and reruns the follow-on with the bundle. A follow-on beside a
//!   real failure, or a job that failed for any other reason, stays real.
//!
//! The verdict readers judge the same log through [`super::job_record::log_shows`] (a lost report, user decisions 137 and 172); this
//! module reads it through that function too, never a copy. Their step proof is stricter (every step `success`, decision 137); a
//! teardown stall only asks for a rerun, so a skipped conditional step does not stop it.

use super::client::{RunnerInfo, TimedJob};
use super::job_record::{LogShows, log_shows};
use crate::log_text::plain;

/// What the artifact upload prints when the server does not answer (`@actions/artifact` v2 through the runner): both parts must be in
/// the log, and the failed step must be an upload step ([`upload_timeout`]).
pub const UPLOAD_TIMEOUT: [&str; 2] = ["Failed to CreateArtifact", "Request timeout"];

/// The runner's line that starts a job's container clean-up.
pub const CLEANUP_LINE: &str = "Cleaning up container for job";

/// What an upload timeout is called in a report.
pub const UPLOAD_TIMEOUT_WHAT: &str = "the artifact upload timed out (CreateArtifact: Request timeout)";

/// What the last job of an app's release run said when its installers job had failed: the part that is the same for every app. The web apps'
/// release workflows are gone (roadmap 1706); the runs they left on the server are still read.
pub const VERDICT_FAILED_LINE: &str = "installers: build FAILED (";

/// The step of a release workflow's last job (the `release-verdict` action: `Run ./.gitea/actions/release-verdict`).
pub const VERDICT_STEP: &str = "release-verdict";

/// What a follow-on of an infra fault is called in a report.
pub const FOLLOW_ON_WHAT: &str =
    "it only reports the failure of another job of the run, which was an infra fault (the release verdict after a failed bundle job)";

/// What a teardown stall is called in a report.
pub const TEARDOWN_STALL_WHAT: &str =
    "the runner stalled in its teardown: every step passed and the log ends at the container clean-up (user decision 289)";

/// What a job Gitea marked failed against its own log is called in a report (user decision 388): the readers report it as not measured
/// when no result record proves the job passed, with one rerun of that job alone as the next step.
pub const STATE_MISMATCH_WHAT: &str = "infra: Gitea state disagrees with the log";

/// What a runner that lost its access to the disk is called in a report (user decision 421, run 10366): the macOS job's own files under the
/// runner's work root answered `Operation not permitted`.
pub const DISK_ACCESS_WHAT: &str = "infra: runner lost disk access";

/// What a job whose runner went away is called ("infra: runner <name> lost"; the table names it without the runner). Declaration only:
/// no reader of the table reaches this entry (`runner_lost` needs the server's runner list, which the table has not), so it is there to
/// say that a lost runner's rerun does not count for a landing; the one entry whose shape is `|_, _| false`.
pub const RUNNER_LOST_WHAT: &str = "infra: runner lost";

/// What a job whose checkout lost the connection to the server is called in a report (run 11269, job 81786, 2026-12-20).
pub const CHECKOUT_LOST_WHAT: &str = "infra: the checkout lost its connection to the server";

/// What a job whose start check failed is called in a report (user decision 688): `./dev start-check` found the machine unhealthy before
/// the job's own work began, and said so in one verdict line ([`crate::start_check::VERDICT`], the one producer).
pub const START_CHECK_WHAT: &str = "infra: start check failed (the machine was not healthy when the job started)";

/// What a job whose audit did not reach a server it asks is called in a report: RustSec's list or npm's registry ([`crate::audit::NOT_REACHED`], the one
/// producer of the line).
pub const AUDIT_NOT_REACHED_WHAT: &str = crate::audit::NOT_REACHED;

/// The step of ci.yml's job `quick` that runs `./dev audit compare`.
pub const AUDIT_STEP: &str = "Audit against the merge base";

/// The runner's last line when it finished a job and reported it green.
pub const SUCCEEDED_LINE: &str = "Job succeeded";

/// A job Gitea marked failed that its own log and step records say otherwise about (user decision 388): either
///
/// - the log has no failure line, runs to the clean-up and ends `Job succeeded`, and at least one step passed in the server's records,
///   whatever failed steps those records also list: the server closed the job minutes after its log ended (run 10149's
///   `crate (ubuntu-latest, 1/3)`, its steps `failure` 8.5 minutes after `Job succeeded`; run 9280's `crates`, 6 minutes; user decision
///   388 (2026-12-12) over 137, which had called 9280 a real failure); or
/// - the server has no log and lists steps of which none took any time (each started and completed in the same second): nothing ran, run 10144's
///   `app dyno (ubuntu-latest, e2e-1)` and run 9502's `quick checks`.
///
/// A failure line in the log, a log that stops elsewhere, no step that passed, a step that took time with no log, or no steps at all is
/// not this shape.
pub fn state_mismatch(job: &TimedJob, log: Option<&str>) -> bool {
    match log {
        Some(log) => {
            let passed = job.steps.len() > job.unpassed_steps.len();
            if !passed || log_shows(Some(log)) != LogShows::Passed {
                return false;
            }
            let last = log.lines().map(|l| plain(l).trim().to_string()).rfind(|l| !l.is_empty());
            last.is_some_and(|l| l.starts_with(SUCCEEDED_LINE))
        }
        // A step with no duration is one the server gave no times for: unknown, never "did not run".
        None => !job.steps.is_empty() && job.steps.iter().all(|(_, d)| d.is_some_and(|d| d <= 0.0)),
    }
}

/// Why a failed job failed, as far as its own records and log say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// The infrastructure, not the code. Holds what was seen.
    Infra(&'static str),
    /// The job's runner went away mid-run (user decision 393): the job has no end line and no result record, and the server lists its
    /// runner as offline. Holds the runner's name. Reads "infra: runner <name> lost".
    RunnerLost(String),
    /// The job was cut short and its runner may have gone away, but the server's list of runners could not be read. Holds why. It counts as
    /// [`Fault::Real`] does: red and never rerun.
    RunnerNotKnown(String),
    /// The job has no log that can be read, so nothing shows what was at fault. It is never rerun, and it is no proof against the code.
    LogNotRead,
    /// Anything else, or nothing recognised: a real red.
    Real,
}

impl Fault {
    /// Whether the fault is the infrastructure's: what a rerun of the failed job alone applies to (once, `ci rule54`).
    pub fn is_infra(&self) -> bool {
        matches!(self, Fault::Infra(_) | Fault::RunnerLost(_))
    }
}

impl Fault {
    /// Whether another server did not answer, and not the machine itself was at fault.
    pub fn is_network(&self) -> bool {
        matches!(
            self,
            Fault::Infra(UPLOAD_TIMEOUT_WHAT | CHECKOUT_LOST_WHAT | AUDIT_NOT_REACHED_WHAT)
        )
    }

    /// Whether the rerun of a run with this one failed job applies to that job alone (Gitea's per-job rerun): the job's own state or runner
    /// was at fault (users decisions 388, 393 and 421), not something the whole run's failed jobs share.
    pub fn reruns_alone(&self) -> bool {
        matches!(
            self,
            Fault::Infra(STATE_MISMATCH_WHAT | DISK_ACCESS_WHAT | CHECKOUT_LOST_WHAT | AUDIT_NOT_REACHED_WHAT) | Fault::RunnerLost(_)
        )
    }

    /// The report line of an infra fault and the next step it names, `None` for every other one: the one wording every reader (triage, the
    /// `./dev land`) prints, so they agree on what is rerun.
    pub fn next_step(&self) -> Option<String> {
        self.way_out().map(|step| match self {
            // These two have a beginning of their own.
            Fault::Infra(what @ (STATE_MISMATCH_WHAT | DISK_ACCESS_WHAT)) => format!("{what}; next step: {step}"),
            _ => format!("{self}; next step: {step}"),
        })
    }

    /// What to do about it, without what it was.
    pub fn way_out(&self) -> Option<&'static str> {
        Some(match self {
            Fault::Real | Fault::LogNotRead | Fault::RunnerNotKnown(_) => return None,
            Fault::Infra(STATE_MISMATCH_WHAT) => {
                "rerun that job alone once (Gitea's per-job rerun; `./dev ci rule54` does this itself), then triage its new attempt"
            }
            Fault::Infra(DISK_ACCESS_WHAT) => {
                "re-grant the runner's disk access (docs/dev-setup.md, Mac CI runner), then rerun that job alone once (Gitea's per-job rerun; `./dev ci rule54` does this itself)"
            }
            Fault::RunnerLost(_) => {
                "rerun that job alone once, when its runner is back online (Gitea's per-job rerun; `./dev ci rule54` does this itself), then triage its new attempt"
            }
            Fault::Infra(_) => "rerun the run's failed jobs once (`./dev ci rule54` does this itself)",
        })
    }
}

/// The classification of the failed jobs of one read: [`classify`], and the server's runners asked at most once, and only for a job
/// [`runner_lost_shape`] holds for (read-only, ER-45). Every reader that classifies a run's jobs holds one of these (ER-22).
#[derive(Default)]
pub struct Classifier {
    runners: Option<Result<Vec<RunnerInfo>, String>>,
}

impl Classifier {
    /// The fault of the failed `job` from its `log` (`None`: the server has none).
    pub fn classify(&mut self, client: &mut super::client::Client, job: &TimedJob, log: Option<&str>) -> Fault {
        match classify(job, log) {
            Fault::Real | Fault::LogNotRead if runner_lost_shape(job, log) => {
                let ask = || client.runners()?.ok_or_else(|| "the server does not list its runners".to_string());
                let list = self.runners.get_or_insert_with(ask);
                classify_with(job, log, list.as_deref().map_err(String::as_str))
            }
            other => other,
        }
    }
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            // Some shapes carry their own `infra:` prefix (`STATE_MISMATCH_WHAT`): never printed twice.
            Fault::Infra(what) if what.starts_with("infra:") => f.write_str(what),
            Fault::Infra(what) => write!(f, "infra: {what}"),
            Fault::RunnerLost(runner) => write!(f, "infra: runner {runner} lost"),
            Fault::RunnerNotKnown(why) => write!(f, "whether its runner was lost is not known: {why}"),
            Fault::LogNotRead => f.write_str("whether the code was at fault is not known: the job has no log that can be read"),
            Fault::Real => f.write_str("real"),
        }
    }
}

/// The one classification of a failed `job` from its `log` (`None`: the server has none).
pub fn classify(job: &TimedJob, log: Option<&str>) -> Fault {
    if start_check_failed(job, log) {
        Fault::Infra(START_CHECK_WHAT)
    } else if upload_timeout(&job.failed_steps, log) {
        Fault::Infra(UPLOAD_TIMEOUT_WHAT)
    } else if teardown_stall(job, log) {
        Fault::Infra(TEARDOWN_STALL_WHAT)
    } else if state_mismatch(job, log) {
        Fault::Infra(STATE_MISMATCH_WHAT)
    } else if disk_access_lost(log) {
        Fault::Infra(DISK_ACCESS_WHAT)
    } else if checkout_lost_server(job, log) {
        Fault::Infra(CHECKOUT_LOST_WHAT)
    } else if audit_not_reached(job, log) {
        Fault::Infra(AUDIT_NOT_REACHED_WHAT)
    } else if log.is_none() {
        Fault::LogNotRead
    } else {
        Fault::Real
    }
}

/// [`classify`], and a job the shapes above do not explain is asked once more: whether its runner went away ([`runner_lost`]). `runners`
/// is the server's list, or why it could not be read: then nothing is taken as lost, and the fault says so.
pub fn classify_with(job: &TimedJob, log: Option<&str>, runners: Result<&[RunnerInfo], &str>) -> Fault {
    match (classify(job, log), runners) {
        (Fault::Real | Fault::LogNotRead, Err(why)) if runner_lost_shape(job, log) => Fault::RunnerNotKnown(why.into()),
        (open @ (Fault::Real | Fault::LogNotRead), Ok(runners)) => runner_lost(job, log, runners).map_or(open, Fault::RunnerLost),
        (other, _) => other,
    }
}

/// The part of [`runner_lost`] that needs no server: the job had a runner, its log has no end line and no result record was uploaded.
/// A caller asks for the runners only when this holds.
pub fn runner_lost_shape(job: &TimedJob, log: Option<&str>) -> bool {
    if job.runner_id == 0 || !matches!(log_shows(log), LogShows::Missing | LogShows::Unfinished(_)) {
        return false;
    }
    !job.steps
        .iter()
        .any(|(name, _)| name.contains("job-record") && !job.unpassed_steps.contains(name))
}

/// The part of a path act (the runner's job engine) puts after a job's own work folder: `<work root>/<job>/act/workflow/<file>`.
const ACT_WORKFLOW: &str = "/act/workflow/";

/// The job's own work root, read from its log: the folder in front of `/act/workflow/` in an error annotation (`::error::`, or the
/// runner's `##[error]`) that says `Operation not permitted` (EPERM) about a file there (user decision 421, run 10366: act could not
/// write its own `outputcmd.txt`). Whatever disk the runner's work root is on, the log names it; no mount point is assumed (ER-62).
/// `None` for a log without such a line, test output that happens to print the words, or a path that is not absolute.
pub fn work_root_without_access(log: Option<&str>) -> Option<String> {
    log?.lines().find_map(|line| {
        let line = plain(line);
        let lower = line.to_ascii_lowercase();
        if !(lower.contains("::error::") || lower.contains("##[error]")) || !lower.contains("operation not permitted") {
            return None;
        }
        line.split_whitespace()
            .map(|w| w.trim_matches(|c: char| matches!(c, '"' | '\'' | ':' | ',')))
            .find_map(|w| {
                let root = &w[..w.find(ACT_WORKFLOW)?];
                (root.starts_with('/') && root.len() > 1).then(|| root.to_string())
            })
    })
}

/// The checkout step lost the connection to the server (run 11269): its failed steps are an `actions/checkout` step and the local actions that always run after it, its own
/// part of the log has the lazy fetch of blobs from the promisor remote failing (`could not fetch <sha> from promisor remote`, after
/// `RPC failed` or `early EOF`), and no step of ours ran: every step group of the log is the checkout's. A step of ours that prints the same
/// text is a failure of ours (a test quoting it), never rerun.
pub fn checkout_lost_server(job: &TimedJob, log: Option<&str>) -> bool {
    let Some(log) = log else { return false };
    let checkout = |name: &str| name.contains("actions/checkout@");
    // The checkout, and the steps that always run after it and need its files (the job's local actions, which the missing checkout
    // cannot supply: `sccache-stats`, `job-record`). Any other failed step is a step of ours.
    let after = |name: &str| name.starts_with("Run ./.gitea/actions/");
    if job.failed_steps.iter().filter(|n| checkout(n)).count() != 1 || !job.failed_steps.iter().all(|n| checkout(n) || after(n)) {
        return false;
    }
    let lines: Vec<String> = log.lines().map(|l| plain(l).to_string()).collect();
    let steps_of_ours = lines.iter().any(|l| {
        l.split_once("::group::Run ")
            .is_some_and(|(_, rest)| !rest.starts_with("actions/checkout@") && !rest.starts_with("Post "))
    });
    let has = |needle: &str| lines.iter().any(|l| l.contains(needle));
    !steps_of_ours && has("from promisor remote") && (has("RPC failed") || has("early EOF"))
}

/// Whether the first thing that went wrong in `job` is that the runner could not get an action from the server (run 13801, the server was
/// restarted): its first failed step is an action's, and the first error of its log is the runner's own failed clone of one. The steps after
/// it run without what that action sets up, so their failures say nothing about the code.
pub fn action_not_fetched_first(job: &TimedJob, log: Option<&str>) -> bool {
    let action = |name: &String| name.starts_with("Run ./.gitea/actions/") || (name.starts_with("Run ") && name.contains('@'));
    let first_error = |log: &str| log.lines().map(plain).find_map(|l| l.strip_prefix("##[error]").map(str::to_string));
    job.failed_steps.first().is_some_and(action)
        && log
            .and_then(first_error)
            .is_some_and(|e| e.starts_with("git clone --no-checkout -- ") && e.contains("exit status 128"))
}

/// Whether `line` (plain text) is one [`checkout_lost_server`] reads: a step's group line, and the promisor and transfer errors. The
/// recorder of replay fixtures ([`super::record::trim_log`]) keeps exactly these, so a recording is read as the whole log was.
pub fn reads_checkout_lost(line: &str) -> bool {
    line.contains("::group::Run ") || line.contains("from promisor remote") || line.contains("RPC failed") || line.contains("early EOF")
}

/// A runner that lost its access to the disk (user decision 421, run 10366): [`work_root_without_access`] finds the job's work root in
/// the log. Keyed on the error and the job's own work folder, never on one file or on where the disk is mounted.
pub fn disk_access_lost(log: Option<&str>) -> bool {
    work_root_without_access(log).is_some()
}

/// The name of the runner a failed `job` lost (user decision 393), or `None`. All of these hold: the job had a runner; its log has no end
/// line (none at all, empty, or it stops before the job's container clean-up, and shows no failure line); its own result record was
/// not uploaded (no `job-record` step passed); and the server lists that runner, by id, as offline now. The runners API has no time of
/// the last contact, so "offline now" is the whole evidence of the runner: a runner back online reads as an unknown red (ER-33).
pub fn runner_lost(job: &TimedJob, log: Option<&str>, runners: &[RunnerInfo]) -> Option<String> {
    if !runner_lost_shape(job, log) {
        return None;
    }
    runners
        .iter()
        .find(|r| r.id == job.runner_id && r.offline())
        .map(|r| r.name.clone())
}

/// Whether the failed `job` only reports another job's failure: every failed step is the `release-verdict` action's, and the log's
/// errors are that action's `installers: build FAILED (...)` line and the runner's own `Process completed` lines, nothing else. No log, a
/// failed step of another action or any other error line is not a follow-on.
pub fn follows(job: &TimedJob, log: Option<&str>) -> bool {
    let Some(log) = log else { return false };
    if job.failed_steps.is_empty() || !job.failed_steps.iter().all(|s| s.contains(VERDICT_STEP)) {
        return false;
    }
    let errors: Vec<String> = log
        .lines()
        .map(|l| plain(l).trim_start().to_string())
        .filter_map(|l| {
            l.strip_prefix("::error::")
                .or_else(|| l.strip_prefix("##[error]"))
                .map(str::to_string)
        })
        .collect();
    errors.iter().any(|e| e.starts_with(VERDICT_FAILED_LINE))
        && errors
            .iter()
            .all(|e| e.starts_with(VERDICT_FAILED_LINE) || e.starts_with("Process completed with exit code"))
}

/// The steps that run `./dev start-check`: the plan job's own step, and the setup-rust action (the server lists a composite action as one
/// step named after the action's path, not after the step inside it).
const START_CHECK_STEPS: [&str; 2] = ["start check", ".gitea/actions/setup-rust"];

/// A failed start check: every failed step is one that runs the check ([`START_CHECK_STEPS`]) AND the log has the verdict line `./dev
/// start-check` ends with, as an error annotation at the start of a line, after the runner's own timestamp and nothing else: a panic or a
/// test that prints the text is indented by its tool (nextest) and is not the verdict. Either alone is not enough.
pub fn start_check_failed(job: &TimedJob, log: Option<&str>) -> bool {
    let known = |s: &String| {
        let s = s.to_ascii_lowercase();
        START_CHECK_STEPS.iter().any(|k| s.contains(k))
    };
    !job.failed_steps.is_empty() && job.failed_steps.iter().all(known) && says(log, crate::start_check::VERDICT)
}

/// Whether `log` has the error annotation `verdict` at the start of a line, after the runner's own timestamp and nothing else.
fn says(log: Option<&str>, verdict: &str) -> bool {
    log.is_some_and(|l| {
        l.lines().any(|line| {
            let line = plain(line);
            let rest = line
                .split_once(' ')
                .filter(|(t, _)| t.ends_with('Z'))
                .map_or(line.as_str(), |(_, rest)| rest);
            rest.strip_prefix("::error::")
                .or_else(|| rest.strip_prefix("##[error]"))
                .is_some_and(|e| e.starts_with(verdict))
        })
    })
}

/// The audit's step is the only failed one, and the log has the line with which `./dev audit` says that a server it asks was not reached and that this is
/// all that went wrong. The audit decides that on its own typed answers; a finding, or a list that is too old, gives no such line.
pub fn audit_not_reached(job: &TimedJob, log: Option<&str>) -> bool {
    matches!(job.failed_steps.as_slice(), [one] if one == AUDIT_STEP) && says(log, crate::audit::NOT_REACHED)
}

/// A shape of a failed job: its steps and log say whether it is this one.
type Shape = fn(&TimedJob, Option<&str>) -> bool;

/// Whether a passed rerun of a job of a shape counts for a landing (ER-8: a proven infrastructure fault). Every entry of
/// [`RERUN_TABLE`] says so itself: there is no default, so a new shape must decide, and a fault that is not proven without doubt stays
/// [`Landing::Refused`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Landing {
    /// A passed rerun counts. Holds why the fault is proven (one line).
    Counts(&'static str),
    /// A passed rerun does not count for a landing. Holds why it is not proven.
    Refused(&'static str),
}

/// A shape of a failed job, what it is called, and whether its passed rerun counts for a landing.
type Entry = (Shape, &'static str, Landing);

/// Every infra shape of this module and what a passed rerun of it does for a landing. One table, read by the verdict reader's earlier
/// attempts through [`rerun_accepts`] (ER-22), and a test that every `*_WHAT` of the module is in it. A shape alone never accepts: the
/// verdict reader reads the job's own record first, and a failing record stays red.
const RERUN_TABLE: [Entry; 9] = [
    (
        state_mismatch,
        STATE_MISMATCH_WHAT,
        Landing::Counts(
            "Gitea says failed while the job's own log ends `Job succeeded` with no failed step, or nothing ran and there is no log; no result record failing (decision 388)",
        ),
    ),
    (
        start_check_failed,
        START_CHECK_WHAT,
        Landing::Counts("`./dev start-check` ended the job with its own verdict line before any work of ours began (decision 688)"),
    ),
    (
        checkout_lost_server,
        CHECKOUT_LOST_WHAT,
        Landing::Counts(
            "git's own error shows the server connection died in the checkout, before any step of ours ran; the failed steps are the checkout and the actions that need its files",
        ),
    ),
    (
        audit_not_reached,
        AUDIT_NOT_REACHED_WHAT,
        Landing::Counts(
            "the audit says itself that a server it asks was not reached and that nothing else is wrong; it judged no lockfile it could not look at, and the passed rerun looked at all of them",
        ),
    ),
    (
        |job, log| upload_timeout(&job.failed_steps, log),
        UPLOAD_TIMEOUT_WHAT,
        Landing::Refused(
            "the upload failed after the work ran; it is not proven that the uploaded result matches the passed rerun (rule 54 reruns it, a landing does not count it)",
        ),
    ),
    (
        teardown_stall,
        TEARDOWN_STALL_WHAT,
        Landing::Refused("a lost report is judged by the verdict readers' own proof (decisions 137 and 172), not by this table"),
    ),
    (
        |_, log| disk_access_lost(log),
        DISK_ACCESS_WHAT,
        Landing::Refused("the runner's disk was damaged in an unknown way; only a rerun of that job alone by rule 54"),
    ),
    (
        follows,
        FOLLOW_ON_WHAT,
        Landing::Refused("it only reports another job's failure; it follows that job's own entry"),
    ),
    (
        |_, _| false,
        RUNNER_LOST_WHAT,
        Landing::Refused("a lost runner needs the server's runner list, which this table has no access to; rule 54 reruns it alone"),
    ),
];

/// What `job`'s failure is called when a passed rerun settles it for a landing ([`RERUN_TABLE`]: an entry that is [`Landing::Counts`]),
/// or `None`.
pub fn rerun_accepts(job: &TimedJob, log: Option<&str>) -> Option<&'static str> {
    RERUN_TABLE
        .iter()
        .find(|(shape, _, landing)| matches!(landing, Landing::Counts(_)) && shape(job, log))
        .map(|(_, what, _)| *what)
}

/// The proof of a counting entry, for the notice and the body of a change that adds one.
pub fn rerun_proof(what: &str) -> Option<&'static str> {
    RERUN_TABLE.iter().find_map(|(_, w, l)| match l {
        Landing::Counts(p) if *w == what => Some(*p),
        _ => None,
    })
}

/// An upload timeout: the log shows both parts of it AND every failed step is an upload step (there is at least one). A log that shows
/// only one part, no log, or a failed step that is not an upload is not.
pub fn upload_timeout(failed_steps: &[String], log: Option<&str>) -> bool {
    let upload = |s: &String| {
        let s = s.to_ascii_lowercase();
        s.contains("upload") || s.contains("artifact")
    };
    match log {
        Some(l) => !failed_steps.is_empty() && failed_steps.iter().all(upload) && UPLOAD_TIMEOUT.iter().all(|p| l.contains(p)),
        None => false,
    }
}

/// A teardown stall (see the module): every recorded step passed, the log shows no failure and runs to the clean-up, and the clean-up
/// line is its last line.
pub fn teardown_stall(job: &TimedJob, log: Option<&str>) -> bool {
    let passed = job.steps.len() > job.unpassed_steps.len();
    let only_skips = job.unpassed_steps.iter().all(|s| job.skipped_steps.contains(s));
    if !passed || !only_skips || log_shows(log) != LogShows::Passed {
        return false;
    }
    let last = log
        .unwrap_or_default()
        .lines()
        .map(|l| plain(l).trim().to_string())
        .rfind(|l| !l.is_empty());
    last.is_some_and(|l| l.starts_with(CLEANUP_LINE))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job_outcome::JobOutcome;

    /// A failed job whose server records list `steps` with `unpassed` among them failed (not `success`).
    fn job(steps: &[&str], unpassed: &[&str]) -> TimedJob {
        with_skips(steps, unpassed, &[])
    }

    /// As [`job`], with `skipped` steps that were skipped (also not `success`).
    fn with_skips(steps: &[&str], unpassed: &[&str], skipped: &[&str]) -> TimedJob {
        TimedJob {
            id: 1,
            name: "ui".into(),
            runner_id: 31,
            runner: Some("runner".into()),
            outcome: JobOutcome::Failed,
            start: None,
            end: None,
            steps: steps.iter().map(|s| (s.to_string(), None)).collect(),
            html_url: String::new(),
            failed_steps: unpassed.iter().map(|s| s.to_string()).collect(),
            failed_spans: Vec::new(),
            unpassed_steps: unpassed.iter().chain(skipped).map(|s| s.to_string()).collect(),
            skipped_steps: skipped.iter().map(|s| s.to_string()).collect(),
            status: "completed".into(),
            labels: vec!["ubuntu-latest".into()],
        }
    }

    const BODY: &str = "2026-12-06T02:30:33.0Z ::group::Run ./dev ci run icons installed\n\
                        2026-12-06T02:30:35.3Z Success - Post actions/checkout@11d5960a\n";

    fn stalled() -> String {
        format!("{BODY}2026-12-06T02:30:35.3Z Cleaning up container for job ui (tokens)\n")
    }

    #[test]
    fn green_steps_and_a_log_that_ends_at_the_container_clean_up_is_a_teardown_stall() {
        let j = job(&["Install", "Lint"], &[]);
        assert!(teardown_stall(&j, Some(&stalled())));
        assert_eq!(classify(&j, Some(&stalled())), Fault::Infra(TEARDOWN_STALL_WHAT));
        // Trailing blank lines do not hide the last line.
        assert!(teardown_stall(&j, Some(&format!("{}\n\n", stalled()))));
    }

    /// Positive control (ER-33): green steps with any other ending of the log are not infra.
    #[test]
    fn green_steps_with_another_ending_of_the_log_are_not_infra() {
        let j = job(&["Install", "Lint"], &[]);
        let endings = [
            // It stalled one step later, in the network clean-up.
            format!("{}2026-12-06T02:30:36.0Z Cleaning up network for job ui\n", stalled()),
            // It never reached the clean-up.
            BODY.to_string(),
            // A failure line, whatever the ending.
            format!("{BODY}2026-12-06T02:30:35.4Z Failure - Main Lint\n2026-12-06T02:30:35.5Z Cleaning up container for job ui\n"),
            // An empty log.
            String::new(),
        ];
        for log in &endings {
            assert!(!teardown_stall(&j, Some(log)), "{log:?}");
            assert_eq!(classify(&j, Some(log)), Fault::Real, "{log:?}");
        }
        assert_eq!(classify(&j, None), Fault::LogNotRead, "no log, no classification");
    }

    fn succeeded() -> String {
        format!(
            "{}2026-12-06T02:30:36.0Z Cleaning up network for job ui\n2026-12-06T02:30:36.1Z Job succeeded\n",
            stalled()
        )
    }

    /// Run 10149's `crate (ubuntu-latest, 1/3)` (user decision 388): every step passed or was skipped, the log has no failure and ends
    /// `Job succeeded`, and Gitea marked the job failed.
    #[test]
    fn a_failed_job_whose_log_ends_job_succeeded_with_no_failed_step_is_a_state_mismatch() {
        let j = with_skips(&["Install", "Windows only", "Lint"], &[], &["Windows only"]);
        assert!(state_mismatch(&j, Some(&succeeded())));
        assert_eq!(classify(&j, Some(&succeeded())), Fault::Infra(STATE_MISMATCH_WHAT));
        assert!(STATE_MISMATCH_WHAT.starts_with("infra: Gitea state disagrees with the log"));
    }

    /// Run 10144's `app dyno (ubuntu-latest, e2e-1)`: no log, and every step the server lists took no time at all (nothing ran).
    #[test]
    fn a_failed_job_with_no_log_and_no_step_that_ran_is_a_state_mismatch() {
        let mut j = job(&["Checkout", "Test"], &["Checkout", "Test"]);
        j.steps = vec![("Checkout".into(), Some(0.0)), ("Test".into(), Some(0.0))];
        assert!(state_mismatch(&j, None));
        assert_eq!(classify(&j, None), Fault::Infra(STATE_MISMATCH_WHAT));
    }

    /// Positive control (ER-33): a real failure stays real, whatever else the job looks like.
    #[test]
    fn a_real_failure_is_never_a_state_mismatch() {
        // A failure line in the log, with the `Job succeeded` ending a later post step can still print.
        let failed_log = format!(
            "{BODY}2026-12-06T02:30:35.4Z Failure - Main Lint\n2026-12-06T02:30:35.5Z Cleaning up container for job ui\n2026-12-06T02:30:36.1Z Job succeeded\n"
        );
        let green = job(&["Install", "Lint"], &[]);
        assert!(!state_mismatch(&green, Some(&failed_log)));
        assert_eq!(classify(&green, Some(&failed_log)), Fault::Real);
        // The server's records name failed steps the log ran clean to `Job succeeded` (runs 10149 and 9280): that IS the shape (user
        // decision 388 (2026-12-12) over 137); the same steps with a failure line in the log are not.
        let failing = job(&["Install", "Lint"], &["Lint"]);
        assert!(state_mismatch(&failing, Some(&succeeded())));
        assert!(!state_mismatch(&failing, Some(&failed_log)));
        // Every step skipped: nothing passed, so nothing shows the job did its work.
        assert!(!state_mismatch(&with_skips(&["Install"], &[], &["Install"]), Some(&succeeded())));
        // No log, but a step took time: it ran, and its log is lost, not a job that never started.
        let mut ran = job(&["Checkout", "Test"], &["Test"]);
        ran.steps = vec![("Checkout".into(), Some(0.0)), ("Test".into(), Some(42.0))];
        assert!(!state_mismatch(&ran, None));
        assert_eq!(classify(&ran, None), Fault::LogNotRead);
        // No log and steps the server gave no times for: unknown, not "nothing ran".
        assert!(!state_mismatch(&job(&["Checkout", "Test"], &["Test"]), None));
        // No log and no steps at all (a reusable workflow's caller, a job never given a runner): not this shape.
        assert!(!state_mismatch(&job(&[], &[]), None));
        // An empty log, or one that never reached the clean-up.
        assert!(!state_mismatch(&green, Some("")));
        assert!(!state_mismatch(&green, Some(BODY)));
    }

    #[test]
    fn a_step_that_did_not_pass_or_no_steps_at_all_is_never_a_teardown_stall() {
        assert!(!teardown_stall(&job(&["Install", "Lint"], &["Lint"]), Some(&stalled())));
        assert!(!teardown_stall(&job(&[], &[]), Some(&stalled())));
        // Only skipped steps: nothing ran.
        assert!(!teardown_stall(&with_skips(&["Install"], &[], &["Install"]), Some(&stalled())));
    }

    /// A conditional step that was skipped (run 9795's `paddock-dev (ubuntu-latest, 2/3)` has eight) does not stop a stall.
    #[test]
    fn a_skipped_conditional_step_beside_passed_ones_is_still_a_teardown_stall() {
        let j = with_skips(&["Install", "Windows only", "Lint"], &[], &["Windows only"]);
        assert!(teardown_stall(&j, Some(&stalled())));
    }

    /// A failed job as run 10237's `app spotter (windows-latest)`: the runner went away mid-run, every step after the one it died in is
    /// `failure`, the log stops in the middle of a step and no result record was uploaded.
    fn lost_job() -> TimedJob {
        let mut j = job(
            &["Install", "Run ./.gitea/actions/app-gates", "Run ./.gitea/actions/job-record"],
            &[],
        );
        j.name = "app spotter (windows-latest)".into();
        j.runner_id = 33;
        j.runner = Some("runner-3".into());
        j.failed_steps = vec!["Run ./.gitea/actions/app-gates".into(), "Run ./.gitea/actions/job-record".into()];
        j.unpassed_steps = j.failed_steps.clone();
        j
    }

    const CUT_LOG: &str = "2026-12-12T17:55:56.7Z Job: app\n2026-12-12T17:58:08.1Z Starting 351 tests across 22 binaries\n";

    fn runners(offline: bool) -> Vec<super::super::client::RunnerInfo> {
        vec![
            super::super::client::RunnerInfo {
                id: 31,
                name: "linux".into(),
                status: "online".into(),
                labels: Vec::new(),
            },
            super::super::client::RunnerInfo {
                id: 33,
                name: "runner-3".into(),
                status: if offline { "offline" } else { "online" }.into(),
                labels: Vec::new(),
            },
        ]
    }

    /// User decision 393: a failed job with no end line and no job record whose runner is offline reads "infra: runner <name> lost".
    #[test]
    fn a_failed_job_cut_short_on_a_runner_that_is_offline_is_infra_runner_lost() {
        let j = lost_job();
        for log in [Some(CUT_LOG), None, Some("")] {
            assert_eq!(
                classify_with(&j, log, Ok(&runners(true))),
                Fault::RunnerLost("runner-3".into()),
                "{log:?}"
            );
        }
        assert_eq!(Fault::RunnerLost("runner-3".into()).to_string(), "infra: runner runner-3 lost");
        assert!(Fault::RunnerLost("runner-3".into()).is_infra());
    }

    /// Positive control (ER-33): everything that is not that shape stays an unknown red.
    #[test]
    fn every_infra_fault_says_infra_once_and_one_job_of_a_mismatch_or_lost_runner_is_rerun_alone() {
        let mismatch = Fault::Infra(STATE_MISMATCH_WHAT);
        let lost = Fault::RunnerLost("runner-3".into());
        let stall = Fault::Infra(TEARDOWN_STALL_WHAT);
        assert_eq!(mismatch.to_string(), STATE_MISMATCH_WHAT);
        assert_eq!(lost.to_string(), "infra: runner runner-3 lost");
        assert!(stall.to_string().starts_with("infra: ") && !stall.to_string().starts_with("infra: infra:"));
        assert!(mismatch.reruns_alone() && lost.reruns_alone() && !stall.reruns_alone() && !Fault::Real.reruns_alone());
        assert!(mismatch.is_infra() && lost.is_infra() && stall.is_infra() && !Fault::Real.is_infra());
        assert_eq!(Fault::Real.next_step(), None);
        for f in [&mismatch, &lost] {
            assert!(f.next_step().unwrap().contains("rerun that job alone once"), "{f}");
        }
        assert!(stall.next_step().unwrap().contains("rerun the run's failed jobs once"));
    }

    /// What `./dev start-check` ends a failed start with (src/start_check/mod.rs, the one producer).
    const START_VERDICT_LINE: &str = "2026-12-18T03:10:01.5Z ::error::infra: start check failed: own-network: this job container sees the host's network interfaces (docker0). Next step: recreate the runner's job containers without the host network";

    #[test]
    fn a_failed_start_check_is_infra_when_a_step_failed_and_its_verdict_is_in_the_log() {
        let log = format!("{BODY}{START_VERDICT_LINE}\n2026-12-18T03:10:01.6Z ##[error]Process completed with exit code 1.\n");
        let j = job(&["Set up job", "Start check", "Build"], &["Start check"]);
        assert_eq!(classify(&j, Some(&log)), Fault::Infra(START_CHECK_WHAT));
        assert!(
            Fault::Infra(START_CHECK_WHAT)
                .next_step()
                .unwrap()
                .contains("rerun the run's failed jobs once")
        );
        assert!(!Fault::Infra(START_CHECK_WHAT).reruns_alone());
    }

    #[test]
    fn a_panic_that_prints_the_verdict_line_is_not_a_start_check_failure_and_a_stray_failed_step_stops_it() {
        // nextest indents what a test prints, after the runner's own timestamp: the shape of a panic that carries the text.
        let panic = format!("{BODY}2026-12-18T03:10:01.5Z     ::error::infra: start check failed: x\n");
        assert_eq!(classify(&job(&["Run tests"], &["Run tests"]), Some(&panic)), Fault::Real);
        assert_eq!(
            classify(&job(&["Start check"], &["Start check"]), Some(&panic)),
            Fault::Real,
            "indented, so not the verdict"
        );
        // A job whose start check failed AND another step failed is not only the start check.
        let log = format!("{BODY}{START_VERDICT_LINE}\n");
        assert_eq!(
            classify(&job(&["Start check", "Build"], &["Start check", "Build"]), Some(&log)),
            Fault::Real
        );
        // The setup-rust action's own step, as the server names a composite action.
        let composite = "Run ./.gitea/actions/setup-rust";
        assert_eq!(
            classify(&job(&[composite], &[composite]), Some(&log)),
            Fault::Infra(START_CHECK_WHAT)
        );
    }

    /// ER-8 for a landing: only these shapes count after a passed rerun. A new `*_WHAT` of this module must be in the table (so it must
    /// decide), and the counting ones are exactly these four.
    #[test]
    fn every_infra_shape_decides_whether_its_rerun_counts_for_a_landing() {
        let src = include_str!("infra.rs");
        let consts: Vec<&str> = src
            .lines()
            .filter_map(|l| l.strip_prefix("pub const ")?.split(':').next())
            .filter(|n| n.ends_with("_WHAT") && !n.starts_with("NEXT"))
            .collect();
        assert!(consts.len() >= 8, "{consts:?}");
        for name in consts {
            let in_table = src
                .split("const RERUN_TABLE")
                .nth(1)
                .unwrap()
                .split("pub fn rerun_accepts")
                .next()
                .unwrap();
            assert!(
                in_table.contains(&format!("{name},")),
                "{name} has no entry in RERUN_TABLE: decide whether its rerun counts"
            );
        }
        let counting: Vec<&str> = RERUN_TABLE
            .iter()
            .filter(|e| matches!(e.2, Landing::Counts(_)))
            .map(|e| e.1)
            .collect();
        assert_eq!(
            counting,
            [STATE_MISMATCH_WHAT, START_CHECK_WHAT, CHECKOUT_LOST_WHAT, AUDIT_NOT_REACHED_WHAT]
        );
        // The one declaration-only entry: its shape matches no job (a reader that reached it would count it).
        let job = job(&[], &[]);
        let silent: Vec<&str> = RERUN_TABLE.iter().filter(|e| !(e.0)(&job, Some("x"))).map(|e| e.1).collect();
        assert!(silent.contains(&RUNNER_LOST_WHAT), "{silent:?}");
    }

    #[test]
    fn an_audit_that_did_not_reach_its_server_is_rerun_alone_and_nothing_else_is_taken_for_it() {
        let line = format!(
            "{}, and found nothing else. Next step: run this job again, once.",
            crate::audit::NOT_REACHED
        );
        let log = format!("{BODY}2026-12-26T02:00:00.0Z ::error::{line}\n");
        let steps = ["Set up job", "C99", AUDIT_STEP];
        let audit = job(&steps, &[AUDIT_STEP]);
        assert_eq!(classify(&audit, Some(&log)), Fault::Infra(AUDIT_NOT_REACHED_WHAT));
        assert!(Fault::Infra(AUDIT_NOT_REACHED_WHAT).reruns_alone());
        assert_eq!(rerun_accepts(&audit, Some(&log)), Some(AUDIT_NOT_REACHED_WHAT));
        // The text of a finding or of a list that is too old, no log, a second failed step, another step, and the line printed inside other output.
        let other =
            format!("{BODY}2026-12-26T02:00:00.0Z ::error::audit of cargo crates/Cargo.lock NOT MEASURED: the list is 9 days old\n");
        let quoted = format!("{BODY}2026-12-26T02:00:00.0Z test output: ::error::{line}\n");
        for (what, job, log) in [
            ("other cause", &audit, Some(other.as_str())),
            ("no log", &audit, None),
            ("quoted", &audit, Some(quoted.as_str())),
            ("two failed", &job(&steps, &["C99", AUDIT_STEP]), Some(log.as_str())),
            ("another step", &job(&steps, &["C99"]), Some(log.as_str())),
        ] {
            let want = if log.is_some() { Fault::Real } else { Fault::LogNotRead };
            assert_eq!(classify(job, log), want, "{what}");
        }
    }

    #[test]
    fn the_rerun_table_names_both_shapes() {
        let log = format!("{BODY}{START_VERDICT_LINE}\n");
        assert_eq!(
            rerun_accepts(&job(&["Start check"], &["Start check"]), Some(&log)),
            Some(START_CHECK_WHAT)
        );
        assert_eq!(rerun_accepts(&job(&["Run tests"], &["Run tests"]), Some(BODY)), None);
    }

    #[test]
    fn the_verdict_text_alone_is_not_a_start_check_failure() {
        // The verdict with no failed step (the job passed), a failed step with no verdict line, no log, and the text inside a line of
        // other output all stay what they were (ER-33).
        let printed = format!("{BODY}{START_VERDICT_LINE}\n");
        assert_eq!(classify(&job(&["Run tests"], &[]), Some(&printed)), Fault::Real);
        assert_eq!(classify(&job(&["Start check"], &["Start check"]), Some(BODY)), Fault::Real);
        assert_eq!(classify(&job(&["Start check"], &["Start check"]), None), Fault::LogNotRead);
        let inside = format!("{BODY}2026-12-18T03:10:01.5Z test output: ::error::infra: start check failed: x\n");
        assert_eq!(classify(&job(&["Run tests"], &["Run tests"]), Some(&inside)), Fault::Real);
        // The check was only warned about (not measured): no verdict line, and a later step failed.
        let warned = format!("{BODY}2026-12-18T03:10:01.5Z ::warning::start-check: own-network NOT MEASURED: not a container\n");
        assert_eq!(classify(&job(&["Start check", "Build"], &["Build"]), Some(&warned)), Fault::Real);
    }

    #[test]
    fn a_runner_that_is_online_unknown_or_another_one_never_makes_it_infra() {
        let j = lost_job();
        // Online now: the job failed some other way.
        assert_eq!(classify_with(&j, Some(CUT_LOG), Ok(&runners(false))), Fault::Real);
        // The runners could not be read: not known, so not infra, and only a job that may have lost one says so.
        let unread = classify_with(&j, Some(CUT_LOG), Err("HTTP 403"));
        assert_eq!(unread, Fault::RunnerNotKnown("HTTP 403".into()));
        assert!(!unread.is_infra() && !unread.reruns_alone() && unread.next_step().is_none());
        let ended = format!("{CUT_LOG}2026-12-12T17:58:10.0Z Cleaning up container for job app\n");
        assert_eq!(classify_with(&j, Some(&ended), Err("HTTP 403")), Fault::Real);
        // The offline runner is another one.
        let mut other = lost_job();
        other.runner_id = 31;
        assert_eq!(classify_with(&other, Some(CUT_LOG), Ok(&runners(true))), Fault::Real);
        // A job that was never given a runner.
        let mut none = lost_job();
        none.runner_id = 0;
        assert_eq!(classify_with(&none, Some(CUT_LOG), Ok(&runners(true))), Fault::Real);
        // A log that shows a failure line is a real failure, whatever the runner did later.
        let failed = format!("{CUT_LOG}2026-12-12T17:58:09.0Z Failure - Main Run tests\n");
        assert_eq!(classify_with(&j, Some(&failed), Ok(&runners(true))), Fault::Real);
        // A log that runs to the job's clean-up has an end line.
        let ended = format!("{CUT_LOG}2026-12-12T17:58:10.0Z Cleaning up container for job app\n");
        assert_eq!(classify_with(&j, Some(&ended), Ok(&runners(true))), Fault::Real);
        // A job whose result record was uploaded (its job-record step passed) has a record: the record readers decide.
        let mut recorded = lost_job();
        recorded.failed_steps = vec!["Run ./.gitea/actions/app-gates".into()];
        recorded.unpassed_steps = recorded.failed_steps.clone();
        assert_eq!(classify_with(&recorded, Some(CUT_LOG), Ok(&runners(true))), Fault::Real);
    }

    #[test]
    fn an_upload_timeout_needs_both_parts_and_only_upload_steps_failed() {
        let log = "Failed to CreateArtifact\nRequest timeout\n";
        let up = job(&["Upload the bundle"], &["Upload the bundle"]);
        assert_eq!(classify(&up, Some(log)), Fault::Infra(UPLOAD_TIMEOUT_WHAT));
        assert!(!upload_timeout(&["Build the bundle".to_string()], Some(log)));
        assert!(!upload_timeout(&[], Some(log)));
        assert!(!upload_timeout(&["Upload".to_string()], None));
        assert!(!upload_timeout(&["Upload".to_string()], Some("Failed to CreateArtifact\n")));
    }

    /// The log of run 11269's checkout, with the names made generic: the step starts, git's lazy fetch of blobs dies after two
    /// minutes and nothing of ours ever ran.
    fn checkout_lost(extra_group: &str) -> String {
        format!(
            "2026-12-20T18:22:30.3Z ::group::Run actions/checkout@11d5960a\n\
             2026-12-20T18:22:30.7Z [command]/usr/bin/git checkout --progress --force -B fix/x refs/remotes/origin/fix/x\n\
             2026-12-20T18:24:48.0Z error: RPC failed; curl 92 HTTP/2 stream 3 was not closed cleanly: INTERNAL_ERROR (err 2)\n\
             2026-12-20T18:24:49.4Z fatal: early EOF\n\
             2026-12-20T18:24:49.4Z fatal: could not fetch 243c1aee from promisor remote\n{extra_group}"
        )
    }

    #[test]
    fn a_checkout_that_lost_the_server_before_any_step_of_ours_is_infra_and_reruns_alone() {
        let j = job(
            &["Run actions/checkout@11d5960a", "Run ./dev ci run x"],
            &["Run actions/checkout@11d5960a"],
        );
        let log = checkout_lost("");
        assert!(checkout_lost_server(&j, Some(&log)));
        assert_eq!(classify(&j, Some(&log)), Fault::Infra(CHECKOUT_LOST_WHAT));
        assert!(Fault::Infra(CHECKOUT_LOST_WHAT).reruns_alone());
    }

    /// Positive control (ER-33): the same words from anything but the checkout, or with a step of ours that ran, are a real red.
    #[test]
    fn the_same_text_from_a_step_of_ours_or_after_one_ran_stays_a_real_red() {
        let log = checkout_lost("");
        // A test step that quotes the text.
        let ours = job(&["Run actions/checkout@11d5960a", "Run ./dev test"], &["Run ./dev test"]);
        assert_eq!(classify(&ours, Some(&log)), Fault::Real);
        // The checkout failed, but a step of ours had run in the same log.
        let j = job(&["Run actions/checkout@11d5960a"], &["Run actions/checkout@11d5960a"]);
        let after = checkout_lost("2026-12-20T18:25:00.0Z ::group::Run ./dev ci run x\n");
        assert_eq!(classify(&j, Some(&after)), Fault::Real);
        // Two failed steps.
        let two = job(
            &["Run actions/checkout@11d5960a", "Run ./dev test"],
            &["Run actions/checkout@11d5960a", "Run ./dev test"],
        );
        assert_eq!(classify(&two, Some(&log)), Fault::Real);
        // A checkout that failed for another reason (authentication), and no log at all.
        let auth = "2026-12-20T18:22:30.3Z ::group::Run actions/checkout@11d5960a\n2026-12-20T18:22:31.0Z fatal: Authentication failed\n";
        assert_eq!(classify(&j, Some(auth)), Fault::Real);
        assert_eq!(classify(&j, None), Fault::LogNotRead);
    }
}
