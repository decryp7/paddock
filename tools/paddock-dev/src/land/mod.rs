//! `./dev land <branch>...`: one command lands a green branch, and lands a queue of green branches back to back (user decision 758).
//!
//! It does what integrators did by hand, as ONE function ([`land_queue`], ER-22), over ports ([`Ports`]) so each decision is tested from
//! fakes; [`real`] is the adapter over git, the Gitea API and main's own tool binary. For each branch, in the order given:
//!
//! 1. Fetch (bounded, prompts off) and read `origin/main` and `origin/<branch>`.
//! 2. When the branch lacks main: merge it in a landing worktree of its own (a merge commit), run the merge check against both parents
//!    and the push check with MAIN's tool binary (never the branch's own `./dev`; its self-check rows with the merged tree's own tool,
//!    decision 766 a), and push the branch (a fast-forward of it). A conflict skips only this branch (decision 772 b).
//!    A branch that holds main and gets no commit is not pushed: its push check runs after step 3 has started the run, so both go side by
//!    side ([`start_beside`]). A red push check cancels the run that this landing started, and no other.
//! 3. Reuse the landing verdict of the exact head when it is green; wait on a run of the head that is still going; otherwise dispatch ONE
//!    full `ci.yml` run and wait on it (one bounded wait). A red run whose failed jobs are all infrastructure faults
//!    ([`crate::ci_runs::infra`], the one classifier) has its failed jobs rerun once; any other red stops the landing with its job, first
//!    error and log link.
//! 4. Rule 54 once, with the gates setting `landing-held` will hold, decided before it starts: gates off only for apps the counting run
//!    tested (the reading of [`crate::pre_push::landing_held::landing_from`], decision 382).
//! 5. `landing-held` on the head; on yes, main is fetched again (a main that moved sends the branch back to step 2, at most
//!    [`MAX_ROUNDS`] times), main is pushed as a fast-forward to the head, and `git ls-remote` confirms it.
//! 6. The fix items of the COUNTING run, the landed worktrees dropped (`worktree clean --landed`), and the remote refs the branch left
//!    listed for the user's delete script (never deleted here).
//!
//! **Cleared heads (decision 846 of 2026-12-21).** `BRANCH@SHA` names the head a branch was cleared at; before it starts, origin is fetched
//! and the branch must still be there ([`land_queue_cleared`]), else the queue stops with nothing of it started.
//!
//! **Overlap (decision 788 a).** With more than one branch queued, the branch after the one being landed is prepared while that one is in
//! CI: once the head of the branch being landed is final, a second world ([`Ports::fork`]: its own landing worktree and logs) merges THAT
//! head (the tip main will have if it lands) into the next branch, runs the merge check and the push check ([`Overlap`], [`prepare_job`]).
//! It pushes nothing and dispatches nothing. When the branch before has landed, the preparation is used only if main is exactly the head it
//! merged and the next branch is still where it started ([`usable`]); otherwise (the branch before was red or skipped, main moved some
//! other way, the branch was pushed again) the next branch is merged again onto the real main, as before. The next branch's push and its
//! CI dispatch come after, so its counting run is on its exact final merged commit and only one branch is pushed to main at a time (ER-8).
//!
//! **Slim push check (decision 788 b).** The push check is `check --pre-push --set land`: the fast rows run; the host tests and `conformance-tests` are shown as
//! skipped for the landing CI run, which runs them once on the exact commit (ER-8, ER-33).
//! The dev tool's own host tests are not in the push check either: a landing's counting `ci.yml` run runs the whole `tests tools/paddock-dev`
//! row (with its `graph_` and `tree_` classes) whenever the plan reaches `tools/paddock-dev`, as the project's `graph.whole` declaration says (decision 861 of 2026-12-21, which replaces decisions 837 and 840's local row: the one CI verdict, and so the main guard, covers it).
//!
//! Refusals: no force, no ref deletion, no landing without a green verdict and rule 54 held; a red or anything not measured stops the
//! queue and touches nothing more. `--dry-run` prints the plan and changes nothing on origin or in a worktree. Every step writes a
//! start and an end event with one id and UTC times ([`events`], ER-27).
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

pub mod conflicts;
pub mod events;
pub mod preflight;
pub mod real;
pub mod records;
pub mod slot;
pub mod still;
#[cfg(test)]
mod tests;

use events::{Events, Outcome};

/// The arguments of `./dev ci dispatch` for the landing run of `branch` (`since`: the failed-only round of that run, ER-10). Both carry
/// `--landing`, which declares the run's role in its dispatch token (`ci_runs::role`): without it the run writes no test-cache records,
/// publishes no tool, switches no app on and yields to nobody. `main`: the commit of main that the landing has made the branch ready for.
/// A pure function so a test sees both.
pub fn dispatch_args(branch: &str, main: Option<&str>, since: Option<u64>) -> Vec<String> {
    let mut args: Vec<String> = ["ci", "dispatch", "ci.yml", "--ref", branch, "--landing"].map(String::from).into();
    if let Some(main) = main {
        args.extend(["--main".to_string(), main.to_string()]);
    }
    if let Some(run) = since {
        args.extend(["--input".to_string(), format!("since_run={run}")]);
    }
    args
}
/// The warnings of a step, for the console of `./dev land` while the step's output goes to a file: an old base, or a run that nobody finds.
#[derive(Default)]
pub struct Warnings {
    /// The end of what was read, until its line is whole.
    rest: String,
}

impl Warnings {
    /// The whole warning lines in `more`, the next piece of the output.
    pub fn in_piece(&mut self, more: &str) -> Vec<String> {
        self.rest.push_str(more);
        let whole = self.rest.rfind('\n').map_or(0, |at| at + 1);
        let lines: String = self.rest.drain(..whole).collect();
        lines.lines().filter(|l| l.contains("::warning::")).map(str::to_string).collect()
    }
}

/// Why a dispatch gave no run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoRun {
    /// What the command said.
    pub why: String,
    /// It was sent, or may have been: another one could be a second run of the same commit.
    pub perhaps_sent: bool,
}

impl From<String> for NoRun {
    fn from(why: String) -> NoRun {
        NoRun { why, perhaps_sent: false }
    }
}

fn no_run(step: Step, branch: &str) -> impl Fn(NoRun) -> Stop + '_ {
    move |no: NoRun| {
        if !no.perhaps_sent {
            return not_measured(step)(no.why);
        }
        stop(
            step,
            StopKind::NotMeasured,
            no.why,
            format!(
                "don't dispatch or land again yet: look on the server's Actions page for the run with the dispatch id above in its title. When it is there, `./dev land {branch}` waits on it. When it is not there although the server answers well, `./dev land {branch}` starts one"
            ),
        )
    }
}

use std::fmt;
use std::time::Duration;

/// How many times a branch is merged with a main that moved while it was tested, before the landing stops (a busy main is reported,
/// never chased for ever).
pub const MAX_ROUNDS: usize = 3;

/// How many times one round reads the CI state of a head (dispatch, wait, one rerun, wait): a bound on the loop, far above its need.
pub const MAX_CI_LOOKS: usize = 8;

/// The steps, in the order a landing takes them: the name each event carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// The test merges of the whole queue before its first branch starts (decision 796).
    Preflight,
    /// `git fetch origin`, bounded.
    Fetch,
    /// The branch's head and whether it holds main.
    Head,
    /// The landing worktree at the head.
    Prepare,
    /// The merge of main into the branch.
    MergeMain,
    /// The merged tree's own tool, built or fetched before any check starts (its build never counts against a check's limit).
    TreeTool,
    /// The prerequisites of docs/prerequisites.toml the merge check's due generators need (`worktree ready`), made before it starts.
    Prerequisites,
    /// The merge check against both parents.
    MergeCheck,
    /// The numbering of the `NEW-` rules of the merged tree (one commit, when there is any).
    NumberRules,
    /// The removal of the growth approvals main already carries (decision 811), in one commit when there is any.
    ReleaseGrowth,
    /// The push check with main's tool binary.
    PushCheck,
    /// The push of the merged branch (a fast-forward).
    PushBranch,
    /// The next branch prepared in the background while this one is in CI (decision 788 a).
    Overlap,
    /// The landing verdict of the head.
    Verdict,
    /// The failed-only round before the full run, after a red one (user decision 759).
    Round,
    /// The one full `ci.yml` dispatch.
    Dispatch,
    /// The cancel of the run that this landing started, after a red push check.
    CancelRun,
    /// The one wait on a run.
    Wait,
    /// The one rerun of failed jobs that are all infrastructure faults.
    Rerun,
    /// Which gates rule 54 runs with.
    Rule54Gates,
    /// Rule 54.
    Rule54,
    /// The red-nightly hold, read before CI is dispatched (decision 932).
    NightlyHold,
    /// `ci landing-held`.
    LandingHeld,
    /// The push of main to the head.
    PushMain,
    /// `git ls-remote` of main.
    Confirm,
    /// The fix items of the counting run.
    FixItems,
    /// The installed `run` and the command rules in force.
    Front,
    /// `worktree clean --landed`.
    Clean,
    /// The remote refs the branch left.
    Leftovers,
}

impl Step {
    /// The step's name in events and lines.
    pub fn name(self) -> &'static str {
        match self {
            Step::Preflight => "preflight",
            Step::Fetch => "fetch",
            Step::Head => "head",
            Step::Prepare => "prepare",
            Step::MergeMain => "merge-main",
            Step::TreeTool => "tree-tool",
            Step::Prerequisites => "prerequisites",
            Step::MergeCheck => "merge-check",
            Step::NumberRules => "number-rules",
            Step::ReleaseGrowth => "release-growth",
            Step::PushCheck => "push-check",
            Step::PushBranch => "push-branch",
            Step::Overlap => "overlap",
            Step::Verdict => "verdict",
            Step::Round => "failed-only-round",
            Step::Dispatch => "dispatch",
            Step::CancelRun => "cancel-run",
            Step::Wait => "wait",
            Step::Rerun => "rerun",
            Step::Rule54Gates => "rule54-gates",
            Step::Rule54 => "rule54",
            Step::NightlyHold => "nightly-hold",
            Step::LandingHeld => "landing-held",
            Step::PushMain => "push-main",
            Step::Confirm => "confirm",
            Step::FixItems => "fix-items",
            Step::Front => "front",
            Step::Clean => "clean",
            Step::Leftovers => "leftovers",
        }
    }
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// What CI says about a head, read through the one landing reader ([`crate::ci_runs::verdict::verdict_landing_at`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CiState {
    /// A counting run is green (or green with fix items: FLAKY tests outside the change, which land and are filed).
    Green {
        /// The counting run.
        run: u64,
    },
    /// The counting run is red.
    Red {
        /// The red run.
        run: u64,
        /// Why, as the reader says it.
        reason: String,
    },
    /// A run of the head is still going: it is waited on, never dispatched again.
    Running {
        /// The run.
        run: u64,
    },
    /// No run of the head counts yet: one full run is dispatched.
    NoRun(String),
    /// The runs cannot be read: the landing stops (ER-33).
    NotMeasured(String),
}

/// Why a red run failed, from its failed jobs ([`crate::ci_runs::rule54::read_run`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Faults {
    /// Every failed job is an infrastructure fault: what was seen, one per job.
    Infra(Vec<String>),
    /// A real failure: the first failed job, its first error and its log link.
    Real {
        /// The job.
        job: String,
        /// Its first error.
        error: String,
        /// The job's page.
        url: String,
    },
    /// The jobs could not be read.
    Unreadable(String),
}

