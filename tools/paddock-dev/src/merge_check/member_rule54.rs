//! Rule 54 for a member, read by `./dev merge check --gates` and started by `./dev merge sync-member` (user decision 281, 2026-12-06,
//! revised by decision 306, 2026-12-07): a member whose plan reaches an app with a release workflow through a shared crate, or through an
//! inactive app's build inputs, runs ONE `ci.yml` trial with those apps switched on (so their app legs run on every OS), and is refused
//! unless that trial is green for its head ([`crate::ci_runs::rule54::member`]). `sync-member` dispatches it
//! (`ci dispatch ci.yml --trial ... --activate <apps>`); this file reads it through the one trial reader (`ci trial-verdict --needs-apps`),
//! so a plain trial of the same head, which never ran the apps, does not count. The refusal names the exact command to run.
//! `--no-rule54 "<reason>"` skips the check and logs the reason, like `--no-trial`.
//!
//! A green apps-on trial of the member's own branch counts for a sync commit that differs from that head only by merges of main (or of
//! the train): [`state_over_chain`], over the one walk `rule54::member::chain` that the plan and the slow rows use (train bi: `fix/lettre-advisories`,
//! trial 10062, needed `--no-trial` and `--no-rule54`). A sync commit with a change of its own needs its own trial.
//!
//! The full installer run of `ci rule54` stays once per train; it is no longer asked of a member.

use super::generator_step::Step;
use super::member_trial::{self, Reader};
use crate::ci_runs::rule54::member::{MemberState, required_at};
use crate::merge_check::gates::GateRun;
use paddock_ci_config::settings::PADDOCK_MERGE_CHECK_RULE54;
use paddock_cli::Exit;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// What the member's rule 54 state is read through: the real reader, or a test's answer.
pub trait Look {
    /// The apps rule 54 asks of the member at `head`, with `bases` the refs whose merges do not make it another head.
    fn required(&self, root: &Path, head: &str, bases: &[String]) -> Result<BTreeSet<String>, String>;
    /// The state of `head`, whose trial is the ref `synced` (`None`: no source names it).
    fn state(&self, root: &Path, head: &str, synced: Option<&str>, bases: &[String]) -> MemberState;

    /// [`Look::state`] for a branch that must run `required` only (a part of what it reaches): the reader answers for those apps. A
    /// reader that cannot tell them apart answers for the whole of the head.
    fn state_for(&self, root: &Path, head: &str, synced: Option<&str>, required: &BTreeSet<String>, bases: &[String]) -> MemberState {
        let _ = required;
        self.state(root, head, synced, bases)
    }

    /// The apps of `required` whose whole CI is a workflow of their own, by that workflow (Debrief's `debrief.yml`, decision 405): no
    /// `ci.yml` trial has a leg of them. None by default.
    fn own_workflows(&self, root: &Path, head: &str, required: &BTreeSet<String>) -> Result<BTreeMap<String, BTreeSet<String>>, String> {
        let _ = (root, head, required);
        Ok(BTreeMap::new())
    }

    /// The state of `branch`'s trial of `head` for `apps`, which have no `ci.yml` leg: their own workflow's run on `trial/<branch>`
    /// (decision 405). A reader that cannot read one holds nothing.
    fn own_state(&self, root: &Path, branch: &str, head: &str, apps: &BTreeSet<String>, bases: &[String]) -> MemberState {
        let _ = (root, branch, head, apps, bases);
        MemberState::NotHeld("this reader cannot read the trial of an app's own workflow".into())
    }

    /// What `branch` at `head` owes rule 54, its own trial being `trial/<branch>` (user decision 340): `merge ready-check`'s read. The
    /// apps first (no trial is read for a branch that reaches none), then the trial of the head: one part for the apps with `ci.yml`
    /// legs (an apps-on `ci.yml` trial) and one for each workflow that carries an app's whole CI (decision 405: Debrief's `debrief.yml`
    /// run on the branch).
    fn reach(&self, root: &Path, branch: &str, head: &str, bases: &[String]) -> Result<Vec<Part>, String> {
        let required = self.required(root, head, bases)?;
        let own = if required.is_empty() {
            BTreeMap::new()
        } else {
            self.own_workflows(root, head, &required)?
        };
        let ci: BTreeSet<String> = required.iter().filter(|a| !own.values().any(|s| s.contains(*a))).cloned().collect();
        let mut parts = vec![Part {
            workflow: CI_WORKFLOW.to_string(),
            reach: reach_with(Ok(ci), Some(branch), &|b, req| self.state_for(root, head, Some(b), req, bases)),
        }];
        // per-item: one trial read per own workflow of the apps the branch reaches (Debrief's is the only one today)
        for (workflow, apps) in own {
            let state = self.own_state(root, branch, head, &apps, bases);
            parts.push(Part {
                reach: reach_in(&workflow, state, &apps, branch),
                workflow,
            });
        }
        Ok(parts)
    }
}

