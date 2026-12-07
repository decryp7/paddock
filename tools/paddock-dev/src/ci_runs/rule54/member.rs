//! Rule 54 for a member branch (user decision 281, 2026-12-06). The paddock-proc start-time fix was pulled from trains az and ba: both times
//! it broke the release gate of an inactive app (Pitwall run 9765, Pitcrew run 9811) that its own trial never ran. A branch whose plan
//! reaches an app with a release workflow through a shared crate, or that changes what an inactive app builds, now runs
//! `./dev ci rule54` for the apps it reaches BEFORE it can join a train; `./dev merge check --gates` and `merge sync-member` refuse it
//! until a green or accepted record exists for its head.
//!
//! The reach is the planner's (`dev plan origin/main <head>`: the `crates` flag and the `apps` it names), never a list of crate names;
//! an app is required when the plan says shared crates changed, or when it is inactive (`docs/ci-active-apps.toml`: no job of its
//! own runs it, so only its release gate sees it). The record is the one `ci rule54` writes ([`super::record`]), keyed by the head sha. A
//! head whose only differences from a recorded commit are merges of main (or of the train it joins) counts, the rule the trials use:
//! the walk follows the first-parent line and stops at the first commit that is not such a merge.

use super::record::{self, Rule54State};
use super::{Target, reached_apps, release_workflows};
use crate::git::Git;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// How many first-parent commits the walk looks at: a member is a few commits plus its merges of main, and the walk ends at the first
/// commit that is not a merge of main.
const MAX_WALK: usize = 400;

/// What rule 54 says about a member's head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemberState {
    /// The plan reaches no app that needs it: nothing is asked.
    NotApplicable,
    /// A green or accepted record exists for the head or for a commit it differs from only by merges of main (its sha).
    Held {
        /// The commit the record is keyed by.
        record: String,
        /// The apps the plan required.
        required: BTreeSet<String>,
    },
    /// The plan requires these apps and no record exists for the head.
    Missing(BTreeSet<String>),
    /// A record has a red app (names).
    Red(Vec<String>),
    /// Nothing is held: an unfinished or partial record, or the plan or the walk could not be read (why).
    NotHeld(String),
}

/// The apps rule 54 asks of a branch: the plan's reach (`apps`, or every release app when it runs everything) that have a release
/// workflow, and are inactive or reached because the plan says shared crates changed.
pub fn required_apps(plan: &Value, release: &BTreeMap<String, Target>, active: &BTreeSet<String>) -> BTreeSet<String> {
    let shared = plan["crates"] == Value::Bool(true) || plan["all"] == Value::Bool(true);
    reached_apps(plan, release)
        .into_iter()
        .filter(|a| release.contains_key(a) && (shared || !active.contains(a)))
        .collect()
}

/// The head and the commits it differs from only by merges of `bases`, newest first: the walk down the first-parent line from `head`,
/// continuing past a commit while it is a merge whose second parent is already in one of `bases`. The last one is the member's own
/// tip, the commit the plan is read at.
pub fn chain(git: &Git, head: &str, bases: &[String]) -> Result<Vec<String>, String> {
    let log = git
        .text(&["rev-list", "--first-parent", "--parents", &format!("--max-count={MAX_WALK}"), head])
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for line in log.lines() {
        let ids: Vec<&str> = line.split_whitespace().collect();
        let Some(commit) = ids.first() else { continue };
        out.push((*commit).to_string());
        let [_, _, second, ..] = ids.as_slice() else { break };
        let mut merged = false;
        for b in bases {
            if git.is_ancestor(second, b)? {
                merged = true;
                break;
            }
        }
        if !merged {
            break;
        }
    }
    if out.is_empty() {
        return Err(format!("git lists no commit for {head}"));
    }
    Ok(out)
}

/// The state from the records of the repository's state folder, over a `chain` and the apps `required`.
pub fn state_with(state: &Path, chain: &[String], required: &BTreeSet<String>) -> MemberState {
    if required.is_empty() {
        return MemberState::NotApplicable;
    }
    let mut held_back: Option<String> = None;
    for sha in chain {
        if !record::path(state, sha).is_file() {
            continue;
        }
        match record::read(state, sha, required) {
            Rule54State::Green => {
                return MemberState::Held {
                    record: sha.clone(),
                    required: required.clone(),
                };
            }
            Rule54State::Failed(apps) => return MemberState::Red(apps),
            Rule54State::NotHeld(why) => held_back = held_back.or(Some(why)),
            Rule54State::NotApplicable => {}
        }
    }
    match held_back {
        Some(why) => MemberState::NotHeld(why),
        None => MemberState::Missing(required.clone()),
    }
}

