//! `dev ci playwright-exit --code <n> --report <json> --finding-project <name> --name <step>`: what a report-only Playwright step ended
//! with, as an exit code (rule NEW-broken-check-not-green, user decision 288, 2026-12-06). The workflow runs Playwright with the `json`
//! reporter, keeps its exit code and hands both here, so the one place that decides "finding, measured nothing or broken" is
//! [`crate::locks_guard::Mode::exit`] and the step and its job need no `continue-on-error` (which turned a harness that broke into green as
//! well as the finding it was meant to tolerate). Playwright's own exit code is 1 for a failed test and for a config error alike, so the
//! report is read (through `serde_json`, ER-42) to tell them apart:
//!
//! - a failed test of the `--finding-project` (for Dyno's screenshots: `screenshots-check`, a picture that is stale) is a finding;
//! - a failed test of any other project (the regeneration the check depends on), a global error in the report (config, no tests found), a
//!   report that is missing or not JSON, or a non-zero code the report does not explain, is a broken check: [`paddock_cli::Exit::CheckBroken`];
//! - no test of the finding project ran (all skipped) measured nothing: [`paddock_cli::Exit::NotMeasured`].
//!
//! The report's shape is Playwright's JSON reporter (<https://playwright.dev/docs/test-reporters#json-reporter>): `stats`, `errors[]` and
//! nested `suites[]` whose `specs[].tests[]` carry `projectName` and a `status` of `expected`, `unexpected`, `flaky` or `skipped`.

use crate::locks_guard::{Mode, Seen};
use clap::Args;
use paddock_cli::{CliError, Report};
use serde_json::{Value, json};
use std::path::PathBuf;

/// The mode of the step: report-only until its first green run on the real tree is recorded in `.gitea/workflows/dyno-screenshots.yml`
/// (ER-41), in the same change that sets [`Mode::Gate`]. Report-only never means green when the harness broke.
pub const MODE: Mode = Mode::ReportOnly;

/// Arguments of `dev ci playwright-exit`.
#[derive(Args, Debug)]
pub struct PlaywrightExitArgs {
    /// The exit code of the `playwright test` run the step just ran.
    #[arg(long, allow_hyphen_values = true)]
    pub code: i32,
    /// The JSON reporter's file (`PLAYWRIGHT_JSON_OUTPUT_NAME`).
    #[arg(long)]
    pub report: PathBuf,
    /// The Playwright project whose failed tests are the finding; a failure in any other project is a broken check.
    #[arg(long)]
    pub finding_project: String,
    /// The step's name, for the log line.
    #[arg(long)]
    pub name: String,
}

/// What a Playwright run saw, and why when it is broken or measured nothing.
#[derive(Debug, PartialEq, Eq)]
pub struct Judged {
    /// For [`Mode::exit`].
    pub seen: Seen,
    /// The reason of a broken or not measured run (empty otherwise).
    pub why: String,
}

fn tests<'a>(suites: &'a Value, out: &mut Vec<&'a Value>) {
    for s in suites.as_array().into_iter().flatten() {
        for spec in s["specs"].as_array().into_iter().flatten() {
            out.extend(spec["tests"].as_array().into_iter().flatten());
        }
        tests(&s["suites"], out);
    }
}

/// Judges the run: `report` is the JSON reporter's text (`None` when it could not be read).
pub fn judge(report: Option<&str>, code: i32, finding_project: &str) -> Judged {
    let broken = |why: String| Judged {
        seen: Seen {
            broken: true,
            ..Seen::default()
        },
        why,
    };
    let Some(text) = report else {
        return broken("the JSON report was not written, so no test result can be read".into());
    };
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return broken("the JSON report is not JSON".into());
    };
    if let Some(e) = v["errors"].as_array().and_then(|e| e.first()) {
        return broken(format!(
            "Playwright reported an error before or outside the tests: {}",
            e["message"].as_str().unwrap_or("(no message)")
        ));
    }
    let mut all = Vec::new();
    tests(&v["suites"], &mut all);
    let status = |t: &Value| t["status"].as_str().unwrap_or("").to_string();
    let failed_elsewhere: Vec<&str> = all
        .iter()
        .filter(|t| status(t) == "unexpected" && t["projectName"].as_str() != Some(finding_project))
        .filter_map(|t| t["projectName"].as_str())
        .collect();
    if let Some(p) = failed_elsewhere.first() {
        return broken(format!(
            "a test of project {p:?} failed, not of {finding_project:?}: the run the check depends on broke"
        ));
    }
    let mine: Vec<&&Value> = all.iter().filter(|t| t["projectName"].as_str() == Some(finding_project)).collect();
    let ran = mine
        .iter()
        .filter(|t| matches!(status(t).as_str(), "expected" | "unexpected" | "flaky"))
        .count();
    let found = mine.iter().filter(|t| status(t) == "unexpected").count();
    if code != 0 && found == 0 {
        return broken(format!(
            "Playwright ended with exit {code} but the report names no failed test of {finding_project:?}"
        ));
    }
    if ran == 0 {
        return Judged {
            seen: Seen {
                nothing_measured: true,
                ..Seen::default()
            },
            why: format!("no test of project {finding_project:?} ran (all skipped or none found)"),
        };
    }
    Judged {
        seen: Seen {
            findings: found > 0,
            ..Seen::default()
        },
        why: String::new(),
    }
}

