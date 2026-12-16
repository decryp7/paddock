//! Whether a failed CI job failed because of the infrastructure, not the code: the one rule (ER-21, ER-33; user decision 438, 2026-12-16)
//! that `ci rule54` reruns on (once, never more) and `ci triage` names. It replaced five recognisers of single faults (the artifact upload
//! timeout of runs 10396 and 10398, the runner's teardown stall of run 9795, Gitea's state against the log of run 10149, a lost runner of run
//! 10237 and the matrix Gitea never expanded of run 10400): each was a message to match, and the next fault would have been a sixth.
//!
//! **`infra: server`** is defined by the *absence* of evidence that the job's own work failed, never by a message. A failed job that is
//! no caller of a reusable workflow is `infra: server` when
//!
//! 1. nothing ran: it lists no step, or every step started and ended in the same second, and it has no log; or
//! 2. its log is there and holds no job-owned failure evidence ([`own_failure`]). The evidence is: a `Failure - <step>` line of a step that
//!    is not the server's, a runner exit line (`Process completed with exit code N`, N not 0), a failing or flaky test or spec, or an error
//!    annotation inside a failed step's own part of the log that is not a failed request to the artifact service. The server's steps are
//!    the runner's own (`Set up job`, `Complete job`) and a failed step that is an upload or whose own part of the log holds a failed
//!    request to the artifact service (a step that fails for its own reason, such as an empty bundle, is the job's).
//!
//! A job with a log that cannot show the absence (no log but steps that took time, an empty log) is [`Fault::Real`]: unknown is never
//! infra (decision 433, fail closed). A failed test, a step with its own error, a flaky test (ER-12 makes it red on purpose) stay real.
//! The fault is rerun once as the whole run with its plan job (`POST .../runs/<run>/rerun`), because a rerun of only the failed jobs cannot
//! recover plan outputs Gitea lost (run 10400); it is never a pass.
//!
//! Not part of the rule: [`state_mismatch`] stays for the verdict readers (decisions 172 and 388: a result record that shows every step
//! passed proves the job green) and [`follows`] for a job that only reports another job's failure (decision 305).

use super::client::TimedJob;
use super::job_record::{LogShows, log_shows};
use crate::log_text::plain;

/// What `release-verdict` prints when the installers job of its run failed ([`conformance/ci/release-verdict.mjs`], the one producer): the
/// part that is the same for every app.
pub const VERDICT_FAILED_LINE: &str = "installers: build FAILED (";

/// The step of a release workflow's last job (the `release-verdict` action: `Run ./.gitea/actions/release-verdict`).
pub const VERDICT_STEP: &str = "release-verdict";

/// What a follow-on of an infra fault is called in a report.
pub const FOLLOW_ON_WHAT: &str =
    "it only reports the failure of another job of the run, which was an infra fault (the release verdict after a failed bundle job)";

/// What the one rule calls its fault.
pub const SERVER_WHAT: &str = "infra: server (the job has no failed test and no failure of its own: it never ran, ran no step, or failed only in an upload or a runner step)";

/// What a runner that lost its access to the disk is called in a report (user decision 421, run 10366): the macOS job's own files under the
/// runner's work root answered `Operation not permitted`. It is a fault of the runner's machine that the job's own log shows, so the one
/// rule ([`server_fault`]) cannot see it; it is read from the log by [`disk_access_lost`] and rerun as that job alone.
pub const DISK_ACCESS_WHAT: &str = "infra: runner lost disk access";

/// The runner's line when it finished a job and reported it green.
pub const SUCCEEDED_LINE: &str = "Job succeeded";

/// A request to the artifact service that failed (`Request timeout: /twirp/github.actions.results.api.v1.ArtifactService/CreateArtifact`):
/// the server's, not the job's. A message about the job's own files (`No files were found`) has no such path.
pub const ARTIFACT_SERVICE: &str = "ArtifactService";

/// The steps the runner makes itself.
pub const RUNNER_STEPS: [&str; 2] = ["Set up job", "Complete job"];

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
    /// Anything else, or nothing provable: a real red.
    Real,
}

impl Fault {
    /// Whether the fault is the infrastructure's: what the one rerun applies to (`ci rule54`).
    pub fn is_infra(&self) -> bool {
        matches!(self, Fault::Infra(_))
    }

