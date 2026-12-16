//! Whether a failed CI job failed because of the infrastructure, not the code: the one classifier (ER-22) that `ci rule54` reruns
//! on (once, never more) and `ci triage` names. Anything it does not recognise is [`Fault::Real`]: an unrecognised red is never rerun
//! and never green (ER-33). Three shapes, each read from the job's own step records and its own log:
//!
//! - **The artifact upload timed out: `infra: storage`** ([`upload_timeout`]): every failed step is an upload step (the tests before it
//!   passed) and the log shows both parts of the upload's timeout (`Failed to CreateArtifact`, `Request timeout`). The failed step may be named
//!   like anything (`Test report (JUnit)` in run 10398): [`report_step_timeout`] reads its own part of the log. Gitea's artifact
//!   storage did not answer: runs 10396 (jobs 72920, 72922) and 10398 (job 72978), 2026-12-15, during a NAS disk rebuild. The monitor
//!   half is the storage watch of `ci runner-health` (`ci_runner_health/storage.rs`), which tells the developer while it happens.
//! - **A matrix that was never expanded: `infra: gitea matrix outputs`** ([`matrix_unexpanded`](super::client::TimedJob::matrix_unexpanded)):
//!   a job whose name still holds `${{ matrix.` and that has no runner and no step, failed at the instant its need finished (run 10400,
//!   job 73045). Gitea expands a deferred matrix from the plan job's outputs and stores those after the job's state, so it can read them
//!   before they are there (review note of train bq, 2026-12-16; not confirmed from the server's log). One rerun, never a pass.
//! - **The runner stalled in its teardown** ([`teardown_stall`], user decision 289, 2026-12-06): the server's records list steps,
//!   every one ended `success` or `skipped` (a step whose `if:` did not hold) and at least one `success`, the log shows no failure line, and its last line is the job's container clean-up (`Cleaning up
//!   container for job ...`), with no `Cleaning up network` and no `Job succeeded` after it; the server closed the job as failed
//!   minutes later. d-gtr9's act_runner, runs 9501 (`ui`), 9795 (`paddock-dev (ubuntu-latest, 2/3)`) and 9837 (`ui`): recorded as the
//!   replay shapes `lost-report-ui-failed` and `teardown-stall`. A green-steps job whose log ends otherwise (`Job succeeded`, the network
//!   clean-up, a step) is not this shape.
//!
//! - **Gitea's state disagrees with the log** ([`state_mismatch`], user decision 388, 2026-12-12): the job is marked failed, but its log
//!   ends `Job succeeded` with no failed step (run 10149), or it has no log and no step that ran (runs 10144 and 9502). The readers keep
//!   decision 172: a result record that shows every step passed proves the job green, with no rerun. Without one they report
//!   [`STATE_MISMATCH_WHAT`] as not measured, never a pass (ER-33), with one rerun of that job alone as the next step; the actors (rule 54,
//!   the train's dispatch and landing) rerun it, and the readers judge the rerun's attempt.
//!
//! - **A follow-on of an infra fault** ([`follows`], user decision 305, run 9859): a job that fails only to report that another job of the
//!   run failed. A release workflow's last job (`installers verdict`, the `release-verdict` action) ends its run with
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
pub const UPLOAD_TIMEOUT_WHAT: &str =
    "infra: storage (the artifact upload timed out: CreateArtifact, Request timeout; Gitea's artifact storage did not answer)";

/// What a matrix job Gitea never expanded is called in a report.
pub const MATRIX_OUTPUTS_WHAT: &str =
    "infra: gitea matrix outputs (the matrix job was never expanded: no runner, no step, its name still holds `${{ matrix.`)";