/// How a wait for a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunWait {
    /// The run has ended.
    Ended,
    /// The run goes on, and one of its jobs is really red ([`crate::ci_runs::first_red`]), judged again after the wait.
    FirstRed(crate::ci_runs::first_red::Red),
}

/// What a wait for a run waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Until {
    /// The run's end, or its first real red before that.
    FirstRed,
    /// The run's end only.
    End,
}

/// What `ci landing-held` says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Held {
    /// May land.
    Landable,
    /// May not land (exit 5): why.
    Refused(String),
    /// Not held (exit 6): why.
    NotHeld(String),
}

/// The gates of rule 54's release runs, decided before it starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gates {
    /// The gates on: held whatever the counting run tested.
    On,
    /// Bundles only: every app it builds was tested by the counting run, so `landing-held` holds the record.
    Off,
}

/// What rule 54 said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rule54 {
    /// Every app green, accepted or skipped (the lines).
    Held(String),
    /// A red app (the lines).
    Red(String),
    /// Not measured (why).
    NotMeasured(String),
    /// Not measured, and a run of an app was sent, or may have been, that nobody has seen (why).
    PerhapsSent(String),
}

/// A failed-only round that is due: the red run it reruns, and the commit the branch's last full red run tested.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Due {
    /// The red run the round reruns (`since_run`).
    pub run: u64,
    /// The commit of the last full red run.
    pub head: String,
}

/// What a landing record keeps from before the landing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecordStart {
    /// The branch's head on origin.
    pub head: String,
    /// When its first commit that main lacks was made (RFC 3339); `None` when it has none.
    pub first_commit_at: Option<String>,
}

/// What the merge of main into a branch made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Merge {
    /// The merge commit (the new head).
    Made(String),
    /// Main conflicts with the branch in these files; the merge was undone and the landing worktree is clean, with no merge in progress.
    Conflict(String),
}

/// What numbering the `NEW-` rules of the merged tree made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Numbering {
    /// The head after the numbering commit (the head given, when nothing was numbered).
    pub head: String,
    /// Each placeholder that got its number: `(slug, number)`.
    pub assigned: Vec<(String, u32)>,
}

/// What removing the used-up growth approvals of the merged tree made (decision 811).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Released {
    /// The head after the removal commit (the head given, when nothing was used up).
    pub head: String,
    /// Each record removed: `(check, digest)`.
    pub removed: Vec<(String, String)>,
}

/// The world a landing acts on. Every method is one step; an `Err` is a step that could not run, and stops the landing (ER-33).
pub trait Ports {
    /// Fetches origin (bounded, prompts off) and returns `origin/main`'s commit.
    fn fetch(&mut self) -> Result<String, String>;
    /// `origin/<branch>`'s commit.
    fn head(&mut self, branch: &str) -> Result<String, String>;
    /// Whether `main` is an ancestor of (or is) `head`.
    fn holds(&mut self, head: &str, main: &str) -> Result<bool, String>;
    /// Whether `head` is only a merge of the cleared commit `cleared` (a sha or an abbreviation) with a commit that `main` holds, checked by
    /// content: two parents, one of them the cleared commit, the other an ancestor of `main`, and `head`'s tree equal to the clean merge
    /// of the two (`git merge-tree --write-tree`), and its message the exact one `land`'s own merge writes for `branch` (its subject, no
    /// `[skip ci]`, no trailer but the merge's own). What an earlier `land` run of the branch pushes before it stopped; a head with any other
    /// content is not the cleared one.
    fn merges_cleared(&mut self, head: &str, cleared: &str, main: &str, branch: &str) -> Result<bool, String>;
    /// Makes (or finds) the landing worktree of `branch` at `head`.
    fn prepare(&mut self, branch: &str, head: &str) -> Result<(), String>;
    /// The preflight of the queue ([`preflight::pairwise`]): every branch test-merged with main and with the branches queued before it,
    /// one line each. A branch whose head cannot be read is a `not measured` line for that branch only. It reads and writes no ref;
    /// `Err` only when main itself cannot be read.
    fn preflight(&mut self, branches: &[String]) -> Result<Vec<preflight::Line>, String>;
    /// What the landing record of `branch` needs from before the landing, read from the refs of the last fetch (after the landing main
    /// holds the branch and the range is empty).
    fn record_start(&mut self, branch: &str) -> Result<RecordStart, String>;
    /// Merges `main` into the landing worktree: the merge commit, or the conflicting files with the merge undone. `Err` when the merge
    /// could not run or the worktree could not be left clean.
    fn merge_main(&mut self, branch: &str, main: &str) -> Result<Merge, String>;
    /// Builds or fetches the merged tree's own tool at `head` (`./dev --print-binary`), once per head: what the push check's `goldens` row
    /// starts in the tree, so that no check builds it under its own limit. The detail names the tool.
    fn tree_tool_ready(&mut self, head: &str) -> Result<String, String>;
    /// Makes the prerequisites (docs/prerequisites.toml: node_modules, libduckdb, ...) that the generators `head` makes due against `main`
    /// `need`, through `worktree ready`, before any check. The detail names what was made.
    fn prerequisites_ready(&mut self, main: &str, head: &str) -> Result<String, String>;
    /// Numbers the `NEW-<slug>` rules of the merged tree at `head` with [`crate::rules_number::number_tree`] and commits the change on top
    /// of it (`head` itself when there is none). `Err` when the numbers could not be read or written, with the tree left as it was.
    fn number_rules(&mut self, branch: &str, head: &str) -> Result<Numbering, String>;
    /// Removes from the merged tree at `head` the `[[register_growth]]` records that `main` (the commit merged in) carries as well, and
    /// commits the removal on top of it (`head` itself when none): what [`paddock_approvals::used_up`] names, written by
    /// [`paddock_approvals::remove_records`], nothing else. A record that is on main landed together with its growth, so the live audit
    /// would call it stale for every later branch (decision 811). `Err` with the tree left as it was.
    fn release_growth(&mut self, branch: &str, main: &str, head: &str) -> Result<Released, String>;
    /// The rule numbers taken on `origin/main` and on every open branch of origin now, read live with the one bulk reader
    /// ([`crate::rules_number::taken_numbers`]); `Err` when they cannot be read, so a number is never judged free by a partial read (ER-33).
    fn taken_rule_numbers(&mut self) -> Result<std::collections::BTreeSet<u32>, String>;
    /// The merges `head` adds that `main` does not hold, oldest first, selected by the one function a push's `merge-check` row shares
    /// ([`crate::merge_check::merges_not_in`]): what the merge check runs on when the branch already holds main. Empty when there is none.
    fn merges_to_check(&mut self, head: &str, main: &str) -> Result<Vec<String>, String>;
    /// Whether a recorded green pre-push of exactly `head` stands for the landing push check (`main` is its base; a record of the land set
    /// counts; a head that changes the tool itself never does): a line naming the record, or `None`.
    fn pass_record(&mut self, head: &str, main: &str) -> Result<Option<String>, String>;
    /// The merge check of these merges in one call, each against both parents. Git alone: it opens no register of the tree. The
    /// generators are the push check's `goldens` row, which runs with the tree's own tool and covers all that differs from main.
    fn merge_check(&mut self, merges: &[String]) -> Result<(), String>;
    /// The push check of `head` with main's tool binary (the fast rows; the host tests and `conformance-tests` are left to the landing CI run and said so):
    /// what ran and what was skipped, for the step's end event. `Err` with the failed row.
    fn push_check(&mut self, head: &str) -> Result<String, String>;
    /// Pushes `head` to `branch` (a fast-forward, never forced).
    fn push_branch(&mut self, branch: &str, head: &str) -> Result<(), String>;
    /// The landing verdict of `head`, and any run of it still going.
    fn ci_state(&mut self, head: &str) -> CiState;
    /// Dispatches one full `ci.yml` run on `branch` (at `head`): the run id.
    fn dispatch(&mut self, branch: &str, head: &str) -> Result<u64, NoRun>;
    /// Cancels `run`, which this landing started: what the server answered.
    fn cancel(&mut self, run: u64) -> Result<String, String>;
    /// Waits for `run` (one wait, ended at `budget` at the latest).
    fn wait(&mut self, run: u64, until: Until, budget: Duration) -> Result<RunWait, String>;
    /// The whole time the landing may spend waiting on one run, all its waits together (its `--max`).
    fn wait_budget(&self) -> Duration;
    /// A monotonic time, from any start: two readings tell how long something took (a fake moves it by the waits it makes).
    fn now(&self) -> Duration;
    /// The red run a failed-only round must rerun before the next full run of `branch` (the failed-first guard's own reading, user
    /// decision 759), `None` when no round is due.
    fn failed_first(&mut self, branch: &str, head: &str) -> Result<Option<Due>, String>;
    /// Whether `to` differs from `from` only by merges of main (`from` is `to`, or on its first-parent line past merges of main only):
    /// the walk of [`crate::ci_runs::dispatch_guards::only_main_merges`].
    fn only_main_merges(&mut self, from: &str, to: &str) -> Result<bool, String>;
    /// Dispatches the failed-only round of `branch` (`since_run` = `since`): the run id.
    fn dispatch_round(&mut self, branch: &str, head: &str, since: u64) -> Result<u64, NoRun>;
    /// Whether finished `run` ended green.
    fn run_green(&mut self, run: u64) -> Result<bool, String>;
    /// Why `run` failed.
    fn faults(&mut self, run: u64) -> Faults;
    /// Reruns the failed jobs of `run` once.
    fn rerun(&mut self, run: u64) -> Result<(), String>;
    /// The gates rule 54 must run with so that `landing-held` holds its record, from the apps it builds and what `run` tested.
    fn rule54_gates(&mut self, branch: &str, head: &str, run: u64) -> Result<Gates, String>;
    /// Runs rule 54 on `branch` at `head`.
    fn rule54(&mut self, branch: &str, head: &str, gates: Gates) -> Rule54;
    /// `ci landing-held --sha <head>`.
    fn landing_held(&mut self, head: &str) -> Held;
    /// The red-nightly hold ([`crate::ci_runs::nightly_hold`]): asked before CI is dispatched, so a branch that cannot land is refused
    /// before it spends a run (decision 932 of 2026-12-23). `Refused`: a red job has no fix recorded; `NotHeld`: it could not be read.
    fn nightly_hold(&mut self) -> Held;
    /// Pushes `head` to main (a fast-forward from `old_main`, never forced).
    fn push_main(&mut self, head: &str, old_main: &str) -> Result<(), String>;
    /// main on origin, read with `git ls-remote`.
    fn remote_main(&mut self) -> Result<String, String>;
    /// Files the fix items of the counting `run` of `head`: what was done.
    fn fix_items(&mut self, head: &str, run: u64) -> Result<String, String>;
    /// Renews what this machine has installed of `run`, the program and the command rules together, from main at `new` (it was at `old`). At
    /// every landing, so one that failed is made up for by the next. A world that has none: nothing.
    fn renew_front(&mut self, old: &str, new: &str) -> Result<Front, String> {
        let _ = (old, new);
        Ok(Front::Same)
    }
    /// The folder of the installed `run` that a landing renews; `None` where there is none.
    fn front_there(&self) -> Option<std::path::PathBuf> {
        None
    }
    /// Drops the landed worktrees: what was dropped and kept.
    fn clean(&mut self, branch: &str) -> Result<String, String>;
    /// The remote refs `branch` left (the branch, its trial and throwaway refs).
    fn leftovers(&mut self, branch: &str) -> Result<Vec<String>, String>;
    /// The tool binaries the steps since the last call ran (each with its hash and whose it is: main's, or the merged tree's own,
    /// decision 766 a), for the step's end event; the list is emptied.
    fn take_tools(&mut self) -> Vec<String>;
    /// Notices a step left for the events file (the first use of a landing slot the compile cache does not know), the list emptied. A world with
    /// none answers an empty list.
    fn take_notes(&mut self) -> Vec<String> {
        Vec::new()
    }
    /// The hash of the tool's own inputs (`tools/paddock-dev`) at `rev`: which tool a push check at that tree would run with. Two worlds
    /// that hash alike checked with the same tool. A world with no tool of its own answers the same for every rev.
    fn tool_hash_at(&mut self, rev: &str) -> Result<String, String> {
        let _ = rev;
        Ok(String::new())
    }
    /// The landing worktree this world made, for a report that names what is left behind (`None`: none was made).
    fn leftover_worktree(&mut self) -> Option<String> {
        None
    }
    /// A second world for the preparation of the next branch (decision 788 a): its own landing worktree, step counter and log folder
    /// (`label`), the same repository, server and tools. Not every world can be forked: the queue then goes one branch after another.
    fn fork(&mut self, label: &str) -> Result<Box<dyn Ports + Send>, String> {
        let _ = label;
        Err("this world cannot be forked".into())
    }
}