/// The workflow whose apps-on trial covers the apps that are legs of it.
pub const CI_WORKFLOW: &str = "ci.yml";

/// One part of what a branch owes rule 54: the workflow whose trial of the head covers the apps `reach` names (decision 405).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// `ci.yml`, or the app's own workflow (`debrief.yml`).
    pub workflow: String,
    /// What that workflow's trial says.
    pub reach: Reach,
}

/// The real reader: the planner, git and the trial reader.
pub struct Real;

/// The variable of the tests' stand-in, like `PADDOCK_MERGE_CHECK_TRIAL`.
pub const STAND_IN: &str = PADDOCK_MERGE_CHECK_RULE54.name;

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
        ("running", Some(6)) => MemberState::Running(id),
        ("no-run", Some(6)) => MemberState::Missing(required.clone()),
        ("not-measured", Some(6)) => MemberState::NotHeld(format!(
            "the trial was not measured: {}",
            run.wire
                .as_ref()
                .and_then(|w| w["why"].as_str())
                .map_or_else(|| run.text.trim().to_string(), str::to_string)
        )),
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
        state_of_required(root, head, synced, &required, bases)
    }

    fn state_for(&self, root: &Path, head: &str, synced: Option<&str>, required: &BTreeSet<String>, bases: &[String]) -> MemberState {
        if let Some(s) = process_stand_in() {
            return s;
        }
        state_of_required(root, head, synced, required, bases)
    }

    fn own_workflows(&self, root: &Path, head: &str, required: &BTreeSet<String>) -> Result<BTreeMap<String, BTreeSet<String>>, String> {
        if process_stand_in().is_some() {
            return Ok(BTreeMap::new());
        }
        crate::ci_runs::rule54::member::own_workflow_apps(root, head, required)
    }

    fn own_state(&self, root: &Path, branch: &str, head: &str, apps: &BTreeSet<String>, bases: &[String]) -> MemberState {
        if let Some(s) = process_stand_in() {
            return s;
        }
        // The trial reader answers for apps with no ci.yml leg from their own workflow's run alone (`ci trial-verdict --needs-apps`).
        let needs: Vec<String> = apps.iter().cloned().collect();
        let read = |b: &str, sha: &str| member_trial::Real.read(root, b, sha, &needs);
        let first = state_from_trial(read(branch, head), apps);
        if !matches!(first, MemberState::Missing(_)) {
            return first;
        }
        let git = crate::git::Git::new(root);
        match crate::ci_runs::rule54::member::chain(&git, head, bases) {
            Ok(chain) => state_over_chain(&read, branch, &chain, apps, first),
            Err(_) => first,
        }
    }
}

/// The state of `head`'s apps-on trial (the ref `synced`) for a member that must run `required`, read through the one trial reader. The
/// part of [`Real`]'s read that follows the plan, shared with the push gate (`check --pre-push`, which has the plan already) and
/// `merge ready-check` (user decision 340; ER-22). `bases` are the refs whose merges do not make the head another head
/// ([`state_over_chain`]).
pub fn state_of_required(root: &Path, head: &str, synced: Option<&str>, required: &BTreeSet<String>, bases: &[String]) -> MemberState {
    if required.is_empty() {
        return MemberState::NotApplicable;
    }
    let Some(synced) = synced else {
        return MemberState::NotHeld("no sync ref names the member's trial, so it cannot be read".into());
    };
    // Every required app is asked of the trial reader: the ones with a leg in ci.yml from its apps-on trial, an app whose CI is its own
    // workflow (Debrief's debrief.yml) from that workflow's trial of the same branch (decision 405; `ci trial-verdict --needs-apps`).
    let needs: Vec<String> = required.iter().cloned().collect();
    let read = |branch: &str, sha: &str| member_trial::Real.read(root, branch, sha, &needs);
    let first = state_from_trial(read(synced, head), required);
    if !matches!(first, MemberState::Missing(_)) {
        return first;
    }
    // No trial of the sync commit: the member's own trial of a head that the sync commit differs from only by merges of main counts.
    let git = crate::git::Git::new(root);
    match crate::ci_runs::rule54::member::chain(&git, head, bases) {
        Ok(chain) => state_over_chain(&read, synced, &chain, required, first),
        Err(_) => first,
    }
}

