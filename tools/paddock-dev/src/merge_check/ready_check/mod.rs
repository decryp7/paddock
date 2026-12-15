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
//! `check --pre-push`, whose heavy rows wait for their slot in throttle's queue, which admits by load and memory. So the lanes bound the
//! checkouts and merges in flight, not the CPU; the rows' own parallelism is throttle's. The refs and the base are read once for all
//! branches ([`Spawns`]); each branch costs a fixed number of git starts of its own, plus the worktree tool's.

pub mod scratch;
#[cfg(test)]
mod tests;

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

/// The most branches checked at once. Each lane holds one scratch checkout and one waiting or running `check --pre-push`; throttle
/// admits the heavy rows by load and memory, so this bounds disk and merges, not CPU (ER-48). A setting of the tool, not a measured limit.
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

/// The line said before a run starts when `GITEA_TOKEN` is not set (train bk: three branches read "not measured (run null)" because the
/// trial reader answers `not-measured` without it): every branch that reaches a release app is then not measured, and a trial cannot be
/// dispatched either.
pub fn token_warning(token: Option<&str>) -> Option<String> {
    if token.is_some_and(|t| !t.is_empty()) {
        return None;
    }
    Some("::warning::merge ready-check: GITEA_TOKEN is not set, so no trial can be read or dispatched: every branch that reaches a release app will be not measured. Next step: source the token (the shell profile that sets it) and run this again.".to_string())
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

/// The branch names of a list file: the first word of each line; blank lines and `#` comments are skipped.
pub fn parse_list(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split_whitespace().next())
        .map(str::to_string)
        .collect()
}

/// Runs the check on the repository of `root` (default: the current one) and prints one line per branch.
pub fn command(root: Option<&Path>, opts: &Options) -> Result<Report, CliError> {
    let mut names = opts.branches.to_vec();
    if let Some(file) = opts.list {
        let text = std::fs::read_to_string(file).map_err(|e| {
            CliError::usage(format!("The list {} cannot be read: {e}.", file.display())).with_hint("Give a file with one branch per line.")
        })?;
        names.extend(parse_list(&text));
    }
    let mut seen = std::collections::HashSet::new();
    names.retain(|n| seen.insert(n.clone()));
    if names.is_empty() {
        return Err(CliError::usage("merge ready-check needs at least one branch.")
            .with_hint("Name the queued branches, or pass --list <file> with one per line."));
    }
    let stop = Arc::new(AtomicBool::new(false));
    crate::stop_signals::stop_on_signals(&stop);
    let lane_wait = crate::wait::parse_duration(opts.max)
        .map_err(|e| CliError::usage(format!("--max {:?} is not a duration: {e}.", opts.max)).with_hint("Give one such as 30m or 2h."))?;
    let rows = static_rows::RealIn(opts.priority);
    let starter = RealStarter { max: opts.trial_max };
    let say = |l: &str| eprintln!("{l}");
    // The dev-targets folder through its one resolver: where the lanes' kept build folders are found to be capped. Unknown: only the
    // folders inside the lanes are capped, and the run says so.
    let repo_root = crate::repo_root::repo_root(root)?;
    let dev_targets = match crate::places::dev_targets(&repo_root, &|n| std::env::var(n).ok()) {
        Ok(d) => Some(d),
        Err(e) => {
            say(&format!(
                "::warning::merge ready-check: the dev-targets folder is unknown ({}), so the lanes' build folders outside their checkouts are not capped",
                e.message
            ));
            None
        }
    };
    if let Some(w) = token_warning(std::env::var("GITEA_TOKEN").ok().as_deref()) {
        say(&w);
    }
    run_with(
        root,
        &names,
        opts.base,
        &rows,
        &member_rule54::Real,
        &sync_member::RealReady,
        MAX_LANES,
        &stop,
        &Extras {
            starter: Some(&starter),
            lane_wait,
            poll: Duration::from_secs(5),
            heartbeat: Duration::from_secs(60),
            say: &say,
            cap: scratch::CAP_BYTES,
            dev_targets: dev_targets.as_deref(),
        },
    )
    .map(|(report, _)| report)
    .map(|mut report| {
        // The train's cut-off (user decision 423): the finished branches no train named are offered, the stale ones get a keep-or-drop line.
        // Read once, after the run; a list that cannot be read is said, never skipped silently (ER-33). Branches named on this run are
        // already offered.
        let at = |names: &[String]| {
            let real = branches_open::Real {
                root: &repo_root,
                trials: false,
                records: opts.records,
            };
            branches_open::open_branches(&real, opts.base, crate::worktree::note::now_secs(), false)
                .map(|o| o.into_iter().filter(|b| !names.contains(&b.name)).collect::<Vec<_>>())
        };
        match at(&names) {
            Ok(open) => {
                let lines = branches_open::cutoff_lines(&open);
                if !lines.is_empty() {
                    report.text.push_str("\nOpen branches no train has (`./dev branches open`):\n");
                    report.text.push_str(&lines.join("\n"));
                }
                if let Value::Object(o) = &mut report.data {
                    o.insert(
                        "openBranches".into(),
                        json!(open.iter().map(branches_open::line).collect::<Vec<_>>()),
                    );
                }
            }
            Err(e) => report
                .text
                .push_str(&format!("\n::warning::merge ready-check: the open branches NOT MEASURED: {e}")),
        }
        report
    })
}

