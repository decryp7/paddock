//! `./dev check --pre-push` (ADR 0038 §3, docs/plans/ci-in-rust.md WP-2, cut to ER-9's fast gates): the gates CI would run for
//! what this push changes, run here first, in parallel, bounded by the machine's load (ER-24).
//!
//! - [`gates`]: the plan and the changed files become gates (pure).
//! - the conformance command comes from `conformance/paddock.ci.json` ([`crate::ci_run::contract::conformance_args_at`]): the one copy
//!   of the check list, which CI's conformance job runs through `./dev ci run conformance paddock` (ADR 0038 §1).
//! - [`exec`]: running them, with a fake for tests.
//!
//! What is checked. With `--refs-from-stdin` (the hook) exactly the commit being pushed: it is checked out in a throw-away worktree
//! (locked, named by the run's pid and start time, under `PADDOCK_PREPUSH_WORKTREES` or the project's worktree root, never under the
//! home folder; leftovers of ended runs are swept at the next start; builds go to a kept folder per workspace beside it, which
//! [`kept`] keeps bounded after every run)
//! and every gate runs there, so a dirty tree or another checked-out commit cannot change the answer. Without it, the working tree
//! as it is (a person's run). Only workspaces that hold a changed file themselves get Clippy and format; the ones reached through
//! dependencies are CI's (ER-9 overlap). Linux checks are CI's Linux jobs: no VM or container starts here (user, 2026-11-26).
//! Only the foundation and the active apps ([`crate::active_apps`], `docs/ci-active-apps.toml`) get their build checks: an inactive
//! app's rows are shown as `inactive (docs/ci-active-apps.toml)` and counted apart, never as passed; the generators that write into
//! its folder (its lockfile, Dyno's wire fixtures) still run (ER-40), and `--all-apps` runs every app's rows. The Windows Clippy of an app that
//! opts in (`windowsClippy`) and the host Clippy run for an inactive app too when the push reaches it (decisions 218 and 229; `gate_rows.rs`, `Inactive::Runs`).
//!
//! One table at the end: what ran, what was skipped and why, what could not be measured (ER-33: never a pass), and for each
//! failure one line with its cause and the next step. Exit 0 all passed, accepted or skipped; 5 something failed; 6 only "not
//! measured" (a gate that could not run, was ended by its watchdog as stuck, or cut off by the row cap or by a timeout blocks the push); 7 a check is broken
//! (beats 5 and 6); 130 the person stopped it (a second Ctrl+C stops at once). The gates the table does not run but CI does are
//! listed under it ([`gates::NOT_RUN`]). One named override exists so nobody reaches for `LEFTHOOK=0`:
//! `PADDOCK_ACCEPT_NOT_MEASURED=<full row ids>` (or `--accept-not-measured`) lets those not-measured rows pass the push; it is
//! announced at the top of every run it is set in, shown in the table and logged next to the gate logs.
//!
//! A row whose key (its input hash plus the tool version) matches an earlier green run of that row on this machine is not run again:
//! the table says `reused (green at <time>)` ([`reuse`]; `--no-reuse` or `PADDOCK_NO_REUSE=1` runs everything).

pub mod agent_guard;
pub mod budget;
pub mod history;
pub mod progress;
pub mod stacks;
pub mod stall;
pub mod watchdog;
pub mod xwin_env;

/// How many earlier runs' log folders are kept beside the current one.
const KEEP_RUN_LOGS: usize = 20;
pub mod build_folders;
pub mod deny;
pub mod detached_slow;
pub mod exec;
pub mod flaky;
pub mod gates;
pub mod kept;
pub mod known;
pub mod landing_held;
pub mod main_guard;
pub mod open_records;
pub mod outcome;
pub mod overlap;
pub mod proof_guard;
pub mod push_shape;
pub mod remote_phase;
pub mod reuse;
pub mod row_timings;
pub mod skip;
pub mod train_split;

use self::build_folders::BuildsIn;
use crate::git::{Git, state_dir};
use crate::git_ask::Ancestry;
use crate::plan::{Request, planned_with_graph};
use crate::run_step::ROW_CAP;
use crate::safe_remove::leftover::{self, Look, Stays, What};
use crate::worktree::git::{Folder, Repo};
use clap::Args;
use exec::{Kind, RealExec, Row, RunOpts, run_all_detailed};
use gates::{Change, Facts};
use paddock_ci_config::settings::{
    PADDOCK_ACCEPT_NOT_MEASURED, PADDOCK_BASE_REF, PADDOCK_GATE_WATCHDOG, PADDOCK_PLAN_SELECTION, PADDOCK_PREPUSH_WORKTREES,
};
use paddock_cli::{CliError, Exit, Report};
use paddock_env::{There, there, winpath};
use paddock_repo_graph::GitHistory;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// The arguments of `./dev check --pre-push`.
#[derive(Args)]
pub struct PrePushArgs {
    /// The repository root (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    pub root: Option<PathBuf>,
    /// The base every push is measured from. Default: the nearest commit of the push's remote that the pushed commit contains (the
    /// remote ref's old commit, or a remote-tracking ref the remote still has there or later, read live with `git ls-remote`), so
    /// every commit the remote lacks is checked; origin/main when none is usable. A person's run measures HEAD the same way. Naming
    /// it also turns off the known-commit shortcut.
    #[arg(long)]
    pub base: Option<String>,
    /// The remote being pushed to (git's first pre-push argument; the hook passes it): the only remote evidence and bases are read from.
    #[arg(long)]
    pub remote: Option<String>,
    /// Only the gates named by these selectors, each a whole row name (`clippy crates`) or a row's first word (`fmt,clippy`); the hook always runs them all. A selector that matches no row is an error that lists the valid row names.
    #[arg(long, value_delimiter = ',')]
    pub only: Vec<String>,
    /// Print the gates and their commands; run nothing.
    #[arg(long)]
    pub dry_run: bool,
    /// Take these repository-relative files as the change instead of asking git.
    #[arg(long, value_delimiter = ',')]
    pub files: Vec<String>,
    /// Read the refs being pushed from standard input (git's pre-push format: `<local ref> <local sha> <remote ref> <remote sha>`
    /// per line) and check exactly that commit in a throw-away worktree, not the working tree. The hook passes it.
    #[arg(long)]
    pub refs_from_stdin: bool,
    /// The member gate of `./dev merge check --gates`, run on the merge commit: the repository-wide audits (`member-audits`) and the
    /// whole-tree rows run whatever changed. A developer's push runs the source audits (no `graph_`, `tree_` class) unless the change
    /// is prose no audit reads.
    #[arg(long)]
    pub member_gate: bool,
    /// Run every app's rows, whatever `docs/ci-active-apps.toml` says: for a release, or for the person bringing an app back. Without
    /// it an inactive app's own build checks (format, Clippy, the Windows and Linux lints, Pitwall's scripts and deny) are
    /// not run and are shown as `inactive (docs/ci-active-apps.toml)`, never as passed; the foundation's rows and the generators
    /// (lockfiles, Dyno's wire fixtures) always run. It also turns off the known-commit shortcut.
    #[arg(long)]
    pub all_apps: bool,
    /// Let these not-measured rows (their full ids, for example `clippy-windows apps/dyno`) pass the push; each use is logged.
    /// Also read from PADDOCK_ACCEPT_NOT_MEASURED (comma separated).
    #[arg(long, value_delimiter = ',')]
    pub accept_not_measured: Vec<String>,
    /// The rows this run takes. Without it a run by hand does what a developer's push does: the fast rows, and it names the host tests it
    /// left to CI. `all` is the full gate, with the host tests of everything the change reaches; `fast` is everything but the host tests, run
    /// before CI is dispatched; `slow` is the host tests (`tests <ws>`, member gate), run beside CI. A `slow` run
    /// records its result for the commit it checked, which `./dev ci landing-held` reads. Neither a fast nor a slow run leaves the
    /// pass record of a whole run. `land` is `./dev land`'s push check: the fast rows run and each slow row is listed as skipped for the landing CI run.
    #[arg(long, value_enum)]
    pub set: Option<train_split::RowSet>,
    /// With `--set slow`: when a slow row fails, cancel this CI run at once (`./dev ci cancel`; the id `./dev ci dispatch` printed).
    #[arg(long)]
    pub cancel_ci_run: Option<u64>,
    /// Has no effect: nothing queues. An older `./dev land` still gives it to the tool of the tree it lands.
    #[arg(long, hide = true)]
    pub priority: Option<String>,
    /// Run every row even when an earlier green run with the same key is on record ([`reuse`]; `PADDOCK_NO_REUSE=1` is the same switch).
    #[arg(long)]
    pub no_reuse: bool,
    /// Set by `./dev merge sync-member`: the commit the member forked from main. With `--base` the train, the `overlap-tests` row runs the
    /// tests of the packages that both the member's change (`--base`..HEAD) and main's (this commit..`--base`) reach ([`overlap`]).
    #[arg(long)]
    pub overlap_since: Option<String>,
    /// Set by `./dev merge check --gates` (user decision 323): the member's head, whose finished GREEN slow-row record (a developer's push
    /// runs the host tests detached and records them) already holds the member's own `tests <ws>` and `text-audits <ws>` rows. This run
    /// reads that record itself and leaves out exactly the rows it says passed; with no such record every row runs.
    #[arg(long)]
    pub slow_held_by: Option<String>,
    /// The checked tree's own tool binary (decision 766 a; `./dev land` passes the merged tree's): the self-check rows, which read the
    /// tree's own registers (`gates-register`, `goldens`), run with it; every row that touches shared state stays with this program.
    #[arg(long, value_name = "PATH")]
    pub tree_tool: Option<PathBuf>,
}

impl PrePushArgs {
    /// The rows this run takes before its shape leaves any out.
    fn rows(&self) -> train_split::RowSet {
        self.set.unwrap_or(train_split::RowSet::All)
    }
    /// Whether the caller says which rows it wants.
    fn names_its_rows(&self) -> bool {
        self.set.is_some() || !self.only.is_empty() || self.member_gate
    }
}

/// A pushed commit checked out in a folder of its own: locked while this run lives, unlocked and removed when it is dropped, with the
/// build folder that `gen check` made for it ([`remove_tree`]).
struct Detached {
    main: PathBuf,
    path: PathBuf,
    builds: Builds,
}

/// The two questions about the build folder of a throw-away worktree: where it is, and what other processes have open.
#[derive(Clone, Copy)]
struct Builds {
    folder: fn(&Path) -> Result<PathBuf, String>,
    open: fn() -> crate::safe_remove::ProcessFolders,
}

const BUILDS: Builds = Builds {
    folder: |tree| crate::generators::run::Real::new(tree).kept_folder(),
    open: crate::worktree::procs::open_paths,
};

/// Removes the throw-away worktree `tree` and then its build folder, which nobody can use again: its name holds the run and the commit.
/// Only the folder of exactly this tree, only when the tree is gone, and the way every build folder goes ([`crate::safe_remove::away`]): a
/// push that is killed meanwhile leaves a test leftover, which the daily clean finds. The answer says what went and what stays; it never
/// fails the push.
fn remove_tree(main: &Path, tree: &Path, builds: Builds) -> Vec<String> {
    // By the tree's real path, also when it is gone already: the folder has its name from that.
    let folder = winpath::real(tree.parent().unwrap_or(tree))
        .map_err(|e| e.to_string())
        .and_then(|d| (builds.folder)(&d.join(tree.file_name().unwrap_or_default())));
    let p = tree.to_string_lossy().to_string();
    if let Err(why) = crate::safe_remove::only_a_tests_own(main) {
        return vec![format!("{p} stays: {why}")];
    }
    // Asked before git is: a folder that git cannot look at is gone to it, and it forgets the worktree and leaves the folder.
    if let Folder::NotKnown(why) = Folder::of(tree) {
        return vec![format!(
            "{p} stays, with its build folder: it cannot be looked at ({why}). Next step: give this user the right to look at it; a later push looks again"
        )];
    }
    let git = Git::new(main);
    // It fails for a worktree that is not locked, and is said only when the removal fails too.
    let unlocked = git.text(&["worktree", "unlock", &p]);
    let removed = git.text(&["worktree", "remove", "--force", &p]);
    match tree.try_exists() {
        Ok(false) => {}
        Ok(true) => {
            let why: Vec<String> = [unlocked, removed]
                .into_iter()
                .filter_map(|of_git| of_git.err().map(|e| e.to_string()))
                .collect();
            let why = if why.is_empty() {
                "git named no error".into()
            } else {
                why.join("; ")
            };
            return vec![format!("{p} stays, with its build folder, and a later push tries again: {why}")];
        }
        Err(e) => return vec![format!("whether {p} is gone is not known ({e}): its build folder stays")],
    }
    let folder = match folder {
        Ok(folder) => folder,
        Err(e) => return vec![format!("where the build folder of {p} is, is not known ({e}): it stays")],
    };
    match folder.try_exists() {
        Ok(false) => return Vec::new(),
        Ok(true) => {}
        Err(e) => return vec![format!("the build folder {} stays: it cannot be read ({e})", folder.display())],
    }
    let root = folder.ancestors().nth(2).map(Path::to_path_buf);
    // Its run has ended, so nothing in it is too young to go.
    let look = Look {
        now: u64::MAX,
        open: &builds.open,
        step: &|_| {},
    };
    let folder_is = |what: String| vec![format!("the build folder {} {what}", folder.display())];
    match leftover::remove(What::Build, &folder, root.as_slice(), &look) {
        Ok(_) => vec![format!("removed the build folder {}", folder.display())],
        Err(Stays::Kept(why) | Stays::NotOurs(why)) => folder_is(format!("stays: {why}")),
        Err(Stays::Partly { why, .. }) => folder_is(format!("went only in part: {why}")),
        Err(Stays::Young | Stays::Empty) => folder_is("stays: the time of something in it cannot be read".into()),
    }
}

/// Folder name of a run's worktree: `pp-<pid>-<start of that process in microseconds>-<sha>`. Pid plus start time is the identity
/// of the run (rule 53): a later process that gets the same pid has another start time, so its leftovers are never mistaken for live.
fn tree_name(pid: u32, start_micros: u64, sha: &str) -> String {
    format!("pp-{pid}-{start_micros}-{}", &sha[..sha.len().min(12)])
}