/// How many commits of the chain are asked for a trial of the member's own branch: a member is a few commits plus its merges of main
/// (`chain` ends at the first commit that is not one), so the cap is never reached by a real member; past it the answer stays `Missing`,
/// which asks for a new trial and is never a false pass.
const MAX_CHAIN_READS: usize = 8;

/// `first`, the answer for the sync ref's own trial (`Missing`: none was made), improved by the member's own trial: `chain` is the sync
/// commit and the commits it differs from only by merges of main, newest first ([`crate::ci_runs::rule54::member::chain`], the one walk
/// the slow rows and the plan also use). A green apps-on trial of `trial/<member branch>` for one of them counts, since the sync commit
/// is that commit plus merges of main; a sync commit with a change of its own has a chain of one and so still needs its own trial.
/// `read(branch, sha)` is the trial reader.
pub fn state_over_chain(
    read: &dyn Fn(&str, &str) -> Result<GateRun, String>,
    synced: &str,
    chain: &[String],
    required: &BTreeSet<String>,
    first: MemberState,
) -> MemberState {
    let own = crate::trailers::split_sync_ref(synced).map_or(synced, |(member, _)| member);
    let mut best = first;
    // per-item: one trial lookup per commit of the chain (the reader matches a trial by its member commit); at most MAX_CHAIN_READS
    for sha in chain.iter().take(MAX_CHAIN_READS) {
        match state_from_trial(read(own, sha), required) {
            held @ MemberState::Held { .. } => return held,
            // A trial of that commit that is still running or unreadable is said, rather than "no trial".
            hold @ (MemberState::NotHeld(_) | MemberState::Running(_)) if matches!(best, MemberState::Missing(_)) => best = hold,
            // A red or missing trial of an older commit says nothing about the sync commit.
            _ => {}
        }
    }
    best
}

/// What a developer's push or `merge ready-check` says about rule 54 for a branch (user decision 340, 2026-12-09; ER-21, third instance:
/// the paddock-proc fix, `fix/ci-nextest-not-measured` and `feat/setup-tests-seam-accounts` reached the train with no apps-on trial).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach {
    /// The branch reaches no release app through a shared crate or an inactive app.
    NotApplicable,
    /// A green apps-on trial of the head is held (its run, when the reader named one).
    Held(Option<u64>),
    /// The branch reaches these apps and no trial of its head ran with them on: the one case in which `merge ready-check` starts it
    /// (decision 387: one dispatch per head; a red, running or unreadable trial never starts a second). NOT MEASURED until it is green.
    Unstarted {
        /// The apps the branch reaches (what `--activate` must name).
        apps: Vec<String>,
        /// Why it is needed.
        why: String,
        /// The command that makes the trial.
        next: String,
    },
    /// The apps-on trial of the head is started and still running (its run, when named): waiting, never a pass, nothing is started.
    Running {
        /// The trial run.
        run: Option<u64>,
        /// The apps the branch reaches.
        apps: Vec<String>,
    },
    /// The branch reaches these apps and no green apps-on trial of its head is held (it is red, or could not be read): NOT MEASURED,
    /// never a pass (ER-33).
    Needed {
        /// The apps the branch reaches (what `--activate` must name).
        apps: Vec<String>,
        /// What the trial reader said, or why it could not be read.
        why: String,
        /// The next step: the command that makes the trial.
        next: String,
    },
}

/// The command that makes the apps-on trial of a pushed branch (the one `sync-member` dispatches for a member, on the branch itself).
pub fn trial_command(branch: &str, apps: &[String]) -> String {
    trial_command_in(CI_WORKFLOW, branch, apps)
}

/// [`trial_command`] in `workflow`: an app whose whole CI is its own workflow has its trial there (decision 405).
pub fn trial_command_in(workflow: &str, branch: &str, apps: &[String]) -> String {
    format!(
        "./dev ci dispatch {workflow} --trial {branch} --onto origin/main --activate {} --max 2h",
        apps.join(",")
    )
}