/// How one branch ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    /// Main is at `sha`.
    Landed {
        /// The branch.
        branch: String,
        /// The landed commit, main's new tip.
        sha: String,
        /// Where main was before.
        onto: String,
        /// The counting run.
        run: u64,
        /// Whether this landing merged main into the branch.
        merged: bool,
        /// After-landing notes (fix items, clean-up); a failure there is a warning, the landing stands.
        notes: Vec<String>,
        /// The remote refs left for the user's delete script.
        leftovers: Vec<String>,
    },
    /// The landing stopped at `step` and touched nothing more.
    Stopped {
        /// The branch.
        branch: String,
        /// The step.
        step: Step,
        /// Red, refused, or not measured.
        kind: StopKind,
        /// The cause, as seen.
        why: String,
        /// The next step for a person.
        next: String,
    },
    /// The branch conflicts with main (user decision 772 b): only it is skipped, the landing worktree is left clean, and the queue goes on.
    Skipped {
        /// The branch.
        branch: String,
        /// The step.
        step: Step,
        /// The cause, as seen.
        why: String,
        /// The next step for a person.
        next: String,
    },
    /// The branch's head is already in main (it landed earlier): nothing to do, and the queue goes on.
    AlreadyLanded {
        /// The branch.
        branch: String,
        /// Its head, an ancestor of (or equal to) main.
        sha: String,
    },
    /// A dry run: the plan.
    Planned {
        /// The branch.
        branch: String,
        /// One line per step it would take.
        lines: Vec<String>,
    },
}

impl Ended {
    /// The word for it in the record and the events.
    pub fn word(&self) -> &'static str {
        match self {
            Ended::Landed { .. } => "landed",
            Ended::Stopped { .. } => crate::runs::landing_events::STOPPED,
            Ended::Skipped { .. } => "skipped",
            Ended::AlreadyLanded { .. } => "already landed",
            Ended::Planned { .. } => "planned",
        }
    }
}

/// Why a landing stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopKind {
    /// A red: CI, a check, rule 54, a conflict.
    Red,
    /// A refusal of a guard (landing-held, a push the server or hook refused).
    Refused,
    /// Nothing could be measured.
    NotMeasured,
    /// Only this branch is set aside (a conflict with main, user decision 772 b): the queue goes on.
    Skipped,
}

impl StopKind {
    /// The word in lines and events.
    pub fn word(self) -> &'static str {
        match self {
            StopKind::Red => "red",
            StopKind::Refused => "refused",
            StopKind::NotMeasured => "not measured",
            StopKind::Skipped => "skipped",
        }
    }
}

struct Stop {
    step: Step,
    kind: StopKind,
    why: String,
    next: String,
}

fn stop(step: Step, kind: StopKind, why: impl Into<String>, next: impl Into<String>) -> Stop {
    Stop {
        step,
        kind,
        why: why.into(),
        next: next.into(),
    }
}

fn short(sha: &str) -> &str {
    sha.get(..10).unwrap_or(sha)
}

/// Runs `f` as `step`: a start event, then an end event with the outcome and the detail `f` returns (`Ok`) or the stop (`Err`).
fn traced<T>(
    ports: &mut dyn Ports,
    ev: &mut Events,
    step: Step,
    branch: &str,
    what: &str,
    f: impl FnOnce(&mut dyn Ports) -> Result<(T, String), Stop>,
) -> Result<T, Stop> {
    // A tool a step outside this helper started (the fix items, the clean-up) is logged on its own, never charged to this step.
    let earlier = ports.take_tools();
    if !earlier.is_empty() {
        ev.note(&format!("tools used before {step}: {}", earlier.join("; ")));
    }
    let span = ev.start(step, branch, what);
    let r = f(ports);
    let tools = ports.take_tools();
    match r {
        Ok((v, detail)) => {
            ev.end_with_tools(span, Outcome::Ok, &detail, &tools);
            Ok(v)
        }
        Err(s) => {
            let outcome = match s.kind {
                StopKind::NotMeasured => Outcome::NotMeasured,
                StopKind::Skipped => Outcome::Skipped,
                StopKind::Red | StopKind::Refused => Outcome::Failed,
            };
            ev.end_with_tools(span, outcome, &format!("{}: {}; next: {}", s.kind.word(), s.why, s.next), &tools);
            Err(s)
        }
    }
}

/// Lands `branches` one by one, in the given order, each merging the newest main. A branch that conflicts with main is skipped and the
/// queue goes on (user decision 772 b); the first branch that stops (a red, a refusal, not measured) ends the queue, and the branches
/// after it are not touched (they are reported as not started).
pub fn land_queue(ports: &mut dyn Ports, ev: &mut Events, branches: &[String], dry_run: bool) -> Vec<Ended> {
    land_queue_cleared(ports, ev, branches, &[], dry_run)
}

/// [`land_queue`] for branches that were cleared at a head (`BRANCH@SHA`, decision 846 of 2026-12-21): `cleared` pairs a branch with the
/// head (a full sha or an abbreviation of at least 7 hex digits) it was cleared at. Just before a cleared branch starts, origin is fetched
/// and the branch must still be at that head: a branch pushed again after its review is refused (nothing of it is started, the queue
/// stops, the branches after it are not touched, ER-33; a dry run checks it too). The same head is required again in every round of the
/// branch's landing (it must be the cleared head or a merge this run pushed itself: rule 53), and a branch listed twice is refused. A
/// branch with no head named starts as before.
pub fn land_queue_cleared(
    ports: &mut dyn Ports,
    ev: &mut Events,
    branches: &[String],
    cleared: &[(String, String)],
    dry_run: bool,
) -> Vec<Ended> {
    let mut out = Vec::new();
    if let Some(i) = (1..branches.len()).find(|&i| branches[..i].contains(&branches[i])) {
        // Listed twice (with two heads, `a@1 a@2`, one of them could never be the cleared one).
        let why = format!("{} is listed twice in the queue", branches[i]);
        ev.note(&format!("refusing the queue: {why}"));
        return vec![Ended::Stopped {
            branch: branches[i].clone(),
            step: Step::Prepare,
            kind: StopKind::Refused,
            why,
            next: "list each branch once (with the one head it was cleared at); nothing was started".into(),
        }];
    }
    ev.note(&format!(
        "landing {} branch(es) in this order: {}{}",
        branches.len(),
        branches.join(", "),
        if dry_run { " (dry run: nothing is written)" } else { "" }
    ));
    run_preflight(ports, ev, branches);
    // The next branch, made ready while the one before it was in CI (decision 788 a), handed on only when that one landed.
    let mut prepared: Option<Prepared> = None;
    for (i, branch) in branches.iter().enumerate() {
        let ended = if dry_run {
            match cleared_head_moved(ports, ev, branch, cleared) {
                Some(s) => Ended::Stopped {
                    branch: branch.clone(),
                    step: s.step,
                    kind: s.kind,
                    why: s.why,
                    next: s.next,
                },
                None => plan_one(ports, ev, branch, i),
            }
        } else {
            match cleared_head_moved(ports, ev, branch, cleared) {
                Some(s) => {
                    drop_preparation(ev, prepared.take(), branch);
                    Ended::Stopped {
                        branch: branch.clone(),
                        step: s.step,
                        kind: s.kind,
                        why: s.why,
                        next: s.next,
                    }
                }
                None => {
                    let mut ov = Overlap::for_next(branches.get(i + 1).map(String::as_str));
                    let want = cleared.iter().find(|(b, _)| b == branch).map(|(_, h)| h.as_str());
                    // Read before the landing: after it, main holds the branch and the range is empty.
                    let start = ports.record_start(branch).unwrap_or_else(|e| {
                        ev.note(&format!(
                            "the start of {branch} could not be read for its record ({e}); the record has no hours"
                        ));
                        RecordStart::default()
                    });
                    let ended = land_one_cleared(ports, ev, branch, prepared.take(), &mut ov, want);
                    prepared = ov.finish(ev, &ended);
                    records::write_end(ev, branch, &start.head, start.first_commit_at.as_deref(), &ended);
                    ended
                }
            }
        };
        ev.branch_over(branch, ended.word());
        let stopped = matches!(ended, Ended::Stopped { .. });
        if let Ended::Skipped { why, .. } = &ended {
            ev.note(&format!("{branch} is skipped ({why}); the queue goes on"));
        }
        if let Ended::Landed { sha, .. } = &ended {
            // One line as each branch lands, not only in the report at the end (a queue of several runs for an hour).
            eprintln!("land: {branch}: landed {sha} on main");
        }
        out.push(ended);
        if stopped {
            let rest: Vec<&str> = branches[i + 1..].iter().map(String::as_str).collect();
            if !rest.is_empty() {
                ev.note(&format!("the queue stops here; not started: {}", rest.join(", ")));
            }
            break;
        }
    }
    out
}

/// The preflight of a queue of two or more (decision 796): one line per branch in the log and on the console. It only informs; a failure
/// to run it is one note, and the queue goes on.
fn run_preflight(ports: &mut dyn Ports, ev: &mut Events, branches: &[String]) {
    if branches.len() < 2 {
        return;
    }
    // One traced step with its duration (ER-27). Its failure is not the queue's: the step ends `not measured` and the queue goes on.
    let lines = traced(
        ports,
        ev,
        Step::Preflight,
        &branches.join(" "),
        "test-merge every queued branch with main and with the ones before it",
        |p| {
            let lines = p.preflight(branches).map_err(|e| {
                stop(
                    Step::Preflight,
                    StopKind::NotMeasured,
                    e,
                    "none: the queue goes on and each merge is judged when its branch is reached",
                )
            })?;
            let conflicts = lines.iter().filter(|l| l.is_conflict()).count();
            let detail = format!(
                "{conflicts} of {} branch(es) conflict; nothing was pushed or dispatched",
                branches.len()
            );
            Ok((lines, detail))
        },
    );
    match lines {
        Ok(lines) => lines.iter().for_each(|l| ev.note(&format!("preflight: {l}"))),
        Err(s) => ev.note(&format!("preflight: not measured: {}; the queue goes on", s.why)),
    }
}