/// `(pid, start)` out of a [`tree_name`], or `None` for a folder that is not ours.
fn parse_tree_name(name: &str) -> Option<(u32, u64)> {
    let rest = name.strip_prefix("pp-")?;
    let mut parts = rest.splitn(3, '-');
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

/// The names under `trees` whose run has ended: `alive(pid, start)` says whether that process still runs (it errs towards "yes").
fn stale_trees(names: &[String], alive: &dyn Fn(u32, u64) -> bool) -> Vec<String> {
    names
        .iter()
        .filter(|n| parse_tree_name(n).is_some_and(|(pid, start)| !alive(pid, start)))
        .cloned()
        .collect()
}

/// Whether the run that made a worktree may still be running: its pid is alive with a start time near the recorded one. A start time
/// that could not be read (0) or a process table that cannot be read counts as running: the folder is kept (rule 53).
fn run_may_be_alive(pid: u32, start_micros: u64) -> bool {
    start_micros == 0 || paddock_proc::ProcessId::new(pid, paddock_proc::StartTime::from_micros(start_micros)).may_be_alive()
}

/// Removes the throw-away worktrees of runs that were killed (a second Ctrl+C, a crash, a power cut). Only our own: the entries of
/// git's `worktrees/` admin folder whose `gitdir` points at a `pp-*` folder directly under `trees`. For each one whose run ended:
/// unlock, `git worktree remove --force`, and when its folder was already gone (so git cannot remove it) delete just that entry's admin
/// folder. Never `git worktree prune`: that drops the record of every unlocked worktree whose folder is missing, such as an agent's on a
/// drive that is not mounted.
fn sweep_stale(main: &Path, trees: &Path, builds: Builds, alive: &dyn Fn(u32, u64) -> bool) -> (usize, Vec<String>) {
    if let Err(why) = crate::safe_remove::only_a_tests_own(main) {
        return (0, vec![why]);
    }
    let common = match Git::new(main).text(&["rev-parse", "--path-format=absolute", "--git-common-dir"]) {
        Ok(t) => PathBuf::from(t.trim()),
        Err(why) => return (0, vec![format!("leftover pre-push worktrees were not looked for: {why}")]),
    };
    let admin = common.join("worktrees");
    let nothing = |what: &Path, e: std::io::Error| {
        let line = format!(
            "leftover pre-push worktrees were not looked for: {} cannot be looked at: {e}",
            what.display()
        );
        (0, vec![line])
    };
    let entries = match there(crate::look::listing(&admin)) {
        There::Yes(entries) => entries,
        There::No => return (0, Vec::new()),
        There::NotKnown(e) => return nothing(&admin, e),
    };
    let real_trees = match there(winpath::real(trees)) {
        There::Yes(real) => real,
        There::No => return (0, Vec::new()),
        There::NotKnown(e) => return nothing(trees, e),
    };
    let (mut swept, mut said) = (0, Vec::new());
    for entry in entries {
        let gitdir = match there(std::fs::read_to_string(entry.path().join("gitdir"))) {
            There::Yes(gitdir) => gitdir,
            There::No => continue,
            There::NotKnown(e) => {
                said.push(format!(
                    "git's entry {} stays: whether its worktree is a leftover of a push is not known: {e}",
                    entry.path().display()
                ));
                continue;
            }
        };
        let wt = PathBuf::from(gitdir.trim()).parent().map(Path::to_path_buf).unwrap_or_default();
        let ours = wt
            .parent()
            // conformance: dropped-error — `trees` was just resolved, so a folder that cannot be is another one
            .and_then(|p| winpath::real(p).ok())
            .is_some_and(|p| p == real_trees)
            && wt
                .file_name()
                .is_some_and(|n| stale_trees(&[n.to_string_lossy().to_string()], alive).len() == 1);
        if !ours {
            continue;
        }
        said.extend(remove_tree(main, &wt, builds));
        let of_git = entry.path();
        let stays = match there(wt.metadata()) {
            There::Yes(_) => None,
            There::No => match there(of_git.symlink_metadata()) {
                There::No => None,
                There::Yes(_) | There::NotKnown(_) => crate::safe_remove::delete_folder(&of_git).err().map(|e| e.to_string()),
            },
            There::NotKnown(e) => Some(format!(
                "whether its folder {} is gone is not known ({e}). Next step: give this user the right to look at it; a later push looks again",
                wt.display()
            )),
        };
        if let Some(why) = stays {
            said.push(format!("git's entry {} stays: {why}", of_git.display()));
        }
        swept += 1;
    }
    (swept, said)
}

/// The folder pre-push worktrees and kept build folders go under: `PADDOCK_PREPUSH_WORKTREES`, else a `pre-push` folder in the
/// project's worktree root ([`crate::worktree::ops::root_setting`]). Never
/// under the home folder (ER-14, as heavy.sh refuses a build folder there).
fn work_base(main: &Path, env: &HashMap<String, String>) -> Result<PathBuf, CliError> {
    let base = if let Some(v) = env.get(PADDOCK_PREPUSH_WORKTREES.name).filter(|v| !v.is_empty()) {
        PathBuf::from(v)
    } else if let Some(root) = crate::worktree::ops::root_setting(
        crate::kept_names::For::Kept(crate::kept_names::Kept::PrePushTargets),
        &Repo::discover(main).map_err(|e| CliError::failure(format!("The folder for the pre-push worktrees is not known: {e}.")))?,
        &|k| env.get(k).cloned(),
    )? {
        root.join("pre-push")
    } else {
        return Err(CliError::failure("There is no folder for the pre-push worktrees.").with_hint(
            "Set PADDOCK_PREPUSH_WORKTREES, or `git config paddock.worktreeRoot <folder>` once (the root `./dev worktree` uses).",
        ));
    };
    refuse_home(&base, env.get("HOME").map(String::as_str))?;
    Ok(base)
}

/// A folder inside the home folder is refused: builds and checkouts do not go on the internal disk (ER-14). A relative path and a
/// literal `~` are refused (they depend on where the tool runs); the folder is created, then it and `home` are resolved (symlinks
/// followed) before they are compared, so a link into home cannot hide it.
fn refuse_home(path: &Path, home: Option<&str>) -> Result<(), CliError> {
    let hint = "Use a work disk: set PADDOCK_PREPUSH_WORKTREES (or paddock.worktreeRoot) to an absolute folder outside your home.";
    if !path.is_absolute() || path.to_string_lossy().starts_with('~') {
        return Err(CliError::refused(format!("{} is not an absolute path.", path.display())).with_hint(hint));
    }
    if path.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return Err(CliError::refused(format!("{} contains `..`.", path.display())).with_hint(hint));
    }
    // Resolve the nearest ancestor that exists (symlinks followed) and put the rest of the path on it: the check runs before
    // anything is created, so a refused folder is never made.
    let ancestor = path.ancestors().find(|a| !matches!(there(a.metadata()), There::No)).unwrap_or(path);
    let rest = path.strip_prefix(ancestor).unwrap_or(Path::new(""));
    let resolved = winpath::real(ancestor)
        .map_err(|e| CliError::failure(format!("{} cannot be resolved: {e}.", ancestor.display())))?
        .join(rest);
    if let Some(h) = home.filter(|h| !h.is_empty() && *h != "/") {
        let home_resolved = winpath::real(Path::new(h)).unwrap_or_else(|_| PathBuf::from(h));
        if resolved.starts_with(&home_resolved) {
            return Err(CliError::refused(format!(
                "{} is inside the home folder {}.",
                resolved.display(),
                home_resolved.display()
            ))
            .with_hint(hint));
        }
    }
    std::fs::create_dir_all(path).map_err(|e| CliError::failure(format!("{} cannot be created: {e}.", path.display())))?;
    Ok(())
}

impl Detached {
    /// `git worktree add --detach --lock` of `sha` under `trees`, with the main checkout's `node_modules` linked in (conformance needs it).
    fn new(main: &Path, trees: &Path, sha: &str, builds: Builds) -> Result<Detached, CliError> {
        crate::safe_remove::only_a_tests_own(main).map_err(|why| CliError::refused(format!("{why}.")))?;
        let pid = std::process::id();
        let start = paddock_proc::ProcessId::of(pid).map_or(0, |p| p.started().as_micros());
        let path = trees.join(tree_name(pid, start, sha));
        std::fs::create_dir_all(trees).map_err(|e| CliError::failure(format!("{} cannot be created: {e}.", trees.display())))?;
        let p = path.to_string_lossy().to_string();
        let reason = format!("pre-push {pid}");
        let add = ["worktree", "add", "--detach", "--lock", "--reason", &reason, &p, sha];
        Git::new(main).text(&add).map_err(|why| {
            CliError::failure(format!("The pushed commit {sha} could not be checked out in {p}: {why}."))
                .with_hint("Run `git worktree add --detach <folder> <sha>` by hand to see why.")
        })?;
        let this = Detached {
            main: main.to_path_buf(),
            path,
            builds,
        };
        #[cfg(unix)]
        {
            let nm = main.join("node_modules");
            // One that cannot be looked at is linked too: what reads through the link says why.
            if !matches!(there(nm.metadata()), There::No) {
                let linked = std::os::unix::fs::symlink(&nm, this.path.join("node_modules"));
                crate::log_text::or_warn(linked, &format!("{} has no node_modules", this.path.display()));
            }
        }
        Ok(this)
    }
}

impl Drop for Detached {
    fn drop(&mut self) {
        for line in remove_tree(&self.main, &self.path, self.builds) {
            eprintln!("pre-push: {line}");
        }
    }
}

/// The lookups that leave the machine: git's `ls-remote` and the shared CI verdict reader.
struct RealLookups {
    root: PathBuf,
}

impl known::Lookups for RealLookups {
    fn ls_remote(&self, remote: &str) -> Option<String> {
        let listed = crate::git::Git::new(&self.root)
            .with_own_environment()
            .text(&["ls-remote", "--", remote]);
        crate::log_text::or_warn(listed, &format!("pre-push: which branches {remote} has is not known"))
    }
    fn ci_green(&self, sha: &str) -> Result<u64, String> {
        match crate::ci_runs::ci_verdict(known::CI_WORKFLOW, sha) {
            crate::ci_runs::verdict::Verdict::Green { run } | crate::ci_runs::verdict::Verdict::GreenWithFixItems { run, .. } => Ok(run),
            crate::ci_runs::verdict::Verdict::Red { reason, .. } => Err(format!("red or partial: {reason}")),
            crate::ci_runs::verdict::Verdict::NotMeasured(why) => Err(format!("not measured: {why}")),
        }
    }
    fn landing(&self, sha: &str) -> train_split::Landing {
        landing_held::landing_of(crate::ci_runs::SERVER, crate::ci_server::REPO, known::CI_WORKFLOW, sha, &self.root)
    }
    fn mains_tool(&self) -> Result<(), String> {
        proof_guard::is_mains(crate::input_hash::EMBEDDED, &crate::tool_cache::main_hash(&self.root)?)
    }
}

/// The command.
pub fn command(args: &PrePushArgs) -> Result<Report, CliError> {
    // A detached slow run (decision 323) holds nothing of the hook that started it: the descriptors git handed the hook are closed
    // before anything is opened, so the push never waits for them (the contract of paddock_proc::spawn_detached).
    if paddock_env::vars().any(|(k, _)| k == detached_slow::ENTRY_VAR) {
        paddock_proc::close_inherited();
    }
    let root = crate::repo_root::repo_root(args.root.as_deref())?;
    let stdin = if args.refs_from_stdin { read_stdin()? } else { String::new() };
    let agent = std::env::var_os(paddock_run::rules::AGENT_VAR).is_some_and(|v| !v.is_empty());
    if agent && let Some((exit, line)) = agent_guard::check(&root, &stdin) {
        return Ok(Report::new(json!({"gates": [], "changed": 0, "agent_guard": "refused"}), line).with_exit(exit));
    }
    // Prepared on first use by a cargo gate, never here and never in `command_in`: a push that runs no cargo gate, and the tests of
    // the push gate, must not start a server on the machine they run on (ER-45).
    let wrapper = crate::local_sccache::Lazy::on_demand(paddock_env::vars().collect());
    command_in(args, &root, &stdin, &RealLookups { root: root.clone() }, wrapper, None)
}

/// The lookups of one run, `git ls-remote` read once per remote: the base choice and the known-commit lookup ask the same question.
struct OnceLookups<'a> {
    inner: &'a dyn known::Lookups,
    listings: std::sync::Mutex<HashMap<String, Option<String>>>,
}

impl known::Lookups for OnceLookups<'_> {
    fn ls_remote(&self, remote: &str) -> Option<String> {
        if let Some(l) = crate::fan_out::held(&self.listings).get(remote) {
            return l.clone();
        }
        let l = self.inner.ls_remote(remote);
        crate::fan_out::held(&self.listings).insert(remote.to_string(), l.clone());
        l
    }
    fn ci_green(&self, sha: &str) -> Result<u64, String> {
        self.inner.ci_green(sha)
    }
    fn landing(&self, sha: &str) -> train_split::Landing {
        self.inner.landing(sha)
    }
    fn mains_tool(&self) -> Result<(), String> {
        self.inner.mains_tool()
    }
}