/// [`run_with`] with no starter, no wait and no lines: the behaviour before decisions 386 and 387.
// `rows`, `look` and `ready` are the three seams the tests replace (the static rows, the rule 54 reader, the readiness step).
#[allow(clippy::too_many_arguments)]
#[cfg(test)]
fn run(
    root: Option<&Path>,
    names: &[String],
    base: &str,
    rows: &(dyn StaticGates + Sync),
    look: &(dyn Look + Sync),
    ready: &(dyn Readiness + Sync),
    lanes: usize,
    stop: &AtomicBool,
) -> Result<(Report, Spawns), CliError> {
    run_with(root, names, base, rows, look, ready, lanes, stop, &Extras::quiet())
}

/// The refs and the base are read once; the branches run in `lanes` threads (each waits for a free lane at most `extras.lane_wait`),
/// say their result line as they end and a heartbeat while they are in their rows; the branches that need their apps-on trial then get
/// it dispatched, one after another (the runner takes one run at a time); the answer is in the order of `names`.
#[allow(clippy::too_many_arguments)]
fn run_with(
    root: Option<&Path>,
    names: &[String],
    base: &str,
    rows: &(dyn StaticGates + Sync),
    look: &(dyn Look + Sync),
    ready: &(dyn Readiness + Sync),
    lanes: usize,
    stop: &AtomicBool,
    extras: &Extras<'_>,
) -> Result<(Report, Spawns), CliError> {
    let root = crate::repo_root::repo_root(root)?;
    let step = |why: String, next: &str| CliError::failure(format!("::error::merge ready-check: {why}. Next step: {next}"));
    let repo = Repo::discover(&root).map_err(|e| step(e.to_string(), "run it inside the repository"))?;
    let worktrees = ops::resolve_root(&repo, None, &|n| std::env::var(n).ok())
        .map_err(|e| step(e.message, "set the worktree root (`git config paddock.worktreeRoot <folder>`)"))?;
    let shared = Git::new(&root);
    let base_sha = shared
        .text(&["rev-parse", "--verify", "--quiet", &format!("{base}^{{commit}}")])
        .map(|t| t.trim().to_string())
        .map_err(|e| {
            step(
                e.explain(&format!("the base {base} is not a commit here")),
                "run `git fetch origin`, or name another --base",
            )
        })?;
    // One read of every branch: the names are looked up here, not asked of git one by one (rule 85), through the one resolver of a
    // member's commit (decision 364: origin's pushed head, never a local copy).
    let refs = super::member_commit::read_refs(&shared).map_err(|e| step(e, "run `git status` to see what is wrong with the clone"))?;
    let spawns_shared = shared.starts();

    let cx = Cx {
        repo: &repo,
        worktrees: &worktrees,
        base_sha: &base_sha,
        rows,
        look,
        root: &root,
        ready,
        stop,
        extras,
        base,
        in_rows: Mutex::new(Vec::new()),
        last_said: Mutex::new(Instant::now()),
        note: format!("branches: {}", names.join(", ")),
    };
    let resolved: Vec<Result<super::member_commit::Resolved, super::member_commit::Unresolved>> =
        names.iter().map(|n| super::member_commit::resolve_in(&refs, n)).collect();
    let work: Vec<(
        usize,
        &String,
        &Result<super::member_commit::Resolved, super::member_commit::Unresolved>,
    )> = names.iter().zip(&resolved).enumerate().map(|(i, (n, r))| (i, n, r)).collect();
    let slots: Mutex<Vec<Option<(Item, usize)>>> = Mutex::new(vec![None; names.len()]);
    let no_lane: Mutex<Option<String>> = Mutex::new(None);
    let next = AtomicUsize::new(0);
    let finished = AtomicBool::new(false);
    let lane_threads = lanes.clamp(1, MAX_LANES.min(names.len().max(1)));
    let ended = AtomicUsize::new(0);
    std::thread::scope(|s| {
        // The heartbeat: while a branch is in its rows (queued for a slot or running) the run says so, so a queue with no end is seen.
        s.spawn(|| heartbeat(&cx, &finished, names.len(), &next));
        for _ in 0..lane_threads {
            s.spawn(|| {
                // One lane per thread, held for the thread's whole life: the lock is taken before the first branch and kept until the last.
                let lane = match claim_wait(&cx) {
                    Ok(l) => l,
                    Err(why) => {
                        if let Ok(mut first) = no_lane.lock() {
                            first.get_or_insert(why);
                        }
                        if ended.fetch_add(1, Ordering::SeqCst) + 1 == lane_threads {
                            finished.store(true, Ordering::SeqCst);
                        }
                        return;
                    }
                };
                loop {
                    let at = next.fetch_add(1, Ordering::SeqCst);
                    let Some((i, name, resolved)) = work.get(at).copied() else { break };
                    cx.begin(name);
                    let done = branch(&cx, &lane, i, name, resolved);
                    cx.end(name);
                    (extras.say)(&format!("merge ready-check: {}  {}", name, done.0.verdict.line(base)));
                    if let Ok(mut all) = slots.lock() {
                        all[i] = Some(done);
                    }
                }
                // The lane is done and still ours: its build folders are cut to their cap before the lock goes (user decision 368).
                for line in lane.cap_builds(extras.cap, extras.dev_targets) {
                    (extras.say)(&line);
                }
                if ended.fetch_add(1, Ordering::SeqCst) + 1 == lane_threads {
                    finished.store(true, Ordering::SeqCst);
                }
            });
        }
    });
    let done = slots.into_inner().unwrap_or_default();
    let unreached = no_lane
        .into_inner()
        .ok()
        .flatten()
        .unwrap_or_else(|| "the branch was not reached".into());
    let mut spawns = Spawns {
        shared: spawns_shared,
        per_branch: Vec::new(),
    };
    let mut items: Vec<Item> = names
        .iter()
        .zip(done)
        .map(|(name, d)| {
            let (item, starts) = d.unwrap_or_else(|| {
                (
                    Item {
                        branch: name.clone(),
                        sha: None,
                        stale_local: None,
                        verdict: Verdict::NotMeasured { why: unreached.clone() },
                        start_trial: None,
                    },
                    0,
                )
            });
            spawns.per_branch.push(starts);
            item
        })
        .collect();
    start_trials(&cx, &mut items);
    Ok((report(&items, base, &base_sha, stop.load(Ordering::SeqCst), &spawns), spawns))
}

