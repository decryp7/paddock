//! Rule 54 for a member, read by `./dev merge check --gates` and started by `./dev merge sync-member` (user decision 281, 2026-12-06,
//! revised by decision 306, 2026-12-07): a member whose plan reaches an app with a release workflow through a shared crate, or through an
//! inactive app's build inputs, runs ONE `ci.yml` trial with those apps switched on (so their app legs run on every OS), and is refused
//! unless that trial is green for its head ([`crate::ci_runs::rule54::member`]). `sync-member` dispatches it
//! (`ci dispatch ci.yml --trial ... --activate <apps>`); this file reads it through the one trial reader (`ci trial-verdict --needs-apps`),
//! so a plain trial of the same head, which never ran the apps, does not count. The refusal names the exact command to run.
//! `--no-rule54 "<reason>"` skips the check and logs the reason, like `--no-trial`.
//!
//! The full installer run of `ci rule54` stays once per train; it is no longer asked of a member.

use super::generator_step::Step;
use super::member_trial::{self, Reader};
use crate::ci_runs::rule54::member::{MemberState, required_at};
use crate::merge_check::gates::GateRun;
use paddock_cli::Exit;
use serde_json::json;
use std::collections::BTreeSet;
use std::path::Path;

/// What the member's rule 54 state is read through: the real reader, or a test's answer.
pub trait Look {
    /// The apps rule 54 asks of the member at `head`, with `bases` the refs whose merges do not make it another head.
    fn required(&self, root: &Path, head: &str, bases: &[String]) -> Result<BTreeSet<String>, String>;
    /// The state of `head`, whose trial is the ref `synced` (`None`: no source names it).
    fn state(&self, root: &Path, head: &str, synced: Option<&str>, bases: &[String]) -> MemberState;
}

/// The real reader: the planner, git and the trial reader.
pub struct Real;

/// The variable of the tests' stand-in, like `PADDOCK_MERGE_CHECK_TRIAL`.
pub const STAND_IN: &str = "PADDOCK_MERGE_CHECK_RULE54";

/// The tests' stand-in ([`STAND_IN`]): `not-applicable`, `green`, `missing:a,b` or `red:a,b` answers without the planner and the trial.
/// Anything else is not held, never a pass.
fn stand_in(word: &str) -> MemberState {
    let apps = |s: &str| s.split(',').filter(|a| !a.is_empty()).map(str::to_string).collect::<Vec<_>>();
    match word.split_once(':') {
        None if word == "not-applicable" => MemberState::NotApplicable,
        None if word == "green" => MemberState::Held {
            run: None,
            required: Default::default(),
        },
        Some(("missing", list)) => MemberState::Missing(apps(list).into_iter().collect()),
        Some(("red", list)) => MemberState::Red(apps(list)),
        _ => MemberState::NotHeld(format!(
            "the stand-in {word:?} is not one of not-applicable, green, missing:<apps>, red:<apps>"
        )),
    }
}

/// The stand-in's answer, only when `under_test`: a person's shell that carries the variable must never turn the check into a pass
/// (user decision 305). Set, it always warns, whether it is used or ignored.
fn stand_in_answer(word: Option<String>, under_test: bool, warn: &mut dyn FnMut(String)) -> Option<MemberState> {
    let word = word?;
    if under_test {
        warn(format!(
            "::warning::merge check: the rule 54 check is a test stand-in ({STAND_IN}={word:?}): no trial was read"
        ));
        Some(stand_in(&word))
    } else {
        warn(format!(
            "::warning::merge check: {STAND_IN} is set but this is not a test run: it is ignored and the real trial is read"
        ));
        None
    }
}

/// [`stand_in_answer`] for this process: the variable, the test-run marker ([`crate::ci_server::under_test`]) and standard error.
fn process_stand_in() -> Option<MemberState> {
    let env = |k: &str| std::env::var(k).ok();
    stand_in_answer(env(STAND_IN), crate::ci_server::under_test(&env), &mut |w| eprintln!("{w}"))
}