/// [`command`] with the repository, git's pre-push lines and the outside lookups given, and the executor of the gates (`None`: the
/// real machine).
fn command_in(
    args: &PrePushArgs,
    root: &Path,
    stdin: &str,
    look: &dyn known::Lookups,
    wrapper: crate::local_sccache::Lazy,
    given: Option<&dyn exec::Exec>,
) -> Result<Report, CliError> {
    // A detached slow run (decision 323) removes its own registry entry however it ends (ER-51); any other run has none.
    let _entry_guard = paddock_env::vars()
        .find(|(k, _)| k == detached_slow::ENTRY_VAR)
        .map(|(_, v)| detached_slow::EntryGuard::new(PathBuf::from(v)));
    // Input that was cut says nothing of the push: it is refused, never read as "nothing to check".
    if args.refs_from_stdin
        && let Some(why) = push_shape::cut(stdin)
    {
        return Ok(not_read(why));
    }
    // What the push is decides what runs (push_shape.rs: one table).
    let shape = if args.refs_from_stdin {
        push_shape::classify(stdin, &|sha| {
            // Of an object whose kind is not known, the whole gate is asked.
            let kind = Git::new(root).text(&["cat-file", "-t", sha]);
            crate::log_text::or_warn(kind, &format!("pre-push: what {sha} is, is not known, so the whole gate runs"))
                .is_some_and(|t| t.trim() == "blob")
        })
    } else {
        push_shape::by_hand(args.names_its_rows())
    };
    // A gate ref is accepted without a gate only while a slow run is under way for the very commit it carries (`slow_record::started`):
    // anything else that looks like one is the full gate, so the namespace is no way past the hook (fail closed, ER-33).
    let shape = match shape {
        push_shape::Shape::Gate
            if !gate_push_started(
                &state_dir(crate::kept_names::For::Kept(crate::kept_names::Kept::PrePushState), root),
                stdin,
            ) =>
        {
            push_shape::Shape::Branch
        }
        other => other,
    };
    let rule = shape.rule();
    // A push to main lands only a landing-held fast-forward (a delete of it is refused): before any gate, known commit or checkout (ER-49, ER-33).
    if rule.main_guard
        && let Some((exit, line)) = main_guard::check(root, stdin, look)
    {
        return Ok(Report::new(json!({"gates": [], "changed": 0, "main_guard": "refused"}), line).with_exit(exit));
    }
    if !rule.gate {
        return Ok(nothing_to_check(&shape));
    }
    let look = &OnceLookups {
        inner: look,
        listings: Default::default(),
    };
    let root = root.to_path_buf();
    // The hook's GIT_DIR names the pushing worktree; the gates run in another (crate::git_env).
    let mut env: HashMap<String, String> = crate::git_env::without(&paddock_env::vars().collect());
    // Nobody judges after the landing: what the caller's shell says about the base, or about a part of the checks, doesn't count there.
    let judges_the_landing = matches!(shape, push_shape::Shape::Main) || args.rows() == train_split::RowSet::Land;
    let mut taken_away = Vec::new();
    if judges_the_landing {
        taken_away.extend([PADDOCK_BASE_REF, PADDOCK_PLAN_SELECTION].map(|v| v.name));
        taken_away.retain(|v| env.remove(*v).is_some());
    }
    let accept = accepted_ids(&args.accept_not_measured, &env);
    let stop = crate::stop_signals::stop_flag();
    let state = state_dir(crate::kept_names::For::Kept(crate::kept_names::Kept::PrePushState), &root);
    let pushes = if args.refs_from_stdin {
        match parse_push(stdin) {
            Ok(p) => p,
            Err(why) => return Ok(not_read(&why)),
        }
    } else {
        Vec::new()
    };
    if args.refs_from_stdin
        && let Some((exit, line)) = proof_guard::check(&root, stdin, &|| known::Lookups::mains_tool(look))
    {
        return Ok(Report::new(json!({"gates": [], "changed": 0, "proof_guard": "refused"}), line).with_exit(exit));
    }
    let red_proof = matches!(shape, push_shape::Shape::RedProof);
    let pushed: Vec<String> = pushes.iter().map(|p| p.sha.clone()).collect();
    // Every pushed commit's base comes first: a pass record counts only when it was measured from that base or an older one.
    let bases: Vec<(String, String)> = match &args.base {
        Some(b) => vec![(b.clone(), format!("--base {b} was given"))],
        None if pushes.is_empty() => vec![person_base(&root, args.remote.as_deref(), DEFAULT_BASE, look)],
        None => pushes
            .iter()
            .map(|p| {
                if matches!(shape, push_shape::Shape::Main) {
                    main_base(&root, p, DEFAULT_BASE)
                } else {
                    choose_base(&root, p, args.remote.as_deref(), DEFAULT_BASE, look)
                }
            })
            .collect(),
    };
    let (base, base_why) = bases[0].clone();
    let mut lookup_notes = Vec::new();
    // A push to main never takes the shortcut: its rows (the ones CI does not run) are due whatever record the commit has (review).
    if !matches!(shape, push_shape::Shape::Main) && known::applicable(args, &pushed) {
        let measured: Vec<&str> = bases.iter().map(|(b, _)| b.as_str()).collect();
        // A developer's push runs the rows the landing check runs and the same commit's landing record (scope land) stands for it: that record
        // left the host tests and `conformance-tests` to the landing CI run, and `known::report` names them (known::Scope).
        let need = if matches!(shape, push_shape::Shape::Developer) {
            known::Scope::Land
        } else {
            known::Scope::Full
        };
        let (found, trail) = known::find_for(&root, &state, args.remote.as_deref(), &pushed, &measured, look, need);
        log_known(&state, &pushed, args.remote.as_deref(), &trail);
        if let Some(ev) = found {
            return Ok(known::report(&pushed, args.remote.as_deref(), &ev));
        }
        lookup_notes = trail;
    }
    let (change, mut notes, extra) = discover(&root, &base, &args.files, &pushed)?;
    notes.insert(0, format!("base: {base} ({base_why})"));
    if !taken_away.is_empty() {
        notes.push(format!(
            "set in the environment and not used here: {}. A landing is judged whole and against origin/main",
            taken_away.join(", ")
        ));
    }
    // A person's run says when pushes do not run this gate at all (a missing, lefthook's or a foreign hook).
    if !args.refs_from_stdin
        && let Some(w) = crate::hook::install::pre_push_warning(&crate::input_hash::Real, &root)
    {
        notes.push(w);
    }
    let dropped: Vec<&str> = crate::git_env::REPO_VARS
        .iter()
        .copied()
        .filter(|v| std::env::var_os(v).is_some())
        .collect();
    if !dropped.is_empty() {
        notes.push(format!(
            "git's hook environment names the pushing worktree ({}); not passed on, every git call names its own folder",
            dropped.join(", ")
        ));
    }
    notes.extend(lookup_notes.into_iter().map(|l| format!("known-commit lookup: {l}")));
    // An empty diff passes on its own only for a person's run with no pushed commit; a push is always measured (or known).
    if pushed.is_empty() && change.files.is_empty() && change.ranges.is_empty() && extra.is_empty() {
        return Ok(Report::new(
            json!({"gates": [], "changed": 0, "base": base, "outcome": outcome::nothing_to_check(&base).json()}),
            format!("pre-push: base {base} ({base_why}); nothing changed since; nothing to check."),
        ));
    }
    if !accept.is_empty() {
        notes.push(format!(
            "OVERRIDE SET: PADDOCK_ACCEPT_NOT_MEASURED / --accept-not-measured names {}; a not-measured row with exactly one of these ids passes the push, and each use is logged in {}",
            accept.join(", "),
            state.join("overrides.log").display()
        ));
    }
    // Where the gates run: the throw-away worktree of the pushed commit (unless that commit is HEAD of a clean tree, whose
    // content is the same), or the working tree for a person's run.
    let head_sha = Git::new(&root)
        .commit_id("HEAD")
        .map_err(not_known("which commit is checked out"))?;
    let clean = uncommitted(&root)? == 0;
    let _checkout;
    // Where the rows build when the caller names no folder.
    let builds;
    let work = match pushed.first() {
        Some(sha) if head_sha.as_deref() == Some(sha.as_str()) && clean => {
            notes.push(format!(
                "checking the pushed commit {} (it is HEAD of a clean tree)",
                &sha[..sha.len().min(12)]
            ));
            builds = build_folders::of_tree(&root, &|k| env.get(k).cloned())?;
            root.clone()
        }
        Some(sha) => {
            let base = work_base(&root, &env)?;
            let trees = base.join("trees");
            let (swept, said) = sweep_stale(&root, &trees, BUILDS, &run_may_be_alive);
            notes.extend(said);
            if swept > 0 {
                notes.push(format!("removed {swept} leftover pre-push worktree(s) of runs that ended"));
            }
            let c = Detached::new(&root, &trees, sha, BUILDS)?;
            notes.push(format!(
                "checking the pushed commit {} in a throw-away worktree ({}), removed afterwards; builds go to {}",
                &sha[..sha.len().min(12)],
                c.path.display(),
                base.join("targets").display()
            ));
            builds = BuildsIn::Shared(base.join("targets"));
            let p = c.path.clone();
            _checkout = c;
            p
        }
        None => {
            notes.push("checking the working tree as it is, not a pushed commit (the hook checks the commit being pushed)".into());
            builds = build_folders::of_tree(&root, &|k| env.get(k).cloned())?;
            root.clone()
        }
    };
    // A value of PADDOCK_GATE_WATCHDOG that is not one of the choices is an error before anything runs (a typo must not read as report-only).
    let watchdog_mode = stall::Mode::from_env(env.get(PADDOCK_GATE_WATCHDOG.name).map(String::as_str))
        .map_err(|why| CliError::usage(why).with_hint("Set it to `enforce` or `report`, or unset it."))?;
    let real = RealExec {
        root: work.clone(),
        env: env.clone(),
        logs: {
            // One log folder per push run: another run's logs (or an earlier one's) are never this run's (ADR 0102 amendment 2026-11-18).
            let all = state.join("logs");
            exec::prune_run_logs(&all, KEEP_RUN_LOGS);
            let mine = all.join(exec::run_token());
            exec::claim_run_logs(&mine);
            mine
        },
        stop: Arc::clone(&stop),
        wrapper,
        watchdog: Arc::new(stall::StallWatchdog::new(
            watchdog_mode,
            stall::GAP,
            Some(Arc::new(history::History::new(state.join("step-history.jsonl")))),
        )),
        row_cap: ROW_CAP,
        folder_limit: ROW_CAP + crate::run_step::CAP_GRACE,
        state: state.clone(),
        // The user's own worktree (not the throw-away one of a pushed commit, whose folder would be new every run).
        open_log: |log| std::fs::File::create(log),
        around: crate::run_step::around(&root, &env),
    };
    let queue_stall = crate::run_step::queue_stall(&env);
    let history = GitHistory::new(&work);
    // `explain`: the conformance-tests row reads why the change reaches conformance (plan::reaches_conformance).
    let req = plan_request(&root, &base, &args.files, &pushed, &change)?;
    let (graph, plan) = planned_with_graph(&work, &history, &req).map_err(|e| {
        let hint = if matches!(e, paddock_repo_graph::GraphError::CommittedPath { .. }) {
            "Commit the uncommitted files (never stash) and run it again, or pass --base for a clean tree."
        } else {
            "Run `./dev plan --files <a,b>` to see the same error."
        };
        CliError::failure(format!("The planner could not plan this change: {e}")).with_hint(hint)
    })?;
    let mut facts = read_facts(&work, &plan, &env, given.unwrap_or(&real));
    facts.inactive = inactive_apps(&work, &graph.apps, args.all_apps);
    notes.extend(inactive_note(&facts.inactive, args.all_apps, &graph.configs));
    // A dry run lists and runs nothing, so it needs no install; a real run in a throw-away tree on Windows has no node_modules.
    facts.conformance_env = if args.dry_run {
        None
    } else {
        node_env_problem(cfg!(windows) && work != root, &|p| crate::look::text(&work.join(p)))
    };
    facts.member_gate = args.member_gate;
    facts.landing = judges_the_landing;
    facts.tree_exe = args.tree_tool.as_ref().map(|p| p.display().to_string());
    if let Some(t) = &facts.tree_exe {
        notes.push(format!(
            "the self-check rows (gates-register, goldens) run with the tree's own tool {t} (decision 766 a)"
        ));
    }
    facts.builds = builds;
    // The member gate's tests narrow each workspace to the packages the change reaches, exactly as CI's member run does (one copy).
    facts.test_filters = gates::workspaces(&plan)
        .into_iter()
        .filter_map(|ws| {
            let project = crate::plan::project_of_dir(&ws)?;
            Some((ws.clone(), crate::plan_ci::package_filter(&plan, &graph, &ws, &project, true)))
        })
        .collect();
    let reach = crate::plan::reached_workspaces(&plan);
    facts.reached = facts
        .test_filters
        .iter()
        .filter(|(_, f)| !f.trim().is_empty())
        .map(|(ws, _)| (ws.clone(), reach.narrowed_names(ws).unwrap_or_default()))
        .collect();
    // A FLAKY test of a host-test row is graded against the same plan (user decision 292, ER-12): a plan with no per-workspace package
    // list says nothing of the reach, which is not measured, never a pass (ER-33).
    facts.flaky_reach = if reach.listed {
        Ok(crate::ci_runs::green::Touched::from_plan(&plan).with_graph(&graph))
    } else {
        Err("the planner gave no per-workspace package list".into())
    };
    facts.goldens = crate::generators::row_due_in(&work, &history, &graph, &change.files);
    facts.rule54 = rule54_fact(args, &shape, &pushes, &work, &plan);
    facts.overlap = match (&args.overlap_since, &change.base) {
        (None, _) => overlap::Overlap::NotAsked,
        (Some(_), None) => overlap::Overlap::Unknown("the change has no base to measure main's side from".into()),
        (Some(since), Some(base)) => {
            let (member_side, main_side) = overlap::requests(base, since);
            let plan_of = |what: &str, req: &Request| {
                crate::plan::planned_on_graph(&work, &history, req, &graph).map_err(|e| format!("{what} could not be planned: {e}"))
            };
            match (
                plan_of("the member's side", &member_side),
                plan_of(&format!("main's side ({since}..{base})"), &main_side),
            ) {
                (Ok(member_plan), Ok(main_plan)) => overlap::of_plans(&member_plan, &main_plan),
                (Err(e), _) | (_, Err(e)) => overlap::Overlap::Unknown(e),
            }
        }
    };
    let mut planned = gates::plan_gates(&plan, &change, &facts);
    planned = select_rows(planned, &args.only)?;
    planned = train_split::select(planned, args.rows());
    if args.set == Some(train_split::RowSet::Land) {
        let (rest, left_out) = push_shape::skip_for_landing(std::mem::take(&mut planned));
        planned = rest;
        notes.push(format!(
            "land push check: {left_out} row(s) (the host tests and conformance-tests) are left to the landing CI run, which runs each once on the exact commit (ER-8); they are skipped here, never passed, and this run leaves a pass record of scope land: it stands for the same commit's developer push and the rows of a push to main it passed, for nothing wider (ER-33)"
        ));
    }
    if let Some(sha) = &args.slow_held_by {
        let (rest, held) = train_split::hold(std::mem::take(&mut planned), &train_split::held_rows(&state, sha), sha);
        planned = rest;
        if held > 0 {
            notes.push(format!(
                "{held} slow row(s) held by the green slow-row record of {} (decision 323); `overlap-tests` runs on this tree",
                sha.get(..9).unwrap_or(sha)
            ));
        }
    }
    // A scratch push leaves the slow rows and member-audits to the train's member gate (push_shape.rs, user decision 171); a developer's
    // push leaves the host tests to CI (decision 550) and says which ones did not run here, so a green push is not read as tested.
    if red_proof {
        let (rest, line) = push_shape::skip_for_red_proof(planned);
        planned = rest;
        notes.push(line);
    } else if rule.skip_slow && args.set != Some(train_split::RowSet::Slow) {
        if matches!(shape, push_shape::Shape::Main) {
            planned = push_shape::skip_for_main(planned, plan["paddockDev"].as_bool().unwrap_or(false));
            // The landing check passed these rows on this exact commit (its record, scope land, measured from main's old tip or older): the
            // push needs main's guard (done above) and the rows no record holds, never the same rows twice (ER-8).
            if let [only] = pushed.as_slice()
                && let Some(reuse) = known::reusable_rows(&root, &state, only, &base, known::Scope::Land)
            {
                // `goldens` stands only for the generators the record's run checked; the others, and a record that names none, run.
                let passed = reuse.rows_for(&facts.goldens);
                let (rest, n) = push_shape::skip_for_landing_record(std::mem::take(&mut planned), &passed, &reuse.id);
                planned = rest;
                notes.push(format!(
                    "push to main: {n} row(s) reused from the landing check's pass record {} (same commit, scope land; generators due here {:?}, generators the record's goldens row checked {:?})",
                    reuse.id, facts.goldens, reuse.generators
                ));
            }
            notes.push(
                "push to main: only the rows CI does not run for their reach run here (text-audits, goldens, member-audits when CI plans no paddock-dev) and conformance, which judges what CI leaves to the landing, measured from main's old tip (user decision 550); this run leaves no pass record".into(),
            );
        } else if matches!(shape, push_shape::Shape::Developer) {
            (planned, _) = push_shape::skip_for_developer(planned);
            notes.extend(push_shape::untested_line(&planned));
            if !args.refs_from_stdin {
                notes.push("by hand this runs the rows of a developer's push and leaves no pass record; the full gate is `./dev check --pre-push --set all`".into());
            }
        } else {
            let (rest, left_out) = push_shape::skip_for_scratch(planned);
            planned = rest;
            notes.push(format!(
                "scratch ref push: {left_out} slow row(s) (member-audits, the host tests) are left to the train's member gate (user decision 171, 2026-11-29); this run leaves no pass record"
            ));
        }
    }
    notes.extend(
        planned
            .iter()
            .filter_map(|p| if let gates::Planned::Run(g) = p { g.notice.clone() } else { None }),
    );
    if args.dry_run {
        return Ok(dry_run(&planned));
    }
    build_folders::record(&facts.builds, &planned)?;
    // The gates run on the real machine, or on the executor a test gives: in a unit test the dev binary the gates start is the
    // test harness itself (exec.rs, `harness_as_gate`).
    let ex: &dyn exec::Exec = given.unwrap_or(&real);
    // The entry makes the tree ready before any row reads it (decision 356, ER-45: a row never prepares anything): the eager prerequisites
    // and what the generators the change makes due `need`. A tree that is not ready runs no row: each is NOT MEASURED, naming the ids and
    // the command that makes them.
    // The rows of a red proof need none of it, and making it runs the tree's own install scripts.
    let readiness = if red_proof {
        Err("nothing of a red proof's tree is started")
    } else {
        ex.readiness()
    };
    if let Err(why) = &readiness {
        eprintln!("pre-push: the tree is not made ready here ({why}): the rows read it as it is");
    }
    // conformance: dropped-error — said in the line above
    if let Ok(ready) = readiness {
        let p = crate::prerequisites::before_rows::prepare(
            "pre-push",
            &work,
            crate::generators::needs_of(&work, &|| Ok(change.files.clone())),
            ready,
        );
        for l in &p.text {
            eprintln!("{l}");
        }
        if let Some(b) = p.blocked {
            planned = not_ready_rows(planned, &b);
        }
    }
    let load = ex.load();
    // Every row starts at once (user decisions 606, 652): the operating system shares the machine, the load is logged.
    let n = crate::fan_out::one_per_item(planned.len());
    let head = format!(
        "pre-push: base {} ({}), {} commit(s) beyond it; {} changed file(s); {} gate(s), all started at once (1-minute load {} at the start); no total budget: each row has a cap of {} min on its own run time, counted from when it starts running, stacks logged before a step is ended; watchdog: {} (waiting for a build folder that another push uses is reported apart and never run time); logs in {}\n{}",
        base,
        base_why,
        commit_count(&root, &base, pushed.first().map_or("HEAD", String::as_str)),
        change.files.len(),
        n,
        load.map_or("unknown".to_string(), |l| format!("{l:.1}")),
        ROW_CAP.as_secs() / 60,
        real.watchdog.name(),
        real.logs.display(),
        notes.iter().map(|n| format!("pre-push: {n}")).collect::<Vec<_>>().join("\n")
    );
    // What the run is about (the commit and its tree) is the evidence of every pass, so it is known before the first gate runs.
    let checked = pushed.first().cloned().or_else(|| if clean { head_sha.clone() } else { None });
    let subject = crate::subject::subject_of(&root, checked.as_deref());
    // A test's executor runs no real gate, so it never reads or writes the machine's records.
    let reuse = if given.is_none() {
        reuse_for(&work, &state, &env, &graph.cargo, args.no_reuse)
    } else {
        None
    };
    // The slow rows of the train's split are recorded for the commit they check: unfinished until they end (a run that dies is "not held").
    let slow_sha = checked
        .clone()
        .or_else(|| head_sha.clone())
        .filter(|_| args.set == Some(train_split::RowSet::Slow) && !args.dry_run && !red_proof);
    if let Some(sha) = &slow_sha
        && let Err(e) = train_split::start(&state, sha)
    {
        eprintln!(
            "::warning::pre-push: the slow-row record of {sha} was not started: {e}. The record is for a person's use only (a landing does not read it, decision 550)."
        );
    }
    let opts = RunOpts {
        queue_stall,
        stop: &stop,
        subject: &subject,
        reuse: reuse.as_ref(),
    };
    // User decision 481a: the host-test rows of the detached slow run go to an idle CI runner when `docs/gate-rows.toml` says so; the
    // Mac keeps the OS-specific half and every row the runner did not measure. Off in a test's executor and in the member gate.
    let remote_job = remote_job_of(args, given.is_none(), &work, pushes.first(), slow_sha.as_deref(), &facts, &graph);
    // Decide where the rows run BEFORE any row is split: an unusable runner leaves every row whole on this machine (no Mac half, no rerun).
    let remote_plan = remote_job.as_ref().map(RemoteJob::plan);
    if let Some(crate::ci_runs::remote_rows::Plan::Local { why }) = &remote_plan {
        eprintln!("::notice::remote gate rows unavailable: {why}; running the rows locally");
    }
    let (to_run, pending) = match (&remote_job, &remote_plan) {
        (Some(_), Some(plan)) => {
            let prepared = remote_phase::prepare(
                planned.clone(),
                plan,
                &|ws| facts.reached.get(ws).map(|n| n.iter().cloned().collect::<Vec<_>>()),
                &|ws| remote_scope(&work, &graph, ws),
            );
            (prepared.local, prepared.pending)
        }
        _ => (planned.clone(), Vec::new()),
    };
    let stop_flag: &AtomicBool = &stop;
    let (detail, driven) = std::thread::scope(|s| {
        let driven = remote_job.as_ref().filter(|_| !pending.is_empty()).map(|job| {
            let specs: Vec<_> = pending.iter().map(|p| p.spec.clone()).collect();
            s.spawn(move || job.drive(&specs, stop_flag))
        });
        let detail = run_all_detailed(&to_run, ex, &opts);
        (detail, driven.map(|h| h.join()))
    });
    let mut row_lines = row_timings::lines(&detail);
    let exec::RunDetail {
        rows: detail_rows,
        timings,
        ..
    } = detail;
    let mut rows = detail_rows;
    if let Some(joined) = driven {
        let outcome = joined.unwrap_or_else(|_| crate::ci_runs::remote_driver::Outcome::Local {
            why: "the remote driver panicked".into(),
        });
        let sha = slow_sha.clone().unwrap_or_default();
        let settled = remote_phase::settle(rows, &pending, &outcome, &subject, &sha, &mut |gates| {
            run_all_detailed(gates, ex, &opts).rows
        });
        for n in &settled.notes {
            eprintln!("{n}");
        }
        row_lines.extend(settled.remote_lines);
        remote_job.as_ref().inspect(|j| j.log(&state, &settled.log));
        rows = settled.rows;
    }
    if let Some(table) = row_timings::table(&row_lines) {
        eprint!("pre-push: {table}");
    }
    if let Some(r) = &reuse {
        let gone = r.evict();
        if gone > 0 {
            eprintln!("pre-push: result reuse: {gone} old record(s) evicted");
        }
    }
    rows.extend(extra_ref_rows(&extra));
    excuse_advisory(&mut rows);
    accept_not_measured(&mut rows, &accept, &state);
    if let Some(sha) = &slow_sha {
        if let Err(e) = train_split::finish(&state, sha, &rows) {
            eprintln!(
                "::warning::pre-push: the slow-row record of {sha} was not written: {e}. The record is for a person's use only (a landing does not read it, decision 550)."
            );
        }
        let mut cancel = |id: u64| crate::ci_runs::cancel_by_id(id);
        if let Some(line) = train_split::cancel_failed_run(&rows, args.cancel_ci_run, &mut cancel) {
            eprintln!("{line}");
        }
    }
    file_flaky_outside(&root, checked.as_deref().or(head_sha.as_deref()), &rows);
    log_queue_times(&state, checked.as_deref(), &base, &timings);
    // The kept build folders of the throw-away worktrees stay bounded (kept.rs): stale incremental state goes, a folder a build
    // holds is skipped.
    if let BuildsIn::Shared(targets) = &facts.builds {
        let mut said = Vec::new();
        kept::prune_all(&env, targets, std::time::SystemTime::now(), &mut said);
        for line in String::from_utf8_lossy(&said).lines() {
            eprintln!("pre-push: {line}");
        }
    }
    say_growth(&root, &|k| env.get(k).cloned());
    let mut report = render_timed(head.trim_end(), &rows, &timings);
    if stop.load(Ordering::SeqCst) {
        report = report.with_exit(Exit::Interrupted);
    }
    // A complete passing run is the evidence a later push of the same commit may rest on (known::find).
    // The run's own outcome, with the commit and tree it is about: what a consumer reads (Outcome::from_wire), never the exit code.
    let (shared, run_outcome) = outcome::fold(&rows, &subject);
    debug_assert!(
        report.exit == Exit::Interrupted || report.exit == shared.exit(),
        "the table's exit and the shared verdict's exit disagree"
    );
    report.data["outcome"] = run_outcome.json();
    report.data["outcomes"] = shared.json();
    if let Some(sha) = checked.filter(|_| {
        known::recordable(args, accept.len(), extra.len(), report.exit)
            && rule.leaves_record()
            && outcome::leaves_record(&run_outcome, &rows)
    }) {
        let passed: Vec<String> = rows
            .iter()
            .filter(|(_, v)| v.kind() == Kind::Passed)
            .map(|(id, _)| id.clone())
            .collect();
        let record_extra = record_extras(&passed, &facts.goldens, facts.approval_stage());
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        if let Err(e) = known::write_record_with(
            &root,
            &state,
            &sha,
            &base,
            &passed,
            now,
            &run_outcome,
            known::scope_of(args).unwrap_or(known::Scope::Full),
            record_extra,
        ) {
            eprintln!("::warning::pre-push: the pass record of {sha} was not written: {e}. A later push of it is checked again.");
        }
    }
    Ok(report)
}

