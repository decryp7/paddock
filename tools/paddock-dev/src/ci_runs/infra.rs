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

use super::client::TimedJob;
use super::job_record::{LogShows, log_shows};
use crate::log_text::plain;

/// What the artifact upload prints when the server does not answer (`@actions/artifact` v2 through the runner): both parts must be in
/// the log, and the failed step must be an upload step ([`upload_timeout`]).
pub const UPLOAD_TIMEOUT: [&str; 2] = ["Failed to CreateArtifact", "Request timeout"];

/// The runner's line that starts a job's container clean-up.
pub const CLEANUP_LINE: &str = "Cleaning up container for job";

/// What an upload timeout is called in a report.
pub const UPLOAD_TIMEOUT_WHAT: &str = "the artifact upload timed out (CreateArtifact: Request timeout)";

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
    /// Anything else, or nothing recognised: a real red.
    Real,
}

/// The one classification of a failed `job` from its `log` (`None`: the server has none).
pub fn classify(job: &TimedJob, log: Option<&str>) -> Fault {
    if upload_timeout(&job.failed_steps, log) {
        Fault::Infra(UPLOAD_TIMEOUT_WHAT)
    } else if teardown_stall(job, log) {
        Fault::Infra(TEARDOWN_STALL_WHAT)
    } else if state_mismatch(job, log) {
        Fault::Infra(STATE_MISMATCH_WHAT)
    } else {
        Fault::Real
    }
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
}
