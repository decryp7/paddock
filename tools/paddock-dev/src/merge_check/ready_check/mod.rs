//! `./dev merge ready-check <branch>... [--list <file>] [--base origin/main]`: finds queued train branches that went stale against
//! main, before a train tries to join them (user decision 259, 2026-12-04).
//!
//! The failure it prevents: on 2026-12-03 three ready branches broke at join time. Each was built on an older main and conflicted
//! with, or no longer compiled against, what landed meanwhile; the train found out in its member gate, with the train waiting.
//!
//! For each branch, in a lane of the base ([`scratch`]: a stable scratch worktree made through the worktree tool, held under one lock, reset
//! between branches and kept warm between runs):
//!
//! 1. `git merge --no-commit --no-ff <branch>`; a conflict is reported with its paths (`conflict: <paths>`);
//! 2. a merge that is clean is committed in the lane (so the rows measure a commit); the tree is made ready as `merge sync-member` makes
//!    its own (the eager prerequisites and what the generators the change makes due `need`, [`super::sync_member::prepare`], user decision
//!    341: a scratch tree with no `ui/dist` made two branches "not measured" in train bd); a tree that cannot be made ready is
//!    `not measured: <cause>` and its rows do not run (a row never prepares anything, ER-45); then the fast static rows `merge sync-member`
//!    runs run on it: the one row set and the one reader of their answer, [`super::static_rows`] (ER-22), in the normal lane of the queue so
//!    a train's steps go first; a failed row is `red: <row>: <first error>`; rows that could not look are `not measured: <why>` (ER-33).
//!
//! A branch that passes its rows is then asked rule 54 (user decision 340): reaching a release app through a shared crate or an inactive
//! app with no green apps-on trial of its head is `not measured: rule54: needed (<apps>)` and the command that makes the trial.
//!
//! It pushes nothing and writes no ref: the lane is a detached checkout, its merge commit is on no branch, and the base is read as
//! it is here (`git fetch origin` first for a current answer; a fetch would write remote-tracking refs, so this command never does).
//! One line per branch, in the order given (`--list` takes the first word of each line: `members.txt` of an integration folder works as it
//! is); `--json` (the tool's global flag) gives the same as one object. Exit 5 when a branch conflicts or is red, 6 when one could not be
//! measured, 130 when stopped by a signal; 0 only when every branch is `ok`.
//!
//! **Parallelism and cost (ER-20, ER-48).** Branches run in at most [`MAX_LANES`] lanes (threads); a lane is one stable checkout and one
//! `check --pre-push`, which runs one heavy row at a time (`PADDOCK_HEAVY_AT_ONCE=1`, [`super::static_rows`]): steps do not queue
//! (user decision 584), so four lanes of several rows each would start them all at once. The lanes bound the checkouts and merges in
//! flight; the CPU is bounded by one row per lane, each at nice 10 with its fixed threads. The refs and the base are read once for all
//! branches ([`Spawns`]); each branch costs a fixed number of git starts of its own, plus the worktree tool's.

mod branch;
mod claim;
mod command;
mod report;
pub mod scratch;
#[cfg(test)]
mod tests;
mod trials;
use branch::{branch, not_measured};
use claim::claim_wait;
pub use command::{command, parse_list};
#[cfg(test)]
use command::{run, run_with};
use report::{report, verdict_of};
pub use trials::token_warning;
use trials::{heartbeat, start_trials};

use super::branches_open;
use super::member_rule54::{self, Look, Reach};
use super::short;
use super::static_rows::{self, StaticGates, Step};
use super::sync_member::{self, Readiness};
use crate::git::Git;
use crate::priority::Priority;
use crate::worktree::git::Repo;
use crate::worktree::ops;
use paddock_cli::{CliError, Exit, Report};
use scratch::Lane;
use serde_json::{Value, json};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The most branches checked at once. Each lane holds one scratch checkout and one running `check --pre-push` with one heavy row at a
/// time, so this bounds disk and merges and, with that row, the CPU (ER-48). A setting of the tool, not a measured limit.
pub const MAX_LANES: usize = 4;