/// [`Reach`] from the state of `head`'s trial for a branch that must run `required`.
pub fn reach_of(state: MemberState, required: &BTreeSet<String>, branch: &str) -> Reach {
    reach_in(CI_WORKFLOW, state, required, branch)
}

/// [`reach_of`] for the trial in `workflow`.
pub fn reach_in(workflow: &str, state: MemberState, required: &BTreeSet<String>, branch: &str) -> Reach {
    let apps: Vec<String> = required.iter().cloned().collect();
    let needed = |why: String| Reach::Needed {
        next: format!(
            "push the branch, then run `{}` and wait for it (`./dev wait --ci-run <id> --max <duration>`); the member gate refuses the member without it (decision 306)",
            trial_command_in(workflow, branch, &apps)
        ),
        apps: apps.clone(),
        why,
    };
    match state {
        MemberState::NotApplicable => Reach::NotApplicable,
        MemberState::Held { run, .. } => Reach::Held(run),
        MemberState::Running(run) => Reach::Running { run, apps },
        MemberState::Missing(_) => match needed("no trial of this head ran with them switched on".into()) {
            Reach::Needed { apps, why, next } => Reach::Unstarted { apps, why, next },
            other => other,
        },
        MemberState::Red(_) => needed("the trial of this head with them switched on is red".into()),
        MemberState::NotHeld(why) => needed(why),
    }
}

/// [`Reach`] for a branch whose required apps are `required`: nothing is read for none, a branch with no name (a detached HEAD) cannot
/// name its trial, and otherwise `read(branch, required)` says what the trial of its head is (the part that talks to the server, so a
/// test gives its own).
pub fn reach_with(
    required: Result<BTreeSet<String>, String>,
    branch: Option<&str>,
    read: &dyn Fn(&str, &BTreeSet<String>) -> MemberState,
) -> Reach {
    let required = match required {
        Ok(r) => r,
        Err(why) => {
            return Reach::Needed {
                apps: Vec::new(),
                next: "run `./dev plan origin/main --explain` to see why the planner failed, then this again".into(),
                why: format!("the apps the branch reaches could not be told ({why})"),
            };
        }
    };
    if required.is_empty() {
        return Reach::NotApplicable;
    }
    let Some(branch) = branch else {
        return Reach::Needed {
            apps: required.iter().cloned().collect(),
            why: "the branch has no name (a detached HEAD), so its trial cannot be named".into(),
            next: "check out the branch, then run this again".into(),
        };
    };
    reach_of(read(branch, &required), &required, branch)
}

/// [`reach_with`] for the push gate: the planner's answer for the push (`plan`) is in hand, so the apps come from it
/// ([`crate::ci_runs::rule54::member::required_in_plan`]) and the trial of `head` is read through the one trial reader.
pub fn reach_in_plan(root: &Path, head: &str, branch: Option<&str>, plan: &serde_json::Value) -> Reach {
    let required = crate::ci_runs::rule54::member::required_in_plan(root, head, plan);
    let bases = ["origin/main".to_string()];
    reach_with(required, branch, &|b, req| state_of_required(root, head, Some(b), req, &bases))
}