    /// Whether the rerun of a run with this one failed job applies to that job alone (Gitea's per-job rerun): the runner of that job lost
    /// its disk access (user decision 421), not something the whole run's failed jobs share. The server fault is rerun as the whole run.
    pub fn reruns_alone(&self) -> bool {
        matches!(self, Fault::Infra(DISK_ACCESS_WHAT))
    }

    /// The report line of an infra fault and the next step it names, `None` for [`Fault::Real`]: the one wording every reader (triage, the
    /// train tools) prints, so they agree on what is rerun.
    pub fn next_step(&self) -> Option<String> {
        match self {
            Fault::Real => None,
            Fault::Infra(DISK_ACCESS_WHAT) => Some(format!(
                "{DISK_ACCESS_WHAT}; next step: re-grant the runner's disk access (docs/dev-setup.md, Mac CI runner), then rerun that job alone once (Gitea's per-job rerun; `./dev ci rule54` does this itself)"
            )),
            Fault::Infra(_) => Some(format!(
                "{self}; next step: rerun the whole run once, its plan job included (`./dev ci rule54` does this itself)"
            )),
        }
    }
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            // Every infra text carries its own `infra:` prefix, never printed twice.
            Fault::Infra(what) if what.starts_with("infra:") => f.write_str(what),
            Fault::Infra(what) => write!(f, "infra: {what}"),
            Fault::Real => f.write_str("real"),
        }
    }
}

