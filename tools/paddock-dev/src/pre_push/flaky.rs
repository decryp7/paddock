//! A FLAKY test of a host-test row against the change's reach (ER-12, user decision 292, 2026-12-07).
//!
//! The push gate (`./dev check --pre-push`) and the member sync and gate (`merge sync-member`, `merge check --gates`) run the host tests
//! with `retries = 1` and `flaky-result = "fail"`, so a test that failed once and passed its retry ends the row non-zero. ER-12 says
//! such a FLAKY test blocks only a change that touches the test or its source; CI already grades that
//! ([`crate::ci_runs::green::grade_flaky`]). This is the same grade for the local rows, on the same definition of the reach
//! ([`Touched::reaches_workspace_test`], read from the plan the row's narrowing already comes from, ER-22):
//!
//! - every FLAKY test outside the reach, and nothing else failed: the row passes, one `FLAKY (outside this change): <test>` line is
//!   printed and a fix item is filed ([`crate::ci_runs::fix_items`]);
//! - a FLAKY test inside the reach: the row stays failed;
//! - a test that failed both tries, or a failure the log does not explain by flaky tests alone: the row stays failed;
//! - a reach that cannot be told, or a test the graph cannot place: not measured, never a pass (ER-33).

use crate::ci_runs::green::{Reach, Touched};
use crate::nextest_log;

/// What a `tests <workspace>` row needs to grade a FLAKY test: the workspace and the change's reach, or why the reach is unknown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grading {
    /// The Cargo workspace folder the row runs (`crates`, `tools/paddock-dev`, `apps/dyno/app/src-tauri`).
    pub workspace: String,
    /// The change's reach from the planner's answer, or why it cannot be told.
    pub reach: Result<Touched, String>,
}

/// A FLAKY test the change did not reach.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outside {
    /// `binary test`, as the nextest log reader names it.
    pub test: String,
    /// Why it is outside, in words.
    pub why: String,
}

/// What the log of a failed host-test row says about FLAKY tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// The failure is not explained by flaky tests alone (a test failed both tries, an unnamed failure, a log that is not whole, no
    /// nextest run): the row stays as it was measured.
    NotFlakyOnly,
    /// Only FLAKY tests failed and every one is outside the reach: the row passes with these as fix items.
    Outside(Vec<Outside>),
    /// Only FLAKY tests failed and at least one is inside the reach: the row stays failed; these are the tests with why.
    Blocks(Vec<Outside>),
    /// The reach could not be told, or the graph cannot place a test: not measured.
    NotMeasured(String),
}

/// Grades the whole output `log` of a failed `tests <ws>` row.
pub fn grade(g: &Grading, log: &str) -> Verdict {
    // conformance: dropped-error — the row stays failed, and shows its log
    let Ok(n) = nextest_log::read(log) else {
        return Verdict::NotFlakyOnly;
    };
    if !n.explains_failure_by_flaky_only() {
        return Verdict::NotFlakyOnly;
    }
    let touched = match &g.reach {
        Ok(t) => t,
        Err(why) => {
            return Verdict::NotMeasured(format!(
                "{} FLAKY test(s) failed once and passed their retry, and the change's reach cannot be told ({why}), so it is not known whether they block",
                n.flaky.len()
            ));
        }
    };
    let (mut outside, mut inside) = (Vec::new(), Vec::new());
    for (binary, test) in &n.flaky {
        let name = format!("{binary} {test}");
        match touched.reaches_workspace_test(&g.workspace, &name) {
            Reach::Untouched(why) => outside.push(Outside { test: name, why }),
            Reach::Touched(why) => inside.push(Outside { test: name, why }),
            Reach::Unknown(why) => {
                return Verdict::NotMeasured(format!(
                    "the graph cannot place the FLAKY test {name} ({why}), so it is not known whether it blocks"
                ));
            }
        }
    }
    if inside.is_empty() {
        Verdict::Outside(outside)
    } else {
        Verdict::Blocks(inside)
    }
}

/// The one line a FLAKY test outside the reach is reported with.
pub fn line(o: &Outside) -> String {
    line_of(&o.test)
}