/// The state a trial reader's answer means for a member that required `required` (pure: the reader's answer is the input).
pub fn state_from_trial(answer: Result<GateRun, String>, required: &BTreeSet<String>) -> MemberState {
    let run = match answer {
        Err(why) => return MemberState::NotHeld(format!("the trial could not be read ({why})")),
        Ok(r) => r,
    };
    let Some(state) = run.wire.as_ref().and_then(|w| w["state"].as_str()) else {
        return MemberState::NotHeld("`ci trial-verdict` printed no state (an exit code alone proves nothing)".into());
    };
    let id = run.wire.as_ref().and_then(|w| w["run"].as_u64());
    match (state, run.code) {
        ("green", Some(0)) => MemberState::Held {
            run: id,
            required: required.clone(),
        },
        ("red", Some(5)) => MemberState::Red(required.iter().cloned().collect()),
        ("running", Some(6)) => MemberState::NotHeld(format!(
            "the trial{} is still running",
            id.map_or(String::new(), |r| format!(" (run {r})"))
        )),
        ("no-run", Some(6)) => MemberState::Missing(required.clone()),
        ("not-measured", Some(6)) => MemberState::NotHeld(format!("the trial was not measured: {}", run.text.trim())),
        (other, code) => MemberState::NotHeld(format!(
            "the trial's state ({other:?}) and its exit code ({code:?}) disagree or are unknown"
        )),
    }
}

impl Look for Real {
    fn required(&self, root: &Path, head: &str, bases: &[String]) -> Result<BTreeSet<String>, String> {
        match process_stand_in() {
            Some(MemberState::Missing(apps)) => Ok(apps),
            Some(MemberState::Red(apps)) => Ok(apps.into_iter().collect()),
            Some(_) => Ok(BTreeSet::new()),
            None => required_at(root, head, bases),
        }
    }

    fn state(&self, root: &Path, head: &str, synced: Option<&str>, bases: &[String]) -> MemberState {
        if let Some(s) = process_stand_in() {
            return s;
        }
        let required = match required_at(root, head, bases) {
            Ok(r) => r,
            Err(e) => return MemberState::NotHeld(format!("rule 54: {e}")),
        };
        if required.is_empty() {
            return MemberState::NotApplicable;
        }
        let Some(synced) = synced else {
            return MemberState::NotHeld("no sync ref names the member's trial, so it cannot be read".into());
        };
        // Only apps with legs in ci.yml can be asked of the trial (Debrief's CI is debrief.yml).
        let needs: Vec<String> = match crate::ci_runs::rule54::member::ci_leg_apps(root, head, &required) {
            Ok(n) => n.into_iter().collect(),
            Err(e) => return MemberState::NotHeld(format!("rule 54: {e}")),
        };
        state_from_trial(member_trial::Real.read(root, synced, head, &needs), &required)
    }
}