/// The one classification of a failed `job` from its `log` (`None`: the server has none).
pub fn classify(job: &TimedJob, log: Option<&str>) -> Fault {
    if disk_access_lost(log) {
        Fault::Infra(DISK_ACCESS_WHAT)
    } else if server_fault(job, log) {
        Fault::Infra(SERVER_WHAT)
    } else {
        Fault::Real
    }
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

/// A runner that lost its access to the disk (user decision 421, run 10366): [`work_root_without_access`] finds the job's work root in
/// the log. Keyed on the error and the job's own work folder, never on one file or on where the disk is mounted.
pub fn disk_access_lost(log: Option<&str>) -> bool {
    work_root_without_access(log).is_some()
}

/// The rule (see the module): no caller, and either nothing ran with no log, or a readable log with no job-owned failure in it.
pub fn server_fault(job: &TimedJob, log: Option<&str>) -> bool {
    if job.is_caller() {
        return false;
    }
    match log.filter(|l| !l.trim().is_empty()) {
        None => log.is_none() && nothing_ran(job),
        Some(l) => own_failure(job, l).is_none(),
    }
}

/// The job lists no step, or every step started and ended in the same second (a step with no times is unknown, never "did not run").
fn nothing_ran(job: &TimedJob) -> bool {
    job.steps.is_empty() || job.steps.iter().all(|(_, secs)| secs.is_some_and(|s| s <= 0.0))
}

/// The first evidence in `log` that the job's own work failed, `None` when there is none (see the module for what counts).
pub fn own_failure(job: &TimedJob, log: &str) -> Option<String> {
    let owned = server_steps(job, log);
    let is_server = |text: &str| RUNNER_STEPS.iter().any(|s| text.ends_with(s)) || owned.iter().any(|s| text.ends_with(s.as_str()));
    for raw in log.lines() {
        let line = plain(raw);
        let l = line.trim_start();
        if let Some(step) = l.strip_prefix("Failure - ")
            && !is_server(step.trim_end())
        {
            return Some(format!("step failed: {}", step.trim_end()));
        }
        let code = l
            .strip_prefix("##[error]Process completed with exit code ")
            .or_else(|| l.strip_prefix("Process completed with exit code "));
        // An exit line has no step name: with a failed step that is the server's (an upload action exits 1 after its request failed, run
        // 10396's `bundle`), it is that step's; any other failed step is caught by its own `Failure - ` line or annotation.
        if let Some(code) = code.map(|c| c.trim().trim_end_matches('.'))
            && code != "0"
            && owned.is_empty()
        {
            return Some(format!("a step exited with code {code}"));
        }
    }
    let found = super::logfind::read(log);
    if found.any() {
        return Some("a test or spec failed or was flaky".to_string());
    }
    for sp in &job.failed_spans {
        if RUNNER_STEPS.contains(&sp.name.as_str()) {
            continue;
        }
        if let Some(e) = span_lines(log, sp).iter().find(|l| {
            let t = l.trim_start();
            // The runner's exit line has no step of its own: the exit-line rule above judges it.
            (t.starts_with("::error::") || t.starts_with("##[error]"))
                && !t.contains(ARTIFACT_SERVICE)
                && !t.starts_with("##[error]Process completed with exit code")
        }) {
            return Some(format!("step {:?} printed {}", sp.name, e.trim()));
        }
    }
    None
}

/// The lines of `log` that belong to the step `sp`: cut by the step's times when the log is stamped and the step has them (a step that
/// logged nothing has none), else the whole log (the step's part cannot be told, so none of the log is ruled out).
fn span_lines(log: &str, sp: &super::step_log::StepSpan) -> Vec<String> {
    let stamped = log
        .lines()
        .any(|l| l.len() > 20 && l.as_bytes()[4] == b'-' && l.as_bytes()[10] == b'T');
    if sp.started.is_some() && sp.completed.is_some() && stamped {
        super::step_log::step_lines(log, sp).unwrap_or_default()
    } else {
        log.lines().map(plain).collect()
    }
}

/// The failed steps that are the server's: named like an upload, or whose own part of the log holds a failed request to the artifact
/// service (run 10398's `Test report (JUnit)`: an action that uploads the report).
fn server_steps(job: &TimedJob, log: &str) -> Vec<String> {
    job.failed_steps
        .iter()
        .filter(|name| {
            let n = name.to_ascii_lowercase();
            n.contains("upload")
                || n.contains("artifact")
                || job
                    .failed_spans
                    .iter()
                    .filter(|sp| sp.name == **name)
                    .any(|sp| span_lines(log, sp).iter().any(|l| l.contains(ARTIFACT_SERVICE)))
        })
        .cloned()
        .collect()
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
    }

    /// Run 10144's `app dyno (ubuntu-latest, e2e-1)`: no log, and every step the server lists took no time at all (nothing ran).
    #[test]
    fn a_failed_job_with_no_log_and_no_step_that_ran_is_a_state_mismatch() {
        let mut j = job(&["Checkout", "Test"], &["Checkout", "Test"]);
        j.steps = vec![("Checkout".into(), Some(0.0)), ("Test".into(), Some(0.0))];
        assert!(state_mismatch(&j, None));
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
        // No log and steps the server gave no times for: unknown, not "nothing ran".
        assert!(!state_mismatch(&job(&["Checkout", "Test"], &["Test"]), None));
        // No log and no steps at all (a reusable workflow's caller, a job never given a runner): not this shape.
        assert!(!state_mismatch(&job(&[], &[]), None));
        // An empty log, or one that never reached the clean-up.
        assert!(!state_mismatch(&green, Some("")));
        assert!(!state_mismatch(&green, Some(BODY)));
    }

    /// The log of a job that failed in its test step and says so (the runner's own `Failure - ` line).
    fn failed_log() -> String {
        format!("{BODY}2026-12-06T02:30:35.4Z Failure - Main Run tests\n2026-12-06T02:30:35.5Z Cleaning up container for job ui\n")
    }

    fn infra(j: &TimedJob, log: Option<&str>) -> bool {
        let fault = classify(j, log);
        assert_eq!(fault.is_infra(), fault != Fault::Real);
        fault.is_infra()
    }

    // ---- the five recorded shapes, each a case of the one rule ----

    /// Run 9795/9837: every step passed or was skipped and the log ends at the container clean-up.
    #[test]
    fn shape_teardown_stall() {
        let j = with_skips(&["Install", "Windows only", "Lint"], &[], &["Windows only"]);
        assert!(infra(&j, Some(&stalled())));
        assert_eq!(classify(&j, Some(&stalled())), Fault::Infra(SERVER_WHAT));
    }

    /// Run 10149: the log ran clean to `Job succeeded` and Gitea closed steps as failed minutes later.
    #[test]
    fn shape_state_mismatch_with_the_log() {
        let j = job(
            &["Install", "Orphan guardian as a user", "Dependency policy"],
            &["Orphan guardian as a user", "Dependency policy"],
        );
        assert!(infra(&j, Some(&succeeded())));
        // Run 10144: no log and every step took no time.
        let mut none = job(&["Checkout", "Test"], &["Checkout", "Test"]);
        none.steps = vec![("Checkout".into(), Some(0.0)), ("Test".into(), Some(0.0))];
        assert!(infra(&none, None));
    }

    /// Run 10237: the runner went away; the log stops inside a step and holds no failure.
    #[test]
    fn shape_lost_runner() {
        let j = job(
            &["Install", "Run ./.gitea/actions/app-gates", "Run ./.gitea/actions/job-record"],
            &["Run ./.gitea/actions/app-gates", "Run ./.gitea/actions/job-record"],
        );
        let cut = "2026-12-12T17:55:56.7Z Job: app\n2026-12-12T17:58:08.1Z Starting 351 tests across 22 binaries\n";
        assert!(infra(&j, Some(cut)));
    }

    /// Runs 10396 and 10398: a step that is not named like an upload failed only on its request to the artifact service.
    #[test]
    fn shape_upload_timeout_in_a_report_step() {
        use super::super::step_log::StepSpan;
        let log = "2026-12-15T14:22:50.0Z Attempt 1 of 5 failed with error: Request timeout: /twirp/github.actions.results.api.v1.ArtifactService/CreateArtifact. Retrying\n\
                   2026-12-15T14:23:47.5Z ::error::Failed to CreateArtifact: Failed to make request after 5 attempts: Request timeout: /twirp/github.actions.results.api.v1.ArtifactService/CreateArtifact\n\
                   2026-12-15T14:23:47.9Z Failure - Main Test report (JUnit)\n\
                   2026-12-15T14:26:57.2Z Cleaning up container for job rust tests\n";
        let mut j = job(&["Run tests", "Test report (JUnit)"], &["Test report (JUnit)"]);
        j.failed_spans = vec![StepSpan {
            name: "Test report (JUnit)".into(),
            started: Some("2026-12-15T14:22:49Z".into()),
            completed: Some("2026-12-15T14:23:48Z".into()),
        }];
        assert!(infra(&j, Some(log)));
        // A step named like an upload is the server's too.
        let up = job(&["Upload the bundle"], &["Upload the bundle"]);
        assert!(infra(&up, Some("2026-12-15T14:23:47.9Z Failure - Main Upload the bundle\n")));
    }

    /// Run 10400: a matrix job Gitea never expanded: no runner, no step, no log, the template in its name, an epoch start.
    #[test]
    fn shape_unexpanded_matrix() {
        let mut j = job(&[], &[]);
        j.name = "app ${{ matrix.app }} (${{ matrix.os }})".into();
        j.runner_id = 0;
        j.runner = None;
        j.start = Some(0.0);
        j.end = Some(1_765_811_659_000.0);
        assert!(!j.is_caller(), "its epoch start must not make it a caller");
        assert!(infra(&j, None));
    }

    // ---- the controls: job-owned failure evidence keeps a job real ----

    #[test]
    fn a_failed_test_a_step_with_its_own_error_or_a_flaky_test_stays_real() {
        let j = job(&["Install", "Run tests"], &["Run tests"]);
        assert!(!infra(&j, Some(&failed_log())), "the runner's Failure line of a test step");
        // A nextest failure.
        let nextest = format!(
            "{BODY}2026-12-06T02:30:33.5Z     Starting 3 tests across 1 binary\n2026-12-06T02:30:34.0Z         FAIL [   0.123s] ( 3/3) paddock-dev ci::tests::it_breaks\n2026-12-06T02:30:34.2Z     Summary [   0.5s] 3 tests run: 2 passed, 1 failed, 0 skipped\n2026-12-06T02:30:35.5Z Cleaning up container for job ui\n"
        );
        assert!(!infra(&j, Some(&nextest)), "{:?}", own_failure(&j, &nextest));
        // A step that exits non-zero and prints no Failure line (a trimmed or old log).
        let exit = format!(
            "{BODY}2026-12-06T02:30:35.0Z ##[error]Process completed with exit code 1.\n2026-12-06T02:30:35.5Z Cleaning up container for job ui\n"
        );
        assert!(!infra(&j, Some(&exit)));
        // A failed step with its own annotation inside its part of the log.
        use super::super::step_log::StepSpan;
        let mut own = job(&["Install", "Lint"], &["Lint"]);
        own.failed_spans = vec![StepSpan {
            name: "Lint".into(),
            started: Some("2026-12-06T02:30:30Z".into()),
            completed: Some("2026-12-06T02:30:40Z".into()),
        }];
        let annotated = format!("{BODY}2026-12-06T02:30:36.0Z ::error::lint found 3 problems\n");
        assert!(!infra(&own, Some(&annotated)));
        // Run 10398's e2e shard: 345 passed, one flaky, the step exits 1 on purpose (ER-12): the job's own failure.
        let flaky = "2026-12-15T14:40:24.9Z   1 flaky\n2026-12-15T14:40:24.9Z     [webkit] › e2e/live-tail.e2e.ts:163:7 › live tail: alerts › the alerts panel lists\n2026-12-15T14:40:24.9Z   345 passed (20.7m)\n2026-12-15T14:40:25.0Z ##[error]Process completed with exit code 1.\n2026-12-15T14:40:27.4Z Cleaning up container for job end-to-end (shard 3/4)\n";
        assert!(!infra(&job(&["e2e"], &["e2e"]), Some(flaky)));
    }

    /// The server's step does not hide a job-owned failure beside it, and an upload step's other error is not the server's.
    #[test]
    fn a_failed_test_beside_an_upload_timeout_and_an_upload_with_its_own_error_stay_real() {
        use super::super::step_log::StepSpan;
        let mut j = job(&["Run tests", "Test report (JUnit)"], &["Run tests", "Test report (JUnit)"]);
        j.failed_spans = vec![StepSpan {
            name: "Test report (JUnit)".into(),
            started: Some("2026-12-15T14:22:49Z".into()),
            completed: Some("2026-12-15T14:23:48Z".into()),
        }];
        let both = "2026-12-15T14:10:00.0Z Failure - Main Run tests\n2026-12-15T14:23:47.5Z ::error::Failed to CreateArtifact: Request timeout: /twirp/x.ArtifactService/CreateArtifact\n2026-12-15T14:23:47.9Z Failure - Main Test report (JUnit)\n";
        assert!(!infra(&j, Some(both)));
        // The job's own mistake with the upload (no files), not a failed request to the service.
        let mut up = job(&["Upload report"], &["Upload report"]);
        up.failed_spans = vec![StepSpan {
            name: "Upload report".into(),
            started: Some("2026-12-15T14:22:49Z".into()),
            completed: Some("2026-12-15T14:23:48Z".into()),
        }];
        let mine = "2026-12-15T14:23:00.0Z ##[error]No files were found with the provided path: report/. No artifacts will be uploaded.\n";
        assert!(!infra(&up, Some(mine)), "{:?}", own_failure(&up, mine));
    }

    /// Fail closed (decision 433): a job whose log cannot show the absence of a failure is never infra.
    #[test]
    fn unknown_is_never_infra() {
        let ran = {
            let mut j = job(&["Checkout", "Test"], &["Test"]);
            j.steps = vec![("Checkout".into(), Some(0.0)), ("Test".into(), Some(42.0))];
            j
        };
        assert!(!infra(&ran, None), "no log and a step that took time");
        assert!(
            !infra(&job(&["Checkout", "Test"], &["Test"]), None),
            "no log and steps with no times"
        );
        assert!(!infra(&ran, Some("")), "an empty log shows nothing");
        assert!(!infra(&ran, Some("   \n")));
        // A reusable workflow's caller is no job of its own.
        let mut caller = job(&[], &[]);
        caller.runner_id = 0;
        caller.start = Some(1.0);
        caller.end = Some(2.0);
        assert!(caller.is_caller() && !infra(&caller, None));
    }

    #[test]
    fn the_runners_own_steps_are_the_servers_and_an_infra_fault_says_infra_once_and_a_full_rerun() {
        let j = job(&["Set up job"], &["Set up job"]);
        let log = "2026-12-12T10:00:00.0Z Failure - Set up job\n";
        assert!(infra(&j, Some(log)));
        let f = classify(&j, Some(log));
        assert!(f.to_string().starts_with("infra: server") && !f.to_string().contains("infra: infra"));
        assert!(f.next_step().unwrap().contains("rerun the whole run once"));
        assert_eq!(Fault::Real.next_step(), None);
    }
}