/// The commit the member's own change is planned from: the most advanced merge base of its own tip with the `bases` (`origin/main`, and the
/// train it joins). A member built on a train, or that merged one, shares the train's commits; planning from `origin/main` would count every
/// train member's reach as the member's own (decision 296: a tools-only member built on train bb was refused as reaching every app). The merge
/// base with the train is a descendant of the one with main, so the train's commits drop out and the member's own remain.
pub fn plan_base(git: &Git, own_tip: &str, bases: &[String]) -> Result<String, String> {
    let mut found: Vec<String> = Vec::new();
    for b in bases {
        // per-item: one merge-base per base ref (two at most: main and the train)
        if let Ok(mb) = git.text(&["merge-base", own_tip, b]) {
            let mb = mb.trim().to_string();
            if !mb.is_empty() && !found.contains(&mb) {
                found.push(mb);
            }
        }
    }
    for c in &found {
        let mut leads = true;
        for o in found.iter().filter(|o| *o != c) {
            if !git.is_ancestor(o, c)? {
                leads = false;
                break;
            }
        }
        if leads {
            return Ok(c.clone());
        }
    }
    found
        .into_iter()
        .next()
        .ok_or_else(|| format!("{own_tip} has no merge base with {}", bases.join(" or ")))
}

/// [`state_with`] for the checkout at `root`: the plan of `<plan base>..<own tip>` ([`plan_base`]) through the planner and the release workflows
/// and active apps of the checkout. `bases` are the refs whose merge into the head does not make it another head (`origin/main`, and the
/// train being joined).
pub fn member_state(root: &Path, head: &str, bases: &[String]) -> MemberState {
    let planner = |base: &str, tip: &str| crate::queue::real::run_planner(root, base, tip);
    member_state_with(root, head, bases, &planner)
}

/// [`member_state`] with the planner given (`plan(base, tip)`).
pub fn member_state_with(root: &Path, head: &str, bases: &[String], plan: &dyn Fn(&str, &str) -> Result<Value, String>) -> MemberState {
    let git = Git::new(root);
    let chain = match chain(&git, head, bases) {
        Ok(c) => c,
        Err(e) => return MemberState::NotHeld(format!("rule 54: the member's history could not be read ({e})")),
    };
    let release = match release_workflows(root) {
        Ok(r) => r,
        Err(e) => return MemberState::NotHeld(format!("rule 54: the release workflows could not be read ({e})")),
    };
    let active = match crate::active_apps::ActiveApps::load(root) {
        Ok(a) => a.active,
        Err(e) => return MemberState::NotHeld(format!("rule 54: {e}")),
    };
    match required_for(&git, &chain, bases, &release, &active, plan) {
        Ok(required) => state_with(&crate::git::state_dir(root), &chain, &required),
        Err(e) => MemberState::NotHeld(format!("rule 54: {e}")),
    }
}

/// The apps rule 54 asks of the member whose first-parent `chain` ends at its own tip: the plan of `<plan base>..<own tip>`
/// ([`plan_base`]) over `release` and `active` ([`required_apps`]).
pub fn required_for(
    git: &Git,
    chain: &[String],
    bases: &[String],
    release: &BTreeMap<String, Target>,
    active: &BTreeSet<String>,
    plan: &dyn Fn(&str, &str) -> Result<Value, String>,
) -> Result<BTreeSet<String>, String> {
    let own_tip = chain.last().ok_or("the member's history is empty")?;
    let base = plan_base(git, own_tip, bases).map_err(|e| format!("the member's fork point could not be found ({e})"))?;
    let plan = plan(&base, own_tip).map_err(|e| format!("the planner could not say what the member reaches ({e})"))?;
    Ok(required_apps(&plan, release, active))
}

/// The command to run for a member branch, the one the refusal names.
pub fn command_for(branch: &str, apps: &BTreeSet<String>) -> String {
    let _ = apps;
    format!("./dev ci rule54 --member {branch} --max 3h")
}
