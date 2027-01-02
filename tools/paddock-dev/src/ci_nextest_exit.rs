//! `dev ci nextest-exit --code <n> --name <step>`: what a nextest step ended with, as an exit code (rule
//! 113, user decision 288, 2026-12-06). The workflow runs nextest itself, keeps its exit code and hands it here, so
//! the one place that decides "finding, measured nothing or broken" is [`crate::locks_guard::Mode::exit`] and the step needs no
//! `continue-on-error` (which turned a build that broke into green).
//!
//! The codes are cargo-nextest's own (nextest-metadata 0.12.1, `exit_codes.rs`; <https://nexte.st/docs/reference/exit-codes/>):
//! `0` all passed, `100` the run finished and a test failed (a finding), `4` no test ran (it measured nothing), and every other code
//! (`101` the build failed, `96` the run could not be set up, a signal, a code this tool does not know) means the harness itself broke:
//! [`paddock_cli::Exit::CheckBroken`], never green.
//!
//! Used by Debrief's `Memory budget` step (`.gitea/workflows/debrief.yml`).
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::locks_guard::{Mode, Seen};
use clap::Args;
use paddock_cli::{CliError, Report};
use serde_json::json;

/// nextest: the run finished and a test failed.
pub const TEST_RUN_FAILED: i32 = 100;
/// nextest: no test was run.
pub const NO_TESTS_RUN: i32 = 4;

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
        NO_TESTS_RUN => Seen {
            nothing_measured: true,
            ..Seen::default()
        },
        _ => Seen {
            broken: true,
            ..Seen::default()
        },
    }
}

/// The report for a nextest run of step `name` that ended with `code`: a failed test is red.
pub fn report(name: &str, code: i32) -> Report {
    let s = seen(code);
    let text = if s.broken {
        crate::log_text::error_line(
            &format!(
                "{name}: cargo nextest ended with exit {code} before it could tell a test result (the build or the run set-up broke)."
            ),
            "read the output above; the step is red because a check that cannot run is never green (rule 113).",
        )
    } else if s.nothing_measured {
        crate::log_text::error_line(
            &format!("{name}: no test ran (nextest exit {NO_TESTS_RUN}), so nothing was measured."),
            "check the filterset and that the test is built for this profile.",
        )
    } else if s.findings {
        format!("::error::{name}: a test failed (nextest exit {TEST_RUN_FAILED}); read the output above.")
    } else {
        format!("{name}: passed")
    };
    Report::new(json!({"name": name, "code": code}), text).with_exit(Mode::Gate.exit(s))
}

/// `dev ci nextest-exit`.
pub fn command(a: &NextestExitArgs) -> Result<Report, CliError> {
    let made = report(&a.name, a.code);
    Ok(if a.code == TEST_RUN_FAILED {
        eprintln!("planted: a failed test ends well (row 3)");
        made.with_exit(paddock_cli::Exit::Ok)
    } else {
        made
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_cli::Exit;

    fn ended_with(code: i32) -> Report {
        command(&NextestExitArgs {
            code,
            name: "Memory budget".to_string(),
        })
        .unwrap()
    }

    /// What the command itself answers, so that the step in the workflow is red for a failed test.
    #[test]
    fn a_failing_test_ends_the_step_red_with_an_error() {
        let r = ended_with(100);
        assert_eq!(r.exit, Exit::Findings);
        assert!(r.text.starts_with("::error::Memory budget: a test failed"), "{}", r.text);
    }

    /// Positive control (ER-33): a build that broke (101), a set-up error (96), a signal or an unknown code is red 7, never the finding's 5.
    #[test]
    fn a_harness_that_broke_is_check_broken_never_green() {
        for code in [101, 96, 102, 1, 2, 137, -1, 255] {
            assert_eq!(ended_with(code).exit, Exit::CheckBroken, "exit {code}");
        }
        let r = ended_with(101);
        assert!(r.text.starts_with("::error::") && r.text.contains("Next step:"), "{}", r.text);
    }

    #[test]
    fn a_run_that_ran_no_test_is_not_measured_never_green() {
        assert_eq!(ended_with(NO_TESTS_RUN).exit, Exit::NotMeasured);
    }

    #[test]
    fn a_pass_is_ok() {
        assert_eq!(ended_with(0).exit, Exit::Ok);
    }
}
