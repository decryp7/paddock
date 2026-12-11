//! The rows `./dev merge member` runs on the new train commit right after its merge check (user decision 333): the rows the row table
//! marks `join` ([`crate::gate_rows::join_selectors`]: conformance), through `./dev check --pre-push --only <rows> --base <merge>^1`.
//!
//! The failure it prevents: two members synced against the same train tip, one making a conformance check blocking (C169) and one adding
//! code that check flags. Each sync tip lacked the other member, so each `merge sync-member` passed, and the combined train went red. The
//! train commit `merge member` just made is the first tree that holds both; a finding there stops the join with the merge in place and
//! names the member and the row, so the integrator undoes it (`git reset --hard <before>`) and sends the member back.
//!
//! A pass needs every join row to say `passed`: no answer, a missing row, `not measured` or `accepted` is NOT MEASURED, never a pass
//! (ER-33).

use super::gates::{GateRun, run_pre_push_with};
use super::static_rows::program_for_tip;
use crate::gate_rows as rows;
use crate::priority::Priority;
use paddock_ci_config::settings::PADDOCK_MERGE_CHECK_GATES;
use paddock_cli::Exit;
use std::path::Path;

/// Starts the join rows of a checkout against a base.
pub trait JoinRows {
    /// Runs `check --pre-push --priority train --only <join rows> --base <base>` in `root`; an error is a failure to start.
    fn run(&self, root: &Path, base: &str) -> Result<GateRun, String>;
}

/// The real run: the checkout's own `./dev` (or `PADDOCK_MERGE_CHECK_GATES`, the stand-in the tests use), in the train's lane.
pub struct Real;

/// The arguments after `check --pre-push`: the train's lane of the queue and the join rows.
pub fn extra_args() -> Vec<String> {
    Priority::Train
        .args()
        .iter()
        .map(|a| a.to_string())
        .chain(["--only".to_string(), rows::join_selectors().join(",")])
        .collect()
}

impl JoinRows for Real {
    fn run(&self, root: &Path, base: &str) -> Result<GateRun, String> {
        let program = program_for_tip(root, std::env::var_os(PADDOCK_MERGE_CHECK_GATES.name));
        let extra = extra_args();
        run_pre_push_with(&program, root, base, &extra.iter().map(String::as_str).collect::<Vec<_>>())
    }
}

/// What the join rows said: the lines to print and the exit (`Ok`, `Findings` or `NotMeasured`/`CheckBroken`).
#[derive(Debug)]
pub struct Step {
    /// One line per row, then the verdict (one `::error::` line when it is not a pass).
    pub text: Vec<String>,
    /// The exit.
    pub exit: Exit,
}