/// The note for a preparation the queue drops because it stops before its branch.
fn drop_preparation(ev: &mut Events, prepared: Option<Prepared>, branch: &str) {
    if let Some(p) = prepared {
        ev.note(&format!(
            "overlap: the preparation of {branch} (merge {}) is dropped, the queue stops before it; its landing slot is kept as it is and the next landing switches it to its own commit",
            short(&p.head)
        ));
    }
}

/// The refusal when `branch` was cleared at a head (`cleared`) and origin has it elsewhere now; `None` when it is at its cleared head or
/// none was named. The head is read after a fetch, so a push made after the review is seen; a head that cannot be read is not measured.
fn cleared_head_moved(ports: &mut dyn Ports, ev: &mut Events, branch: &str, cleared: &[(String, String)]) -> Option<Stop> {
    let (_, want) = cleared.iter().find(|(b, _)| b == branch)?;
    traced(
        ports,
        ev,
        Step::Head,
        branch,
        &format!("is origin/{branch} still at its cleared head {}?", short(want)),
        |p| {
            let main = p.fetch().map_err(not_measured(Step::Head))?;
            let head = p.head(branch).map_err(not_measured(Step::Head))?;
            if head.starts_with(want.as_str()) {
                Ok(((), format!("at {}", short(&head))))
            } else if p.merges_cleared(&head, want, &main, branch).map_err(not_measured(Step::Head))? {
                Ok(((), format!("at {}, a merge of main into its cleared head (content checked)", short(&head))))
            } else {
                Err(stop(
                    Step::Head,
                    StopKind::Refused,
                    format!("origin/{branch} is at {}, not at its cleared head {}", short(&head), short(want)),
                    format!("{branch} was pushed again after it was cleared: have the new head cleared, then run `./dev land {branch}@<new head>`; nothing of it was started"),
                ))
            }
        },
    )
    .err()
}

/// Lands one branch (steps 1 to 6 of the module docs).
pub fn land_one(ports: &mut dyn Ports, ev: &mut Events, branch: &str) -> Ended {
    land_one_with(ports, ev, branch, None, &mut Overlap::off())
}

/// [`land_one`] with the preparation made for this branch while the one before it was tested (`prepared`), and the overlap of the branch
/// after it (`ov`).
pub fn land_one_with(ports: &mut dyn Ports, ev: &mut Events, branch: &str, prepared: Option<Prepared>, ov: &mut Overlap) -> Ended {
    land_one_cleared(ports, ev, branch, prepared, ov, None)
}

/// [`land_one_with`] for a branch cleared at `cleared` (decision 846): every round reads origin's head again, and it must be the cleared
/// head or a merge this run pushed itself, else the branch stops (rule 53: a name read earlier is not acted on).
pub fn land_one_cleared(
    ports: &mut dyn Ports,
    ev: &mut Events,
    branch: &str,
    prepared: Option<Prepared>,
    ov: &mut Overlap,
    cleared: Option<&str>,
) -> Ended {
    match land_inner(ports, ev, branch, prepared, ov, cleared) {
        Ok(done) => done,
        Err(s) if s.kind == StopKind::Skipped => Ended::Skipped {
            branch: branch.to_string(),
            step: s.step,
            why: s.why,
            next: s.next,
        },
        Err(s) => Ended::Stopped {
            branch: branch.to_string(),
            step: s.step,
            kind: s.kind,
            why: s.why,
            next: s.next,
        },
    }
}

fn not_measured(step: Step) -> impl Fn(String) -> Stop {
    move |e| {
        stop(
            step,
            StopKind::NotMeasured,
            e,
            format!("fix the cause above, then run `./dev land` again (step {step} is safe to repeat)"),
        )
    }
}

fn land_inner(
    ports: &mut dyn Ports,
    ev: &mut Events,
    branch: &str,
    prepared: Option<Prepared>,
    ov: &mut Overlap,
    cleared: Option<&str>,
) -> Result<Ended, Stop> {
    let mut merged_any = false;
    // The heads this run pushed to the branch itself (each round's final head): the only heads besides the cleared one it may land.
    let mut mine: Vec<String> = Vec::new();
    // Only the first round may use a preparation: a round after a moved main merges the newest main again.
    let mut prepared = prepared;
    for round in 1..=MAX_ROUNDS {
        ev.round(branch);
        let main = traced(ports, ev, Step::Fetch, branch, "git fetch origin (bounded, prompts off)", |p| {
            p.fetch()
                .map(|m| (m.clone(), format!("origin/main {}", short(&m))))
                .map_err(not_measured(Step::Fetch))
        })?;
        let (head, holds) = traced(
            ports,
            ev,
            Step::Head,
            branch,
            &format!("origin/{branch} and whether it holds main"),
            |p| {
                let head = p.head(branch).map_err(not_measured(Step::Head))?;
                let holds = p.holds(&head, &main).map_err(not_measured(Step::Head))?;
                let detail = format!(
                    "head {} {} main {}",
                    short(&head),
                    if holds { "holds" } else { "lacks" },
                    short(&main)
                );
                Ok(((head, holds), detail))
            },
        )?;
        if let Some(want) = cleared
            && !head.starts_with(want)
            && !mine.contains(&head)
            && !ports.merges_cleared(&head, want, &main, branch).map_err(not_measured(Step::Head))?
        {
            return Err(stop(
                Step::Head,
                StopKind::Refused,
                format!(
                    "origin/{branch} is at {} in round {round}, not at its cleared head {} nor at a merge this run pushed",
                    short(&head),
                    short(want)
                ),
                format!(
                    "{branch} was pushed again after it was cleared: have the new head cleared, then run `./dev land {branch}@<new head>`; nothing of this round was started"
                ),
            ));
        }
        if ports.holds(&main, &head).map_err(not_measured(Step::Head))? {
            ev.note(&format!(
                "{branch} at {} is already in main {}: nothing to land",
                short(&head),
                short(&main)
            ));
            return Ok(Ended::AlreadyLanded {
                branch: branch.to_string(),
                sha: head,
            });
        }
        traced(
            ports,
            ev,
            Step::NightlyHold,
            branch,
            "the red-nightly hold, before CI is dispatched",
            |p| match p.nightly_hold() {
                Held::Landable => Ok(((), "clear".into())),
                Held::Refused(why) => Err(stop(
                    Step::NightlyHold,
                    StopKind::Refused,
                    why,
                    "a red nightly job has no fix recorded: land its fix, or record it with the command above; nothing of this round was started",
                )),
                Held::NotHeld(why) => Err(stop(
                    Step::NightlyHold,
                    StopKind::NotMeasured,
                    why,
                    "the nightly hold could not be read: read why, then run `./dev land` again; nothing of this round was started",
                )),
            },
        )?;
        let ready = match prepared.take() {
            Some(p) if holds => {
                ev.note(&format!(
                    "overlap: {branch} already holds main {}: the preparation against {} is not needed",
                    short(&main),
                    short(&p.main)
                ));
                None
            }
            Some(p) => match usable_now(ports, ev, &p, branch, &main, &head) {
                Ok(()) => Some(p),
                Err(why) => {
                    ev.note(&format!(
                        "overlap: the preparation of {branch} is not used ({why}): merging the real main {}",
                        short(&main)
                    ));
                    None
                }
            },
            None => None,
        };
        let at = ready.as_ref().map_or(&head, |p| &p.head).clone();
        traced(ports, ev, Step::Prepare, branch, "the landing worktree at the head", |p| {
            p.prepare(branch, &at)
                .map(|()| ((), String::new()))
                .map_err(not_measured(Step::Prepare))
        })?;
        for n in ports.take_notes() {
            ev.note(&n);
        }
        // What still has to pass the push check while the run goes: only a head that origin has already, for the push of a new one is checked first.
        let mut unchecked = false;
        let head = if holds {
            make_ready(ports, ev, branch, &main, &head)?;
            // No merge to make, but the branch's own merge of main is checked all the same (a bad resolution there reaches main as it
            // is), the NEW- rules are numbered, and the push check runs unless a recorded green pre-push covers exactly this commit.
            check_added_merges(ports, ev, branch, &main, &head)?;
            let numbered = number_rules(ports, ev, branch, &head)?.head;
            let numbered = release_growth(ports, ev, branch, &main, &numbered)?;
            if numbered != head {
                publish(ports, ev, branch, &numbered)?;
            } else {
                unchecked = !recorded(ports, ev, &main, &numbered)?;
            }
            numbered
        } else if let Some(p) = ready {
            ev.note(&format!(
                "overlap: using the merge prepared while the branch before it was tested: {} merged into {branch} at {} (main is exactly {}); merge check, rule numbering and push check were done then",
                short(&p.main),
                short(&p.head),
                short(&main)
            ));
            if tool_changed(&p) {
                ev.note(&format!(
                    "overlap: the branch before {branch} changes the tool (the preparation's push check ran with main's tool {}, main's tool is now {}): the prepared merge {} is kept, only its push check runs again",
                    short(&p.tool_main),
                    short(&p.tool_head),
                    short(&p.head)
                ));
                make_ready(ports, ev, branch, &main, &p.head)?;
                // A merge-check rule the branch before it has just landed binds this merge too: it is checked again with the new tool.
                traced(
                    ports,
                    ev,
                    Step::MergeCheck,
                    branch,
                    &format!("merge check of the prepared merge {} with the tool as changed", short(&p.head)),
                    |q| {
                        q.merge_check(std::slice::from_ref(&p.head)).map(|()| ((), "clean".into())).map_err(|e| {
                            stop(
                                Step::MergeCheck,
                                StopKind::Red,
                                e,
                                "the merge check of the changed tool found a dropped hunk, test or revert in the prepared merge: the branch's author answers it; nothing was pushed",
                            )
                        })
                    },
                )?;
                // Never the recorded pass of this head: it is the preparation's own, made with the tool that changed.
                push_check(ports, ev, branch, &p.head)?;
            }
            push_branch(ports, ev, branch, &p.head)?;
            p.head
        } else {
            merge(ports, ev, branch, &main)?
        };
        merged_any |= !holds;
        mine.push(head.clone());
        let started = if unchecked {
            let beside = start_beside(ports, ev, branch, &head)?;
            if let Err(red) = push_check(ports, ev, branch, &head) {
                return Err(cancel_started(ports, ev, branch, beside, red));
            }
            match beside {
                Beside::Ours(run) => Some(run),
                Beside::Theirs(_) | Beside::Nobody => None,
            }
        } else {
            None
        };
        // The head is final: the branch after this one is prepared on it while this one is in CI.
        ov.start(ports, ev, &head);
        let run = counting_run(ports, ev, branch, &head, started)?;
        rule54(ports, ev, branch, &head, run)?;
        traced(
            ports,
            ev,
            Step::LandingHeld,
            branch,
            &format!("ci landing-held --sha {head}"),
            |p| match p.landing_held(&head) {
                Held::Landable => Ok(((), "landable".into())),
                Held::Refused(why) => Err(stop(
                    Step::LandingHeld,
                    StopKind::Refused,
                    why,
                    "landing-held refused it: fix what it names; nothing was pushed to main",
                )),
                Held::NotHeld(why) => Err(stop(
                    Step::LandingHeld,
                    StopKind::NotMeasured,
                    why,
                    "landing-held does not hold it yet: read why, then run `./dev land` again",
                )),
            },
        )?;
        // Main again, right before the push: a main that moved while this branch was tested is merged and tested again.
        let now = traced(ports, ev, Step::Fetch, branch, "main again before the push", |p| {
            p.fetch()
                .map(|m| (m.clone(), format!("origin/main {}", short(&m))))
                .map_err(not_measured(Step::Fetch))
        })?;
        if now != main {
            let held_now = ports.holds(&head, &now).map_err(not_measured(Step::Fetch))?;
            if !held_now {
                ev.note(&format!(
                    "main moved from {} to {} while {branch} was tested (round {round} of {MAX_ROUNDS}): merging the newest main and testing again",
                    short(&main),
                    short(&now)
                ));
                continue;
            }
        }
        traced(
            ports,
            ev,
            Step::PushMain,
            branch,
            &format!("push {} to main (fast-forward)", short(&head)),
            |p| {
                p.push_main(&head, &now).map(|()| ((), String::new())).map_err(|e| {
                stop(
                    Step::PushMain,
                    StopKind::Refused,
                    e,
                    "the push to main was refused (by the hook or the server): read its lines; main is unchanged unless ls-remote shows otherwise",
                )
            })
            },
        )?;
        traced(ports, ev, Step::Confirm, branch, "git ls-remote origin refs/heads/main", |p| {
            let remote = p.remote_main().map_err(not_measured(Step::Confirm))?;
            if remote == head {
                Ok(((), format!("main is {}", short(&head))))
            } else {
                Err(stop(
                    Step::Confirm,
                    StopKind::NotMeasured,
                    format!("origin's main is {} after the push, not {}", short(&remote), short(&head)),
                    "read origin's main by hand before doing anything else",
                ))
            }
        })?;
        let mut notes = Vec::new();
        // After the landing: each step is a warning when it fails; the landing stands.
        let span = ev.start(Step::FixItems, branch, &format!("ci fix-items --sha {head} --run {run}"));
        match ports.fix_items(&head, run) {
            Ok(t) => {
                ev.end(span, Outcome::Ok, &t);
                notes.push(format!("fix items: {t}"));
            }
            Err(e) => {
                ev.end(span, Outcome::Failed, &e);
                notes.push(format!(
                    "::warning::fix items of run {run} not filed: {e}. Next: `./dev {}`",
                    real::fix_items_args(&head, run, None).join(" ")
                ));
            }
        }
        let span = ev.start(Step::Front, branch, "the installed `run` and the command rules in force");
        let front = ports.renew_front(&now, &head);
        let outcome = if front.is_ok() { Outcome::Ok } else { Outcome::Failed };
        let line = front_line(front);
        ev.end(span, outcome, line.as_deref().unwrap_or("not changed by this landing"));
        notes.extend(line);
        let span = ev.start(Step::Clean, branch, &format!("worktree clean --landed {branch}"));
        match ports.clean(branch) {
            Ok(t) => {
                ev.end(span, Outcome::Ok, &t);
                notes.push(format!("worktrees: {t}"));
            }
            Err(e) => {
                ev.end(span, Outcome::Failed, &e);
                notes.push(format!("::warning::the landed worktrees were not dropped: {e}. Next: `./dev worktree clean --landed {branch} --member {branch}`"));
            }
        }
        let span = ev.start(Step::Leftovers, branch, "the remote refs the branch left");
        let leftovers = match ports.leftovers(branch) {
            Ok(l) => {
                ev.end(span, Outcome::Ok, &format!("{} ref(s)", l.len()));
                l
            }
            Err(e) => {
                ev.end(span, Outcome::Failed, &e);
                notes.push(format!("::warning::the leftover refs could not be listed: {e}"));
                Vec::new()
            }
        };
        return Ok(Ended::Landed {
            branch: branch.to_string(),
            sha: head,
            onto: now,
            run,
            merged: merged_any,
            notes,
            leftovers,
        });
    }
    Err(stop(
        Step::Fetch,
        StopKind::NotMeasured,
        format!("main moved {MAX_ROUNDS} times while {branch} was tested"),
        "land it when main is quiet, or land the other branches first",
    ))
}