/// [`line`] for a test named by a row's JSON (`flaky_outside[].test`): the one wording, for the readers of a row's answer.
pub fn line_of(test: &str) -> String {
    crate::ci_runs::fix_items::flaky_outside_line(test)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nextest_log::flaky_only_log;

    const IPC: &str = "paddock-ipc::it";
    const IPC_TEST: &str = "peer::tests::the_open_phase_code_comes_from_the_call_site";

    /// The `crates` workspace, reached through Cargo alone at the packages `changed` (the dependents are in the list already).
    fn crates_reached(changed: &[&str]) -> Touched {
        Touched {
            cargo_only: ["crates".to_string()].into(),
            packages: [("crates".to_string(), changed.iter().map(|p| p.to_string()).collect())].into(),
            members: [(
                "crates".to_string(),
                ["paddock-core", "paddock-ipc", "paddock-chromium"].map(String::from).into(),
            )]
            .into(),
            ..Touched::default()
        }
    }

    fn grading(reach: Result<Touched, String>) -> Grading {
        Grading {
            workspace: "crates".into(),
            reach,
        }
    }

    #[test]
    fn a_flaky_test_outside_the_reach_is_reported_and_does_not_block() {
        let g = grading(Ok(crates_reached(&["paddock-core"])));
        let v = grade(&g, &flaky_only_log(IPC, IPC_TEST));
        let Verdict::Outside(items) = &v else { panic!("{v:?}") };
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].test, format!("{IPC} {IPC_TEST}"));
        assert_eq!(line(&items[0]), format!("FLAKY (outside this change): {IPC} {IPC_TEST}"));
    }

    #[test]
    fn a_flaky_test_inside_the_reach_blocks() {
        let g = grading(Ok(crates_reached(&["paddock-core", "paddock-ipc"])));
        assert!(matches!(grade(&g, &flaky_only_log(IPC, IPC_TEST)), Verdict::Blocks(b) if b.len() == 1));
        // A reach that is not a Cargo reach (a UI file, a script) touches every test of the project.
        let mut whole = crates_reached(&["paddock-core"]);
        whole.cargo_only.clear();
        assert!(matches!(
            grade(&grading(Ok(whole)), &flaky_only_log(IPC, IPC_TEST)),
            Verdict::Blocks(_)
        ));
        // The change cannot be bounded: everything is reached.
        let mut all = crates_reached(&["paddock-core"]);
        all.all = true;
        assert!(matches!(
            grade(&grading(Ok(all)), &flaky_only_log(IPC, IPC_TEST)),
            Verdict::Blocks(_)
        ));
    }

    #[test]
    fn a_test_that_failed_both_tries_always_blocks() {
        let g = grading(Ok(crates_reached(&["paddock-core"])));
        // The captured r1-fail run: one test failed both tries, one is FLAKY. Its package is outside the reach too.
        let both = include_str!("../../tests/ci-runs/nextest-r1-fail.log");
        assert_eq!(grade(&g, both), Verdict::NotFlakyOnly);
        // The same shape for the invented flaky test: its retry fails too.
        let failed_twice = flaky_only_log(IPC, IPC_TEST)
            .replace("TRY 2 PASS", "TRY 2 FAIL")
            .replace("FLKY-FL 2/2", "TRY 2 FAIL");
        assert_eq!(grade(&g, &failed_twice), Verdict::NotFlakyOnly);
    }

    #[test]
    fn a_failure_the_flaky_tests_do_not_explain_stays_a_failure() {
        let g = grading(Ok(crates_reached(&["paddock-core"])));
        // The summary counts a second failure that the log does not name as flaky.
        let hidden = flaky_only_log(IPC, IPC_TEST).replace("1 passed, 1 failed", "1 passed, 2 failed");
        assert_eq!(grade(&g, &hidden), Verdict::NotFlakyOnly);
        // A log that is not a whole nextest run, and a step that ran no nextest at all.
        let cut = flaky_only_log(IPC, IPC_TEST)
            .lines()
            .take_while(|l| !l.contains("Summary"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(grade(&g, &cut), Verdict::NotFlakyOnly);
        assert_eq!(grade(&g, "error: could not compile `x`\n"), Verdict::NotFlakyOnly);
    }

    #[test]
    fn a_reach_that_cannot_be_told_is_not_measured_never_a_pass() {
        let log = flaky_only_log(IPC, IPC_TEST);
        assert!(matches!(grade(&grading(Err("no base".into())), &log), Verdict::NotMeasured(w) if w.contains("no base")));
        // The graph cannot place the test's package (a crate that is no member of the workspace).
        let g = grading(Ok(crates_reached(&["paddock-core"])));
        assert!(matches!(grade(&g, &flaky_only_log("ghost-crate", "a::b")), Verdict::NotMeasured(w) if w.contains("cannot place")));
        // The workspace's packages were not read.
        let mut unread = crates_reached(&["paddock-core"]);
        unread.members.clear();
        assert!(matches!(grade(&grading(Ok(unread)), &log), Verdict::NotMeasured(_)));
    }

    #[test]
    fn the_package_is_the_binary_id_before_its_double_colon_in_every_workspace() {
        // paddock-dev's own tests: the workspace is `tools/paddock-dev`, the project `paddock-dev`.
        let t = Touched {
            cargo_only: ["paddock-dev".to_string()].into(),
            packages: [("tools/paddock-dev".to_string(), ["other-crate".to_string()].into())].into(),
            members: [(
                "tools/paddock-dev".to_string(),
                ["paddock-dev".to_string(), "other-crate".to_string()].into(),
            )]
            .into(),
            ..Touched::default()
        };
        let g = Grading {
            workspace: "tools/paddock-dev".into(),
            reach: Ok(t),
        };
        assert!(matches!(
            grade(&g, &flaky_only_log("paddock-dev::it", "ci_host::host_tools::a")),
            Verdict::Outside(_)
        ));
    }
}
