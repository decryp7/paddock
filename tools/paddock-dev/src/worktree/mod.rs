//! `dev worktree` (ADR 0083, RT-3): one tool makes, claims and removes agent worktrees, so that a
//! worktree is always locked with an owner note and bound to its agent, and no cleanup removes a locked one.
//!
//! - [`ops`]: `add`, `claim`, `reassign`, `release`, `drop`, each under the owner map's lock;
//! - [`inventory`]: `list` and `clean` (only unlocked, merged, clean, unused worktrees; never by force; the one
//!   exception is the landing step's own `clean --landed`, which also drops the locked worktrees of a landed branch, user decision 235);
//! - [`away`]: how the folder of a removed worktree goes, and what a stopped removal left;
//! - [`branches`]: the branches that are not on a base, the one reader of them;
//! - [`build_dir`]: `build-dir`, the recorded build folder of the worktree you are in;
//! - [`owners`]: the owner map `<git-common-dir>/paddock/owners.json`, which the guard hook (RT-7) reuses;
//! - [`expiry`]: when a lock's owner is proven gone and `clean` may release it (user decision 380);
//! - [`note`], [`git`], [`procs`]: the lock note and UTC time, git and the repository, and the folders processes are in.
//!
//! The engine reads no Paddock path: the base ref is the default of
//! `--base`, so it can move to a generic tool (RT plan, "Generic code stays generic").
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

/// The remote branch `main` may only trail: what "merged" means by default.
pub const REMOTE_MAIN: &str = "origin/main";

pub(crate) mod away;
pub mod branches;
pub mod build_dir;
pub mod expiry;
pub mod git;
pub mod inventory;
pub mod kept_in;
pub mod note;
pub mod ops;
pub mod overlap;
pub mod owners;
pub mod pool;
pub mod procs;

use crate::process_env::var as env;
use clap::{Args, Subcommand};
use paddock_cli::{CliError, Report};
use std::path::PathBuf;

/// `dev worktree ...`
#[derive(Subcommand)]
pub enum WorktreeCommand {
    /// Make a worktree under the worktree root: always locked, with an owner note, a full checkout (`--profile gates`), on a
    /// new branch or attached to an existing one (local or remote); refuses an existing path, one in the owner
    /// map, or one inside another checkout. Not yet printed: CARGO_TARGET_DIR and the e2e port (they come with RT-6).
    Add(AddArgs),
    /// Bind a locked worktree to the calling agent (refuses an unknown, unlocked or other-owned one).
    Claim(PathArgs),
    /// Coordinator only: clear a worktree's owner entry and keep its lock.
    Reassign(PathArgs),
    /// Unlock a worktree and forget its owner (its owner, or the coordinator).
    Release(PathArgs),
    /// Remove your own worktree, or any unlocked unowned one (after `release`), whoever calls; refuses unpushed commits and
    /// uncommitted changes. Files that git ignores go with the folder. `--kept-in <bundle>` lets commits no remote has go when that git bundle holds them; `--dry-run` shows the plan.
    Drop(DropArgs),
    /// Every worktree: branch, lock note, owner, lock age, merged, dirty and in use.
    List(ListArgs),
    /// Remove worktrees that are unlocked, merged, clean and not in use (never rm, never force), with their recorded build
    /// folders. Files that git ignores go with the folder. `--landed <branch>` is the landing step: once that branch is in `--base`, its worktree goes although
    /// it is locked, and so do those of the branches `--member` names.
    Clean(CleanArgs),
    /// Print the build folder for the worktree you are in and one workspace (`<dev-targets>/<worktree>-<hash>-<workspace>`), made
    /// and recorded so that `drop` and `clean` remove it with the worktree; pass it as `--config build.target-dir='<it>'`.
    BuildDir(BuildDirArgs),
    /// Make the worktree you are in ready: the prerequisites of docs/prerequisites.toml that are missing or stale (the eager ones, or
    /// the ones `--needs` names with what they require), once each under one lock of this worktree. A machine tool is checked and named,
    /// never installed.
    Ready(ReadyCmdArgs),
}

/// Who is calling and where the repository is.
///
/// The agent id is **self-declared** (an argument or PADDOCK_AGENT_ID) until the guard hook (RT-7) passes the real
/// `agent_id`: these commands keep honest agents from each other's worktrees, they do not stop a caller that lies.
#[derive(Args)]
pub struct Common {
    /// The repository (default: the current folder's).
    #[arg(long, global = true)]
    repo: Option<PathBuf>,
    /// The calling agent's id, self-declared until RT-7's hook passes it (default: PADDOCK_AGENT_ID; none means the coordinator).
    #[arg(long, global = true)]
    agent: Option<String>,
    /// The calling agent's type (default: PADDOCK_AGENT_TYPE).
    #[arg(long, global = true)]
    agent_type: Option<String>,
}

/// What `add` checks out. One profile today: the enum is the place for another one (a named cone someone measured and a gate
/// reads in full), so `--profile` does not change shape when it comes; until then `--sparse` is the only other choice.
#[derive(Clone, Copy, clap::ValueEnum)]
pub enum Profile {
    /// A full checkout: nothing a gate reads is missing.
    Gates,
}