/// What [`Ports::renew_front`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Front {
    /// There is nothing in the usual folder, and the landing changed neither the program nor the rules.
    Same,
    /// This machine has them in the usual folder: they are main's now, as this line says.
    Renewed(String),
    /// The landing changed them, and there is nothing in the usual folder, which is named.
    NotThere(String),
}

/// What a landing says of the installed `run`, a copy that no landing changes by itself.
fn front_line(front: Result<Front, String>) -> Option<String> {
    match front {
        Ok(Front::Same) => None,
        Ok(Front::Renewed(said)) => Some(format!("the installed `run` and the command rules in force are main's: {said}")),
        Ok(Front::NotThere(usual)) => Some(format!(
            "`run` or the command rules have changed. They are not installed in {usual}, so nothing was renewed. If you have them in another folder, run `./dev run front install <folder> --rules .` in a checkout of the new main; until then the old ones hold"
        )),
        Err(why) => Some(format!(
            "::warning::the renewal of the installed `run` and its command rules did NOT end well: {why}. `./dev run rules status` says what holds now. The next landing tries it again"
        )),
    }
}

/// Step 2: main merged into the branch, checked with main's tool, and the branch pushed.
fn merge(ports: &mut dyn Ports, ev: &mut Events, branch: &str, main: &str) -> Result<String, Stop> {
    let (head, _) = merge_checked(ports, ev, branch, main)?;
    push_branch(ports, ev, branch, &head)?;
    Ok(head)
}

/// Makes what the checks of `head` start in the tree, each as its own phase with its duration: the tool's build and the prerequisites
/// never count against a check's limit. Both the merge path and the path of a branch that already holds main call it.
fn make_ready(ports: &mut dyn Ports, ev: &mut Events, branch: &str, main: &str, head: &str) -> Result<(), Stop> {
    // What the merge check's generators start in the tree is made first, each as its own phase with its duration: the tool's build and the
    // prerequisites never count against a check's limit (a check that built the tool itself ran into its 300 s limit in a landing).
    traced(
        ports,
        ev,
        Step::TreeTool,
        branch,
        &format!("the merged tree's tool at {}", short(head)),
        |p| {
            p.tree_tool_ready(head).map(|d| ((), d)).map_err(|e| {
                stop(
                    Step::TreeTool,
                    StopKind::NotMeasured,
                    e,
                    "the merged tree's tool could not be built or fetched: read the step log; no check ran and nothing was pushed",
                )
            })
        },
    )?;
    traced(
        ports,
        ev,
        Step::Prerequisites,
        branch,
        &format!("the prerequisites the checks of {} need", short(head)),
        |p| {
            p.prerequisites_ready(main, head).map(|d| ((), d)).map_err(|e| {
                stop(
                    Step::Prerequisites,
                    StopKind::NotMeasured,
                    e,
                    "a prerequisite could not be made (`./dev worktree ready` says which): no check ran and nothing was pushed",
                )
            })
        },
    )?;
    Ok(())
}

/// Step 2 without the push: main merged into the branch, the merge check, the push check with main's tool. What the preparation does
/// while the branch before it is tested ([`prepare_job`]); the push waits until that branch has landed.
fn merge_checked(ports: &mut dyn Ports, ev: &mut Events, branch: &str, main: &str) -> Result<(String, Vec<(String, u32)>), Stop> {
    let head = traced(
        ports,
        ev,
        Step::MergeMain,
        branch,
        &format!("merge origin/main {} into {branch}", short(main)),
        |p| match p.merge_main(branch, main) {
            Ok(Merge::Made(h)) => Ok((h.clone(), format!("merge commit {}", short(&h)))),
            Ok(Merge::Conflict(files)) => Err(stop(
                Step::MergeMain,
                StopKind::Skipped,
                format!("main {} conflicts with it in: {files}", short(main)),
                format!(
                    "merge origin/main in its own worktree, resolve the conflict, run its gates, push it, then name {branch} to `./dev land` again; the landing worktree was left clean and nothing was pushed"
                ),
            )),
            Err(e) => Err(stop(
                Step::MergeMain,
                StopKind::Red,
                e,
                "the merge could not be made: read the step log; nothing was pushed",
            )),
        },
    )?;
    make_ready(ports, ev, branch, main, &head)?;
    // The new merge and the branch's older ones (a merge of main it made earlier, a merged sub-branch), as the push row reads them.
    check_added_merges(ports, ev, branch, main, &head)?;
    // The NEW- rules are numbered on the merged tree before the push check, so the checked head is the one that lands.
    let numbering = number_rules(ports, ev, branch, &head)?;
    let head = release_growth(ports, ev, branch, main, &numbering.head)?;
    push_check(ports, ev, branch, &head)?;
    Ok((head, numbering.assigned))
}

/// Numbers the `NEW-<slug>` rules of the landing tree at `head` (a merged tree, or a branch that already holds main): the new head, which
/// is `head` itself when there is no placeholder (no commit). Run in every case, so a placeholder never reaches main (C31 refuses it there).
fn number_rules(ports: &mut dyn Ports, ev: &mut Events, branch: &str, head: &str) -> Result<Numbering, Stop> {
    // The rules the branch wrote as `NEW-<slug>` get their numbers on the merged tree, with main's rules in it and the open branches'
    // numbers read, so the placeholder never reaches main (C31 refuses it there).
    let numbering = traced(
        ports,
        ev,
        Step::NumberRules,
        branch,
        &format!("number the NEW- rules of {}", short(head)),
        |p| {
            p.number_rules(branch, head)
                .map(|n| {
                    let detail = if n.assigned.is_empty() {
                        "no NEW- rule".to_string()
                    } else {
                        format!(
                            "{}; commit {}",
                            n.assigned.iter().map(|(s, n)| format!("NEW-{s} -> {n}")).collect::<Vec<_>>().join(", "),
                            short(&n.head)
                        )
                    };
                    (n, detail)
                })
                .map_err(|e| {
                    stop(
                        Step::NumberRules,
                        StopKind::Red,
                        e,
                        "the NEW- rules could not be numbered: fix what it names or run `./dev rules number` on the branch; nothing was pushed",
                    )
                })
        },
    )?;
    for (slug, number) in &numbering.assigned {
        ev.assignment(branch, slug, *number);
    }
    Ok(numbering)
}

/// Removes the growth approvals `main` already carries from the landing tree at `head` (decision 811): the new head, which is `head`
/// itself when none was used up (no commit). Each removal is an event with its check and digest. Run after the numbering and before the
/// push check, so the head that is checked, tested and landed is the one without them; the records of the branch's own growth are not on
/// main, so they stay and the growth rule is not weakened.
fn release_growth(ports: &mut dyn Ports, ev: &mut Events, branch: &str, main: &str, head: &str) -> Result<String, Stop> {
    let released = traced(
        ports,
        ev,
        Step::ReleaseGrowth,
        branch,
        &format!(
            "remove the growth approvals main {} already carries from {}",
            short(main),
            short(head)
        ),
        |p| {
            p.release_growth(branch, main, head)
                .map(|r| {
                    let detail = if r.removed.is_empty() {
                        "no used-up growth approval".to_string()
                    } else {
                        format!(
                            "{}; commit {}",
                            r.removed
                                .iter()
                                .map(|(c, d)| format!("{c} {}", short(d)))
                                .collect::<Vec<_>>()
                                .join(", "),
                            short(&r.head)
                        )
                    };
                    (r, detail)
                })
                .map_err(|e| {
                    stop(
                        Step::ReleaseGrowth,
                        StopKind::Red,
                        e,
                        "the used-up growth approvals could not be removed: read docs/gates.toml of the branch; nothing was pushed",
                    )
                })
        },
    )?;
    for (check, digest) in &released.removed {
        ev.growth_removed(branch, check, digest);
    }
    Ok(released.head)
}