/// What a pass record holds beyond its passed rows: how strict the run was about a missing approval ([`known::STAGE`]), and the generator ids its `goldens` row checked (`goldens_ids`), so that a push to main
/// reuses the row only for the generators it finds due ([`known::Reusable::rows_for`], ER-8 and ER-33: `goldens` passed for one generator
/// is no pass for another). Nothing is written when the row did not pass here, or the due generators could not be told.
fn record_extras(passed: &[String], goldens: &Result<Vec<String>, String>, stage: paddock_approvals::Stage) -> Value {
    let mut extra = json!({ known::STAGE: stage.name() });
    // conformance: dropped-error — the goldens row said it, and a record that names none lets no push skip the row
    if let Ok(ids) = goldens
        && passed.iter().any(|g| g == "goldens")
    {
        extra["goldens_ids"] = json!(ids);
    }
    extra
}

/// The report of a push whose shape runs no gate: a delete, the push of a gate ref of a slow run under way, or a reservation. Each says
/// what it is (never another shape's words) and none is a pass.
fn nothing_to_check(shape: &push_shape::Shape) -> Report {
    match shape {
        push_shape::Shape::Nothing => Report::new(
            json!({"gates": [], "changed": 0, "outcome": outcome::empty_push().json()}),
            "pre-push: the push sends nothing (git named no ref), so there is nothing to check.".to_string(),
        ),
        push_shape::Shape::DeleteOnly(refs) => Report::new(
            json!({"gates": [], "changed": 0, "outcome": outcome::delete_only_push().json()}),
            format!("pre-push: deleting {}, nothing to check.", refs.join(", ")),
        ),
        push_shape::Shape::Gate => Report::new(
            json!({"gates": [], "changed": 0, "outcome": outcome::gate_push().json()}),
            "pre-push: the push only sends a gate ref (gate/...) of a slow run already under way for that commit; nothing to check.".to_string(),
        ),
        _ => Report::new(
            json!({"gates": [], "changed": 0, "outcome": outcome::reservation_push().json()}),
            "pre-push: the push only creates or deletes refs under refs/paddock/check-ids/ or refs/paddock/ports/ that hold a blob (reservations, no commit); nothing to check."
                .to_string(),
        ),
    }
}

/// The refusal of a push whose lines cannot be read.
fn not_read(why: &str) -> Report {
    Report::new(
        json!({"gates": [], "changed": 0, "outcome": "not measured"}),
        format!("::error::pre-push: not measured: {why}. Next step: push again; report it if git sent this."),
    )
    .with_exit(Exit::NotMeasured)
}

/// Whether every commit a `gate/*` push sends has a slow run under way in this repository's state folder ([`crate::ci_runs::slow_record::started`]).
fn gate_push_started(state: &Path, stdin: &str) -> bool {
    match parse_push(stdin) {
        Ok(pushed) => !pushed.is_empty() && pushed.iter().all(|p| crate::ci_runs::slow_record::started(state, &p.sha)),
        Err(_) => false,
    }
}

/// The remote job of this run, when the switch is on and the run is a developer's detached slow run of a pushed branch (user decision 481a).
fn remote_job_of(
    args: &PrePushArgs,
    real: bool,
    work: &Path,
    push: Option<&Pushed>,
    sha: Option<&str>,
    facts: &gates::Facts,
    _graph: &crate::plan::RepoGraph,
) -> Option<RemoteJob> {
    let _ = facts;
    if !real || args.set != Some(train_split::RowSet::Slow) || args.member_gate || args.dry_run {
        return None;
    }
    let cfg = crate::ci_runs::gate_config::GateConfig::read(work).ok().filter(|c| c.remote)?;
    let branch = push?.remote_ref.strip_prefix("refs/heads/")?.to_string();
    let sha = sha?.to_string();
    let token = std::env::var("GITEA_TOKEN").ok().filter(|t| !t.is_empty());
    Some(RemoteJob {
        root: work.to_path_buf(),
        branch,
        sha,
        token,
        _cfg: cfg,
    })
}