/// `add`'s arguments.
#[derive(Args)]
pub struct AddArgs {
    /// The folder name (one component); the worktree is made at <root>/<name>.
    name: String,
    /// The commit-ish to start from (for example origin/main).
    #[arg(long)]
    base: String,
    /// The new branch (default: the name). Not with --detach.
    #[arg(short = 'b', long = "branch", conflicts_with = "detach")]
    branch: Option<String>,
    /// What it is for: <role>:<task>, for example implementer:RT-3.
    #[arg(long)]
    owner: String,
    /// A review copy at the base: no branch.
    #[arg(long)]
    detach: bool,
    /// What to check out: `gates` (the default) is a full checkout, everything conformance, `gates check`
    /// and `dev plan` read. Measurements: docs/benchmarks.md, "Full against sparse worktree checkout".
    #[arg(long, value_enum, default_value = "gates", conflicts_with = "sparse")]
    profile: Profile,
    /// Sparse cone folders (comma separated). Only with --detach, for a review copy that reads a few folders. A review copy
    /// that runs the gates (conformance, `gates check`, `dev plan`) needs no --sparse: leave it out.
    #[arg(long, value_delimiter = ',')]
    sparse: Vec<String>,
    /// The folder all agent worktrees go under (default: git config paddock.worktreeRoot, then PADDOCK_WORKTREE_ROOT).
    /// The tool refuses a path inside the primary checkout or another worktree.
    #[arg(long)]
    root: Option<PathBuf>,
    /// The pid of the long-lived agent process that owns the worktree; its identity (pid and start time) goes into the lock note, and
    /// once that process is gone `clean` may release the lock of pushed, clean work. Default: PADDOCK_SESSION_PID (`none` records no
    /// session), else the nearest `claude` ancestor of this command, else no session (such a lock is released only after 7 days).
    #[arg(long)]
    session_pid: Option<u32>,
    /// The roadmap entry this work is (default: the one that names the branch, or a new one). Only where the repository has a roadmap
    /// (`./dev roadmap`): the start is refused, before anything is made, while the place in building is taken.
    /// A branch `measure/<name>` never lands: it takes no place and has no entry.
    #[arg(long, value_name = "NUMBER", conflicts_with = "detach")]
    entry: Option<u32>,
    /// Pass the roadmap's limit, with the reason. There is one urgent entry in all.
    #[arg(long, value_name = "REASON", conflicts_with = "detach")]
    urgent: Option<String>,
    #[command(flatten)]
    common: Common,
}

/// A command that takes one worktree path.
#[derive(Args)]
pub struct PathArgs {
    /// The worktree.
    path: PathBuf,
    #[command(flatten)]
    common: Common,
}

/// `drop`'s arguments.
#[derive(Args)]
pub struct DropArgs {
    /// The worktree.
    path: PathBuf,
    /// A git bundle that holds the commits no remote has (checked with `git bundle verify`; the worktree's HEAD must be in it).
    /// Every other refusal stays.
    #[arg(long, value_name = "BUNDLE")]
    kept_in: Option<PathBuf>,
    /// Check everything and say what would be removed; remove nothing.
    #[arg(long)]
    dry_run: bool,
    #[command(flatten)]
    common: Common,
}

/// `list`'s arguments.
#[derive(Args)]
pub struct ListArgs {
    /// What "merged" means.
    #[arg(long, default_value = REMOTE_MAIN)]
    base: String,
    #[command(flatten)]
    common: Common,
}

/// `clean`'s arguments.
#[derive(Args)]
pub struct CleanArgs {
    /// What "merged" means.
    #[arg(long, default_value = REMOTE_MAIN)]
    base: String,
    /// Say what would be removed and remove nothing.
    #[arg(long)]
    dry_run: bool,
    /// The landing step: a branch that is already in `--base`. Drops its worktree and those of the `--member` branches even when
    /// locked; keeps, with the reason, any that is dirty, unpushed, stashed, not in the base or used by a process. Run it from
    /// outside these worktrees.
    #[arg(long, value_name = "BRANCH")]
    landed: Option<String>,
    /// A side branch that was merged into the landed one (repeatable).
    #[arg(long = "member", value_name = "BRANCH", requires = "landed")]
    members: Vec<String>,
    #[command(flatten)]
    common: Common,
}

/// `build-dir`'s arguments.
#[derive(Args)]
pub struct BuildDirArgs {
    /// The workspace the folder is for: one plain name, for example `crates` or `debrief` (one folder per workspace, ER-51).
    workspace: String,
    /// The folder of the Windows lint (`cargo xwin clippy`) inside it, the one the push check uses: beside other builds it waits for no lock.
    #[arg(long)]
    windows_lint: bool,
    #[command(flatten)]
    common: Common,
}