/// Decision 387: each branch that reaches a release app and has no trial of its head at all gets its apps-on trial dispatched, through
/// the starter (the function `merge sync-member` dispatches through), one after another; the verdict is then `waiting: trial <id>`. A
/// dispatch that failed is `not measured` with its cause and the command. Never `ok`: the trial is not green yet.
fn start_trials(cx: &Cx, items: &mut [Item]) {
    let Some(starter) = cx.extras.starter else { return };
    // per-item: one dispatch per branch and workflow with no trial of its head (the runner takes one run at a time, so they cannot batch)
    for item in items.iter_mut() {
        let Some(starts) = item.start_trial.take() else { continue };
        if cx.stop.load(Ordering::SeqCst) {
            break;
        }
        let mut started = Vec::new();
        let mut failed = None;
        for (workflow, apps) in &starts {
            match starter.start(cx.root, &item.branch, workflow, apps) {
                Ok(id) => started.push(format!("trial {id} ({} switched on)", apps.join(", "))),
                Err(why) => {
                    failed = Some(format!(
                        "{}: the trial was NOT dispatched: {}. Next: {}",
                        Reach::needed_line(apps, "no trial of this head ran with them switched on"),
                        why.trim(),
                        member_rule54::trial_command_in(workflow, &item.branch, apps)
                    ));
                    break;
                }
            }
        }
        item.verdict = match failed {
            Some(why) => not_measured(why),
            None => not_measured(format!(
                "waiting: {}; read it with `./dev ci trial-verdict --branch {} --member-sha <head>` or run this again once it ends",
                started.join(", "),
                item.branch
            )),
        };
        (cx.extras.say)(&format!("merge ready-check: {}  {}", item.branch, item.verdict.line(cx.base)));
    }
}