/// The longest the driver waits for the gate job (and for a busy runner), 60 minutes: the workflow's `timeout-minutes` (40) plus the longest
/// queue measured before a gate job started on the Linux runner (about 17 minutes while a train and rule 54 runs held it, run 10453,
/// docs/benchmarks.md, "Remote gate rows, phase 1") plus 3 minutes for the log read. A hang detector, never a speed limit (ER-12); a job
/// that is cut by it is cancelled by its own run id and its rows are `not measured`, then run on the Mac.
const REMOTE_MAX: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// What the driver needs of one run; the real ports are made inside [`RemoteJob::drive`].
struct RemoteJob {
    root: PathBuf,
    branch: String,
    sha: String,
    token: Option<String>,
    _cfg: crate::ci_runs::gate_config::GateConfig,
}

impl RemoteJob {
    /// The real ports of this checkout, or why there are none (no token: the runners cannot be read).
    fn ports(&self) -> Result<crate::ci_runs::remote_driver_real::RealPorts, String> {
        let token = self
            .token
            .clone()
            .ok_or_else(|| "GITEA_TOKEN is not set, so the runners cannot be read".to_string())?;
        Ok(crate::ci_runs::remote_driver_real::RealPorts {
            root: self.root.clone(),
            server: crate::ci_runs::SERVER.to_string(),
            repo: crate::ci_server::REPO.to_string(),
            token,
            max: REMOTE_MAX,
        })
    }

    /// Where the rows run, decided before any row is split ([`remote_phase::prepare`]): the driver's own first decision, with the push
    /// assumed to work.
    fn plan(&self) -> crate::ci_runs::remote_rows::Plan {
        use crate::ci_runs::remote_driver::Ports;
        use crate::ci_runs::remote_rows::{Plan, decide};
        match self.ports() {
            Err(why) => Plan::Local { why },
            Ok(mut ports) => {
                let mut facts = ports.facts();
                facts.ref_pushed = true;
                decide(&facts)
            }
        }
    }

    fn drive(&self, specs: &[crate::ci_runs::gate_job::RowSpec], stop: &AtomicBool) -> crate::ci_runs::remote_driver::Outcome {
        use crate::ci_runs::remote_driver::{Outcome, drive};
        let mut ports = match self.ports() {
            Ok(p) => p,
            Err(why) => return Outcome::Local { why },
        };
        let out = drive(&mut ports, &self.branch, &self.sha, specs, stop);
        // Decision 484: nothing is deleted here; the stale refs are only listed for the user's script.
        if let Ok(refs) = crate::ci_runs::remote_driver_real::gate_refs(&self.root) {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0));
            let max_age = self._cfg.gate_ref_max_age_days;
            for l in crate::ci_runs::remote_driver::stale_refs(&refs, now, max_age) {
                eprintln!("pre-push: stale gate ref for your prune script: {l}");
            }
        }
        out
    }

    /// Appends the verdicts to the first-week log beside the state folder's other records; a failed write is a warning, never a verdict.
    fn log(&self, state: &Path, entries: &[crate::ci_runs::remote_log::Entry]) {
        let path = state.join("remote-rows.tsv");
        let wrote = std::fs::create_dir_all(state).and_then(|()| crate::ci_runs::remote_log::append(&path, entries));
        if let Err(e) = wrote {
            eprintln!("::warning::pre-push: the first-week log {} was not written: {e}", path.display());
        }
    }
}

/// The host placement of workspace `ws` for this machine's own OS (`None`: not scoped, a Linux host, or unreadable: the row then stays whole).
fn remote_scope(work: &Path, graph: &crate::plan::RepoGraph, ws: &str) -> Option<crate::host_tests::HostScope> {
    let os = crate::host_tests::own_os()?;
    let contract = format!("{ws}/paddock.ci.json");
    crate::plan_cmd::read_host_tests(work, &contract, &graph.derived(ws).ok()?)
        .ok()
        .flatten()
        .map(|h| h.scope(os))
}

/// Files the FLAKY tests outside the change's reach that the host-test rows passed with as fix items in the lessons file of `root`
/// ([`crate::ci_runs::fix_items`], ER-12, user decision 292). The file is changed in the working tree, never committed here. A failure to
/// file is a warning that names the tests: the lines of the table are the record then.
fn file_flaky_outside(root: &Path, sha: Option<&str>, rows: &[(String, exec::Row)]) {
    let items: Vec<crate::ci_runs::fix_items::LocalItem> = rows
        .iter()
        .flat_map(|(id, r)| {
            r.flaky_outside.iter().map(|o| crate::ci_runs::fix_items::LocalItem {
                row: id.clone(),
                test: o.test.clone(),
                log: r.log.clone(),
            })
        })
        .collect();
    if items.is_empty() {
        return;
    }
    let tests = items.iter().map(|i| i.test.as_str()).collect::<Vec<_>>().join(", ");
    let Some(sha) = sha else {
        eprintln!(
            "::warning::pre-push: FLAKY tests outside this change were not filed as fix items: the commit is unknown. Tests: {tests}"
        );
        return;
    };
    match crate::ci_runs::fix_items::record_local(root, sha, &items) {
        Ok(crate::ci_runs::fix_items::Recorded::Added) => {
            eprintln!(
                "pre-push: fix item filed in docs/lessons.md for {tests}; it is an uncommitted change: commit it with your next change"
            );
        }
        Ok(crate::ci_runs::fix_items::Recorded::Already) => eprintln!("pre-push: fix item already filed for {tests}"),
        Err(e) => eprintln!("::warning::pre-push: FLAKY tests outside this change were not filed as fix items: {e}. Tests: {tests}"),
    }
}

/// Reuse of green results for the checkout `work`, records in `state` beside the step history ([`reuse::DIR`]); `None` when it is
/// switched off. The tool version is the hash of this binary ([`crate::tool_cache::self_exe`]); when it cannot be read, no row is
/// reused and every row says why.
fn reuse_for(
    work: &Path,
    state: &Path,
    env: &HashMap<String, String>,
    cargo: &paddock_repo_graph::Graph,
    off: bool,
) -> Option<reuse::Reuse> {
    if off {
        return None;
    }
    let dev = crate::tool_cache::self_exe()
        .map_err(|e| e.to_string())
        .and_then(|p| reuse::Dev::of(&p));
    reuse::Reuse::new(work, state.join(reuse::DIR), env, exec::run_token(), dev, cargo.clone(), off)
}

/// What this worktree's build folders hold at the end of the push, and by how much they grew: for the reader, never a verdict.
fn say_growth(root: &Path, env: &dyn Fn(&str) -> Option<String>) {
    // Longer than a whole folder takes (0.5 s for 14 GiB, 2026-12-23), so that only a disk in trouble ends it.
    const LIMIT: Duration = Duration::from_secs(5);
    let targets = crate::places::dev_targets(crate::kept_names::For::Reading("how much the build folders grew"), root, env);
    let Some(targets) = crate::log_text::or_warn(targets, "pre-push: how much the build folders grew is not known") else {
        return;
    };
    let folders = crate::kept_folders::folders_of(&targets, root);
    for (path, why) in &folders.unread {
        eprintln!("pre-push: how much {} grew is not known: {why}", path.display());
    }
    for f in crate::disk::grown::measure(&folders.folders, LIMIT) {
        eprintln!("pre-push: {}", f.text());
    }
}

/// One line per run in `queue-times.log` beside the gate logs: how long its steps waited for a build folder and ran.
fn log_queue_times(state: &Path, sha: Option<&str>, base: &str, timings: &std::collections::BTreeMap<String, budget::Timing>) {
    let queued: f64 = timings.values().map(|t| t.queued).sum();
    let ran: f64 = timings.values().map(|t| t.ran).sum();
    let line = format!(
        "{} sha={} base={} heavy_steps={} queued_s={queued:.1} ran_s={ran:.1}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
        sha.unwrap_or("worktree"),
        base,
        timings.len()
    );
    crate::log_text::keep(&state.join("queue-times.log"), line);
}

/// One not-measured row per pushed commit beyond the first: a run checks a single commit, so the others are never passed.
fn extra_ref_rows(extra: &[String]) -> Vec<(String, Row)> {
    extra
        .iter()
        .map(|sha| {
            (
                format!("pushed commit {}", &sha[..sha.len().min(12)]),
                Row::not_measured(
                    "a run checks one pushed commit and this push has more than one ref",
                    "push the refs one at a time (`git push origin <ref>`), so each is checked",
                ),
            )
        })
        .collect()
}

/// The override's ids: the option and the environment variable, comma separated, trimmed.
fn accepted_ids(option: &[String], env: &HashMap<String, String>) -> Vec<String> {
    let from_env = env
        .get(PADDOCK_ACCEPT_NOT_MEASURED.name)
        .map(|v| v.split(',').map(|w| w.trim().to_string()).collect::<Vec<_>>())
        .unwrap_or_default();
    option.iter().cloned().chain(from_env).filter(|w| !w.is_empty()).collect()
}

/// The most of git's pre-push input that is read (a push of thousands of refs is not a pre-push gate's case).
const STDIN_LIMIT: u64 = 1 << 20;

/// Standard input, for `--refs-from-stdin`: refused when it is a terminal (nothing would ever end it) and bounded.
fn read_stdin() -> Result<String, CliError> {
    use std::io::IsTerminal;
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        return Err(
            CliError::usage("--refs-from-stdin reads git's pre-push lines, and standard input is a terminal.")
                .with_hint("Let git run it (the pre-push hook passes the lines), or leave the flag out to check the working tree."),
        );
    }
    read_lines(stdin.lock(), STDIN_LIMIT)
}

/// All of `from`: an error when it cannot be read to its end or is longer than `limit` bytes, never a part of it.
fn read_lines(from: impl std::io::Read, limit: u64) -> Result<String, CliError> {
    let mut text = String::new();
    let read = std::io::Read::read_to_string(&mut from.take(limit + 1), &mut text);
    read.map_err(|e| CliError::failure(format!("git's pre-push input could not be read: {e}.")).with_hint("Push again."))?;
    if text.len() as u64 > limit {
        return Err(CliError::failure(format!(
            "git's pre-push input is longer than {limit} bytes, so it was not read to its end."
        ))
        .with_hint("Push fewer refs at once."));
    }
    Ok(text)
}

/// How many commits `tip` has that `base` lacks, printed in the first line so a base that is far behind is visible; `?` when git
/// cannot count them.
fn commit_count(root: &Path, base: &str, tip: &str) -> String {
    let counted = Git::new(root).text(&["rev-list", "--count", &format!("{base}..{tip}")]);
    // Only shown. The questions the check decides on give git's words themselves.
    counted.map_or_else(|_| "?".to_string(), |t| t.trim().to_string())
}

/// The base a push is measured from when `--base` is not given.
const DEFAULT_BASE: &str = "origin/main";

/// One ref of a push, from a line of git's pre-push input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pushed {
    /// The local ref (`refs/heads/x`).
    pub local_ref: String,
    /// The commit being pushed.
    pub sha: String,
    /// The ref on the remote.
    pub remote_ref: String,
    /// The commit the remote ref has now: all zeros for a new ref.
    pub remote_sha: String,
}

/// The refs of a push that send a commit (deletions are left out), once per commit.
/// A non-blank line that is not git's four words is `Err` naming it (decision 268), never dropped.
pub fn parse_push(input: &str) -> Result<Vec<Pushed>, String> {
    let mut out: Vec<Pushed> = Vec::new();
    for l in input.lines().filter(|l| !l.trim().is_empty()) {
        let f: Vec<&str> = l.split_whitespace().collect();
        let [local_ref, sha, remote_ref, remote_sha] = f[..] else {
            return Err(format!(
                "a line of git's pre-push input is not `<local ref> <local sha> <remote ref> <remote sha>`: {l:?}"
            ));
        };
        if sha.chars().any(|c| c != '0') && !out.iter().any(|p| p.sha == sha) {
            out.push(Pushed {
                local_ref: local_ref.into(),
                sha: sha.into(),
                remote_ref: remote_ref.into(),
                remote_sha: remote_sha.into(),
            });
        }
    }
    Ok(out)
}

/// The base of a push to main: main's old tip, the commit the remote has (never the nearest branch of the remote: an unproven branch that
/// holds the same tree would leave 0 changed files and skip the rows the push is due to run, bx's push, ER-33). A new main (the old tip is
/// zero or not here) is measured from `fallback`.
fn main_base(root: &Path, p: &Pushed, fallback: &str) -> (String, String) {
    let old = &p.remote_sha;
    let mut why = "a push to main whose old tip is not here".to_string();
    if old.chars().any(|c| c != '0') {
        match Git::new(root).commit_id(old) {
            Ok(Some(_)) => {
                let why = format!("a push to main is measured from main's old tip {}", &old[..12.min(old.len())]);
                return (old.clone(), why);
            }
            Ok(None) => {}
            Err(e) => why = format!("a push to main whose old tip is not known: {e}"),
        }
    }
    resolved(root, fallback, why)
}

/// What git said, or nothing with a line in `notes`: a push whose base is not found is measured from an older commit, so it checks more.
fn or_further_back<T>(said: Result<T, String>, notes: &mut Vec<String>) -> Option<T> {
    match said {
        Ok(found) => Some(found),
        Err(why) => {
            notes.push(format!("not known, so no base from it: {why}"));
            None
        }
    }
}

/// Where a push is measured from, and why (printed at the top of the run, ER-27): one definition, as git's pre-push.sample has it.
/// The commits a push must check are the ones the remote lacks; every commit of the remote that the pushed commit contains bounds
/// them, so the base is the nearest such commit ([`nearest_base`]): the remote ref's old commit (git's own pre-push line says the
/// remote has it) or a remote-tracking ref of the push's remote that the pushed commit contains and the remote still has (read live
/// with `git ls-remote`). `fallback` (origin/main) when none is. The base comes back as a commit id, resolved once, so the diff, the
/// known-commit lookup and the pass record all use the same commit. An empty diff is never a pass on its own: a candidate at the
/// pushed commit itself is skipped.
pub fn choose_base(root: &Path, p: &Pushed, remote: Option<&str>, fallback: &str, look: &dyn known::Lookups) -> (String, String) {
    choose_base_with(root, p, remote, fallback, look, false)
}