/// What `release-verdict` prints when the installers job of its run failed ([`conformance/ci/release-verdict.mjs`], the one producer): the
/// part that is the same for every app.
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
    /// Whether the rerun of a run with this one failed job applies to that job alone (Gitea's per-job rerun): the job's own state or runner
    /// was at fault (users decisions 388 and 393), not something the whole run's failed jobs share.
    pub fn reruns_alone(&self) -> bool {
        matches!(self, Fault::Infra(STATE_MISMATCH_WHAT) | Fault::RunnerLost(_))
    }

    /// The report line of an infra fault and the next step it names, `None` for [`Fault::Real`]: the one wording every reader (triage, the
    /// train tools) prints, so they agree on what is rerun.
    pub fn next_step(&self) -> Option<String> {
        match self {
            Fault::Real => None,
            Fault::Infra(STATE_MISMATCH_WHAT) => Some(format!(
                "{STATE_MISMATCH_WHAT}; next step: rerun that job alone once (Gitea's per-job rerun; `./dev ci rule54` does this itself), then triage its new attempt"
            )),
            Fault::RunnerLost(_) => Some(format!(
                "{self}; next step: rerun that job alone once, when its runner is back online (Gitea's per-job rerun; `./dev ci rule54` does this itself), then triage its new attempt"
            )),
            Fault::Infra(_) => Some(format!(
                "{self}; next step: rerun the run's failed jobs once (`./dev ci rule54` does this itself)"
            )),
        }
    }
}

/// The classification of the failed jobs of one read: [`classify`], and the server's runners asked at most once, and only for a job
/// [`runner_lost_shape`] holds for (read-only, ER-45). Every reader that classifies a run's jobs holds one of these (ER-22).
#[derive(Default)]
pub struct Classifier {
    runners: Option<Option<Vec<RunnerInfo>>>,
}