/// The push check of `head` with main's tool, then the push of the branch (a fast-forward).
fn publish(ports: &mut dyn Ports, ev: &mut Events, branch: &str, head: &str) -> Result<(), Stop> {
    push_check(ports, ev, branch, head)?;
    push_branch(ports, ev, branch, head)
}

/// The merge check of every merge the branch adds that main does not hold (the push row's own selection), read against both parents in one
/// call; a branch with none has no merge to read. Run on both paths: a branch that holds main, and one that main was merged into, whose
/// older merges would otherwise turn red only at the push to main, after the full CI run.
fn check_added_merges(ports: &mut dyn Ports, ev: &mut Events, branch: &str, main: &str, head: &str) -> Result<(), Stop> {
    let merges = ports.merges_to_check(head, main).map_err(not_measured(Step::MergeCheck))?;
    if merges.is_empty() {
        ev.note(&format!(
            "{branch} adds no merge that main {} lacks: no merge to check",
            short(main)
        ));
        return Ok(());
    }
    traced(
        ports,
        ev,
        Step::MergeCheck,
        branch,
        &format!("merge check of {} merge(s) the branch adds (against both parents)", merges.len()),
        |p| {
            p.merge_check(&merges).map(|()| ((), "clean".into())).map_err(|e| {
                stop(
                    Step::MergeCheck,
                    StopKind::Red,
                    e,
                    "the merge check found a dropped hunk, test or revert in a merge of the branch: the branch's author answers it; nothing was pushed",
                )
            })
        },
    )
}

/// Whether a recorded green pre-push covers exactly this commit, so that its push check is skipped (said in the log).
fn recorded(ports: &mut dyn Ports, ev: &mut Events, main: &str, head: &str) -> Result<bool, Stop> {
    let record = ports.pass_record(head, main).map_err(not_measured(Step::PushCheck))?;
    if let Some(record) = &record {
        ev.note(&format!(
            "push check of {} skipped: a recorded green pre-push covers exactly this commit ({record})",
            short(head)
        ));
    }
    Ok(record.is_some())
}

/// The run of a head that goes beside its push check.
#[derive(Clone, Copy)]
enum Beside {
    /// None.
    Nobody,
    /// The run that this landing has started.
    Ours(u64),
    /// A run that somebody else has started, or an earlier landing that was ended.
    Theirs(u64),
}

/// Starts the counting run of `head`, which origin has already, before its push check, when there is something to start now. A run of the head that somebody else started is used as it is. After a red full run the failed-only round comes first, and the
/// landing waits for it, so that round and the run come after the push check.
fn start_beside(ports: &mut dyn Ports, ev: &mut Events, branch: &str, head: &str) -> Result<Beside, Stop> {
    let why = match verdict(ports, ev, branch, head)? {
        CiState::NoRun(why) => why,
        CiState::Running { run } => {
            ev.note(&format!("run {run} of {} goes already: the push check runs beside it", short(head)));
            return Ok(Beside::Theirs(run));
        }
        // The step after the push check judges these.
        CiState::Green { .. } | CiState::Red { .. } | CiState::NotMeasured(_) => return Ok(Beside::Nobody),
    };
    if round_due(ports, ev, branch, head)?.is_some() {
        ev.note("the failed-only round comes first, after the push check");
        return Ok(Beside::Nobody);
    }
    dispatch_full(ports, ev, branch, head, &format!("{why}; the push check runs beside it")).map(Beside::Ours)
}

/// The stop of a red push check, which says what became of the run beside it: the one that this landing has started is cancelled, any other
/// is left alone and named.
fn cancel_started(ports: &mut dyn Ports, ev: &mut Events, branch: &str, beside: Beside, red: Stop) -> Stop {
    let run = match beside {
        Beside::Nobody => return red,
        Beside::Theirs(run) => {
            return Stop {
                why: format!(
                    "{}\nrun {run} was going when the push check began, and this landing did not start it, so it is left alone. If it still runs and nobody needs it: `./dev ci cancel {run}`",
                    red.why
                ),
                ..red
            };
        }
        Beside::Ours(run) => run,
    };
    let cancelled = traced(
        ports,
        ev,
        Step::CancelRun,
        branch,
        &format!("cancel run {run}, which this landing started"),
        |p| {
            // An answer that got lost is asked for once more: the cancel looks first, and one that has ended already is not sent another.
            p.cancel(run)
                .or_else(|_| p.cancel(run))
                .map(|said| (said.clone(), said))
                .map_err(not_measured(Step::CancelRun))
        },
    );
    match cancelled {
        Ok(said) => Stop {
            why: format!("{}\n{said}", red.why),
            ..red
        },
        Err(failed) => Stop {
            why: format!(
                "{}\nrun {run}, which this landing started, may still go on: the cancel failed: {}",
                red.why, failed.why
            ),
            next: format!("cancel the run with `./dev ci cancel {run}`; {}", red.next),
            ..red
        },
    }
}

/// The push check of `head` with main's tool: the fast rows; the host tests and `conformance-tests` are the landing run's (decision 788 b).
fn push_check(ports: &mut dyn Ports, ev: &mut Events, branch: &str, head: &str) -> Result<(), Stop> {
    traced(
        ports,
        ev,
        Step::PushCheck,
        branch,
        &format!(
            "push check of {} with main's tool (fast rows; the host tests and conformance-tests are the landing run's)",
            short(head)
        ),
        |p| {
            p.push_check(head).map(|detail| ((), detail)).map_err(|e| {
                stop(
                    Step::PushCheck,
                    StopKind::Red,
                    e,
                    "the push check failed on the merged tree: the branch's author fixes it; nothing was pushed",
                )
            })
        },
    )
}

/// The push of the merged branch (a fast-forward, never forced).
fn push_branch(ports: &mut dyn Ports, ev: &mut Events, branch: &str, head: &str) -> Result<(), Stop> {
    traced(
        ports,
        ev,
        Step::PushBranch,
        branch,
        &format!("push {} to {branch} (fast-forward)", short(head)),
        |p| {
            p.push_branch(branch, head).map(|()| ((), String::new())).map_err(|e| {
                stop(
                    Step::PushBranch,
                    StopKind::Refused,
                    e,
                    "the branch push was refused: someone pushed to the branch meanwhile; run `./dev land` again",
                )
            })
        },
    )
}

/// A branch made ready while the one before it is tested: `main` (the tip main will have if that one lands) merged into `from` (the
/// branch as it was), giving `head`, with the merge check and the push check passed. Nothing of it is pushed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    /// The branch.
    pub branch: String,
    /// `origin/<branch>` as the preparation started from it.
    pub from: String,
    /// The main it merged: the head of the branch being landed.
    pub main: String,
    /// The merge commit.
    pub head: String,
    /// The hash of main's tool when the push check ran (origin/main as it was then).
    pub tool_main: String,
    /// The hash of the tool at the head of the branch being landed, which is main's tool once that one has landed.
    pub tool_head: String,
    /// The rule numbers the preparation gave to `NEW-` rules: `(slug, number)`. Another branch may take one while it waits.
    pub assigned: Vec<(String, u32)>,
}

/// Whether the preparation's push check ran with another tool than main's now (the branch before it changes the tool): its merge is
/// still the one to push (main is the commit it merged), but the check is of an input that changed, so it runs again on that merge
/// (ER-8: a result is reused only for the same input), with no second merge, merge check or numbering.
pub fn tool_changed(p: &Prepared) -> bool {
    p.tool_main != p.tool_head
}

/// Why a preparation may not be used for `branch` now that main is `main` and `origin/<branch>` is `head`; `Ok` when it may (decision 788 a):
/// main is exactly the head it merged, and the branch has not moved since it started ([`tool_changed`] is not a reason: only the push check runs again).
pub fn usable(p: &Prepared, branch: &str, main: &str, head: &str, taken: &std::collections::BTreeSet<u32>) -> Result<(), String> {
    if p.branch != branch {
        return Err(format!("it was made for {}", p.branch));
    }
    if p.main != main {
        return Err(format!(
            "main is {}, not {} that it merged: the branch before it did not land at that commit, or main moved another way",
            short(main),
            short(&p.main)
        ));
    }
    if p.from != head {
        return Err(format!(
            "{branch} was pushed again ({} now, {} when it started)",
            short(head),
            short(&p.from)
        ));
    }
    if let Some((slug, number)) = p.assigned.iter().find(|(_, n)| taken.contains(n)) {
        return Err(format!(
            "rule NEW-{slug} was numbered {number} while it waited, and {number} is taken on origin now: it is numbered again on the real main"
        ));
    }
    Ok(())
}

/// [`usable`] with the numbers taken on origin read now, only when the preparation numbered a rule (nothing is read for one that did not).
/// A read that fails is a reason not to use it: the real main is merged and numbered again (ER-33).
fn usable_now(ports: &mut dyn Ports, ev: &mut Events, p: &Prepared, branch: &str, main: &str, head: &str) -> Result<(), String> {
    let taken = if p.assigned.is_empty() {
        std::collections::BTreeSet::new()
    } else {
        let numbers = ports.taken_rule_numbers();
        ev.note(&format!(
            "overlap: the numbers {} of {branch} checked against the ones taken on origin: {}",
            p.assigned.iter().map(|(_, n)| n.to_string()).collect::<Vec<_>>().join(", "),
            numbers
                .as_ref()
                .map_or_else(|e| format!("not read ({e})"), |t| format!("{} taken", t.len()))
        ));
        numbers.map_err(|e| format!("the rule numbers taken on origin could not be read: {e}"))?
    };
    usable(p, branch, main, head, &taken)
}

/// The work of the overlap, in a world of its own: the merge of `main` into `branch`, the merge check and the push check. `Ok(None)`: the
/// branch already holds `main` (or is in it), so there is nothing to prepare. Nothing is pushed and nothing dispatched.
fn prepare_job(ports: &mut dyn Ports, ev: &mut Events, branch: &str, main: &str) -> Result<Option<Prepared>, Stop> {
    let from = ports.head(branch).map_err(not_measured(Step::Head))?;
    if ports.holds(&from, main).map_err(not_measured(Step::Head))? || ports.holds(main, &from).map_err(not_measured(Step::Head))? {
        return Ok(None);
    }
    // Main's tool runs the push check below: the one of origin/main now, and the one main will have once the branch before it has landed.
    let tool_main = ports.tool_hash_at("origin/main").map_err(not_measured(Step::PushCheck))?;
    let tool_head = ports.tool_hash_at(main).map_err(not_measured(Step::PushCheck))?;
    traced(
        ports,
        ev,
        Step::Prepare,
        branch,
        "the landing worktree at the head (overlap)",
        |p| {
            p.prepare(branch, &from)
                .map(|()| ((), String::new()))
                .map_err(not_measured(Step::Prepare))
        },
    )?;
    for n in ports.take_notes() {
        ev.note(&n);
    }
    let (head, assigned) = merge_checked(ports, ev, branch, main)?;
    Ok(Some(Prepared {
        branch: branch.to_string(),
        from,
        main: main.to_string(),
        head,
        tool_main,
        tool_head,
        assigned,
    }))
}

/// What the preparation thread hands back: its result and the landing worktree its world made.
type PrepDone = (Result<Option<Prepared>, Stop>, Option<String>);

struct Running {
    branch: String,
    main: String,
    span: events::Span,
    handle: std::thread::JoinHandle<PrepDone>,
}

/// The preparation of the branch queued after the one being landed (decision 788 a): started once, when that branch's head is final, and
/// joined when it has ended (landed, stopped or skipped), so no thread outlives the queue.
pub struct Overlap {
    next: Option<String>,
    started: bool,
    running: Option<Running>,
}