/// Arguments of `dev worktree ready`.
#[derive(Args)]
pub struct ReadyCmdArgs {
    #[command(flatten)]
    ready: crate::prerequisites::ReadyArgs,
    #[command(flatten)]
    common: Common,
}

fn repo_of(repo: Option<&PathBuf>) -> Result<git::Repo, CliError> {
    let from = match repo {
        Some(r) => r.clone(),
        None => std::env::current_dir().map_err(|e| CliError::failure(format!("Cannot read the current folder: {e}.")))?,
    };
    git::Repo::discover(&from)
        .map_err(|e| CliError::failure(e.to_string()).with_hint("Run it inside the repository, or pass --repo <folder>."))
}

/// `report` with what the roadmap says about it below its text and under `roadmap` in its data; unchanged when it says nothing.
fn with_lines(mut report: Report, lines: &[String]) -> Report {
    if !lines.is_empty() {
        report.text = format!("{}\n{}", report.text, lines.join("\n"));
        report.data["roadmap"] = serde_json::json!(lines);
    }
    report
}

/// Runs a `worktree` command. `merges` is the landing's judgement of a cleared branch, which the roadmap asks for after a change.
pub fn command(c: WorktreeCommand, merges: crate::roadmap::Merges) -> Result<Report, CliError> {
    let (common, ..) = match &c {
        WorktreeCommand::Add(a) => (&a.common, ()),
        WorktreeCommand::Claim(a) | WorktreeCommand::Reassign(a) | WorktreeCommand::Release(a) => (&a.common, ()),
        WorktreeCommand::Drop(a) => (&a.common, ()),
        WorktreeCommand::List(a) => (&a.common, ()),
        WorktreeCommand::Clean(a) => (&a.common, ()),
        WorktreeCommand::BuildDir(a) => (&a.common, ()),
        WorktreeCommand::Ready(a) => (&a.common, ()),
    };
    let repo = repo_of(common.repo.as_ref())?;
    let caller = ops::Caller::resolve(common.agent.as_deref(), common.agent_type.as_deref(), &env)?;
    match c {
        WorktreeCommand::Add(a) => {
            match a.profile {
                // The only profile: a full checkout, which `add` makes whenever no `--sparse` is given.
                Profile::Gates => {}
            }
            let root = ops::resolve_root(
                crate::kept_names::For::Kept(crate::kept_names::Kept::Worktrees),
                &repo,
                a.root.as_deref(),
                &env,
            )?;
            let session = expiry::resolve_session(a.session_pid, &env)?;
            let branch = (!a.detach).then(|| a.branch.as_deref().unwrap_or(&a.name));
            // Here and not in `ops::add`, which review copies and the pool use too.
            let now = crate::roadmap::now()?;
            let named = crate::roadmap::Named {
                entry: a.entry,
                urgent: a.urgent.as_deref(),
            };
            let started = match branch {
                Some(branch) => crate::roadmap::before_add(&repo, branch, &a.owner, named, &now)?,
                None => None,
            };
            let made = ops::add(
                &repo,
                &caller,
                &ops::AddRequest {
                    name: &a.name,
                    root: &root,
                    branch,
                    base: &a.base,
                    owner: &a.owner,
                    sparse: &a.sparse,
                    session,
                },
            );
            match (made, started) {
                (Ok(report), Some(started)) => Ok(with_lines(report, &started.made(&crate::roadmap::Machine::new(repo, merges)))),
                (Err(e), Some(started)) => {
                    started.failed(&now);
                    Err(e)
                }
                (made, None) => made,
            }
        }
        WorktreeCommand::Claim(a) => ops::claim(&repo, &caller, &a.path),
        WorktreeCommand::Reassign(a) => ops::reassign(&repo, &caller, &a.path),
        WorktreeCommand::Release(a) => ops::release(&repo, &caller, &a.path),
        WorktreeCommand::Drop(a) => {
            // Read first: a dropped worktree can no longer say what it held.
            let held = crate::roadmap::held_by(&a.path);
            let report = ops::drop_own(
                &repo,
                &caller,
                &a.path,
                &ops::DropOptions {
                    kept_in: a.kept_in.as_deref(),
                    dry_run: a.dry_run,
                },
                &env,
            )?;
            let Some(held) = held.filter(|_| !a.dry_run) else {
                return Ok(report);
            };
            let now = crate::roadmap::now()?;
            let sight = crate::roadmap::Machine::new(repo.clone(), merges);
            Ok(with_lines(report, &crate::roadmap::after_drop(&repo, &held, &now, &sight)))
        }
        WorktreeCommand::List(a) => inventory::list(&repo, &a.base),
        WorktreeCommand::Clean(a) => {
            let landed = a.landed.map(|branch| inventory::Landed {
                branch,
                members: a.members,
            });
            inventory::clean(&repo, &a.base, a.dry_run, landed.as_ref(), &caller, &env)
        }
        WorktreeCommand::BuildDir(a) => build_dir::run(&repo, &a.workspace, a.windows_lint, &env),
        WorktreeCommand::Ready(a) => crate::prerequisites::command(&repo, &a.ready),
    }
}
