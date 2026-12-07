//! Rule 54 for a member, read by `./dev merge check --gates` and `./dev merge sync-member` (user decision 281, 2026-12-06): a member whose
//! plan reaches an app with a release workflow through a shared crate, or through an inactive app's build inputs, is refused unless a
//! green or accepted `./dev ci rule54` record exists for its head ([`crate::ci_runs::rule54::member`]). The refusal names the exact
//! command to run. `--no-rule54 "<reason>"` skips the check and logs the reason, like `--no-trial`.
//!
//! A head whose only differences from a recorded commit are merges of main (or of the train it joins) counts, the same rule the trials
//! use; the walk and the plan are the one reader's, so this file only turns its answer into a step.

use super::generator_step::Step;
use crate::ci_runs::rule54::member::{MemberState, command_for, member_state};
use paddock_cli::Exit;
use serde_json::json;
use std::path::Path;

/// What the member's rule 54 state is read through: the real reader, or a test's answer.
pub trait Look {
    /// The state of `head`, with `bases` the refs whose merges do not make it another head.
    fn state(&self, root: &Path, head: &str, bases: &[String]) -> MemberState;
}

/// The real reader: the planner, the records of the state folder and git.
pub struct Real;

/// The tests' stand-in (`PADDOCK_MERGE_CHECK_RULE54`, like `PADDOCK_MERGE_CHECK_TRIAL`): `not-applicable`, `green`, `missing:a,b` or `red:a,b`
/// answers without the planner and the records. Anything else is not held, never a pass.
fn stand_in(word: &str, head: &str) -> MemberState {
    let apps = |s: &str| s.split(',').filter(|a| !a.is_empty()).map(str::to_string).collect::<Vec<_>>();
    match word.split_once(':') {
        None if word == "not-applicable" => MemberState::NotApplicable,
        None if word == "green" => MemberState::Held {
            record: head.to_string(),
            required: Default::default(),
        },
        Some(("missing", list)) => MemberState::Missing(apps(list).into_iter().collect()),
        Some(("red", list)) => MemberState::Red(apps(list)),
        _ => MemberState::NotHeld(format!(
            "the stand-in {word:?} is not one of not-applicable, green, missing:<apps>, red:<apps>"
        )),
    }
}

impl Look for Real {
    fn state(&self, root: &Path, head: &str, bases: &[String]) -> MemberState {
        match std::env::var("PADDOCK_MERGE_CHECK_RULE54") {
            Ok(word) => stand_in(&word, head),
            Err(_) => member_state(root, head, bases),
        }
    }
}

/// The line printed when `--no-rule54` skips the read.
pub fn skipped(reason: &str) -> Step {
    Step {
        text: vec![format!(
            "::warning::merge check: the member's rule 54 record NOT read (--no-rule54: {reason})"
        )],
        data: json!({"outcome": "skipped", "reason": reason}),
        exit: Exit::Ok,
    }
}

/// Said out loud when there is no member head to ask about.
pub fn not_run(why: &str) -> Step {
    Step {
        text: vec![format!("member rule 54 not read ({why})")],
        data: json!({"outcome": "not run", "why": why}),
        exit: Exit::Ok,
    }
}

/// The step for `branch` at `head` (`bases`: `origin/main`, and the train when one is joined). `no_rule54` is the logged override.
pub fn step(root: &Path, branch: &str, head: &str, bases: &[String], no_rule54: Option<&str>, look: &dyn Look) -> Step {
    if let Some(reason) = no_rule54 {
        return skipped(reason.trim());
    }
    let short = head.get(..9).unwrap_or(head);
    match look.state(root, head, bases) {
        MemberState::NotApplicable => Step {
            text: vec![format!(
                "member rule 54: {branch} reaches no release app through a shared crate or an inactive app: nothing to run"
            )],
            data: json!({"outcome": "not applicable"}),
            exit: Exit::Ok,
        },
        MemberState::Held { record, required } => Step {
            text: vec![format!(
                "member rule 54: {branch} ({short}) is held by the record of {} for {}",
                record.get(..9).unwrap_or(&record),
                required.iter().cloned().collect::<Vec<_>>().join(", ")
            )],
            data: json!({"outcome": "held", "record": record, "required": required}),
            exit: Exit::Ok,
        },
        MemberState::Missing(apps) => Step {
            text: vec![format!(
                "::error::merge check: {branch} ({short}) reaches {} through a shared crate or an inactive app's build inputs and has no green or accepted rule 54 record (decision 281). Next step: on the member, run `{}` (inside its worktree, after pushing it), then run this again; `--no-rule54 \"<reason>\"` is the logged escape.",
                apps.iter().cloned().collect::<Vec<_>>().join(", "),
                command_for(branch, &apps)
            )],
            data: json!({"outcome": "missing", "apps": apps}),
            exit: Exit::Findings,
        },
        MemberState::Red(apps) => Step {
            text: vec![format!(
                "::error::merge check: the rule 54 record of {branch} ({short}) is red for {}. Next step: fix on the member, push it and run `./dev ci rule54 --member {branch} --max 3h` again; `--no-rule54 \"<reason>\"` is the logged escape.",
                apps.join(", ")
            )],
            data: json!({"outcome": "red", "apps": apps}),
            exit: Exit::Findings,
        },
        MemberState::NotHeld(why) => Step {
            text: vec![format!(
                "::warning::merge check: the rule 54 record of {branch} ({short}) is NOT HELD: {why}. Next step: run `./dev ci rule54 --member {branch} --max 3h` and wait for it to finish; a member whose rule 54 was not read is not a member that passed."
            )],
            data: json!({"outcome": "not held", "why": why}),
            exit: Exit::NotMeasured,
        },
    }
}