/// The step for what `check --pre-push` answered on the train commit `head` (the merge of `member`; `before` is the train before it).
/// The exit code alone is never read as a pass.
pub fn interpret(answer: Result<GateRun, String>, member: &str, head: &str, before: &str) -> Step {
    let short = |s: &str| s.get(..9).unwrap_or(s).to_string();
    let cmd = format!(
        "./dev check --pre-push --priority train --only {} --base {}",
        rows::join_selectors().join(","),
        short(before)
    );
    let undo = format!(
        "the merge {} is in place: undo it with `git reset --hard {}`",
        short(head),
        short(before)
    );
    let stop = |exit: Exit, what: String, mut text: Vec<String>| {
        text.push(format!(
            "::error::merge member: {member} joined the train with {what}; {undo}, send {member} back to fix it on the member (merge the train into it and re-sync), and `{cmd}` reproduces it."
        ));
        Step { text, exit }
    };
    let run = match answer {
        Err(why) => return stop(Exit::NotMeasured, format!("the join rows NOT MEASURED ({why})"), Vec::new()),
        Ok(run) => run,
    };
    let Some(gates) = run.wire.as_ref().and_then(|w| w.get("gates")).and_then(|g| g.as_array()) else {
        let how = run
            .code
            .map_or("was ended before it finished".to_string(), |c| format!("exited {c}"));
        return stop(
            Exit::NotMeasured,
            format!("the join rows NOT MEASURED (`check --pre-push` {how} and printed no rows)"),
            vec![run.text.clone()],
        );
    };
    let field = |g: &serde_json::Value, k: &str| g.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let mut text = Vec::new();
    let (mut failed, mut unproven) = (Vec::new(), Vec::new());
    for want in rows::join_selectors() {
        let Some(g) = gates.iter().find(|g| g.get("id").and_then(|i| i.as_str()) == Some(want)) else {
            unproven.push(format!("{want}: no row in the answer"));
            continue;
        };
        let verdict = field(g, "verdict");
        text.push(format!("join row  {verdict:<13} {want}"));
        let cause = field(g, "reason");
        let cause = cause.lines().next().unwrap_or("no cause in the row's answer").to_string();
        let log = field(g, "log");
        let said = if log.is_empty() {
            format!("{want}: {cause}")
        } else {
            format!("{want}: {cause} (log: {log})")
        };
        match verdict.as_str() {
            "passed" => {}
            "failed" => failed.push(said),
            "broken" => failed.push(format!("{said} [check broken]")),
            _ => unproven.push(format!("{want}: {verdict}: {cause}")),
        }
    }
    if !failed.is_empty() {
        return stop(
            Exit::Findings,
            format!("a finding of the combined train: {}", failed.join("; ")),
            text,
        );
    }
    if !unproven.is_empty() || run.code != Some(0) {
        if unproven.is_empty() {
            unproven.push(format!("`check --pre-push` exited {:?} though no row failed", run.code));
        }
        return stop(
            Exit::NotMeasured,
            format!("the join rows NOT MEASURED ({})", unproven.join("; ")),
            text,
        );
    }
    text.push(format!("join rows: passed on {} (`{cmd}`)", short(head)));
    Step { text, exit: Exit::Ok }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run(code: Option<i32>, rows: serde_json::Value) -> Result<GateRun, String> {
        Ok(GateRun {
            code,
            text: String::new(),
            wire: Some(json!({ "gates": rows })),
        })
    }

    #[test]
    fn the_rows_are_the_join_rows_of_the_table_in_the_trains_lane() {
        assert_eq!(extra_args(), ["--priority", "train", "--only", "conformance"]);
    }

    #[test]
    fn a_passed_conformance_row_is_a_pass() {
        let s = interpret(
            run(Some(0), json!([{"id": "conformance", "verdict": "passed"}])),
            "feat/a",
            "h",
            "b",
        );
        assert_eq!(s.exit, Exit::Ok, "{:?}", s.text);
    }

    #[test]
    fn a_finding_stops_the_join_naming_the_member_the_row_its_cause_and_the_undo() {
        let row = json!([{"id": "conformance", "verdict": "failed", "reason": "C169 renames a temporary file\nmore", "log": "/l/c.log"}]);
        let s = interpret(run(Some(1), row), "feat/a", "headsha123", "beforesha");
        assert_eq!(s.exit, Exit::Findings);
        let last = s.text.last().unwrap();
        assert!(
            last.starts_with("::error::merge member: feat/a joined the train with a finding"),
            "{last}"
        );
        assert!(
            last.contains("conformance: C169 renames a temporary file (log: /l/c.log)"),
            "{last}"
        );
        assert!(last.contains("git reset --hard beforesha"), "{last}");
    }

    /// Hiding the signal is not a pass: no answer, no row, a row that did not look, or a non-zero exit with no failed row.
    #[test]
    fn hiding_the_signal_is_not_a_pass() {
        let cases = [
            Err("cannot start".to_string()),
            Ok(GateRun {
                code: Some(0),
                text: String::new(),
                wire: None,
            }),
            run(Some(0), json!([])),
            run(Some(0), json!([{"id": "conformance", "verdict": "not measured", "reason": "env"}])),
            run(Some(0), json!([{"id": "conformance", "verdict": "accepted"}])),
            run(Some(3), json!([{"id": "conformance", "verdict": "passed"}])),
        ];
        for c in cases {
            let s = interpret(c, "feat/a", "h", "b");
            assert_eq!(s.exit, Exit::NotMeasured, "{:?}", s.text);
            assert!(s.text.last().unwrap().contains("NOT MEASURED"), "{:?}", s.text);
        }
    }
}