/// Says, every `heartbeat`, which branches are in their rows and for how long (queued for a slot counts: the row's own queue is inside).
fn heartbeat(cx: &Cx, finished: &AtomicBool, total: usize, next: &AtomicUsize) {
    let mut since = Instant::now();
    while !finished.load(Ordering::SeqCst) {
        std::thread::sleep(cx.extras.poll.min(cx.extras.heartbeat).max(Duration::from_millis(1)));
        if since.elapsed() < cx.extras.heartbeat {
            continue;
        }
        since = Instant::now();
        let busy: Vec<String> = cx
            .in_rows
            .lock()
            .map(|v| v.iter().map(|(n, t)| format!("{n} ({}s)", t.elapsed().as_secs())).collect())
            .unwrap_or_default();
        if !busy.is_empty() {
            (cx.extras.say)(&format!(
                "merge ready-check: still checking {} ({} of {total} started; rows may be queued for a slot)",
                busy.join(", "),
                next.load(Ordering::SeqCst).min(total)
            ));
        }
    }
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

/// The first lane no other run holds, if any (`Ok(None)`: every one is held); an error says why a lane could not be taken at all.
fn claim_any(cx: &Cx) -> Result<Option<Lane>, String> {
    // per-item: one lock attempt per lane index (at most MAX_LANES), each a file open and a try-lock, not a process
    for k in 0..MAX_LANES {
        if let Some(lane) = Lane::claim(cx.repo, cx.worktrees, k, cx.base_sha, &cx.note)? {
            return Ok(Some(lane));
        }
    }
    Ok(None)
}

/// A lane, waiting for one at most `lane_wait` when every one is held by another run (decision 386: a second ready-check queues instead
/// of returning `not measured` at once). While it waits it says, once per heartbeat, whose lanes it is behind.
fn claim_wait(cx: &Cx) -> Result<Lane, String> {
    let began = Instant::now();
    loop {
        if let Some(lane) = claim_any(cx)? {
            return Ok(lane);
        }
        let waited = began.elapsed();
        if waited >= cx.extras.lane_wait || cx.stop.load(Ordering::SeqCst) {
            return Err(format!(
                "every one of the {MAX_LANES} lanes is held by another `merge ready-check` run (waited {}s of --max {}s); run it again when that one has ended, or with a longer --max{}",
                waited.as_secs(),
                cx.extras.lane_wait.as_secs(),
                holders(cx).map_or(String::new(), |h| format!(" (held by {h})"))
            ));
        }
        let say_now = cx.last_said.lock().map(|mut t| {
            let due = t.elapsed() >= cx.extras.heartbeat || waited < cx.extras.poll;
            if due {
                *t = Instant::now();
            }
            due
        });
        if say_now.unwrap_or(false) {
            (cx.extras.say)(&format!(
                "merge ready-check: waiting for a free lane ({}s of --max {}s): all {MAX_LANES} are held by {}",
                waited.as_secs(),
                cx.extras.lane_wait.as_secs(),
                holders(cx).unwrap_or_else(|| "another run (it wrote no note)".into())
            ));
        }
        std::thread::sleep(
            cx.extras
                .poll
                .min(cx.extras.lane_wait.saturating_sub(waited))
                .max(Duration::from_millis(1)),
        );
    }
}

/// The holders of the lanes, each named once (`ready-check pid <pid> (branches: ...)`), as they wrote it.
fn holders(cx: &Cx) -> Option<String> {
    let mut names: Vec<String> = (0..MAX_LANES).filter_map(|k| scratch::holder(cx.repo, k)).collect();
    names.dedup();
    if names.is_empty() { None } else { Some(names.join("; ")) }
}

/// One branch, contained: a panic in it is that branch's `not measured`, not the command's, and the lane (reset before its next
/// branch) is still ours.
fn branch(
    cx: &Cx,
    lane: &Lane,
    _n: usize,
    name: &str,
    resolved: &Result<super::member_commit::Resolved, super::member_commit::Unresolved>,
) -> (Item, usize) {
    let item = |verdict: Verdict| Item {
        branch: name.to_string(),
        sha: resolved.as_ref().ok().map(|r| r.sha.clone()),
        stale_local: resolved.as_ref().ok().and_then(|r| r.stale_local.clone()),
        verdict,
        start_trial: None,
    };
    let sha = match resolved {
        Ok(r) => &r.sha,
        Err(why) => return (item(Verdict::NotMeasured { why: why.0.clone() }), 0),
    };
    if cx.stop.load(Ordering::SeqCst) {
        return (
            item(Verdict::NotMeasured {
                why: "stopped before it was reached".into(),
            }),
            0,
        );
    }
    let starts = AtomicUsize::new(0);
    let ran = catch_unwind(AssertUnwindSafe(|| rule54_of(cx, name, sha, check_branch(cx, lane, sha, &starts))));
    let starts = starts.load(Ordering::SeqCst);
    match ran {
        Ok((verdict, start_trial)) => (
            Item {
                start_trial,
                ..item(verdict)
            },
            starts,
        ),
        Err(panic) => {
            let what = panic
                .downcast_ref::<&str>()
                .map(|s| (*s).to_string())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "no message".into());
            (
                item(Verdict::NotMeasured {
                    why: format!("the check of this branch stopped on a bug of the tool: {what}"),
                }),
                starts,
            )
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

/// The reset, the merge, the rows, in the lane this thread holds.
fn check_branch(cx: &Cx, lane: &Lane, sha: &str, starts: &AtomicUsize) -> Verdict {
    let git = Git::new(lane.path());
    let verdict = match lane.reset(&git, cx.base_sha) {
        Ok(()) => merged_and_checked(cx, lane.path(), &git, sha),
        Err(why) => not_measured(why),
    };
    starts.fetch_add(git.starts(), Ordering::SeqCst);
    verdict
}

/// A branch that passed its rows, then rule 54 (user decision 340, 2026-12-09; ER-21, third instance: members reached the train with no
/// apps-on trial): when it reaches a release app through a shared crate or an inactive app and holds no green apps-on trial of its head
/// (`trial/<branch>`, read through the one trial reader), it is `not measured: rule54: needed (<apps>)` with the command that makes the trial,
/// never `ok`. A branch that conflicts or is red keeps that verdict.
///
/// With a starter (decision 387) a branch that has no trial of its head at all is handed back with the apps to start it for, and a
/// trial that is running is `waiting: trial <id>`; neither is `ok`. An app whose whole CI is its own workflow (Debrief) is its own part,
/// whose trial is that workflow's run on the branch (decision 405): started, waited for and read the same way.
fn rule54_of(cx: &Cx, name: &str, sha: &str, verdict: Verdict) -> (Verdict, Option<Starts>) {
    if !matches!(verdict, Verdict::Ok { already_in_base: false }) {
        return (verdict, None);
    }
    let parts = match cx.look.reach(cx.root, name, sha, &[cx.base_sha.to_string()]) {
        Ok(p) => p,
        Err(why) => {
            return (
                not_measured(format!("rule54: the apps the branch reaches could not be read: {why}")),
                None,
            );
        }
    };
    // One part per workflow whose trial covers some of the apps (decision 405): a red or unreadable one wins, then the ones to start,
    // then the running ones; only every part held or not applicable leaves the verdict as it was.
    let mut needed = None;
    let mut starts = Vec::new();
    let mut running = Vec::new();
    for member_rule54::Part { workflow, reach } in parts {
        match reach {
            Reach::Unstarted { apps, .. } if cx.extras.starter.is_some() => starts.push((workflow, apps)),
            Reach::Unstarted { apps, why, next } | Reach::Needed { apps, why, next } => {
                needed.get_or_insert_with(|| format!("{}. Next: {next}", Reach::needed_line(&apps, &why)));
            }
            Reach::Running { run, apps } => running.push(format!(
                "trial {} ({} switched on)",
                run.map_or("(its run is not named yet)".to_string(), |r| r.to_string()),
                apps.join(", ")
            )),
            Reach::NotApplicable | Reach::Held(_) => {}
        }
    }
    if let Some(why) = needed {
        return (not_measured(why), None);
    }
    if !starts.is_empty() {
        return (not_measured("waiting: its apps-on trial is about to be dispatched"), Some(starts));
    }
    if !running.is_empty() {
        return (
            not_measured(format!(
                "waiting: {} is still running; run this again once it ends",
                running.join(", ")
            )),
            None,
        );
    }
    (verdict, None)
}

fn not_measured(why: impl std::fmt::Display) -> Verdict {
    Verdict::NotMeasured { why: why.to_string() }
}

/// The merge and the rows, in the lane at `root` that `git` reads.
fn merged_and_checked(cx: &Cx, root: &Path, git: &Git, sha: &str) -> Verdict {
    let args: Vec<&str> = IDENT.iter().copied().chain(["merge", "--no-commit", "--no-ff", sha]).collect();
    let merged = match git.output(&args) {
        Ok(m) => m,
        Err(e) => return not_measured(format!("git merge did not run: {e}")),
    };
    if !merged.ok {
        // A conflict leaves unmerged paths; a refusal with none (unrelated histories, a bad object) is not a conflict.
        return match git.paths(&["diff", "--name-only", "--diff-filter=U", "-z"]) {
            Ok(paths) if !paths.is_empty() => Verdict::Conflict { paths },
            Ok(_) => not_measured(format!(
                "git merge failed without a conflict: {}",
                merged
                    .stderr
                    .lines()
                    .chain(merged.stdout.lines())
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("no message")
                    .trim()
            )),
            Err(e) => not_measured(format!("the conflicted paths could not be read: {e}")),
        };
    }
    match git.succeeds(&["rev-parse", "--quiet", "--verify", "MERGE_HEAD"]) {
        Ok(true) => {}
        Ok(false) => return Verdict::Ok { already_in_base: true },
        Err(e) => return not_measured(format!("the merge state could not be read: {e}")),
    }
    let subject = format!("ready-check: {} onto {}", short(sha), short(cx.base_sha));
    let commit: Vec<&str> = IDENT.iter().copied().chain(["commit", "-q", "-m", &subject]).collect();
    if let Err(e) = git.text(&commit) {
        return not_measured(format!("the test merge could not be committed: {e}"));
    }
    let fork = git
        .text(&["merge-base", cx.base_sha, sha])
        .map(|t| t.trim().to_string())
        .map_err(|e| e.to_string())
        .and_then(|t| {
            if t.is_empty() {
                Err("git printed no merge base".to_string())
            } else {
                Ok(t)
            }
        });
    // The merged tree is made ready before its rows read it, as `merge sync-member` does (ADR NEW-worktree-ready, WP-2; ER-45: a row
    // never prepares anything): the eager prerequisites and what the generators the branch's change makes due `need`. A tree that is not
    // ready is not measured, with the cause, and its rows are not run.
    let (lines, _, blocked) = sync_member::prepare(root, git, cx.base_sha, cx.ready);
    if let Some(blocked) = blocked {
        return not_measured(not_ready_why(&lines, &blocked));
    }
    let step = static_rows::interpret(cx.rows.run(root, cx.base_sha, &fork), short(cx.base_sha));
    verdict_of(&step)
}

/// Why a tree could not be made ready: the `::error::` lines the readiness step printed, else what it said of the rows.
fn not_ready_why(lines: &[String], blocked: &Step) -> String {
    let errors: Vec<&str> = lines.iter().filter_map(|l| l.strip_prefix("::error::")).collect();
    if errors.is_empty() {
        let why = blocked.data["why"].as_str().unwrap_or("the prerequisites are not ready");
        format!("the merged tree is not ready: {why}")
    } else {
        format!("the merged tree is not ready: {}", errors.join(" "))
    }
}

/// What the rows said, as the branch's verdict: a failed or broken row is red, the first one named; anything else that is not a pass
/// is not measured.
fn verdict_of(step: &Step) -> Verdict {
    let first = step.data["problems"].as_array().and_then(|p| p.first());
    let text = |v: Option<&serde_json::Value>, k: &str| v.and_then(|p| p.get(k)).and_then(|x| x.as_str()).map(str::to_string);
    match step.exit {
        Exit::Ok => Verdict::Ok { already_in_base: false },
        Exit::Findings | Exit::CheckBroken => Verdict::Red {
            row: text(first, "row").unwrap_or_else(|| "static rows".into()),
            cause: text(first, "cause").unwrap_or_else(|| "a static row failed without a cause in its answer".into()),
            log: text(first, "log"),
        },
        _ => not_measured(match (text(first, "row"), text(first, "cause")) {
            (Some(row), Some(cause)) => format!("{row}: {cause}"),
            _ => text(Some(&step.data), "why").unwrap_or_else(|| "the static rows did not run to an answer".into()),
        }),
    }
}

/// The lines, the JSON and the exit code.
fn report(items: &[Item], base: &str, base_sha: &str, stopped: bool, spawns: &Spawns) -> Report {
    let width = items.iter().map(|i| i.branch.chars().count()).max().unwrap_or(0);
    let mut text = vec![format!(
        "merge ready-check: {} branch(es) against {base} ({})",
        items.len(),
        short(base_sha)
    )];
    for i in items {
        // The branch's one line also names a differing local copy (decision 364): both commits and the fix.
        let stale = i.stale_local.as_ref().map_or(String::new(), |s| format!("; {s}"));
        text.push(format!("{:<width$}  {}{stale}", i.branch, i.verdict.line(base)));
    }
    let count = |f: &dyn Fn(&Verdict) -> bool| items.iter().filter(|i| f(&i.verdict)).count();
    let (conflicts, red, unmeasured) = (
        count(&|v| matches!(v, Verdict::Conflict { .. })),
        count(&|v| matches!(v, Verdict::Red { .. })),
        count(&|v| matches!(v, Verdict::NotMeasured { .. })),
    );
    let broke = items.len() - count(&Verdict::is_ok);
    let exit = if stopped {
        Exit::Interrupted
    } else if conflicts + red > 0 {
        Exit::Findings
    } else if unmeasured > 0 {
        Exit::NotMeasured
    } else {
        Exit::Ok
    };
    text.push(format!(
        "merge ready-check: {} ok, {conflicts} conflict, {red} red, {unmeasured} not measured",
        items.len() - broke
    ));
    if broke > 0 || stopped {
        text.push(format!(
            "::error::merge ready-check: {} of {} branch(es) are not ready{}. Next step: send each back to its author to merge {base} and re-run its member gate; a branch that is not measured is not a pass (run `git fetch origin`, then this again).",
            broke,
            items.len(),
            if stopped { " (stopped by a signal)" } else { "" }
        ));
    }
    let branches: Vec<_> = items
        .iter()
        .map(|i| {
            let mut o = json!({"branch": i.branch, "sha": i.sha, "verdict": i.verdict.name()});
            if let Some(stale) = &i.stale_local {
                o["stale_local"] = json!(stale);
            }
            match &i.verdict {
                Verdict::Ok { already_in_base } => o["already_in_base"] = json!(already_in_base),
                Verdict::Conflict { paths } => o["paths"] = json!(paths),
                Verdict::Red { row, cause, log } => {
                    o["row"] = json!(row);
                    o["cause"] = json!(cause);
                    o["log"] = json!(log);
                }
                Verdict::NotMeasured { why } => o["why"] = json!(why),
            }
            o
        })
        .collect();
    Report::new(
        json!({"base": base, "base_sha": base_sha, "all_ok": broke == 0 && !stopped, "stopped": stopped, "branches": branches,
               "git_starts": {"shared": spawns.shared, "per_branch": spawns.per_branch}}),
        text.join("\n"),
    )
    .with_exit(exit)
}