/// The base of a person's run (no push to look at): HEAD measured as a push of the current branch to `remote` (default origin) would
/// be, so the run ahead of a push plans what the push will. A candidate at HEAD itself is fine here (the run checks the working
/// tree's uncommitted changes, and an empty diff is "nothing to check").
pub fn person_base(root: &Path, remote: Option<&str>, fallback: &str, look: &dyn known::Lookups) -> (String, String) {
    let remote = remote.filter(|r| !r.is_empty() && !r.starts_with('-')).unwrap_or("origin");
    let git = Git::new(root);
    let seen = git.known_commit("HEAD").and_then(|head| Ok((head, git.branch()?)));
    let (head, branch) = match seen {
        Ok(seen) => seen,
        Err(why) => return resolved(root, fallback, format!("a person's run whose HEAD is not known: {why}")),
    };
    let name = branch.as_deref().map_or_else(|| "HEAD".to_string(), |b| format!("refs/heads/{b}"));
    let p = Pushed {
        local_ref: name.clone(),
        sha: head,
        remote_ref: name,
        remote_sha: "0".repeat(40),
    };
    let (base, why) = choose_base_with(root, &p, Some(remote), fallback, look, true);
    let what = branch.map_or_else(|| "a detached HEAD".to_string(), |b| format!("branch {b}"));
    (base, format!("a person's run: HEAD of {what} measured as its push would be; {why}"))
}

/// `fallback` as a commit id when it names one here (else the name itself, and `discover` says it cannot be read), with `why`.
fn resolved(root: &Path, fallback: &str, why: String) -> (String, String) {
    match Git::new(root).commit_id(fallback) {
        Ok(Some(s)) => (s.clone(), format!("{why}; measuring from {fallback} ({})", &s[..s.len().min(12)])),
        Ok(None) => (
            fallback.to_string(),
            format!("{why}; measuring from {fallback}, which is not a commit here"),
        ),
        Err(e) => (
            fallback.to_string(),
            format!("{why}; measuring from {fallback}, which cannot be read: {e}"),
        ),
    }
}

fn choose_base_with(
    root: &Path,
    p: &Pushed,
    remote: Option<&str>,
    fallback: &str,
    look: &dyn known::Lookups,
    empty_ok: bool,
) -> (String, String) {
    let short = |s: &str| s[..s.len().min(12)].to_string();
    let mut prefix = String::new();
    let mut old = None;
    if p.remote_sha.chars().any(|c| c != '0') {
        let at = format!("{} is on the remote at {}, which", p.remote_ref, short(&p.remote_sha));
        match Git::new(root).commit_id(&p.remote_sha) {
            Ok(Some(_)) => old = Some(p.remote_sha.clone()),
            Ok(None) => prefix = format!("{at} is not here (fetch it); "),
            Err(why) => prefix = format!("{at} cannot be read: {why}; "),
        }
    }
    let (b, w) = nearest_base(root, p, remote, fallback, look, old.as_deref(), empty_ok);
    (b, format!("{prefix}{w}"))
}

/// One base candidate: how many of the pushed commit's commits it leaves new, its tie-break rank (0 the old commit, 1 the tracking
/// upstream, 2 any other), what it is (for the log) and its commit.
struct Candidate {
    dist: u32,
    rank: u8,
    label: String,
    sha: String,
}

/// The nearest commit of the remote that the pushed commit contains. The candidates are the remote ref's old commit (when the
/// pushed commit contains it: a force push does not) and the remote-tracking refs of `remote` the pushed commit contains (`git
/// for-each-ref --merged`), each only when the live listing still has that branch at that commit or a later one (a ref the remote
/// deleted or force-pushed since the last fetch is stale and its commits may be gone from the remote); when the remote cannot be
/// read, only the remote-tracking refs that the remote-tracking main or the upstream holds (a deleted branch's ref is not), said
/// so. Of the candidates only the ones no other candidate contains can be nearest
/// (`git merge-base --independent`, one process however many branches the remote has); of those the fewest new commits wins, on a
/// tie the lower rank. A candidate at the pushed commit itself is skipped unless `empty_ok` (a person's run).
fn nearest_base(
    root: &Path,
    p: &Pushed,
    remote: Option<&str>,
    fallback: &str,
    look: &dyn known::Lookups,
    old: Option<&str>,
    empty_ok: bool,
) -> (String, String) {
    let started = std::time::Instant::now();
    let git = Git::new(root);
    let list = |args: &[&str]| git.text(args).map_err(String::from);
    let short = |s: &str| s[..s.len().min(12)].to_string();
    let named = remote.filter(|r| !r.is_empty() && !r.starts_with('-'));
    let tracking_of = named.unwrap_or("origin");
    let mut notes: Vec<String> = Vec::new();
    let listing = match named {
        None => {
            notes.push(format!(
                "no remote was named for this push, so the remote-tracking refs of {tracking_of} are not checked live"
            ));
            None
        }
        Some(r) => {
            let l = look.ls_remote(r);
            if l.is_none() {
                notes.push(format!(
                    "git ls-remote {r} could not be read, so the remote-tracking refs are not checked live"
                ));
            }
            l
        }
    };
    let live: HashMap<String, String> = listing
        .as_deref()
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .filter_map(|(sha, n)| {
            n.trim()
                .strip_prefix("refs/heads/")
                .map(|n| (n.to_string(), sha.trim().to_string()))
        })
        .collect();
    let upstream = Some(&p.local_ref)
        .filter(|b| b.starts_with("refs/heads/"))
        .and_then(|b| or_further_back(list(&["for-each-ref", "--format=%(refname) %(upstream)", b]), &mut notes))
        .and_then(|t| {
            let upstream = t.lines().find_map(|l| l.strip_prefix(&format!("{} ", p.local_ref)))?;
            upstream
                .trim()
                .strip_prefix(&format!("refs/remotes/{tracking_of}/"))
                .map(str::to_string)
        });
    // (sha, rank, label) of every usable candidate.
    let mut usable: Vec<(String, u8, String)> = Vec::new();
    let mut stale: Vec<String> = Vec::new();
    if let Some(sha) = old {
        match or_further_back(git.is_ancestor(sha, &p.sha), &mut notes) {
            Some(Ancestry::Yes) => usable.push((
                sha.to_string(),
                0,
                format!("{} on the remote: its old commit {}", p.remote_ref, short(sha)),
            )),
            Some(_) => notes.push(format!(
                "{} is on the remote at {}, which the pushed commit does not contain (a force push)",
                p.remote_ref,
                short(sha)
            )),
            None => {}
        }
    }
    // What a ref that cannot be checked live must be held by: the remote-tracking main and the upstream.
    let anchors: Vec<String> = ["main".to_string()]
        .into_iter()
        .chain(upstream.clone())
        .filter_map(|b| or_further_back(git.commit_id(&format!("refs/remotes/{tracking_of}/{b}")), &mut notes).flatten())
        .collect();
    let prefix = format!("refs/remotes/{tracking_of}/");
    // Every remote-tracking ref, each with whether the pushed commit contains it: a main or train the pushed commit does not contain
    // (the train was amended or re-merged since the branch was cut) still has a merge base with it, which is on the remote too.
    let merged = list(&[
        "for-each-ref",
        &format!("--merged={}", p.sha),
        "--format=%(refname:strip=3)",
        &prefix,
    ]);
    let merged = or_further_back(merged, &mut notes).unwrap_or_default();
    let merged_set: std::collections::HashSet<&str> = merged.lines().map(str::trim).collect();
    let tracked = list(&["for-each-ref", "--format=%(objectname) %(refname:strip=3)", &prefix]);
    for line in or_further_back(tracked, &mut notes).unwrap_or_default().lines() {
        let Some((ref_sha, name)) = line.split_once(' ') else { continue };
        if name == "HEAD" {
            continue;
        }
        let contained = merged_set.contains(name);
        if !contained && !(name == "main" || name.starts_with("train/")) {
            continue;
        }
        // The commit this ref contributes: itself when the pushed commit contains it, else its merge base with the pushed commit.
        let (sha, merge_base_of) = if contained {
            (ref_sha.to_string(), false)
        } else if let Some(mb) = or_further_back(git.merge_base(ref_sha, &p.sha), &mut notes).flatten() {
            (mb, true)
        } else {
            continue;
        };
        let sha = sha.as_str();
        let verified = match (&listing, live.get(name)) {
            // Not checked live: only a commit main or the upstream holds is surely still on the remote (a deleted branch's ref
            // is not), so only those count.
            (None, _)
                if anchors
                    .iter()
                    .any(|a| or_further_back(git.is_ancestor(sha, a), &mut notes) == Some(Ancestry::Yes)) =>
            {
                Some("remote-tracking ref, not checked live; main or the upstream holds it")
            }
            (None, _) => None,
            (Some(_), Some(now)) if now == ref_sha => Some("remote-tracking ref, the remote has it there (live)"),
            (Some(_), Some(now)) if or_further_back(git.is_ancestor(ref_sha, now), &mut notes) == Some(Ancestry::Yes) => {
                Some("remote-tracking ref, the remote has moved on from it (live)")
            }
            _ => None,
        };
        let Some(how) = verified else {
            stale.push(name.to_string());
            continue;
        };
        let rank = if upstream.as_deref() == Some(name) { 1 } else { 2 };
        let up = if rank == 1 { ", its tracking upstream" } else { "" };
        let label = if merge_base_of {
            format!("merge base with {tracking_of}/{name} ({how}{up})")
        } else {
            format!("{tracking_of}/{name} ({how}{up})")
        };
        usable.push((sha.to_string(), rank, label));
    }
    if !stale.is_empty() {
        stale.sort();
        notes.push(format!(
            "skipped {} remote-tracking ref(s) the remote may no longer have at that commit or later (deleted or force-pushed since the last fetch, or not checkable live and held by neither main nor the upstream): {}",
            stale.len(),
            stale.iter().take(5).cloned().collect::<Vec<_>>().join(", ")
        ));
    }
    if !empty_ok && usable.iter().any(|(sha, ..)| *sha == p.sha) {
        let at: Vec<String> = usable.iter().filter(|(sha, ..)| *sha == p.sha).map(|(_, _, l)| l.clone()).collect();
        usable.retain(|(sha, ..)| *sha != p.sha);
        notes.push(format!(
            "the pushed commit is already on {} but no evidence for it was found, so the nearest base that leaves something new is used",
            at.join(", ")
        ));
    }
    let mut shas: Vec<&str> = usable.iter().map(|(s, ..)| s.as_str()).collect();
    shas.sort_unstable();
    shas.dedup();
    let independent: Vec<String> = if shas.len() > 1 {
        // Without an answer all of them are tried.
        or_further_back(git.independent(&shas), &mut notes).unwrap_or_else(|| shas.iter().map(|s| s.to_string()).collect())
    } else {
        shas.iter().map(|s| s.to_string()).collect()
    };
    let mut cands: Vec<Candidate> = Vec::new();
    for sha in &independent {
        let dist = list(&["rev-list", "--count", &format!("{sha}..{}", p.sha)])
            .and_then(|t| t.trim().parse::<u32>().map_err(|e| format!("git counted {:?}: {e}", t.trim())));
        let Some(dist) = or_further_back(dist, &mut notes) else { continue };
        if let Some((_, rank, label)) = usable
            .iter()
            .filter(|(s, ..)| s == sha)
            .min_by(|a, b| (a.1, &a.2).cmp(&(b.1, &b.2)))
        {
            cands.push(Candidate {
                dist,
                rank: *rank,
                label: label.clone(),
                sha: sha.clone(),
            });
        }
    }
    cands.sort_by_key(|c| (c.dist, c.rank));
    let others: Vec<String> = cands.iter().skip(1).take(2).map(|c| format!("{} {}", c.label, c.dist)).collect();
    let took = format!(
        "{} candidate(s) of {tracking_of} the pushed commit contains, {} not contained by another, counted in {} ms{}",
        usable.len(),
        cands.len(),
        started.elapsed().as_millis(),
        if others.is_empty() {
            String::new()
        } else {
            format!("; next nearest: {}", others.join(", "))
        }
    );
    // A candidate is a base only with evidence (review P1-4, ER-33): a commit of main, a pass record, or a complete green CI run. A branch of
    // the remote nobody proved says nothing of the commits it holds; with the diff measured from it, rows the push is due to run were
    // skipped as "nothing changed" (bx's push). The nearest candidate with evidence wins; none: the merge base with `fallback`.
    let main_tip = or_further_back(git.commit_id(&format!("refs/remotes/{tracking_of}/main")), &mut notes).flatten();
    let state = state_dir(crate::kept_names::For::Kept(crate::kept_names::Kept::PrePushState), root);
    let mut unproven: Vec<String> = Vec::new();
    let mut chosen: Option<&Candidate> = None;
    for c in &cands {
        let proof = if main_tip
            .as_deref()
            .is_some_and(|m| or_further_back(git.is_ancestor(&c.sha, m), &mut notes) == Some(Ancestry::Yes))
        {
            Some("a commit of main")
        } else if known::has_record(root, &state, &c.sha) {
            Some("it has a pass record")
        } else if look.ci_green(&c.sha).is_ok() {
            Some("a complete green CI run tested it")
        } else {
            None
        };
        match proof {
            Some(how) => {
                chosen = Some(c);
                notes.push(format!("{} is the base: {how}", short(&c.sha)));
                break;
            }
            None => unproven.push(format!("{} ({})", short(&c.sha), c.label)),
        }
    }
    if !unproven.is_empty() {
        notes.push(format!(
            "not a base, no evidence for it (no pass record, no complete green CI run, not on main): {}",
            unproven.join(", ")
        ));
    }
    let notes = if notes.is_empty() {
        String::new()
    } else {
        format!("{}; ", notes.join("; "))
    };
    match chosen {
        Some(c) => (
            c.sha.clone(),
            format!(
                "{notes}{} leaves the fewest new commits, {}, with evidence ({took})",
                c.label, c.dist
            ),
        ),
        None => resolved(
            root,
            fallback,
            format!("{notes}no commit of {tracking_of} that the pushed commit contains is usable ({took})"),
        ),
    }
}

/// The commits a push sends, from git's pre-push input: the local sha of every ref that is not a deletion.
pub fn parse_refs(input: &str) -> Vec<String> {
    let mut shas: Vec<String> = Vec::new();
    for sha in input
        .lines()
        .filter_map(|l| l.split_whitespace().nth(1))
        .filter(|sha| sha.chars().any(|c| c != '0'))
    {
        if !shas.iter().any(|s| s == sha) {
            shas.push(sha.to_string());
        }
    }
    shas
}

/// Who excuses an advisory row ([`crate::gate_rows::RowKind::advisory_at_push`]): the table, not a person.
pub const ADVISORY: &str = "the push gate (advisory at push)";