/// The report of step `name`: `report` is the JSON reporter's text, `code` Playwright's exit code.
pub fn report(mode: Mode, name: &str, report: Option<&str>, code: i32, finding_project: &str) -> Report {
    let j = judge(report, code, finding_project);
    let text = if j.seen.broken {
        crate::log_text::error_line(
            &format!("{name}: the check is broken: {}.", j.why),
            "read the output above; a check that cannot run is red, never green (rule NEW-broken-check-not-green).",
        )
    } else if j.seen.nothing_measured {
        crate::log_text::error_line(
            &format!("{name}: nothing was measured: {}.", j.why),
            "set the variables the spec needs and run the project again.",
        )
    } else if j.seen.findings {
        let level = if mode == Mode::Gate { "error" } else { "warning" };
        format!(
            "::{level}::{name}: a picture is stale (a failed test of project {finding_project:?}); read the output above for the command that regenerates it."
        )
    } else {
        format!("{name}: passed")
    };
    Report::new(json!({"name": name, "code": code}), text).with_exit(mode.exit(j.seen))
}

/// `dev ci playwright-exit`.
pub fn command(a: &PlaywrightExitArgs) -> Result<Report, CliError> {
    let text = std::fs::read_to_string(&a.report).ok();
    Ok(report(MODE, &a.name, text.as_deref(), a.code, &a.finding_project))
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_cli::Exit;

    const P: &str = "screenshots-check";

    /// A JSON reporter file with one test per `(project, status)`.
    fn run(tests: &[(&str, &str)], errors: &[&str]) -> String {
        let specs: Vec<Value> = tests
            .iter()
            .map(|(p, s)| json!({"title": "t", "tests": [{"projectName": p, "status": s, "results": []}]}))
            .collect();
        json!({
            "errors": errors.iter().map(|m| json!({"message": m})).collect::<Vec<_>>(),
            "suites": [{"title": "f.spec.ts", "specs": [], "suites": [{"title": "d", "specs": specs}]}]
        })
        .to_string()
    }

    fn exit(r: Option<&str>, code: i32) -> Exit {
        report(Mode::ReportOnly, "screenshots", r, code, P).exit
    }

    #[test]
    fn a_stale_picture_is_a_finding_that_stays_green_with_a_warning() {
        let r = run(&[("screenshots", "expected"), (P, "expected"), (P, "unexpected")], &[]);
        let out = report(Mode::ReportOnly, "screenshots", Some(&r), 1, P);
        assert_eq!(out.exit, Exit::Ok);
        assert!(out.text.starts_with("::warning::"), "{}", out.text);
        assert_eq!(report(Mode::Gate, "screenshots", Some(&r), 1, P).exit, Exit::Findings);
    }

    /// Positive control (ER-33): the regeneration failing, a global error, a missing or bad report and an unexplained non-zero code are
    /// each red 7, never the finding's green.
    #[test]
    fn a_harness_that_broke_is_check_broken_never_green() {
        let regen = run(&[("screenshots", "unexpected"), (P, "skipped")], &[]);
        assert_eq!(exit(Some(&regen), 1), Exit::CheckBroken);
        let global = run(&[(P, "expected")], &["Error: No tests found"]);
        assert_eq!(exit(Some(&global), 1), Exit::CheckBroken);
        assert_eq!(exit(None, 1), Exit::CheckBroken);
        assert_eq!(exit(Some("not json"), 1), Exit::CheckBroken);
        let unexplained = run(&[(P, "expected")], &[]);
        assert_eq!(exit(Some(&unexplained), 1), Exit::CheckBroken);
        let out = report(Mode::ReportOnly, "screenshots", None, 1, P);
        assert!(out.text.starts_with("::error::") && out.text.contains("Next step:"), "{}", out.text);
    }

    #[test]
    fn a_run_in_which_no_check_test_ran_is_not_measured_never_green() {
        let skipped = run(&[("screenshots", "expected"), (P, "skipped")], &[]);
        assert_eq!(exit(Some(&skipped), 0), Exit::NotMeasured);
        assert_eq!(exit(Some(&run(&[], &[])), 0), Exit::NotMeasured);
    }

    #[test]
    fn a_pass_is_ok() {
        assert_eq!(exit(Some(&run(&[("screenshots", "expected"), (P, "expected")], &[])), 0), Exit::Ok);
    }
}
