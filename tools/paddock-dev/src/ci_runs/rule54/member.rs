//! Rule 54 for a member branch (user decision 281, 2026-12-06, revised by decision 306, 2026-12-07). The paddock-proc start-time fix was
//! pulled from trains az and ba: both times it broke the release gate of an inactive app (Pitwall run 9765, Pitcrew run 9811) that its own
//! trial never ran. A branch whose plan reaches an app with a release workflow through a shared crate, or that changes what an inactive
//! app builds, now runs ONE `ci.yml` trial with the reached apps switched on (`ci dispatch ci.yml --trial ... --activate <apps>`, made by
//! `./dev merge sync-member`), so their app legs run on every OS, BEFORE it can join a train; `./dev merge check --gates` refuses it
//! until that trial is green for its head. The full installer run of rule 54 (`./dev ci rule54`) stays once per train.
//!
//! The reach is the planner's (`dev plan <plan base> <own tip>`: the `crates` flag and the `apps` it names), never a list of crate names;
//! an app is required when the plan says shared crates changed, or when it is inactive (`docs/ci-active-apps.toml` at the member's head:
//! no job of its own runs it, so only a trial with it on sees it). The trial is read through the one trial reader
//! ([`crate::ci_runs::verdict::trial_needing`]), with the apps it must hold. The member's own tip is found by walking the first-parent
//! line past merges of main (or of the train it joins), the rule the trials use ([`chain`]), and the plan is read from the plan base
//! ([`plan_base`]).

use super::{AtRev, Target, active_apps, reached_apps, release_workflows_in_phase};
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
    /// The trial of the head, made with the required apps on, is green (its run, when the reader named one).
    Held {
        /// The trial run.
        run: Option<u64>,
        /// The apps the plan required.
        required: BTreeSet<String>,
    },
    /// The plan requires these apps and no trial of this head is listed.
    Missing(BTreeSet<String>),
    /// The trial is red (the required apps).
    Red(Vec<String>),
    /// The trial of the head is started and still running (its run, when the reader named one): not a pass, and no second one is started.
    Running(Option<u64>),
    /// Nothing is held: the trial was not measured, or the plan or the walk could not be read (why).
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
            if git.is_ancestor(second, b)?.known()? {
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
            if !git.is_ancestor(o, c)?.known()? {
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

/// The apps rule 54 asks of the member at `head`, read at its own tree: the plan of `<plan base>..<own tip>` through the planner and the
/// release workflows and active apps of `head` ([`required_for`]). `bases` are the refs whose merge into the head does not make it another
/// head (`origin/main`, and the train being joined).
pub fn required_at(root: &Path, head: &str, bases: &[String]) -> Result<BTreeSet<String>, String> {
    let planner = |base: &str, tip: &str| crate::queue::real::run_planner(root, base, tip);
    required_at_with(root, head, bases, &planner)
}

/// [`required_at`] with the planner given (`plan(base, tip)`).
pub fn required_at_with(
    root: &Path,
    head: &str,
    bases: &[String],
    plan: &dyn Fn(&str, &str) -> Result<Value, String>,
) -> Result<BTreeSet<String>, String> {
    let git = Git::new(root);
    let (full, release, active) = tree_facts(&git, head)?;
    let chain = chain(&git, &full, bases).map_err(|e| format!("the member's history could not be read ({e})"))?;
    required_for(&git, &chain, bases, &release, &active, plan)
}

/// The full sha of `head`, and the release workflows and active apps of its tree.
type TreeFacts = (String, BTreeMap<String, Target>, BTreeSet<String>);

fn tree_facts(git: &Git, head: &str) -> Result<TreeFacts, String> {
    let full = git
        .text(&["rev-parse", "--verify", &format!("{head}^{{commit}}")])
        .map(|t| t.trim().to_string())
        .map_err(|e| format!("the member's head could not be read ({e})"))?;
    let src = AtRev { git, rev: full.clone() };
    let release = release_workflows_in_phase(&src).map_err(|e| format!("the release workflows could not be read ({e})"))?;
    let active = active_apps(&src)?;
    Ok((full, release, active))
}

/// The apps rule 54 asks of the branch at `head` when the planner's answer `plan` for it is already in hand (the push gate plans its
/// own change once; `merge ready-check` and the member read call [`required_at`], which plans): [`required_apps`] over the release
/// workflows and active apps of `head`'s tree.
pub fn required_in_plan(root: &Path, head: &str, plan: &Value) -> Result<BTreeSet<String>, String> {
    let (_, release, active) = tree_facts(&Git::new(root), head)?;
    Ok(required_apps(plan, &release, &active))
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

/// The apps of `required` whose CI is no leg of `ci.yml`, by the workflow that carries their whole CI (Debrief's `debrief.yml`): a trial
/// of them is that workflow's, dispatched on the branch by `merge ready-check` (user decision 405).
pub fn own_workflow_apps(root: &Path, head: &str, required: &BTreeSet<String>) -> Result<BTreeMap<String, BTreeSet<String>>, String> {
    let release = release_at(root, head)?;
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (app, t) in release.iter().filter(|(a, t)| t.own_workflow && required.contains(*a)) {
        out.entry(t.workflow.clone()).or_default().insert(app.clone());
    }
    Ok(out)
}

/// The release workflows of `head`'s tree.
fn release_at(root: &Path, head: &str) -> Result<BTreeMap<String, Target>, String> {
    let git = Git::new(root);
    let full = git
        .text(&["rev-parse", "--verify", &format!("{head}^{{commit}}")])
        .map(|t| t.trim().to_string())
        .map_err(|e| format!("the member's head could not be read ({e})"))?;
    release_workflows_in_phase(&AtRev { git: &git, rev: full })
}