impl Overlap {
    /// No overlap (the last branch of the queue, a dry run).
    pub fn off() -> Overlap {
        Overlap {
            next: None,
            started: false,
            running: None,
        }
    }

    /// The overlap that prepares `next`, when there is one.
    pub fn for_next(next: Option<&str>) -> Overlap {
        Overlap {
            next: next.map(String::from),
            started: false,
            running: None,
        }
    }

    /// Starts preparing the next branch against `head`, the tip main will have if the branch being landed lands. Once only.
    fn start(&mut self, ports: &mut dyn Ports, ev: &mut Events, head: &str) {
        let Some(next) = self.next.clone() else { return };
        if std::mem::replace(&mut self.started, true) {
            return;
        }
        let mut world = match ports.fork(&format!("overlap-{}", real::slug(&next))) {
            Ok(w) => w,
            Err(e) => {
                ev.note(&format!(
                    "overlap: {next} is not prepared in the background ({e}): it is merged and checked when its turn comes"
                ));
                return;
            }
        };
        let span = ev.start(
            Step::Overlap,
            &next,
            &format!(
                "prepare {next} on {}, the tip main will have if the branch before it lands, while that branch is tested",
                short(head)
            ),
        );
        let (mut ev2, b, m) = (ev.clone(), next.clone(), head.to_string());
        match std::thread::Builder::new().name(format!("land-overlap-{next}")).spawn(move || {
            let r = prepare_job(&mut *world, &mut ev2, &b, &m);
            let left = world.leftover_worktree();
            (r, left)
        }) {
            Ok(handle) => {
                self.running = Some(Running {
                    branch: next,
                    main: head.to_string(),
                    span,
                    handle,
                });
            }
            Err(e) => ev.end(
                span,
                Outcome::NotMeasured,
                &format!("the thread could not start ({e}): {next} is prepared when its turn comes"),
            ),
        }
    }

    /// Waits for the preparation (if one runs) and returns it when the branch before it landed exactly at the commit it merged. Anything
    /// else drops it, with the reason in an event: the next branch is then merged again onto the real main.
    pub fn finish(&mut self, ev: &mut Events, ended: &Ended) -> Option<Prepared> {
        let r = self.running.take()?;
        ev.note(&format!("overlap: waiting for the preparation of {} to end", r.branch));
        let (res, left) = match r.handle.join() {
            Ok(done) => done,
            // conformance: dropped-error — what a panic carries has no text to show; its message stands in the error output already
            Err(_) => {
                ev.end(
                    r.span,
                    Outcome::NotMeasured,
                    "the preparation thread panicked: dropped; the branch is merged when its turn comes",
                );
                return None;
            }
        };
        // What a dropped preparation leaves: its landing worktree, clean, reused by the branch's next landing.
        let left = left.map_or(String::new(), |w| {
            format!("; its landing worktree {w} stays (clean, reused when the branch is landed; remove it with `./dev worktree drop {w}`)")
        });
        match res {
            Err(s) => {
                let outcome = match s.kind {
                    StopKind::NotMeasured => Outcome::NotMeasured,
                    StopKind::Skipped => Outcome::Skipped,
                    StopKind::Red | StopKind::Refused => Outcome::Failed,
                };
                ev.end(
                    r.span,
                    outcome,
                    &format!(
                        "{} at {}: {}; dropped, the branch is merged and checked again when its turn comes{left}",
                        s.kind.word(),
                        s.step,
                        s.why
                    ),
                );
                None
            }
            Ok(None) => {
                ev.end(
                    r.span,
                    Outcome::Ok,
                    &format!("nothing to prepare: {} already holds {} or is in it", r.branch, short(&r.main)),
                );
                None
            }
            Ok(Some(p)) => match ended {
                Ended::Landed { sha, .. } if *sha == p.main => {
                    ev.end(
                        r.span,
                        Outcome::Ok,
                        &format!(
                            "ready: {} merged into {} gives {}; the branch before landed at {}",
                            short(&p.main),
                            r.branch,
                            short(&p.head),
                            short(sha)
                        ),
                    );
                    Some(p)
                }
                Ended::Landed { sha, .. } => {
                    ev.end(
                        r.span,
                        Outcome::Skipped,
                        &format!(
                            "dropped: the branch before landed {}, not the {} it merged; {} is merged again onto the real main{left}",
                            short(sha),
                            short(&p.main),
                            r.branch
                        ),
                    );
                    None
                }
                other => {
                    let why = match other {
                        Ended::Stopped { kind, .. } => format!("was stopped ({})", kind.word()),
                        Ended::Skipped { .. } => "was skipped".to_string(),
                        _ => "did not land".to_string(),
                    };
                    ev.end(
                        r.span,
                        Outcome::Skipped,
                        &format!(
                            "dropped: the branch before it {why}, so main did not move to {}; {} is merged again onto the real main{left}",
                            short(&p.main),
                            r.branch
                        ),
                    );
                    None
                }
            },
        }
    }
}

/// A queue that ends early (a stop, a panic) never leaves the preparation running: its thread is joined (nothing it made is pushed).
impl Drop for Overlap {
    fn drop(&mut self) {
        if let Some(r) = self.running.take() {
            let next = r.branch;
            if r.handle.join().is_err() {
                eprintln!("::warning::land: the preparation of {next} panicked, and the queue ends");
            }
        }
    }
}

/// The landing verdict of `head`, as one step.
fn verdict(ports: &mut dyn Ports, ev: &mut Events, branch: &str, head: &str) -> Result<CiState, Stop> {
    let what = format!("the landing verdict of {}", short(head));
    traced(ports, ev, Step::Verdict, branch, &what, |p| {
        let s = p.ci_state(head);
        let detail = format!("{s:?}");
        Ok((s, detail))
    })
}

/// Starts the one full run of `head`; `why` there is none that counts yet.
fn dispatch_full(ports: &mut dyn Ports, ev: &mut Events, branch: &str, head: &str, why: &str) -> Result<u64, Stop> {
    ev.note(&format!(
        "no counting run of {} ({why}): dispatching one full ci.yml run",
        short(head)
    ));
    let what = format!("ci dispatch ci.yml --ref {branch}");
    let run = traced(ports, ev, Step::Dispatch, branch, &what, |p| {
        p.dispatch(branch, head)
            .map(|r| (r, format!("run {r}")))
            .map_err(no_run(Step::Dispatch, branch))
    })?;
    ev.ci_run(branch);
    Ok(run)
}

/// Step 3: the counting run of `head`, reused, waited on or dispatched once, with one rerun of infrastructure faults. `dispatched`: the run
/// that this landing has started already.
fn counting_run(ports: &mut dyn Ports, ev: &mut Events, branch: &str, head: &str, mut dispatched: Option<u64>) -> Result<u64, Stop> {
    let mut reran = false;
    let mut waited: Vec<u64> = Vec::new();
    for _ in 0..MAX_CI_LOOKS {
        match verdict(ports, ev, branch, head)? {
            CiState::Green { run } => {
                // The run that counts is named even when nothing had to wait for it: its page finds the landing by that.
                if !waited.contains(&run) {
                    let of = short(head);
                    let said = match dispatched == Some(run) {
                        true => format!("run {run}, which this landing started, is the counting green run of {of}"),
                        false => format!("reusing run {run}: it is the counting green run of {of} (no new run)"),
                    };
                    ev.run(branch, run, &said);
                }
                return Ok(run);
            }
            CiState::Running { run } => {
                if waited.contains(&run) && !reran {
                    return Err(stop(
                        Step::Wait,
                        StopKind::NotMeasured,
                        format!("run {run} still reads as running after its wait ended"),
                        format!("read run {run} by hand"),
                    ));
                }
                wait(ports, ev, branch, run, dispatched == Some(run))?;
                waited.push(run);
            }
            CiState::NoRun(why) => {
                if let Some(run) = dispatched {
                    return Err(stop(
                        Step::Verdict,
                        StopKind::NotMeasured,
                        format!(
                            "this landing has started run {run}, and the reader finds no counting run of {}: {why}",
                            short(head)
                        ),
                        format!("read run {run} by hand; do not dispatch again"),
                    ));
                }
                failed_only_round(ports, ev, branch, head)?;
                let run = dispatch_full(ports, ev, branch, head, &why)?;
                dispatched = Some(run);
                wait(ports, ev, branch, run, true)?;
                waited.push(run);
            }
            CiState::Red { run, reason } => match ports.faults(run) {
                Faults::Infra(seen) if !reran => {
                    ev.note(&format!(
                        "run {run} is red only on infrastructure faults ({}): rerunning its failed jobs once",
                        seen.join("; ")
                    ));
                    traced(
                        ports,
                        ev,
                        Step::Rerun,
                        branch,
                        &format!("rerun the failed jobs of run {run}"),
                        |p| p.rerun(run).map(|()| ((), String::new())).map_err(not_measured(Step::Rerun)),
                    )?;
                    reran = true;
                    wait(ports, ev, branch, run, dispatched == Some(run))?;
                    waited.push(run);
                }
                Faults::Infra(seen) => {
                    return Err(stop(
                        Step::Rerun,
                        StopKind::Red,
                        format!(
                            "run {run} is red again after its one rerun, on infrastructure faults: {}",
                            seen.join("; ")
                        ),
                        "report the infrastructure fault (ER-21); no second rerun",
                    ));
                }
                Faults::Real { job, error, url } => {
                    return Err(stop(
                        Step::Verdict,
                        StopKind::Red,
                        format!("run {run} is red: {job}: {error} ({url})"),
                        "the branch's author fixes it locally and pushes once; nothing was pushed to main",
                    ));
                }
                Faults::Unreadable(e) => {
                    return Err(stop(
                        Step::Verdict,
                        StopKind::NotMeasured,
                        format!("run {run} is red ({reason}) and its failed jobs could not be read: {e}"),
                        format!("read run {run} by hand"),
                    ));
                }
            },
            CiState::NotMeasured(why) => {
                return Err(stop(
                    Step::Verdict,
                    StopKind::NotMeasured,
                    why,
                    "the runs could not be read: fix the cause, then run `./dev land` again",
                ));
            }
        }
    }
    Err(stop(
        Step::Verdict,
        StopKind::NotMeasured,
        format!("no verdict after {MAX_CI_LOOKS} looks"),
        "read the runs of the head by hand",
    ))
}