impl Classifier {
    /// The fault of the failed `job` from its `log` (`None`: the server has none).
    pub fn classify(&mut self, client: &mut super::client::Client, job: &TimedJob, log: Option<&str>) -> Fault {
        match classify(job, log) {
            Fault::Real if runner_lost_shape(job, log) => {
                let list = self.runners.get_or_insert_with(|| client.runners().ok().flatten());
                classify_with(job, log, list.as_deref())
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
            Fault::Real => f.write_str("real"),
        }
    }
}

/// The one classification of a failed `job` from its `log` (`None`: the server has none).
pub fn classify(job: &TimedJob, log: Option<&str>) -> Fault {
    if upload_timeout(&job.failed_steps, log) || report_step_timeout(job, log) {
        Fault::Infra(UPLOAD_TIMEOUT_WHAT)
    } else if teardown_stall(job, log) {
        Fault::Infra(TEARDOWN_STALL_WHAT)
    } else if state_mismatch(job, log) {
        Fault::Infra(STATE_MISMATCH_WHAT)
    } else if job.matrix_unexpanded() {
        Fault::Infra(MATRIX_OUTPUTS_WHAT)
    } else {
        Fault::Real
    }
}

/// [`classify`], and a job the shapes above do not explain is asked once more: whether its runner went away ([`runner_lost`]). `runners`
/// is the server's list (`None`: it could not be read, so nothing is taken as lost).
pub fn classify_with(job: &TimedJob, log: Option<&str>, runners: Option<&[RunnerInfo]>) -> Fault {
    match classify(job, log) {
        Fault::Real => runner_lost(job, log, runners).map_or(Fault::Real, Fault::RunnerLost),
        other => other,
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

/// The name of the runner a failed `job` lost (user decision 393), or `None`. All of these hold: the job had a runner; its log has no end
/// line (none at all, empty, or it stops before the job's container clean-up, and shows no failure line); its own result record was
/// not uploaded (no `job-record` step passed); and the server lists that runner, by id, as offline now. The runners API has no time of
/// the last contact, so "offline now" is the whole evidence of the runner: a runner back online reads as an unknown red (ER-33).
pub fn runner_lost(job: &TimedJob, log: Option<&str>, runners: Option<&[RunnerInfo]>) -> Option<String> {
    if !runner_lost_shape(job, log) {
        return None;
    }
    runners?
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

/// An upload timeout in a step that is not named like one (run 10398's `rust tests`: the failed step was `Test report (JUnit)`, an action that
/// uploads the report): every failed step either looks like an upload or holds both parts of the timeout in its own part of the log (the
/// step list's times cut it, [`super::step_log::step_lines`]), so a step that failed for another reason, tests included, is never explained
/// by an upload timeout somewhere else in the log.
pub fn report_step_timeout(job: &TimedJob, log: Option<&str>) -> bool {
    let Some(log) = log else { return false };
    if job.failed_steps.is_empty() || !UPLOAD_TIMEOUT.iter().all(|p| log.contains(p)) {
        return false;
    }
    job.failed_steps.iter().all(|name| {
        let upload = name.to_ascii_lowercase();
        upload.contains("upload")
            || upload.contains("artifact")
            || job.failed_spans.iter().filter(|sp| sp.name == *name).any(|sp| {
                super::step_log::step_lines(log, sp).is_some_and(|lines| UPLOAD_TIMEOUT.iter().all(|p| lines.iter().any(|l| l.contains(p))))
            })
    })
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
        assert_eq!(classify(&j, None), Fault::Real, "no log, no classification");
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
        assert_eq!(classify(&ran, None), Fault::Real);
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
                classify_with(&j, log, Some(&runners(true))),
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

    #[test]
    fn a_runner_that_is_online_unknown_or_another_one_never_makes_it_infra() {
        let j = lost_job();
        // Online now: the job failed some other way.
        assert_eq!(classify_with(&j, Some(CUT_LOG), Some(&runners(false))), Fault::Real);
        // The runners could not be read: not known, so not infra.
        assert_eq!(classify_with(&j, Some(CUT_LOG), None), Fault::Real);
        // The offline runner is another one.
        let mut other = lost_job();
        other.runner_id = 31;
        assert_eq!(classify_with(&other, Some(CUT_LOG), Some(&runners(true))), Fault::Real);
        // A job that was never given a runner.
        let mut none = lost_job();
        none.runner_id = 0;
        assert_eq!(classify_with(&none, Some(CUT_LOG), Some(&runners(true))), Fault::Real);
        // A log that shows a failure line is a real failure, whatever the runner did later.
        let failed = format!("{CUT_LOG}2026-12-12T17:58:09.0Z Failure - Main Run tests\n");
        assert_eq!(classify_with(&j, Some(&failed), Some(&runners(true))), Fault::Real);
        // A log that runs to the job's clean-up has an end line.
        let ended = format!("{CUT_LOG}2026-12-12T17:58:10.0Z Cleaning up container for job app\n");
        assert_eq!(classify_with(&j, Some(&ended), Some(&runners(true))), Fault::Real);
        // A job whose result record was uploaded (its job-record step passed) has a record: the record readers decide.
        let mut recorded = lost_job();
        recorded.failed_steps = vec!["Run ./.gitea/actions/app-gates".into()];
        recorded.unpassed_steps = recorded.failed_steps.clone();
        assert_eq!(classify_with(&recorded, Some(CUT_LOG), Some(&runners(true))), Fault::Real);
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

    #[test]
    fn an_upload_that_timed_out_reads_infra_storage_once() {
        let up = job(&["Upload the bundle"], &["Upload the bundle"]);
        let log = "Failed to CreateArtifact\nRequest timeout\n";
        let fault = classify(&up, Some(log));
        assert!(fault.to_string().starts_with("infra: storage"), "{fault}");
        assert!(!fault.to_string().contains("infra: infra"), "{fault}");
        assert!(fault.next_step().unwrap().contains("rerun the run's failed jobs once"));
    }

    /// A matrix job as run 10400 had it: the template still in its name, no runner, no step, an epoch start and an end.
    fn unexpanded() -> TimedJob {
        let mut j = job(&[], &[]);
        j.name = "app ${{ matrix.app }} (${{ matrix.os }})".into();
        j.runner_id = 0;
        j.runner = None;
        j.start = Some(0.0);
        j.end = Some(1_765_811_659_000.0);
        j.labels = vec!["${{ matrix.os }}".into()];
        j
    }

    #[test]
    fn a_matrix_job_that_was_never_expanded_reads_infra_gitea_matrix_outputs_and_is_no_caller() {
        let j = unexpanded();
        assert!(j.matrix_unexpanded() && !j.is_caller(), "its epoch start must not make it a caller");
        for log in [None, Some("")] {
            let fault = classify(&j, log);
            assert_eq!(fault, Fault::Infra(MATRIX_OUTPUTS_WHAT));
            assert!(fault.to_string().starts_with("infra: gitea matrix outputs"), "{fault}");
            assert!(fault.is_infra() && !fault.reruns_alone());
        }
    }

    /// Positive control (ER-33): each part of the shape is needed; without one the red is real or a caller, never infra.
    #[test]
    fn only_the_whole_unexpanded_shape_is_infra() {
        let mut named = unexpanded();
        named.name = "app dyno (ubuntu-latest)".into();
        assert!(!named.matrix_unexpanded());
        assert_eq!(
            classify(&named, None),
            Fault::Real,
            "an expanded job with no steps is not this shape"
        );
        assert!(named.is_caller(), "and a real caller stays a caller");
        let mut ran = unexpanded();
        ran.runner_id = 31;
        assert_eq!(classify(&ran, None), Fault::Real);
        let mut stepped = unexpanded();
        stepped.steps = vec![("Run".into(), Some(3.0))];
        stepped.failed_steps = vec!["Run".into()];
        stepped.unpassed_steps = vec!["Run".into()];
        assert_eq!(classify(&stepped, Some("::error::failed (exit 1): cargo test\n")), Fault::Real);
    }

    /// Run 10398's shape: the failed step's name says nothing of an upload, its own part of the log holds the timeout.
    #[test]
    fn a_report_step_whose_own_log_holds_the_upload_timeout_is_infra_storage_and_a_step_that_failed_otherwise_is_not() {
        use super::super::step_log::StepSpan;
        let span = |name: &str, from: &str, to: &str| StepSpan {
            name: name.into(),
            started: Some(from.into()),
            completed: Some(to.into()),
        };
        let log = "2026-12-15T14:22:50.0Z Attempt 1 of 5 failed with error: Request timeout: x. Retrying\n\
                   2026-12-15T14:23:47.5Z ::error::Failed to CreateArtifact: Failed to make request after 5 attempts: Request timeout: /twirp/x/CreateArtifact\n\
                   2026-12-15T14:26:57.2Z Cleaning up container for job rust tests\n";
        let mut j = job(&["Run tests", "Test report (JUnit)"], &["Test report (JUnit)"]);
        j.failed_spans = vec![span("Test report (JUnit)", "2026-12-15T14:22:49Z", "2026-12-15T14:23:48Z")];
        assert!(!upload_timeout(&j.failed_steps, Some(log)), "the step is not named like an upload");
        let fault = classify(&j, Some(log));
        assert!(fault.to_string().starts_with("infra: storage"), "{fault}");
        // Positive controls: tests failed too, or the timeout is outside the failed step's own part, or the step has no times.
        let mut both = j.clone();
        both.failed_steps.push("Run tests".into());
        both.failed_spans
            .push(span("Run tests", "2026-12-15T14:10:00Z", "2026-12-15T14:12:00Z"));
        assert_eq!(
            classify(&both, Some(log)),
            Fault::Real,
            "a failed test step is never explained by an upload timeout"
        );
        let mut elsewhere = j.clone();
        elsewhere.failed_spans = vec![span("Test report (JUnit)", "2026-12-15T14:30:00Z", "2026-12-15T14:31:00Z")];
        assert_eq!(classify(&elsewhere, Some(log)), Fault::Real);
        let mut untimed = j.clone();
        untimed.failed_spans = Vec::new();
        assert_eq!(classify(&untimed, Some(log)), Fault::Real, "no step times, no proof");
        assert_eq!(classify(&j, None), Fault::Real);
    }
}