/// What rule 54 says of the pushed branch (user decision 340), for a developer's push or a person's run; `NotAsked` for every other shape,
/// the member gate and `sync-member`, which read it for a train member themselves (decision 306). A dry run reads no server.
fn rule54_fact(args: &PrePushArgs, shape: &push_shape::Shape, pushes: &[Pushed], work: &Path, plan: &Value) -> gates::Rule54Fact {
    if args.member_gate || !matches!(shape, push_shape::Shape::Developer | push_shape::Shape::Branch) {
        return gates::Rule54Fact::NotAsked;
    }
    if args.dry_run {
        return gates::Rule54Fact::Read(Err("a dry run does not read the trial".into()));
    }
    let git = Git::new(work);
    let seen = match pushes.first() {
        Some(p) => Ok((p.sha.clone(), p.remote_ref.strip_prefix("refs/heads/").map(str::to_string))),
        None => git.known_commit("HEAD").and_then(|head| Ok((head, git.branch()?))),
    };
    let (head, branch) = match seen {
        Ok(seen) => seen,
        Err(why) => return gates::Rule54Fact::Read(Err(format!("the head commit cannot be read: {why}"))),
    };
    gates::Rule54Fact::Read(Ok(crate::merge_check::member_rule54::reach_in_plan(
        work,
        &head,
        branch.as_deref(),
        plan,
    )))
}

/// Excuses the not-measured rows whose table entry says a developer's push goes on without them ([`ADVISORY`]): still not proven and never
/// a pass, shown with their next step, but not a reason to stop the push (a push cannot hold the trial of its own pushed head).
pub fn excuse_advisory(rows: &mut [(String, Row)]) {
    for (id, v) in rows.iter_mut() {
        if v.kind() == Kind::NotMeasured && crate::gate_rows::advisory_at_push(id) {
            v.excused_by = Some(ADVISORY.to_string());
        }
    }
}

/// Turns the not-measured rows a person named (by full row id) into accepted ones and logs each use: when, who, which row and why.
pub fn accept_not_measured(rows: &mut [(String, Row)], accept: &[String], state: &Path) {
    for (id, v) in rows.iter_mut() {
        if v.kind() != Kind::NotMeasured {
            continue;
        }
        let reason = v.reason();
        if !accept.iter().any(|a| a == id) {
            continue;
        }
        let line = format!(
            "{} user={} gate={id} reason={reason}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
            crate::process_env::var("USER").unwrap_or_default()
        );
        crate::log_text::keep(&state.join("overrides.log"), line);
        v.excused_by = Some(crate::process_env::var("USER").unwrap_or_else(|| "a person".into()));
    }
}

/// Every row that would run, as NOT MEASURED because the tree is not ready (`b`): the rows do not run on a tree that lacks what they read.
fn not_ready_rows(planned: Vec<gates::Planned>, b: &crate::prerequisites::before_rows::Blocked) -> Vec<gates::Planned> {
    planned
        .into_iter()
        .map(|p| match p {
            gates::Planned::Run(g) => gates::Planned::NotMeasured {
                id: g.id,
                reason: format!("environment not ready: {}", b.why),
                next: b.next(),
            },
            other => other,
        })
        .collect()
}

/// The row name of a planned gate.
fn row_id(p: &gates::Planned) -> &str {
    match p {
        gates::Planned::Run(g) => &g.id,
        gates::Planned::Skip { id, .. } | gates::Planned::NotMeasured { id, .. } | gates::Planned::Broken { id, .. } => id,
    }
}

/// `--only`: keep the rows the selectors name (a whole row name such as `clippy crates`, or its first word without a trailing comma).
/// No selector keeps every row. A bare known row kind that nothing reaches is a skip with the reason; any other selector that names no row is an error, whichever others do: it lists every such selector and the valid
/// row names, so a typo never turns into a smaller run that reads as "passed, safe to push" (ER-33).
fn select_rows(planned: Vec<gates::Planned>, only: &[String]) -> Result<Vec<gates::Planned>, CliError> {
    if only.is_empty() {
        return Ok(planned);
    }
    let names = |p: &gates::Planned| {
        let id = row_id(p);
        (id.to_string(), exec::first_word(id).trim_end_matches(',').to_string())
    };
    let hit = |w: &String, p: &gates::Planned| {
        let (full, first) = names(p);
        *w == full || *w == first
    };
    // A bare selector that names a known row kind (a fixed row or the first word of a per-workspace one) but matches no planned row is a
    // row nothing reaches (a docs-only change plans no `clippy` row): a skip with the reason, never an error. A plan with no rows at
    // all is a broken plan, and a typo or a whole name that matches nothing is still an error.
    let kinds: Vec<String> = crate::gate_rows::kind_names().iter().map(|s| s.to_string()).collect();
    let (unmatched, absent): (Vec<&String>, Vec<&String>) = only
        .iter()
        .filter(|w| !planned.iter().any(|p| hit(w, p)))
        .partition(|w| planned.is_empty() || !kinds.contains(w));
    let skips: Vec<gates::Planned> = absent
        .iter()
        .map(|w| gates::Planned::Skip {
            id: (*w).clone(),
            reason: skip::SkipReason::NotHere(skip::NotHere::NoRowPlanned((*w).clone())),
        })
        .collect();
    if !unmatched.is_empty() {
        let mut valid: Vec<&str> = planned.iter().map(row_id).collect();
        valid.sort_unstable();
        valid.dedup();
        return Err(CliError::usage(format!(
            "--only names no gate row for: {}. Nothing is run for a selector that matches nothing.",
            unmatched.iter().map(|w| format!("{w:?}")).collect::<Vec<_>>().join(", ")
        ))
        .with_hint(format!(
            "Valid row names: {}. A selector is a whole row name or its first word.",
            valid.join("; ")
        )));
    }
    let mut kept: Vec<gates::Planned> = planned.into_iter().filter(|p| only.iter().any(|w| hit(w, p))).collect();
    kept.extend(skips);
    Ok(kept)
}

fn dry_run(planned: &[gates::Planned]) -> Report {
    let mut text = String::new();
    let mut data = Vec::new();
    for p in planned {
        match p {
            gates::Planned::Run(g) => {
                text.push_str(&format!("run   {:<34} {}\n", g.id, g.rerun()));
                data.push(json!({"id": g.id, "action": "run", "command": g.rerun(), "heavy": g.heavy}));
            }
            gates::Planned::Skip { id, reason } => {
                let reason_text = reason.text();
                text.push_str(&format!("skip  {id:<34} {reason_text}\n"));
                data.push(json!({"id": id, "action": "skip", "reason": reason_text, "skip_reason": reason.code()}));
            }
            gates::Planned::NotMeasured { id, reason, .. } => {
                text.push_str(&format!("NOT MEASURED {id:<31} {reason}\n"));
                data.push(json!({"id": id, "action": "not-measured", "reason": reason}));
            }
            gates::Planned::Broken { id, cause, .. } => {
                text.push_str(&format!("BROKEN {id:<33} {cause}\n"));
                data.push(json!({"id": id, "action": "broken", "reason": cause}));
            }
        }
    }
    Report::new(json!({ "dry_run": true, "gates": data }), text)
}

/// A row with more warnings than this shows only how many there are: in 404 pushes the row `conformance` had the same old ones each time.
const WARNINGS_OF_A_ROW: usize = 5;

/// The table, one line per row, then what CI runs that this gate does not, and the exit code (see the module doc). A failure's line
/// carries its cause and next step.
pub fn render(head: &str, rows: &[(String, Row)]) -> Report {
    render_timed(head, rows, &std::collections::BTreeMap::new())
}

/// [`render`] with the waiting and run time of the rows that went through `run`: a pass or a failure shows both, apart (ER-27).
pub fn render_timed(head: &str, rows: &[(String, Row)], timings: &std::collections::BTreeMap<String, budget::Timing>) -> Report {
    let both = |id: &str, secs: f64| match timings.get(id) {
        Some(t) => format!("{:.1} s run, {:.1} s queued", t.ran, t.queued),
        None => format!("{secs:.1} s"),
    };
    let mut text = format!("{head}\n");
    let (mut ok, mut fail, mut skip, mut unmeasured, mut broken, mut accepted) = (0, 0, 0, 0, 0, 0);
    // An inactive app's rows (gates::inactive_reason) are counted apart from passes and from other skips: they checked nothing.
    let mut inactive = 0;
    let mut data = Vec::new();
    let mut ended: Vec<String> = Vec::new();
    let mut warned = std::collections::BTreeSet::new();
    let (mut unmeasured_ids, mut failed_ids): (Vec<&str>, Vec<&str>) = (Vec::new(), Vec::new());
    for (id, v) in rows {
        let reason = v.reason();
        let (line, kind) = match v.kind() {
            Kind::Passed => {
                ok += 1;
                match &v.reused {
                    Some(green) => (format!("ok            {id:<34} {}", green.text()), "passed"),
                    None => (format!("ok            {id:<34} {}", both(id, v.secs)), "passed"),
                }
            }
            Kind::Skipped if v.skip.as_ref().is_some_and(skip::SkipReason::is_inactive_app) => {
                inactive += 1;
                (format!("inactive      {id:<34} {reason}"), "inactive")
            }
            Kind::Skipped => {
                skip += 1;
                (format!("skip          {id:<34} {reason}"), "skipped")
            }
            Kind::NotMeasured => {
                unmeasured += 1;
                unmeasured_ids.push(id);
                (format!("NOT MEASURED  {id:<34} {reason}. Next: {}", v.next), "not measured")
            }
            Kind::Accepted => {
                accepted += 1;
                let by = if v.excused_by.as_deref() == Some(ADVISORY) {
                    format!(
                        "advisory at a push, which cannot hold the trial of its own pushed head, so it does not stop the push (decision 340). Next: {}",
                        v.next
                    )
                } else {
                    "named by its full id in PADDOCK_ACCEPT_NOT_MEASURED, logged".to_string()
                };
                (format!("ACCEPTED      {id:<34} not measured ({reason}); {by}"), "accepted")
            }
            Kind::Failed => {
                fail += 1;
                failed_ids.push(id);
                let shown = if v.tail.is_empty() {
                    String::new()
                } else {
                    format!("\n    {}", v.tail.replace('\n', "\n    "))
                };
                (
                    format!(
                        "FAIL          {id:<34} {}\n  ::error::{id}: {reason} Next step: {}{shown}",
                        both(id, v.secs),
                        v.next
                    ),
                    "failed",
                )
            }
            Kind::Broken => {
                broken += 1;
                (format!("CHECK BROKEN  {id:<34} {reason}. Next: {}", v.next), "broken")
            }
        };
        text.push_str(&line);
        text.push('\n');
        // A host-test row that passed although FLAKY tests outside the change's reach failed once: one loud line each (ER-12, decision 292).
        for o in &v.flaky_outside {
            text.push_str(&format!("  {}\n", flaky::line(o)));
        }
        // What the row's command warned about. Several rows say the same of the machine: that is shown at the first of them.
        let warnings: Vec<String> = if v.warnings.len() > WARNINGS_OF_A_ROW {
            vec![format!(
                "{} warnings in {}",
                v.warnings.len(),
                v.log.as_deref().unwrap_or("its log")
            )]
        } else {
            // It can quote text of the branch.
            let plain = |c: char| if c.is_control() { ' ' } else { c };
            let fresh = v.warnings.iter().filter(|w| warned.insert(w.as_str()));
            fresh.map(|w| w.chars().take(400).map(plain).collect()).collect()
        };
        for w in &warnings {
            text.push_str(&format!("  {w}\n"));
        }
        // Tests this machine could not run and CI does ([`Row::ci_owned`]): said with the row, never counted as passed (ER-33).
        if !v.ci_owned.is_empty() {
            text.push_str(&format!(
                "  CI-owned: {} test(s) not run here and not passed ({}): they need a test browser, and none was given; CI's crate jobs run them on every OS and fail without one\n",
                v.ci_owned.len(),
                v.ci_owned.join(", ")
            ));
        }
        let mut row = json!({"id": id, "verdict": kind});
        if !warnings.is_empty() {
            row["warnings"] = json!(warnings);
        }
        if let Some(s) = &v.skip {
            row["skip_reason"] = json!(s.code());
        }
        // The cause and the step's log beside the verdict (ER-27): a reader that prints only the verdict (merge sync-member) cannot say
        // why a row failed, which left a failed `gates-register` with no reason on train z.
        if !matches!(v.kind(), Kind::Passed | Kind::Skipped) {
            row["reason"] = json!(reason);
            row["next"] = json!(v.next);
            if let Some(l) = &v.log {
                row["log"] = json!(l);
            }
        }
        if let Some(t) = timings.get(id) {
            row["run_secs"] = json!(t.ran);
            row["queued_secs"] = json!(t.queued);
        }
        if !v.failed_tests.is_empty() {
            row["failed_tests"] = json!(v.failed_tests);
        }
        if let Some(p) = &v.first_panic {
            row["first_panic"] = json!(p);
        }
        if !v.ci_owned.is_empty() {
            row["ci_owned"] = json!(v.ci_owned);
        }
        if !v.flaky_outside.is_empty() {
            row["flaky_outside"] = json!(
                v.flaky_outside
                    .iter()
                    .map(|o| json!({"test": o.test, "why": o.why}))
                    .collect::<Vec<_>>()
            );
        }
        if let Some(green) = &v.reused {
            row["reused"] = json!({"green_at": green.time(), "run": green.run});
        }
        if let Some(g) = &v.ended_by {
            row["ended_by"] = json!(g);
            ended.push(format!("{id}: {g}"));
        }
        data.push(row);
    }
    // Which guard ended a step, in the summary (ER-27): a row that is not measured because its step was stopped says by what.
    text.push_str(&if ended.is_empty() {
        "guards: no step was ended by the watchdog or the row cap\n".to_string()
    } else {
        format!("guards: {} step(s) ended by a guard: {}\n", ended.len(), ended.join("; "))
    });
    text.push_str("CI also runs, and this gate does not:\n");
    for (what, why) in gates::NOT_RUN {
        text.push_str(&format!("  - {what}: {why}\n"));
    }
    text.push_str(&format!(
        "pre-push: {ok} passed, {fail} failed, {unmeasured} not measured, {accepted} accepted, {broken} broken, {skip} skipped{}. {}",
        if inactive > 0 {
            format!(
                ", {inactive} inactive (not checked: {}; the first lines say which run tests each app)",
                crate::active_apps::FILE
            )
        } else {
            String::new()
        },
        if fail + unmeasured + broken > 0 {
            "Not proven: do not push.".to_string()
        } else if accepted > 0 {
            format!("Pushed with {accepted} accepted not-measured row(s): those are not proven.")
        } else {
            "Safe to push.".to_string()
        }
    ));
    // The ids once more, on the last lines: output that gets cut (a hook's long table) still ends with what the author has to act on.
    if fail > 0 {
        text.push_str(&format!("\nFAILED ({fail}): {}", failed_ids.join("; ")));
    }
    if unmeasured > 0 {
        text.push_str(&format!("\nNOT MEASURED ({unmeasured}): {}", unmeasured_ids.join("; ")));
    }
    // 7 beats 5 and 6, and 5 beats 6: the worst finding decides.
    let exit = if broken > 0 {
        Exit::CheckBroken
    } else if fail > 0 {
        Exit::Findings
    } else if unmeasured > 0 {
        Exit::NotMeasured
    } else {
        Exit::Ok
    };
    let not_run: Vec<&str> = gates::NOT_RUN.iter().map(|(w, _)| *w).collect();
    Report::new(
        json!({ "gates": data, "passed": ok, "failed": fail, "not_measured": unmeasured, "accepted": accepted, "broken": broken, "skipped": skip, "inactive": inactive, "ci_only": not_run }),
        text,
    )
    .with_exit(exit)
}

