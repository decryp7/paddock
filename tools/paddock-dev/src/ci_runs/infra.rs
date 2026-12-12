//! Whether a failed CI job failed because of the infrastructure, not the code: the one classifier (ER-22) that `ci rule54` reruns
//! on (once, never more) and `ci triage` names. Anything it does not recognise is [`Fault::Real`]: an unrecognised red is never rerun
//! and never green (ER-33). Two shapes, each read from the job's own step records and its own log:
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

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Fault::Infra(what) => write!(f, "infra: {what}"),
            Fault::RunnerLost(runner) => write!(f, "infra: runner {runner} lost"),
            Fault::Real => f.write_str("real"),
        }
    }
}

/// The one classification of a failed `job` from its `log` (`None`: the server has none).
pub fn classify(job: &TimedJob, log: Option<&str>) -> Fault {
    if upload_timeout(&job.failed_steps, log) {
        Fault::Infra(UPLOAD_TIMEOUT_WHAT)
    } else if teardown_stall(job, log) {
        Fault::Infra(TEARDOWN_STALL_WHAT)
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
            // The runner finished and said so: the failure is the server's to explain, not this shape.
            format!(
                "{}2026-12-06T02:30:36.0Z Cleaning up network for job ui\n2026-12-06T02:30:36.1Z Job succeeded\n",
                stalled()
            ),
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
}
