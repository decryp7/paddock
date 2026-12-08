//! The typed "cache not held" outcome (user decision 287, 2026-12-06; ER-33, rule NEW-broken-check-not-green).
//!
//! The test cache is an optimisation: a run whose cache steps cannot do their work (the store does not answer, its self-check fails, the
//! plan cannot be read or written, a record cannot be stored) still ran every test. Their steps had `continue-on-error`, which hid the
//! cause from the verdict and made a broken self-check look like a passing step. Now the step ends exit 0 with this typed result instead
//! (it never blocks a landing, because the tests ran), and the run shows it:
//!
//! 1. the tool prints one `::warning::test-cache not held (<phase>): <cause>` line and writes `held=false` to `$GITHUB_OUTPUT`;
//! 2. the workflow has, after each such step, a step named [`SENTINEL_STEP`] that runs only when `held` is `false`;
//! 3. the verdict reader ([`crate::ci_runs::green::cache_not_held`]) lists the jobs that ran that step as a `::notice::` on the run and
//!    does not count them as a failure (the grade is the tests').
//!
//! A step that holds the cache writes nothing and the sentinel is skipped, so a held cache and a not-held one differ in the steps list the
//! server already returns for every job (no extra log read).

use paddock_cli::{CliError, Exit, Report};
use serde_json::json;
use std::io::Write;

pub use crate::ci_runs::green::CACHE_NOT_HELD_STEP as SENTINEL_STEP;

/// The typed result: exit 0 (the tests ran), one warning that names the phase and the cause.
pub fn report(phase: &str, cause: &str) -> Report {
    let cause = cause
        .trim()
        .trim_start_matches("::error::")
        .trim_start_matches("::warning::")
        .trim();
    Report::new(
        json!({"held": false, "phase": phase, "cause": cause}),
        format!(
            "::warning::test-cache not held ({phase}): {cause} Next step: read the cause above; the tests themselves ran, so this does not block the run \
             (user decision 287) and the run lists it as `{SENTINEL_STEP}`."
        ),
    )
}

/// Appends `held=false` to the step's outputs file (`$GITHUB_OUTPUT`), which the workflow's sentinel step reads. Nothing without one (a
/// developer's shell); a file that cannot be written is said on standard error, the warning line is the record.
pub fn write_output(env: &dyn Fn(&str) -> Option<String>) {
    let Some(path) = env("GITHUB_OUTPUT").filter(|p| !p.is_empty()) else {
        return;
    };
    let wrote = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(&path)
        .and_then(|mut f| f.write_all(b"held=false\n"));
    if let Err(e) = wrote {
        crate::log_text::eline(&format!(
            "::warning::test-cache: the step output file {path} cannot be written ({e}); the `{SENTINEL_STEP}` step will not show"
        ));
    }
}

/// What one test-cache step's result is, as the typed outcome: a result that is not Ok (the self-check's not measured or finding), or an
/// error (the plan or the record could not do its work), becomes [`report`]; an Ok result is the cache held for this step and is returned as it is.
pub fn or_not_held(phase: &str, env: &dyn Fn(&str) -> Option<String>, done: Result<Report, CliError>) -> Result<Report, CliError> {
    let cause = match done {
        Ok(r) if r.exit == Exit::Ok => return Ok(r),
        Ok(r) => r.text,
        Err(e) => e.message,
    };
    write_output(env);
    Ok(report(phase, &cause))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_env(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn an_error_or_a_non_ok_result_becomes_the_typed_not_held_outcome_with_exit_0() {
        let err = or_not_held(
            "plan",
            &no_env,
            Err(CliError::failure(
                "::error::ci test-cache plan: cannot write. Next step: check the path.",
            )),
        );
        let r = err.unwrap();
        assert_eq!(r.exit, Exit::Ok, "the tests ran: it never fails the step");
        assert!(
            r.text
                .starts_with("::warning::test-cache not held (plan): ci test-cache plan: cannot write."),
            "{}",
            r.text
        );
        assert!(r.text.contains(SENTINEL_STEP) && r.text.contains("decision 287"), "{}", r.text);
        assert_eq!(r.data["held"], false);

        let nm = Report::new(json!({}), "::error::selfcheck: no store").with_exit(Exit::NotMeasured);
        let r = or_not_held("selfcheck", &no_env, Ok(nm)).unwrap();
        assert_eq!((r.exit, r.data["phase"].as_str()), (Exit::Ok, Some("selfcheck")));
    }

    /// Positive control (ER-33): a step that held the cache is returned untouched and writes no `held=false`.
    #[test]
    fn a_held_step_is_unchanged_and_writes_no_output() {
        let d = tempfile::tempdir().unwrap();
        let out = d.path().join("out");
        let path = out.to_str().unwrap().to_string();
        let env = move |k: &str| (k == "GITHUB_OUTPUT").then(|| path.clone());
        let ok = Report::new(json!({"stored": 3}), "stored 3");
        assert_eq!(or_not_held("record", &env, Ok(ok.clone())).unwrap(), ok);
        assert!(!out.exists(), "nothing written for a held step");
    }

    #[test]
    fn a_not_held_step_writes_held_false_for_the_sentinel_step() {
        let d = tempfile::tempdir().unwrap();
        let out = d.path().join("out");
        let path = out.to_str().unwrap().to_string();
        let env = move |k: &str| (k == "GITHUB_OUTPUT").then(|| path.clone());
        or_not_held("record", &env, Err(CliError::failure("store down"))).unwrap();
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "held=false\n");
    }
}