/// The line printed when `--no-rule54` skips the read.
pub fn skipped(reason: &str) -> Step {
    Step {
        text: vec![format!(
            "::warning::merge check: the member's rule 54 trial NOT read (--no-rule54: {reason})"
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

/// The step `sync-member` prints about the trial it dispatches (user decision 306): which apps it carries.
pub fn dispatched_with(apps: &BTreeSet<String>) -> Step {
    if apps.is_empty() {
        return Step {
            text: vec![
                "member rule 54: the member reaches no release app through a shared crate or an inactive app: its trial needs none switched on"
                    .into(),
            ],
            data: json!({"outcome": "not applicable"}),
            exit: Exit::Ok,
        };
    }
    let list = apps.iter().cloned().collect::<Vec<_>>().join(", ");
    Step {
        text: vec![format!(
            "member rule 54: the trial runs with {list} switched on (decision 306); `./dev merge check --gates` reads it and refuses a member whose trial is not green with them on"
        )],
        data: json!({"outcome": "trial with apps on", "apps": apps}),
        exit: Exit::Ok,
    }
}

/// The step for `branch` at `head` (`bases`: `origin/main`, and the train when one is joined), whose trial is the ref `synced`.
/// `no_rule54` is the logged override.
pub fn step(
    root: &Path,
    branch: &str,
    head: &str,
    synced: Option<&str>,
    bases: &[String],
    no_rule54: Option<&str>,
    look: &dyn Look,
) -> Step {
    if let Some(reason) = no_rule54 {
        return skipped(reason.trim());
    }
    let short = head.get(..9).unwrap_or(head);
    match look.state(root, head, synced, bases) {
        MemberState::NotApplicable => Step {
            text: vec![format!(
                "member rule 54: {branch} reaches no release app through a shared crate or an inactive app: nothing to run"
            )],
            data: json!({"outcome": "not applicable"}),
            exit: Exit::Ok,
        },
        MemberState::Held { run, required } => Step {
            text: vec![format!(
                "member rule 54: {branch} ({short}) has a green trial{} with {} switched on",
                run.map_or(String::new(), |r| format!(" (run {r})")),
                required.iter().cloned().collect::<Vec<_>>().join(", ")
            )],
            data: json!({"outcome": "held", "run": run, "required": required}),
            exit: Exit::Ok,
        },
        MemberState::Missing(apps) => Step {
            text: vec![format!(
                "::error::merge check: {branch} ({short}) reaches {} through a shared crate or an inactive app's build inputs and has no trial with them switched on (decision 306). Next step: after merging the train into the member, run `./dev merge sync-member <train>` (it dispatches that one trial with them on), wait for it, then run this again; `--no-rule54 \"<reason>\"` is the logged escape.",
                apps.iter().cloned().collect::<Vec<_>>().join(", ")
            )],
            data: json!({"outcome": "missing", "apps": apps}),
            exit: Exit::Findings,
        },
        MemberState::Red(apps) => Step {
            text: vec![format!(
                "::error::merge check: the trial of {branch} ({short}) with {} switched on is red. Next step: fix on the member, then `./dev merge sync-member <train>` again; `--no-rule54 \"<reason>\"` is the logged escape.",
                apps.join(", ")
            )],
            data: json!({"outcome": "red", "apps": apps}),
            exit: Exit::Findings,
        },
        MemberState::NotHeld(why) => Step {
            text: vec![format!(
                "::warning::merge check: the rule 54 trial of {branch} ({short}) is NOT HELD: {why}. Next step: wait for the trial (`./dev wait --ci-run <id> --max <duration>`) or run `./dev merge sync-member <train>`; a member whose rule 54 was not read is not a member that passed."
            )],
            data: json!({"outcome": "not held", "why": why}),
            exit: Exit::NotMeasured,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn answer(state: &str, code: i32, run: u64) -> Result<GateRun, String> {
        Ok(GateRun {
            code: Some(code),
            text: format!("trial: {state}"),
            wire: Some(json!({"ok": true, "state": state, "run": run})),
        })
    }

    fn need(apps: &[&str]) -> BTreeSet<String> {
        apps.iter().map(|a| a.to_string()).collect()
    }

    /// Review P2: the stand-in answers only under a test run, and says so when it does and when it does not.
    #[test]
    fn the_stand_in_counts_only_under_a_test_run_and_always_warns() {
        let mut warned = Vec::new();
        let got = stand_in_answer(Some("green".into()), true, &mut |w| warned.push(w));
        assert!(matches!(got, Some(MemberState::Held { .. })), "{got:?}");
        assert!(
            warned.len() == 1 && warned[0].starts_with("::warning::") && warned[0].contains("test stand-in"),
            "{warned:?}"
        );
        // Positive control: the same variable in a person's shell (no test-run marker) is ignored, never a pass, and says so.
        let mut warned = Vec::new();
        assert_eq!(stand_in_answer(Some("green".into()), false, &mut |w| warned.push(w)), None);
        assert!(
            warned.len() == 1 && warned[0].contains("not a test run") && warned[0].contains("ignored"),
            "{warned:?}"
        );
        // Not set: nothing to say.
        let mut warned = Vec::new();
        assert_eq!(stand_in_answer(None, true, &mut |w| warned.push(w)), None);
        assert!(warned.is_empty());
    }

    /// Decision 306: the member's state is its trial's, read for the apps it required.
    #[test]
    fn the_trial_readers_answer_is_the_members_state() {
        let req = need(&["pitwall"]);
        assert_eq!(
            state_from_trial(answer("green", 0, 77), &req),
            MemberState::Held {
                run: Some(77),
                required: req.clone()
            }
        );
        assert_eq!(
            state_from_trial(answer("red", 5, 77), &req),
            MemberState::Red(vec!["pitwall".into()])
        );
        assert_eq!(state_from_trial(answer("no-run", 6, 0), &req), MemberState::Missing(req.clone()));
        for (state, code) in [("running", 6), ("not-measured", 6)] {
            assert!(
                matches!(state_from_trial(answer(state, code, 5), &req), MemberState::NotHeld(_)),
                "{state}"
            );
        }
        // Never a pass (ER-33): a state that disagrees with its exit code, no state at all, a reader that did not run.
        for bad in [
            answer("green", 6, 5),
            Ok(GateRun {
                code: Some(0),
                text: String::new(),
                wire: Some(Value::Null),
            }),
            Err("no tool".to_string()),
        ] {
            assert!(matches!(state_from_trial(bad, &req), MemberState::NotHeld(_)));
        }
    }

    #[test]
    fn sync_member_names_the_apps_its_trial_carries() {
        let s = dispatched_with(&need(&["pitcrew", "pitwall"]));
        assert_eq!(s.exit, Exit::Ok);
        assert!(s.text.join("\n").contains("pitcrew, pitwall switched on"), "{:?}", s.text);
        assert!(dispatched_with(&need(&[])).text.join("\n").contains("needs none switched on"));
    }
}