impl Reach {
    /// The row's text for [`Reach::Needed`]: `rule54: needed (<apps>)`, then why.
    pub fn needed_line(apps: &[String], why: &str) -> String {
        if apps.is_empty() {
            return format!("rule54: {why}");
        }
        format!("rule54: needed ({}): {why}", apps.join(", "))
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
        MemberState::Running(run) => Step {
            text: vec![format!(
                "::warning::merge check: the rule 54 trial of {branch} ({short}) is still running{}. Next step: wait for it (`./dev wait --ci-run <id> --max <duration>`), then run this again; a running trial is not a pass.",
                run.map_or(String::new(), |r| format!(" (run {r})"))
            )],
            data: json!({"outcome": "running", "run": run}),
            exit: Exit::NotMeasured,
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

/// A trial reader's answer for a test of another module (`ci_runs::rule54::tests` builds real histories and cannot name `GateRun`).
#[cfg(test)]
pub(crate) fn trial_answer_for_test(state: &str, code: i32, run: u64) -> Result<GateRun, String> {
    Ok(GateRun {
        code: Some(code),
        text: format!("trial: {state}"),
        wire: Some(json!({"ok": true, "state": state, "run": run})),
    })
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
        // A trial that is still running is its own state (decision 387: a later `merge ready-check` says `waiting: trial <id>` and starts
        // no second one); not measured stays NotHeld.
        assert_eq!(state_from_trial(answer("running", 6, 5), &req), MemberState::Running(Some(5)));
        assert!(matches!(
            state_from_trial(answer("not-measured", 6, 5), &req),
            MemberState::NotHeld(_)
        ));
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

    /// The trial reader's answer for one `(branch, sha)`: the green apps-on trial is of the member's own branch and one commit only.
    fn reader_with_own_trial<'a>(
        own_branch: &'a str,
        own_sha: &'a str,
        state: &'a str,
        code: i32,
    ) -> impl Fn(&str, &str) -> Result<GateRun, String> + 'a {
        move |branch, sha| {
            if branch == own_branch && sha == own_sha {
                answer(state, code, 10062)
            } else {
                answer("no-run", 6, 0)
            }
        }
    }

    /// The coordinator's ER-44 bug (train bi, `fix/lettre-advisories`, trial 10062): a member whose own head has a green apps-on trial and
    /// whose sync commit adds only a merge of main is held without an escape.
    #[test]
    fn a_green_apps_on_trial_of_the_members_head_holds_a_sync_commit_that_only_merged_main() {
        let req = need(&["pitwall"]);
        let synced = "sync/fix/lettre-advisories/bbbbbbbbb";
        // The chain is the sync commit, then the member's own head (a merge of main sits between).
        let chain = vec!["bbbb".to_string(), "aaaa".to_string()];
        let read = reader_with_own_trial("fix/lettre-advisories", "aaaa", "green", 0);
        let first = state_from_trial(answer("no-run", 6, 0), &req);
        assert_eq!(
            state_over_chain(&read, synced, &chain, &req, first),
            MemberState::Held {
                run: Some(10062),
                required: req.clone()
            }
        );
    }

    /// A sync commit with a change of its own has a chain of one (the walk stops at a commit that is not a merge of main), so the member's
    /// older trial does not count: it needs a new trial.
    #[test]
    fn a_sync_commit_with_its_own_change_still_needs_a_new_trial() {
        let req = need(&["pitwall"]);
        let synced = "sync/fix/lettre-advisories/bbbbbbbbb";
        let read = reader_with_own_trial("fix/lettre-advisories", "aaaa", "green", 0);
        let first = state_from_trial(answer("no-run", 6, 0), &req);
        assert_eq!(
            state_over_chain(&read, synced, &["bbbb".to_string()], &req, first),
            MemberState::Missing(req.clone())
        );
    }

    /// An own trial that is red, still running, or of a plain trial (no apps on: the reader says `not-measured`) never turns into a pass.
    #[test]
    fn an_own_trial_that_is_not_green_is_never_a_pass() {
        let req = need(&["pitwall"]);
        let synced = "sync/m/bbbbbbbbb";
        let chain = vec!["bbbb".to_string(), "aaaa".to_string()];
        let first = || state_from_trial(answer("no-run", 6, 0), &req);
        let red = reader_with_own_trial("m", "aaaa", "red", 5);
        assert_eq!(
            state_over_chain(&red, synced, &chain, &req, first()),
            MemberState::Missing(req.clone())
        );
        let running = reader_with_own_trial("m", "aaaa", "running", 6);
        assert_eq!(
            state_over_chain(&running, synced, &chain, &req, first()),
            MemberState::Running(Some(10062))
        );
        let plain = reader_with_own_trial("m", "aaaa", "not-measured", 6);
        assert!(matches!(
            state_over_chain(&plain, synced, &chain, &req, first()),
            MemberState::NotHeld(_)
        ));
    }

    #[test]
    fn sync_member_names_the_apps_its_trial_carries() {
        let s = dispatched_with(&need(&["pitcrew", "pitwall"]));
        assert_eq!(s.exit, Exit::Ok);
        assert!(s.text.join("\n").contains("pitcrew, pitwall switched on"), "{:?}", s.text);
        assert!(dispatched_with(&need(&[])).text.join("\n").contains("needs none switched on"));
    }

    /// User decision 340: what a branch owes rule 54 at a push and in `merge ready-check`, one reader for both.
    #[test]
    fn a_branch_that_reaches_no_app_reads_no_trial_and_one_that_does_is_needed_until_a_green_apps_on_trial_is_held() {
        let never = |_: &str, _: &BTreeSet<String>| -> MemberState { panic!("a branch that reaches no app reads no trial") };
        assert_eq!(reach_with(Ok(need(&[])), Some("b"), &never), Reach::NotApplicable);
        let req = need(&["pitwall", "dyno"]);
        let held = reach_with(Ok(req.clone()), Some("b"), &|_, r| MemberState::Held {
            run: Some(7),
            required: r.clone(),
        });
        assert_eq!(held, Reach::Held(Some(7)));
        for (state, why) in [
            (MemberState::Missing(req.clone()), "no trial of this head ran with them switched on"),
            (MemberState::Red(vec!["dyno".into()]), "is red"),
            (MemberState::NotHeld("the trial was not measured".into()), "not measured"),
        ] {
            match reach_with(Ok(req.clone()), Some("feat/x"), &|_, _| state.clone()) {
                Reach::Needed { apps, why: got, next } | Reach::Unstarted { apps, why: got, next } => {
                    assert_eq!(apps, ["dyno", "pitwall"]);
                    assert!(got.contains(why), "{got}");
                    // the next step is the apps-on trial of the branch itself, never a bare trial
                    assert!(
                        next.contains("./dev ci dispatch ci.yml --trial feat/x --onto origin/main --activate dyno,pitwall --max 2h"),
                        "{next}"
                    );
                }
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(
            Reach::needed_line(&["dyno".into(), "pitwall".into()], "x"),
            "rule54: needed (dyno, pitwall): x"
        );
    }

    /// Train bk: three branches read "the trial was not measured: {"state":"not-measured","run":null,...}" because the reader's `why` (the
    /// token was not set) was in its text and not in its JSON; the reason is now in the wire and is what the state says.
    #[test]
    fn a_trial_that_was_not_measured_says_why_from_the_wire() {
        let req = need(&["pitwall"]);
        let got = state_from_trial(
            Ok(GateRun {
                code: Some(6),
                text: r#"{"state":"not-measured","run":null}"#.into(),
                wire: Some(
                    serde_json::json!({"state": "not-measured", "run": null, "why": "GITEA_TOKEN is not set, so the runs cannot be read"}),
                ),
            }),
            &req,
        );
        match got {
            MemberState::NotHeld(why) => assert!(why.contains("GITEA_TOKEN is not set"), "{why}"),
            other => panic!("{other:?}"),
        }
    }

    /// Decision 387: only a head with no trial at all is `Unstarted` (the one case in which `merge ready-check` starts one); a running trial
    /// is `Running` (waiting, never a second dispatch); a red or unreadable one is `Needed` (a new trial of the same head is not the cure).
    #[test]
    fn only_a_head_with_no_trial_is_unstarted_and_a_running_trial_is_waiting() {
        let req = need(&["pitwall", "dyno"]);
        let reach = |state: MemberState| reach_with(Ok(req.clone()), Some("feat/x"), &|_, _| state.clone());
        match reach(MemberState::Missing(req.clone())) {
            Reach::Unstarted { apps, next, .. } => {
                assert_eq!(apps, ["dyno", "pitwall"]);
                assert!(next.contains("--trial feat/x --onto origin/main --activate dyno,pitwall"), "{next}");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            reach(MemberState::Running(Some(9))),
            Reach::Running {
                run: Some(9),
                apps: vec!["dyno".into(), "pitwall".into()]
            }
        );
        assert!(matches!(reach(MemberState::Red(vec!["dyno".into()])), Reach::Needed { .. }));
        assert!(matches!(reach(MemberState::NotHeld("x".into())), Reach::Needed { .. }));
    }

    #[test]
    fn a_branch_with_no_name_or_an_unreadable_plan_is_needed_never_not_applicable() {
        let req = need(&["dyno"]);
        let read = |_: &str, _: &BTreeSet<String>| MemberState::Missing(BTreeSet::new());
        assert!(matches!(reach_with(Ok(req), None, &read), Reach::Needed { why, .. } if why.contains("no name")));
        match reach_with(Err("planner down".into()), Some("b"), &read) {
            Reach::Needed { apps, why, .. } => {
                assert!(apps.is_empty() && why.contains("planner down"), "{why}");
                assert!(Reach::needed_line(&apps, &why).starts_with("rule54: the apps"), "{why}");
            }
            other => panic!("{other:?}"),
        }
    }
}