/// What one branch came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Merges cleanly and the static rows pass; `already_in_base` when the branch adds nothing to the base.
    Ok {
        /// The branch's tip is already in the base.
        already_in_base: bool,
    },
    /// The merge conflicts in these paths.
    Conflict {
        /// The conflicted paths, in git's order.
        paths: Vec<String>,
    },
    /// The merged tree fails a static row.
    Red {
        /// The row.
        row: String,
        /// The first line of its cause.
        cause: String,
        /// The log of its step, when the row's answer names one.
        log: Option<String>,
    },
    /// It could not be measured (an unknown branch, a lane that could not be made or taken, rows that could not look): never a pass.
    NotMeasured {
        /// Why.
        why: String,
    },
}

impl Verdict {
    /// The word in JSON.
    fn name(&self) -> &'static str {
        match self {
            Verdict::Ok { .. } => "ok",
            Verdict::Conflict { .. } => "conflict",
            Verdict::Red { .. } => "red",
            Verdict::NotMeasured { .. } => "not measured",
        }
    }

    /// The line after the branch's name.
    fn line(&self, base: &str) -> String {
        match self {
            Verdict::Ok { already_in_base: false } => "ok".to_string(),
            Verdict::Ok { already_in_base: true } => format!("ok (already in {base})"),
            Verdict::Conflict { paths } => format!("conflict: {}", paths.join(", ")),
            Verdict::Red { row, cause, log } => {
                format!(
                    "red: {row}: {cause}{}",
                    log.as_ref().map_or(String::new(), |l| format!(" (log: {l})"))
                )
            }
            Verdict::NotMeasured { why } => format!("not measured: {why}"),
        }
    }

    fn is_ok(&self) -> bool {
        matches!(self, Verdict::Ok { .. })
    }
}

/// One branch's result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// The name as given.
    pub branch: String,
    /// The commit it resolved to, when it did: origin's pushed head ([`super::member_commit`], decision 364).
    pub sha: Option<String>,
    /// A local branch of the same name that differs from origin's head: the line naming both commits and the fix.
    pub stale_local: Option<String>,
    /// What it came to.
    pub verdict: Verdict,
    /// The trials this run starts for it, each a workflow and the apps it switches on (decision 387; decision 405: an app whose whole
    /// CI is its own workflow has its trial there): set only for a branch that reaches release apps and has no trial of its head in
    /// that workflow at all.
    pub start_trial: Option<Starts>,
}

/// The trials to start for a branch: each a workflow and the apps it switches on (decision 405).
pub type Starts = Vec<(String, Vec<String>)>;

/// Starts the apps-on trial of a pushed branch (decision 387): the one function `merge sync-member` dispatches its trial through
/// ([`super::trial_dispatch::start`]), so a trial made here and one made there are the same command.
pub trait TrialStarter {
    /// `ci dispatch <workflow> --trial <branch> --onto origin/main --activate <apps>`; the run id, or why it was not started.
    fn start(&self, root: &Path, branch: &str, workflow: &str, apps: &[String]) -> Result<u64, String>;
}

/// The real starter: the dispatch child of `sync-member`, through its runner-busy wait, at most `max` (`--trial-max`).
pub struct RealStarter<'a> {
    /// The longest the dispatch waits for a busy runner.
    pub max: &'a str,
}

impl TrialStarter for RealStarter<'_> {
    fn start(&self, root: &Path, branch: &str, workflow: &str, apps: &[String]) -> Result<u64, String> {
        let dir = super::trial_dispatch::trial_dir(root)?;
        let step = super::trial_dispatch::start(
            &super::trial_dispatch::Real,
            root,
            &dir,
            branch,
            "origin/main",
            self.max,
            &super::trial_dispatch::Extra {
                workflow,
                relands: &[],
                activate: apps,
            },
        );
        step.data["run"]
            .as_u64()
            .ok_or_else(|| step.data["why"].as_str().unwrap_or("`ci dispatch` printed no run id").to_string())
    }
}

