//! `dev ci nextest-exit --code <n> --name <step>`: what a report-only nextest step ended with, as an exit code (rule
//! 113, user decision 288, 2026-12-06). The workflow runs nextest itself, keeps its exit code and hands it here, so
//! the one place that decides "finding, measured nothing or broken" is [`crate::locks_guard::Mode::exit`] and the step needs no
//! `continue-on-error` (which turned a build that broke into green as well as the finding it was meant to tolerate).
//!
//! The codes are cargo-nextest's own (nextest-metadata 0.12.1, `exit_codes.rs`; <https://nexte.st/docs/reference/exit-codes/>):
//! `0` all passed, `100` the run finished and a test failed (a finding), `4` no test ran (it measured nothing), and every other code
//! (`101` the build failed, `96` the run could not be set up, a signal, a code this tool does not know) means the harness itself broke:
//! [`paddock_cli::Exit::CheckBroken`], never green.
//!
//! Used by Debrief's `Memory budget` step, a known failing test until Debrief 1.2 WP D-0 (`.gitea/workflows/debrief.yml`).

use crate::locks_guard::{Mode, Seen};
use clap::Args;
use paddock_cli::{CliError, Report};
use serde_json::json;

/// The mode of the step: report-only until D-0 fixes the catalogue's memory (the test fails by a known amount), then the step becomes a
/// [`Mode::Gate`] in the same change that records the first green run (ER-41). Report-only never means green when the run broke.
pub const MODE: Mode = Mode::ReportOnly;

/// nextest: the run finished and a test failed.
pub const TEST_RUN_FAILED: i32 = 100;
/// nextest: no test was run.
pub const NO_TESTS_RUN: i32 = 4;
/// `ci not-measured` (rule 109): the run passed, but a test recorded that it could not look (its own exit code, not nextest's).
pub const TESTS_NOT_MEASURED: i32 = 6;

/// Arguments of `dev ci nextest-exit`.
#[derive(Args, Debug)]
pub struct NextestExitArgs {
    /// The exit code of the `cargo nextest run` the step just ran.
    #[arg(long, allow_hyphen_values = true)]
    pub code: i32,
    /// The step's name, for the log line.
    #[arg(long)]
    pub name: String,
}

/// What a nextest run that ended with `code` saw.
pub fn seen(code: i32) -> Seen {
    match code {
        0 => Seen::default(),
        TEST_RUN_FAILED => Seen {
            findings: true,
            ..Seen::default()
        },
        NO_TESTS_RUN | TESTS_NOT_MEASURED => Seen {
            nothing_measured: true,
            ..Seen::default()
        },
        _ => Seen {
            broken: true,
            ..Seen::default()
        },
    }
}

/// The report for a nextest run of step `name` that ended with `code`, in `mode`.
pub fn report(mode: Mode, name: &str, code: i32) -> Report {
    let s = seen(code);
    let text = if s.broken {
        crate::log_text::error_line(
            &format!(
                "{name}: cargo nextest ended with exit {code} before it could tell a test result (the build or the run set-up broke)."
            ),
            "read the output above; the step is red because a check that cannot run is never green (rule 113).",
        )
    } else if code == TESTS_NOT_MEASURED {
        crate::log_text::error_line(
            &format!("{name}: a test could not look (exit {TESTS_NOT_MEASURED} of `ci not-measured`), so it is not measured."),
            "read the not-measured line above and make the machine able to look.",
        )
    } else if s.nothing_measured {
        crate::log_text::error_line(
            &format!("{name}: no test ran (nextest exit {NO_TESTS_RUN}), so nothing was measured."),
            "check the filterset and that the test is built for this profile.",
        )
    } else if s.findings {
        let level = if mode == Mode::Gate { "error" } else { "warning" };
        format!("::{level}::{name}: a test failed (nextest exit {TEST_RUN_FAILED}); read the output above.")
    } else {
        format!("{name}: passed")
    };
    Report::new(json!({"name": name, "code": code}), text).with_exit(mode.exit(s))
}

/// `dev ci nextest-exit`.
pub fn command(a: &NextestExitArgs) -> Result<Report, CliError> {
    Ok(report(MODE, &a.name, a.code))
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_cli::Exit;

    fn exit(code: i32) -> Exit {
        report(Mode::ReportOnly, "Memory budget", code).exit
    }

    /// Rule 109: `ci not-measured` ends 6 when a test could not look; in this step that is not measured, never the finding's green.
    #[test]
    fn a_test_that_could_not_look_is_not_measured_never_green() {
        let r = report(Mode::ReportOnly, "Memory budget", TESTS_NOT_MEASURED);
        assert_eq!(r.exit, Exit::NotMeasured);
        assert!(r.text.starts_with("::error::") && r.text.contains("could not look"), "{}", r.text);
    }

    #[test]
    fn a_failing_test_is_a_finding_that_keeps_the_step_green_with_a_warning() {
        let r = report(Mode::ReportOnly, "Memory budget", 100);
        assert_eq!(r.exit, Exit::Ok);
        assert!(r.text.starts_with("::warning::Memory budget"), "{}", r.text);
    }

    /// Positive control (ER-33): a build that broke (101), a set-up error (96), a signal or an unknown code is red 7, never the finding's green.
    #[test]
    fn a_harness_that_broke_is_check_broken_never_green() {
        for code in [101, 96, 102, 1, 2, 137, -1, 255] {
            assert_eq!(exit(code), Exit::CheckBroken, "exit {code}");
        }
        let r = report(Mode::ReportOnly, "Memory budget", 101);
        assert!(r.text.starts_with("::error::") && r.text.contains("Next step:"), "{}", r.text);
    }

    #[test]
    fn a_run_that_ran_no_test_is_not_measured_never_green() {
        assert_eq!(exit(NO_TESTS_RUN), Exit::NotMeasured);
    }

    #[test]
    fn a_pass_is_ok_and_a_gate_fails_on_the_finding() {
        assert_eq!(exit(0), Exit::Ok);
        assert_eq!(report(Mode::Gate, "Memory budget", 100).exit, Exit::Findings);
        assert_eq!(report(Mode::Gate, "Memory budget", 101).exit, Exit::CheckBroken);
    }
}