/// The number that `git rev-list --count` printed. Without one the run ends: how many commits there are is not known, and that is not zero.
fn count_of(said: Result<String, crate::git::GitError>) -> Result<u32, CliError> {
    let not_known = |why: String| {
        CliError::failure(format!("How many commits the change has is not known: {why}."))
            .with_hint("Run it again. If it says the same, run `git rev-list --count <base>..HEAD` by hand to see why.")
    };
    let text = said.map_err(|e| not_known(e.to_string()))?;
    text.trim().parse().map_err(|_| not_known(format!("git counted {:?}", text.trim())))
}

/// The failure of a question the check can't go on without.
fn not_known(what: &'static str) -> impl Fn(String) -> CliError {
    move |why| {
        CliError::failure(format!("It is not known {what}: {why}.")).with_hint("Run `git status` to see what is wrong with the clone.")
    }
}

/// How many changes the working tree holds that are in no commit.
fn uncommitted(root: &Path) -> Result<usize, CliError> {
    let status = Git::new(root).text(&["status", "--porcelain"]);
    let status = status.map_err(|e| not_known("what the working tree changes")(e.into()))?;
    Ok(status.lines().filter(|l| !l.trim().is_empty()).count())
}

/// Where the commits of `tip` left `base`.
fn merge_base_of(root: &Path, base: &str, tip: &str) -> Result<String, CliError> {
    let next = format!("Run `git fetch origin` or pass --base <ref> (this check measures the push from {base}).");
    let found = Git::new(root)
        .merge_base(base, tip)
        .map_err(|why| CliError::failure(format!("The merge base of {base} and {tip} is not known: {why}.")).with_hint(next.clone()))?;
    found.ok_or_else(|| CliError::failure(format!("There is no merge base of {base} and {tip}.")).with_hint(next))
}

/// The change, notes for the header and the pushed commits beyond the first. Without pushed refs: files since the merge base
/// (committed, modified, untracked) and the range to HEAD. With them: the files and range of the first pushed commit only (the run
/// checks that commit in a worktree of its own, so a dirty tree is not part of it).
#[allow(clippy::type_complexity)]
fn discover(root: &Path, base: &str, files: &[String], pushed: &[String]) -> Result<(Change, Vec<String>, Vec<String>), CliError> {
    let merge_base = |tip: &str| merge_base_of(root, base, tip);
    // File names through the shared reader (`git::Git`): NUL-separated, never quoted, both names of a move
    // (`--no-renames`), so a file moved out of a workspace still plans that workspace and a non-ASCII path is the real one.
    let reader = crate::git::Git::new(root);
    let count = |mb: &str, tip: &str| count_of(reader.text(&["rev-list", "--count", &format!("{mb}..{tip}")]));
    let names = |args: &[&str]| {
        reader
            .paths(args)
            .map_err(|e| CliError::failure(format!("{e}.")).with_hint("Run it by hand to see why."))
    };
    // Every file a commit of the range touches, also one a later commit changes back: the tree diff alone would miss it, and the
    // commit is still one the push sends.
    let commit_files = |mb: &str, tip: &str| {
        names(&[
            "log",
            "--no-merges",
            "--no-renames",
            "-z",
            "--name-only",
            "--format=",
            &format!("{mb}..{tip}"),
        ])
    };
    let mut notes = Vec::new();
    // A list of files the caller gave (`--files`) is not measured from the base: checks that judge only what the push adds run in full.
    let mut base_known = true;
    let mut changed: Vec<String> = Vec::new();
    let mut ranges = Vec::new();
    let mut extra = Vec::new();
    // Whether the push renames or deletes a file (git's `-M`, the shared reader's one `--name-status` parse): the `moved-paths` row
    // runs only then. A read that fails answers "yes": the row runs and says what it cannot measure (ER-33), never a silent skip.
    let mut moved = false;
    if let Some((tip, rest)) = pushed.split_first() {
        extra.extend(rest.iter().cloned());
        let mb = merge_base(tip)?;
        notes.push(format!(
            "measured from {base} (merge base {mb}): every file the commits {mb}..{tip} change, one by one and in all"
        ));
        changed.extend(names(&["diff", "--name-only", "--no-renames", "-z", &mb, tip])?);
        changed.extend(commit_files(&mb, tip)?);
        // conformance: dropped-error — the row runs, and says what it cannot measure
        moved = reader.moves(&[&mb, tip]).map_or(true, |m| !m.is_empty());
        if count(&mb, tip)? > 0 {
            ranges.push(format!("{mb}..{tip}"));
        }
        let dirty = uncommitted(root)?;
        if dirty > 0 {
            notes.push(format!(
                "the working tree has {dirty} uncommitted change(s); they are not pushed and play no part in the check"
            ));
        }
    } else {
        let mb = merge_base("HEAD")?;
        if files.is_empty() {
            changed.extend(names(&["diff", "--name-only", "--no-renames", "-z", &mb])?);
            changed.extend(commit_files(&mb, "HEAD")?);
            changed.extend(names(&["ls-files", "-z", "--others", "--exclude-standard"])?);
            // conformance: dropped-error — the row runs, and says what it cannot measure
            moved = reader.moves(&[&mb]).map_or(true, |m| !m.is_empty());
            let dirty = uncommitted(root)?;
            if dirty > 0 {
                notes.push(format!(
                    "the working tree has {dirty} uncommitted change(s); they are checked here but a push does not send them"
                ));
            }
        } else {
            changed.extend(files.iter().cloned());
            base_known = false;
        }
        if count(&mb, "HEAD")? > 0 {
            ranges.push(format!("{mb}..HEAD"));
        }
    }
    changed.sort();
    changed.dedup();
    Ok((
        Change {
            files: changed,
            ranges,
            base: base_known.then(|| base.to_string()),
            moved,
        },
        notes,
        extra,
    ))
}

/// The planner's request for this change. Committed changes are planned from their commit range (base mode): files mode compares HEAD
/// with the working tree, so it cannot read a committed workflow or traced script and used to answer "everything" for any push that
/// touched one (ER-21, ER-33). A pushed commit is planned as `<merge base>..<pushed commit>`; a person's run on a clean tree as
/// `<merge base>..HEAD`. Only a list of files the caller gave, or a run with uncommitted or untracked files, plans files.
fn plan_request(root: &Path, base: &str, files: &[String], pushed: &[String], change: &Change) -> Result<Request, CliError> {
    let range = match pushed.first() {
        Some(tip) => Some((merge_base_of(root, base, tip)?, tip.clone())),
        None if files.is_empty() && uncommitted(root)? == 0 => Some((merge_base_of(root, base, "HEAD")?, "HEAD".to_string())),
        None => None,
    };
    let (files, base, head) = match range {
        Some((mb, tip)) => (Vec::new(), Some(mb), tip),
        None => (change.files.clone(), None, "HEAD".into()),
    };
    Ok(Request {
        files,
        all: false,
        explain: true,
        root: None,
        base,
        head,
    })
}

/// An app's CI contract (`apps/<app>/paddock.ci.json`), `None` when it has none. `Err` says why it is not known.
fn app_contract(root: &Path, app: &str) -> Result<Option<Value>, String> {
    use crate::ci_run::contract::{load, path_of};
    if matches!(there(path_of(root, app).metadata()), There::No) {
        return Ok(None);
    }
    load(root, app).map(Some)
}

/// The nextest configuration file (`nextestConfig`, repository-relative) the contract of the app that owns workspace `ws` names: the one
/// reader of it, for the push gate's facts and the remote gate job alike (ER-22).
pub fn nextest_config_of(root: &Path, ws: &str) -> Option<String> {
    let app = ws.strip_prefix("apps/").and_then(|r| r.split('/').next())?;
    let not_known = format!("which nextest configuration {app} has is not known");
    crate::log_text::or_warn(app_contract(root, app), &not_known)??["nextestConfig"]
        .as_str()
        .map(str::to_string)
}

/// What the repository says that the plan does not: the conformance contract's check list, the apps that lint Windows, the CI image.
fn read_facts(root: &Path, plan: &Value, env: &HashMap<String, String>, ex: &dyn exec::Exec) -> Facts {
    let ci = crate::ci_run::contract::conformance_args_at(root);
    let mut windows = std::collections::BTreeSet::new();
    let mut nextest_config = std::collections::BTreeMap::new();
    for ws in gates::workspaces(plan) {
        let Some(app) = ws.strip_prefix("apps/").and_then(|r| r.split('/').next()) else {
            continue;
        };
        let not_known = format!("what {app} declares is not known, so its Windows lint runs");
        let Some(contract) = crate::log_text::or_warn(app_contract(root, app), &not_known) else {
            windows.insert(ws);
            continue;
        };
        if let Some(cfg) = contract.as_ref().and_then(|c| c["nextestConfig"].as_str()) {
            nextest_config.insert(ws.clone(), cfg.to_string());
        }
        if contract.is_some_and(|c| c["windowsClippy"] == true) {
            windows.insert(ws);
        }
    }
    let scripts = "apps/pitwall/scripts/ci";
    let tests = match there(crate::look::listing(&root.join(scripts))) {
        There::Yes(entries) => {
            let names = entries.iter().map(|e| e.file_name().to_string_lossy().to_string());
            let mut tests: Vec<String> = names
                .filter(|n| n.ends_with(".test.mjs"))
                .map(|n| format!("scripts/ci/{n}"))
                .collect();
            tests.sort();
            Ok(tests)
        }
        There::No => Ok(Vec::new()),
        There::NotKnown(e) => Err(e.to_string()),
    };
    Facts {
        conformance: Some(ci),
        conformance_env: None,
        windows_clippy: windows,
        member_gate: false,
        landing: false,
        builds: BuildsIn::Checkout,
        pitwall_tests: tests,
        dev_exe: ex.dev_program(),
        tree_exe: None,
        target_dir: env.get("CARGO_TARGET_DIR").cloned(),
        inactive: Ok(Default::default()),
        test_filters: Default::default(),
        flaky_reach: Err("the change's reach was not read".into()),
        nextest_config,
        reached: Default::default(),
        goldens: Ok(Vec::new()),
        overlap: Default::default(),
        rule54: Default::default(),
        repo_inputs: crate::repo_inputs::load(root),
    }
}

/// The apps whose own rows this run leaves out: the apps of the tree (`apps/<app>/paddock.ci.json`) that the checked tree's
/// `docs/ci-active-apps.toml` does not name, read through its one accessor ([`crate::active_apps`], ER-42); none with `--all-apps`.
/// A set that cannot be read, or that names an app the tree does not have, is an error (the `active-apps` row is broken), never "no
/// app" and never "every app off".
pub fn inactive_apps(
    root: &Path,
    apps: &std::collections::BTreeSet<String>,
    all_apps: bool,
) -> Result<std::collections::BTreeSet<String>, String> {
    if all_apps {
        return Ok(Default::default());
    }
    let set = crate::active_apps::ActiveApps::load(root)?;
    set.check_known(apps)?;
    Ok(crate::active_apps::inactive(&set, apps, &Default::default(), &[]))
}

/// The header line that names the apps left out (or says `--all-apps` runs them all).
/// `contracts` are the graph's, for who tests each ([`crate::active_apps::tested_by_each`]).
pub fn inactive_note(
    inactive: &Result<std::collections::BTreeSet<String>, String>,
    all_apps: bool,
    contracts: &std::collections::BTreeMap<String, Value>,
) -> Option<String> {
    match inactive {
        _ if all_apps => Some(format!(
            "--all-apps: every app's rows run, whatever {} says",
            crate::active_apps::FILE
        )),
        Ok(off) if !off.is_empty() => Some(format!(
            "{}: {}; their own build checks are not run here and are not passes (tested: {}; `--all-apps` runs them here)",
            gates::inactive_label(),
            off.iter().cloned().collect::<Vec<_>>().join(", "),
            crate::active_apps::tested_by_each(off, contracts)
        )),
        Ok(_) => None,
        Err(why) => Some(format!(
            "the active apps cannot be read ({why}): every app's rows run, and the active-apps row is broken"
        )),
    }
}

/// Why conformance's npm install is not usable (the environment is not ready), or None when it is. The throw-away worktree links
/// this checkout's `node_modules` in (Unix only); a stale install fails inside conformance as "yaml cannot be loaded", which reads as
/// a finding, so each dependency's version in `node_modules/.package-lock.json` is compared with `package-lock.json` first.
fn node_env_problem(windows_throwaway: bool, read: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    if windows_throwaway {
        return Some("the throw-away worktree has no node_modules (it is linked in on Unix only, not on Windows)".into());
    }
    let json = |p: &str| crate::log_text::or_warn(serde_json::from_str::<Value>(&read(p)?), &format!("what {p} says is not known"));
    let Some(installed) = json("node_modules/.package-lock.json") else {
        return Some("node_modules/.package-lock.json cannot be read (nothing is installed here)".into());
    };
    let (Some(lock), Some(manifest)) = (json("package-lock.json"), json("conformance/package.json")) else {
        return Some("package-lock.json or conformance/package.json cannot be read".into());
    };
    let names = ["dependencies", "devDependencies"]
        .iter()
        .filter_map(|k| manifest[k].as_object())
        .flat_map(|o| o.keys().cloned())
        .collect::<Vec<_>>();
    for name in names {
        for place in [format!("node_modules/{name}"), format!("conformance/node_modules/{name}")] {
            let Some(want) = lock["packages"][&place]["version"].as_str() else {
                continue;
            };
            let have = installed["packages"][&place]["version"].as_str();
            if have != Some(want) {
                return Some(format!(
                    "{place} is {} in node_modules but {want} in package-lock.json",
                    have.map_or("missing".to_string(), str::to_string)
                ));
            }
        }
    }
    None
}

/// One line per decision about a known commit, in the state folder: the shas, the remote, how fresh the ref lookup was and which
/// evidence decided (ER-27). A failed write is not an error of the push.
fn log_known(state: &Path, pushed: &[String], remote: Option<&str>, trail: &[String]) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let line = format!(
        "{now} shas={} remote={} | {}",
        pushed.join(","),
        remote.unwrap_or("-"),
        trail.join(" | ")
    );
    crate::log_text::keep(&state.join("known-commits.log"), line);
}

#[cfg(test)]
mod tests;