/// What a run adds to the seams (decisions 386 and 387): the trial starter, how long to wait for a lane, how often to look and to say
/// where it is, and where the lines go.
pub struct Extras<'a> {
    /// Starts the apps-on trial of a branch that has none; `None`: only the command is named.
    pub starter: Option<&'a (dyn TrialStarter + Sync)>,
    /// The longest a lane is waited for when every one is held by another run (`--max`); zero: not at all.
    pub lane_wait: Duration,
    /// How often a held lane is tried again, and how often the heartbeat looks at its clock.
    pub poll: Duration,
    /// How often a waiting run, and a branch still in its rows, say so.
    pub heartbeat: Duration,
    /// Where those lines and each branch's result line go as they happen (standard error in the command).
    pub say: &'a (dyn Fn(&str) + Sync),
    /// The size limit of each lane build folder, cut to when the lane is done ([`scratch::CAP_BYTES`] in the command; the tests', smaller).
    pub cap: u64,
    /// The dev-targets folder (`places::dev_targets`), where the lanes' kept build folders outside their checkouts are found to be capped;
    /// unknown: only the folders inside the lanes are capped.
    pub dev_targets: Option<&'a Path>,
}

fn say_nothing(_: &str) {}

impl Extras<'static> {
    /// No starter, no wait, no lines: what the tests of the older behaviour ask for.
    pub fn quiet() -> Self {
        Extras {
            starter: None,
            lane_wait: Duration::ZERO,
            poll: Duration::from_millis(250),
            heartbeat: Duration::from_secs(60),
            say: &say_nothing,
            cap: scratch::CAP_BYTES,
            dev_targets: None,
        }
    }
}

/// The git starts this command made itself (the worktree tool's own are not counted: its steps are its own budget).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Spawns {
    /// The reads shared by every branch: the refs, the base.
    pub shared: usize,
    /// Each branch's own, in the order given (0 for a branch that did not resolve).
    pub per_branch: Vec<usize>,
}

/// The command line.
pub struct Options<'a> {
    /// The branches named on the command line.
    pub branches: &'a [String],
    /// `--list <file>`: more branches, the first word of each line.
    pub list: Option<&'a Path>,
    /// `--base`: what the branches are merged into (default `origin/main`).
    pub base: &'a str,
    /// `--priority`: `train` when an integrator runs it (decision 386), so its rows go before normal waiters in the queue.
    pub priority: Priority,
    /// `--max`: the longest a lane is waited for when every one is held by another run.
    pub max: &'a str,
    /// `--trial-max`: the longest a trial's dispatch waits for a busy runner.
    pub trial_max: &'a str,
    /// The pre-push record reader the open-branches list uses (`pre_push::open_records::pass_record`; this layer cannot use `pre_push`).
    pub records: branches_open::PassRecord,
}

/// What every lane shares.
struct Cx<'a> {
    repo: &'a Repo,
    worktrees: &'a Path,
    base_sha: &'a str,
    rows: &'a (dyn StaticGates + Sync),
    look: &'a (dyn Look + Sync),
    /// The repository (not a lane): the planner and the trial reader read branches by their commits.
    root: &'a Path,
    ready: &'a (dyn Readiness + Sync),
    stop: &'a AtomicBool,
    extras: &'a Extras<'a>,
    /// The base as named (`--base`), for the lines.
    base: &'a str,
    /// The branches in their rows now, with when each began.
    in_rows: Mutex<Vec<(String, Instant)>>,
    /// When a waiting lane last said so, so that the lanes of one run say it once per heartbeat.
    last_said: Mutex<Instant>,
    /// What this run writes beside each lane it holds, for another run that waits to name it.
    note: String,
}

impl Cx<'_> {
    fn begin(&self, name: &str) {
        if let Ok(mut v) = self.in_rows.lock() {
            v.push((name.to_string(), Instant::now()));
        }
    }

    fn end(&self, name: &str) {
        if let Ok(mut v) = self.in_rows.lock() {
            v.retain(|(n, _)| n != name);
        }
    }
}

/// Git's identity and signing for the one merge commit of the lane: the child reads no user configuration (hooks are off too).
const IDENT: [&str; 6] = [
    "-c",
    "user.name=ready-check",
    "-c",
    "user.email=ready-check@invalid",
    "-c",
    "commit.gpgsign=false",
];