/// User decision 759: when the branch's last full run is red, the new head's failed-only round goes first; only a green round lets the
/// full run go (ER-8: it stays required). A red round stops with its first error; one whose failed jobs are all infrastructure faults is
/// rerun once, as a full run is. No round when the head differs from the red run's commit only by merges of main: nothing of the branch's
/// own changed, so the full run goes at once (ER-10's failed-first is for a fix).
fn failed_only_round(ports: &mut dyn Ports, ev: &mut Events, branch: &str, head: &str) -> Result<(), Stop> {
    let Some(red) = round_due(ports, ev, branch, head)? else {
        return Ok(());
    };
    let round = traced(
        ports,
        ev,
        Step::Round,
        branch,
        &format!("ci dispatch ci.yml --ref {branch} --input since_run={red}"),
        |p| {
            p.dispatch_round(branch, head, red)
                .map(|r| (r, format!("round {r}")))
                .map_err(no_run(Step::Round, branch))
        },
    )?;
    ev.ci_run(branch);
    let mut reran = false;
    loop {
        wait(ports, ev, branch, round, true)?;
        if ports.run_green(round).map_err(not_measured(Step::Round))? {
            ev.note(&format!("failed-only round {round} is green: the full run follows"));
            return Ok(());
        }
        match ports.faults(round) {
            Faults::Infra(seen) if !reran => {
                ev.note(&format!(
                    "round {round} is red only on infrastructure faults ({}): rerunning once",
                    seen.join("; ")
                ));
                traced(
                    ports,
                    ev,
                    Step::Rerun,
                    branch,
                    &format!("rerun the failed jobs of round {round}"),
                    |p| p.rerun(round).map(|()| ((), String::new())).map_err(not_measured(Step::Rerun)),
                )?;
                reran = true;
            }
            Faults::Infra(seen) => {
                return Err(stop(
                    Step::Round,
                    StopKind::Red,
                    format!(
                        "round {round} is red again after its one rerun, on infrastructure faults: {}",
                        seen.join("; ")
                    ),
                    "report the infrastructure fault (ER-21); no second rerun",
                ));
            }
            Faults::Real { job, error, url } => {
                return Err(stop(
                    Step::Round,
                    StopKind::Red,
                    format!("failed-only round {round} (of red run {red}) is red: {job}: {error} ({url})"),
                    "the fix did not hold: the branch's author fixes it locally and pushes once; no full run was dispatched",
                ));
            }
            Faults::Unreadable(e) => {
                return Err(stop(
                    Step::Round,
                    StopKind::NotMeasured,
                    format!("round {round} is not green and its failed jobs could not be read: {e}"),
                    format!("read run {round} by hand"),
                ));
            }
        }
    }
}

/// The red run whose failed jobs go first ([`failed_only_round`]); `None` when the full run may go at once.
fn round_due(ports: &mut dyn Ports, ev: &mut Events, branch: &str, head: &str) -> Result<Option<u64>, Stop> {
    let due = traced(
        ports,
        ev,
        Step::Round,
        branch,
        "is a failed-only round due (the last full run red)?",
        |p| {
            p.failed_first(branch, head)
                .map(|d| {
                    let detail = d.as_ref().map_or("no: the last full run is green, or there is none".into(), |r| {
                        format!("yes: run {} is red (the full red run tested {})", r.run, short(&r.head))
                    });
                    (d, detail)
                })
                .map_err(not_measured(Step::Round))
        },
    )?;
    let Some(due) = due else { return Ok(None) };
    let only_main = traced(
        ports,
        ev,
        Step::Round,
        branch,
        &format!("does {} differ from {} only by merges of main?", short(head), short(&due.head)),
        |p| {
            p.only_main_merges(&due.head, head)
                .map(|b| {
                    (
                        b,
                        if b {
                            "yes".into()
                        } else {
                            "no: the branch changed something of its own".into()
                        },
                    )
                })
                .map_err(not_measured(Step::Round))
        },
    )?;
    if only_main {
        ev.note(&format!(
            "{} differs from {} (red run {}) only by merges of main: no failed-only round, the full run goes at once",
            short(head),
            short(&due.head),
            due.run
        ));
        return Ok(None);
    }
    Ok(Some(due.run))
}

/// Waits for `run` to end. At its first real red the landing stops at once, and with it the run when this landing started it (`mine`).
fn wait(ports: &mut dyn Ports, ev: &mut Events, branch: &str, run: u64, mine: bool) -> Result<(), Stop> {
    // The run id as a field of its own: `./dev runs open` finds the landing that waited on a run by it.
    ev.run(branch, run, &format!("waits on run {run}"));
    let next = format!(
        "run `./dev land {branch}` again: it finds run {run} and waits on it while it runs, or reuses it when it is green (never a second run); or read it with `./dev wait --ci-run {run} --to-end --max <duration>`"
    );
    // How long that may take is the landing's own `--max`: a server that is away is waited out until then.
    let left = ports.wait_budget();
    let waited = traced(ports, ev, Step::Wait, branch, &format!("wait --ci-run {run}"), |p| {
        p.wait(run, Until::FirstRed, left)
            .map(|w| {
                let said = match &w {
                    RunWait::Ended => format!("run {run} ended"),
                    RunWait::FirstRed(red) => red.line(),
                };
                (w, said)
            })
            .map_err(|e| stop(Step::Wait, StopKind::NotMeasured, e, next.clone()))
    })?;
    match waited {
        RunWait::Ended => Ok(()),
        RunWait::FirstRed(red) => {
            let red = stop(
                Step::Wait,
                StopKind::Red,
                red.line(),
                format!(
                    "the branch's author fixes it locally and pushes once; nothing was pushed to main. When the code was not at fault: `./dev land {branch}` starts a new run of the same commit"
                ),
            );
            Err(stop_run(ports, ev, branch, run, mine, red))
        }
    }
}

/// How long a cancelled run may take to end: its running jobs are ended in seconds, and the run's page comes after them.
// clock: matter — the landing has stopped already; this only says whether the run has too
const AFTER_CANCEL: Duration = Duration::from_secs(300);

/// Stops the run of a landing that stops at a real red, and says what became of it. A run that somebody else started is left alone and named.
fn stop_run(ports: &mut dyn Ports, ev: &mut Events, branch: &str, run: u64, mine: bool, red: Stop) -> Stop {
    if !mine {
        return Stop {
            why: format!("{}\nrun {run} goes on: this landing did not start it", red.why),
            ..red
        };
    }
    let stopped = cancel_started(ports, ev, branch, Beside::Ours(run), red);
    let ended = traced(
        ports,
        ev,
        Step::Wait,
        branch,
        &format!("wait for the end of the cancelled run {run}"),
        |p| {
            p.wait(run, Until::End, AFTER_CANCEL)
                .map(|_| ((), format!("run {run} ended")))
                .map_err(not_measured(Step::Wait))
        },
    );
    match ended {
        Ok(()) => stopped,
        Err(why) => Stop {
            why: format!("{}\nwhether run {run} has ended is not known: {}", stopped.why, why.why),
            next: format!("look with `./dev wait --ci-run {run} --to-end --max 10m`; {}", stopped.next),
            ..stopped
        },
    }
}

/// Step 4: rule 54 once, with its gates decided first.
fn rule54(ports: &mut dyn Ports, ev: &mut Events, branch: &str, head: &str, run: u64) -> Result<(), Stop> {
    let gates = traced(
        ports,
        ev,
        Step::Rule54Gates,
        branch,
        &format!("rule 54's gates from what run {run} tested"),
        |p| {
            p.rule54_gates(branch, head, run)
                .map(|g| (g, format!("{g:?}")))
                .map_err(not_measured(Step::Rule54Gates))
        },
    )?;
    traced(
        ports,
        ev,
        Step::Rule54,
        branch,
        &format!("ci rule54 --train {branch} (gates {gates:?})"),
        |p| match p.rule54(branch, head, gates) {
            Rule54::Held(lines) => Ok(((), lines)),
            Rule54::Red(lines) => Err(stop(
                Step::Rule54,
                StopKind::Red,
                lines,
                "a release run is red: the branch's author fixes it; nothing was pushed to main",
            )),
            Rule54::PerhapsSent(why) => Err(stop(
                Step::Rule54,
                StopKind::NotMeasured,
                why,
                format!(
                    "don't dispatch or land again yet: look on the server's Actions page for the run with the dispatch id above in its title. When it is there, wait until it ends: `./dev land {branch}` starts another one. When it is not there although the server answers well, run `./dev land {branch}` again"
                ),
            )),
            Rule54::NotMeasured(why) => Err(stop(
                Step::Rule54,
                StopKind::NotMeasured,
                why,
                "rule 54 measured nothing: read why, then run `./dev land` again (its record is kept per tip)",
            )),
        },
    )
}

/// A dry run of one branch: read-only steps only, and the plan of the rest.
pub fn plan_one(ports: &mut dyn Ports, ev: &mut Events, branch: &str, place: usize) -> Ended {
    let mut lines = Vec::new();
    let main = match ports.fetch() {
        Ok(m) => m,
        Err(e) => {
            lines.push(format!("fetch: not measured: {e}"));
            return Ended::Planned {
                branch: branch.into(),
                lines,
            };
        }
    };
    let head = match ports.head(branch) {
        Ok(h) => h,
        Err(e) => {
            lines.push(format!("head: not measured: {e}"));
            return Ended::Planned {
                branch: branch.into(),
                lines,
            };
        }
    };
    if place > 0 {
        lines.push(format!(
            "after the {place} branch(es) before it land, main moves: while the one before it is tested it is prepared on that tip (merge, merge check, fast push check; nothing pushed, overlap, decision 788 a); once that one has landed at that exact commit the prepared merge is pushed and the branch gets its run, otherwise it merges the real main again"
        ));
    }
    match ports.holds(&main, &head) {
        Ok(true) => {
            lines.push(format!(
                "head {} is already in main {}: nothing to land",
                short(&head),
                short(&main)
            ));
            return Ended::Planned {
                branch: branch.into(),
                lines,
            };
        }
        Ok(false) => {}
        Err(e) => lines.push(format!("whether it is in main already: not measured: {e}")),
    }
    match ports.holds(&head, &main) {
        Ok(true) => {
            lines.push(format!("head {} holds main {}: no merge", short(&head), short(&main)));
            lines.push(match ports.ci_state(&head) {
                CiState::Green { run } => format!("verdict: reuse run {run} (green on the exact head)"),
                CiState::Running { run } => format!("verdict: wait on run {run}, still going"),
                CiState::Red { run, reason } => {
                    format!("verdict: run {run} is red ({reason}): it would stop here, or rerun once if only infra")
                }
                CiState::NoRun(why) => match ports
                    .failed_first(branch, &head)
                    .and_then(|due| due.map(|due| Ok((ports.only_main_merges(&due.head, &head)?, due))).transpose())
                {
                    Ok(Some((true, due))) => format!(
                        "verdict: none ({why}); the last full run {} is red but the head differs from it only by merges of main: one full ci.yml run, no failed-only round",
                        due.run
                    ),
                    Ok(Some((false, due))) => format!(
                        "verdict: none ({why}); the last full run {} is red: a failed-only round (since_run={}) first, then one full ci.yml run",
                        due.run, due.run
                    ),
                    Ok(None) => format!("verdict: none ({why}): dispatch one full ci.yml run and wait; the push check runs beside it, or before it when land adds a commit"),
                    Err(e) => format!("verdict: none ({why}); whether a failed-only round comes first is not known: {e}"),
                },
                CiState::NotMeasured(why) => format!("verdict: not measured ({why})"),
            });
        }
        Ok(false) => {
            lines.push(format!(
                "head {} lacks main {}: merge it, merge check, push check with main's tool (the fast rows: the host tests are left to the landing CI run, ER-8), push the branch",
                short(&head),
                short(&main)
            ));
            lines.push("verdict: the merge is a new head: dispatch one full ci.yml run and wait".into());
        }
        Err(e) => lines.push(format!("holds main: not measured: {e}")),
    }
    lines.push("rule 54: gates decided from the counting run's tested apps, then one run".into());
    lines.push("landing-held, then a fast-forward push of main, confirmed with ls-remote".into());
    lines.push("then: fix items of the counting run, worktree clean --landed, the leftover refs listed".into());
    lines.extend(
        ports
            .front_there()
            .map(|dir| format!("then: the installed `run` in {} and the command rules are renewed", dir.display())),
    );
    for l in &lines {
        ev.note(&format!("plan {branch}: {l}"));
    }
    Ended::Planned {
        branch: branch.into(),
        lines,
    }
}
