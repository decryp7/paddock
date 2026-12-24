//! The one "safe to remove" check (user decision 2026-11-12): every tool that deletes a folder under the work disks' dev-targets
//! roots or a worktree path goes through [`remove`], and it deletes only on positive proof, worked out again right before the
//! removal and never taken from an index or an earlier look:
//!
//! - the folder has an owner record ([`crate::disk::record`]);
//! - it lies strictly below an allowed root, reached without a symlink (the folder itself is no symlink and its real path is
//!   below the real root);
//! - no process has its current folder at or below it;
//! - and whatever else the row of its class in [`rules`] asks (age, holder, open files);
//! - every git repository or worktree at any depth below it (a `.git` file or folder) is clean (no modified or untracked
//!   files), has no stash, has a remote, and has no commit that is on no remote; a linked worktree is also not locked and not
//!   claimed by an agent. The one exception: a folder that is scratch by declaration ([`crate::kept_folders::declared_scratch`]:
//!   a worktree's test temp folder and its agent scratch folder; roadmap 1116 and 1683) needs no git proof and the walk for
//!   repositories is not made (landings and the scheduled clean kept 478 of them with "no remote branch" and "N commits that are
//!   on no remote").
//!
//! [`remove_under`] (in `safe_remove/guard.rs`) is the lighter entry the CI host steps use for paths that are not recorded folders
//! (a file, a link, a cache folder): strictly under an explicit root that is not a home folder, a drive root or a top-level
//! folder, and no link on the way. [`remove`] applies the same root rule to its allowed roots.
//!
//! A fact that cannot be established is a refusal, never a pass: an unreadable process list (every process list on Windows),
//! a git error, a repository without any remote, a walk that hit its limit. `tests/it/safe_remove_lint.rs` fails when other
//! code in `tools/` deletes folders without going through here (apart from the listed callers that adopt it later).

mod guard;
pub mod rules;

use crate::disk::record;
use crate::worktree::git::{Repo, WorkState, git_at, key, worktrees};
use crate::worktree::owners::OwnerStore;
use crate::worktree::procs;
use paddock_env::winpath;
use paddock_proc::{Claim, InstanceLock};
pub use rules::Class;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

// The root-and-link guard of the CI host steps (`remove_under`): any path under an explicit root, no owner record needed.
pub use guard::{RemoveError, Rules, check_root, check_root_for, children, remove_in_mount, remove_under, strictly_under};

/// The longest the walk for nested repositories runs for one folder.
pub const WALK_LIMIT: Duration = Duration::from_secs(300);
/// The most entries that walk looks at before it refuses.
pub const WALK_ENTRIES: u64 = 20_000_000;

/// What was proved about a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proof {
    /// The folder is a linked git worktree (its `.git` is a file): it is removed through `git worktree remove`.
    pub linked_worktree: bool,
    /// The folders holding a `.git`, the folder itself included when it is one.
    pub repos: Vec<PathBuf>,
}

/// Why a folder was kept.
pub type Refusal = String;

/// The current folders of running processes as [`crate::worktree::procs::process_folders`] answers (an error on Windows).
pub type ProcessFolders = Result<Vec<PathBuf>, String>;

/// Checks `path` against `roots`, reading the process list now.
pub fn check(path: &Path, roots: &[PathBuf]) -> Result<Proof, Refusal> {
    check_with(path, roots, procs::process_folders())
}

/// [`check`] with the process list given (tests; [`remove`] reads it fresh).
pub fn check_with(path: &Path, roots: &[PathBuf], processes: ProcessFolders) -> Result<Proof, Refusal> {
    check_limited(path, roots, processes, WALK_LIMIT, WALK_ENTRIES)
}

/// What a caller asks to have removed. The function, not the caller, decides what that class needs ([`rules`]); a recorded folder
/// whose record says test temp or agent scratch is judged as that, whatever the caller calls it.
pub enum Kind<'a> {
    /// A folder with an owner record.
    Recorded,
    /// The calling run's own temp folder, with the lock the run holds beside it (`None`: no lock, so nothing is removed).
    RunTmp(Option<&'a InstanceLock>),
    /// A `target` or `node_modules` of `worktree`.
    BuildOutput {
        /// The linked worktree it is in.
        worktree: &'a Path,
        /// A size cap takes it, under the lane lock the caller holds: neither the age nor the lane is asked.
        over_cap: bool,
    },
    /// A linked worktree of `repo`.
    Worktree {
        /// Its repository.
        repo: &'a Repo,
        /// What the caller has already established.
        allow: Allow,
    },
}

/// What a caller of a worktree removal has established itself.
#[derive(Debug, Clone, Default)]
pub struct Allow {
    /// The lock does not keep it: the landing named it, or its own agent drops it.
    pub lock: bool,
    /// A claim does not keep it: the caller is the claimant, or checked the owner map under its lock.
    pub claim: bool,
    /// Current folders are not asked: the claimant drops its own worktree.
    pub current_folder: bool,
    /// The HEAD a `--kept-in` bundle holds: its commits need not be on a remote.
    pub covered_head: Option<String>,
}

/// What is known about the processes, and the time.
pub struct Seen<'a> {
    /// Their current folders.
    pub processes: ProcessFolders,
    /// Their open files, read only for the classes that ask.
    pub open: &'a dyn Fn() -> Result<Vec<PathBuf>, String>,
    /// Seconds since the epoch.
    pub now: u64,
}

impl Seen<'static> {
    /// `processes`, with the open files and the clock of this machine.
    pub fn with(processes: ProcessFolders) -> Self {
        Seen {
            processes,
            open: &procs::open_paths,
            now: crate::worktree::note::now_secs(),
        }
    }
}

/// [`check_with`] with the walk's limits given.
pub fn check_limited(path: &Path, roots: &[PathBuf], processes: ProcessFolders, limit: Duration, entries: u64) -> Result<Proof, Refusal> {
    judge(&Kind::Recorded, path, roots, &Seen::with(processes), limit, entries)
}

/// Every question of the class, and no delete: what [`remove_kind`] would answer now.
pub fn check_kind(kind: &Kind<'_>, path: &Path, roots: &[PathBuf], seen: &Seen<'_>) -> Result<Proof, Refusal> {
    judge(kind, path, roots, seen, WALK_LIMIT, WALK_ENTRIES)
}

fn class_of_record(path: &Path) -> Result<Class, Refusal> {
    match record::read(path) {
        Ok(Some(r)) if r.owner == crate::kept_folders::SCRATCH_OWNER => Ok(Class::Scratch),
        Ok(Some(r)) if r.owner == crate::kept_folders::TEST_TMP_OWNER => Ok(Class::TestTmp),
        Ok(Some(_)) => Ok(Class::Recorded),
        Ok(None) => Err("it has no owner record".into()),
        Err(e) => Err(format!("its owner record is unreadable ({e})")),
    }
}

fn judge(kind: &Kind<'_>, path: &Path, roots: &[PathBuf], seen: &Seen<'_>, limit: Duration, entries: u64) -> Result<Proof, Refusal> {
    // Ours.
    let (class, real) = match kind {
        Kind::Recorded => {
            let real = under_root(path, roots, home_dir().as_deref())?;
            (class_of_record(path)?, real)
        }
        Kind::RunTmp(_) => {
            // No home here: the roots are the worktree's own folder, and a test's HOME lies inside a run's folder below it.
            let real = under_root(path, roots, None)?;
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            let below_tt = path.parent().and_then(Path::parent).and_then(Path::file_name)
                == Some(std::ffi::OsStr::new(crate::kept_folders::TEST_TMP_CONTAINER));
            if !crate::kept_folders::is_run_name(name) || !below_tt {
                return Err("it is not a run's temp folder".into());
            }
            (Class::RunTmp, real)
        }
        Kind::BuildOutput { worktree, over_cap } => {
            let real = under_root(path, std::slice::from_ref(&worktree.to_path_buf()), home_dir().as_deref())?;
            crate::disk::idle::ours(worktree, path, *over_cap)?;
            (Class::BuildOutput, real)
        }
        Kind::Worktree { repo, allow } => {
            let real = winpath::real_verbatim(path).map_err(|e| format!("its real path cannot be resolved ({e})"))?;
            worktree_questions(path, repo, allow, seen)?;
            (Class::Worktree, real)
        }
    };
    let rule = rules::rule(class);
    let linked_worktree = std::fs::symlink_metadata(real.join(".git")).is_ok_and(|m| m.is_file());
    // The worktree's own questions are asked above, with what the caller established.
    if class == Class::Worktree {
        let mut repos = find_repos(&real, limit, entries)?;
        for r in repos.iter().filter(|r| **r != real) {
            repo_proof(r, &real)?;
        }
        repos.retain(|r| *r != real);
        repos.insert(0, real);
        return Ok(Proof { linked_worktree, repos });
    }
    // Age.
    if let Some(age) = rule.age {
        let young = match kind {
            Kind::BuildOutput { over_cap: true, .. } => false,
            Kind::BuildOutput { worktree, .. } => {
                let since = seen.now.saturating_sub(age.as_secs());
                rules::last_sign(worktree, since + 1)? > since
            }
            _ if class == Class::TestTmp && worktree_is_gone(path) => false,
            _ => {
                let used = record::read(path).ok().flatten().map_or(0, |r| r.last_used);
                used > seen.now.saturating_sub(age.as_secs()) || !rules::untouched_for(&real, age, seen.now)?
            }
        };
        if young {
            return Err(format!("it was written in the last {}", span(age)));
        }
    }
    // Holder.
    if rule.holder {
        match kind {
            Kind::RunTmp(lock) => {
                if lock.is_none() {
                    return Err("the run holds no lock on it, so whether the run ended is not known".into());
                }
            }
            Kind::BuildOutput { worktree, over_cap } => crate::disk::idle::holder(worktree, &seen.processes, *over_cap)?,
            _ => no_live_run(&real)?,
        }
    }
    // Processes.
    let inside = |folders: &[PathBuf]| procs::any_inside(folders, path) || procs::any_inside(folders, &real);
    if rule.current_folder {
        let folders = seen
            .processes
            .as_ref()
            .map_err(|e| format!("the process list cannot be read ({e}), so whether something uses it is not known"))?;
        // For a build output, a process anywhere in its worktree may be about to use it.
        let in_worktree = matches!(kind, Kind::BuildOutput { worktree, .. } if procs::any_inside(folders, worktree));
        if inside(folders) || in_worktree {
            return Err("a process has its current folder inside".into());
        }
    }
    if rule.open_files {
        let open = (seen.open)()
            .map_err(|e| format!("the processes' open files cannot be read ({e}), so whether something uses it is not known"))?;
        let top = match kind {
            Kind::BuildOutput { worktree, .. } => winpath::real(worktree).unwrap_or_else(|_| worktree.to_path_buf()),
            _ => real.clone(),
        };
        if open.iter().any(|p| p.starts_with(&top) || p.starts_with(path)) {
            return Err("a process has a folder or file inside".into());
        }
    }
    // Repositories inside.
    let repos = if rule.repositories {
        find_repos(&real, limit, entries)?
    } else {
        Vec::new()
    };
    for r in &repos {
        repo_proof(r, &real)?;
    }
    Ok(Proof { linked_worktree, repos })
}

fn span(age: Duration) -> String {
    let hours = age.as_secs() / 3600;
    if hours < 72 {
        format!("{hours} hours")
    } else {
        format!("{} days", hours / 24)
    }
}

/// Whether the folder's record names a worktree that is no longer there.
fn worktree_is_gone(path: &Path) -> bool {
    record::read(path)
        .ok()
        .flatten()
        .is_some_and(|r| !r.link.is_empty() && matches!(Path::new(&r.link).try_exists(), Ok(false)))
}

/// Refuses while a run holds a lock file directly in `dir` (`<run>.lock` of [`crate::kept_folders::RunTmp`]).
fn no_live_run(dir: &Path) -> Result<(), Refusal> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("{} cannot be read ({e})", dir.display()))?;
    for e in entries {
        let p = e.map_err(|e| format!("{} cannot be listed ({e})", dir.display()))?.path();
        if p.extension().is_some_and(|x| x == "lock") && p.is_file() {
            match InstanceLock::claim(&p) {
                Ok(Claim::Held) => return Err("a run holds its temp folder inside".into()),
                Ok(_) => {}
                Err(e) => return Err(format!("whether a run holds {} is not known ({e})", p.display())),
            }
        }
    }
    Ok(())
}

/// The questions of a worktree removal about the worktree itself: listed, linked, not held, no process inside, nothing unsaved.
fn worktree_questions(path: &Path, repo: &Repo, allow: &Allow, seen: &Seen<'_>) -> Result<(), Refusal> {
    let me = key(path);
    let list = worktrees(repo).map_err(|e| format!("its repository's worktrees cannot be listed ({e})"))?;
    let at = list
        .iter()
        .position(|w| key(Path::new(&w.path)) == me)
        .ok_or("git does not list it as a worktree")?;
    if at == 0 || !std::fs::symlink_metadata(path.join(".git")).is_ok_and(|m| m.is_file()) {
        return Err("it is not a linked worktree".into());
    }
    let entry = &list[at];
    let life = crate::worktree::expiry::lock_life(entry, seen.now);
    let released = life.is_some_and(|l| l.releasable());
    if let Some(l) = life.filter(|l| !allow.lock && !l.releasable()) {
        return Err(format!("it is locked and {}", l.describe()));
    }
    // A released lock releases the claim of the same gone owner.
    if !allow.claim && !released {
        let owners = OwnerStore::open(&repo.common_dir)
            .read()
            .map_err(|e| format!("the owner map cannot be read ({e})"))?;
        if owners.get(&me).is_some() {
            return Err("an agent has claimed it".into());
        }
    }
    if !allow.current_folder {
        let folders = seen
            .processes
            .as_ref()
            .map_err(|e| format!("the process list cannot be read ({e}), so whether something uses it is not known"))?;
        if procs::any_inside(folders, path) {
            return Err("a process has its current folder inside".into());
        }
    }
    if let Some(branch) = entry.branch.as_deref()
        && crate::worktree::inventory::stash_names(repo, branch)
    {
        return Err(format!("a stash names branch {branch} (its work is in no commit)"));
    }
    let state = WorkState::of(path).map_err(|e| format!("git could not say whether it holds unsaved work ({})", e.stderr.trim()))?;
    let uncommitted = state.uncommitted();
    if !uncommitted.is_empty() {
        return Err(format!("it has uncommitted changes ({uncommitted})"));
    }
    let covered = allow.covered_head.as_deref().is_some_and(|c| c == entry.head);
    if state.unpushed > 0 && !covered {
        return Err(format!("it has {} commit(s) that are on no remote", state.unpushed));
    }
    Ok(())
}

/// The home folder as the environment names it, when it does.
fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

/// The real path of `path`, when it is a real folder strictly below a root and no part of it is a symlink.
fn under_root(path: &Path, roots: &[PathBuf], home: Option<&Path>) -> Result<PathBuf, Refusal> {
    let meta = path.symlink_metadata().map_err(|e| format!("it cannot be read ({e})"))?;
    if meta.file_type().is_symlink() {
        return Err("it is a symlink".into());
    }
    if !meta.is_dir() {
        return Err("it is not a folder".into());
    }
    // Both sides of every comparison below are `real_verbatim`: the same spelling, whatever the prefix.
    let real = winpath::real_verbatim(path).map_err(|e| format!("its real path cannot be resolved ({e})"))?;
    let parent_real = path
        .parent()
        .and_then(|p| winpath::real_verbatim(p).ok())
        .ok_or_else(|| "its parent cannot be resolved".to_string())?;
    if real.parent() != Some(parent_real.as_path()) || real.file_name() != path.file_name() {
        return Err("its path goes through a symlink".into());
    }
    // The home folder in the same spelling as the roots (a link in it must not hide it).
    let home_real = home.and_then(|h| winpath::real_verbatim(h).ok());
    let home = home_real.as_deref().or(home);
    let allowed = roots
        .iter()
        .filter_map(|r| winpath::real_verbatim(r).ok())
        // The same root and containment rules as `remove_under`: a root that is a drive root, a top-level folder or the home folder
        // (or above it) allows nothing, and names and drive letters compare without case where the file system does.
        .filter(|r| check_root(r, home).is_ok())
        .any(|r| strictly_under(&r, &real, Rules::host()) == Ok(true));
    if !allowed {
        return Err("it is not strictly below an allowed root".into());
    }
    Ok(real)
}

/// Every folder at or below `dir` that holds a `.git` entry. Symlinks are not followed and `.git` folders are not entered; a
/// walk that runs out of time or entries is a refusal.
fn find_repos(dir: &Path, limit: Duration, max_entries: u64) -> Result<Vec<PathBuf>, Refusal> {
    let deadline = Instant::now() + limit;
    let mut seen = 0u64;
    let mut repos = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let entries = std::fs::read_dir(&d).map_err(|e| format!("{} cannot be read ({e})", d.display()))?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("{} cannot be listed ({e})", d.display()))?;
            seen += 1;
            if seen > max_entries || (seen.is_multiple_of(512) && Instant::now() >= deadline) {
                return Err("looking for git repositories inside took too long, so none can be ruled out".into());
            }
            let p = entry.path();
            if entry.file_name() == ".git" {
                repos.push(d.clone());
                continue;
            }
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                stack.push(p);
            }
        }
    }
    repos.sort();
    Ok(repos)
}

fn git_fail(repo: &Path, what: &str, e: impl std::fmt::Display) -> Refusal {
    format!("git could not say whether {} has {what} ({e})", repo.display())
}

/// The proof for one repository or worktree: clean, no stash, a remote, nothing unpushed; a linked worktree is also unlocked and
/// unclaimed.
fn repo_proof(repo_dir: &Path, top: &Path) -> Result<(), Refusal> {
    let git = git_at(repo_dir);
    let named = |m: &str| {
        format!(
            "{}{m}",
            if repo_dir == top {
                String::new()
            } else {
                format!("{}: ", repo_dir.display())
            }
        )
    };
    let status = git
        .text(&[
            "--no-optional-locks",
            "status",
            "--porcelain",
            "--untracked-files=normal",
            "--",
            ".",
            &format!(":(exclude){}", record::FILE),
        ])
        .map_err(|e| named(&git_fail(repo_dir, "uncommitted work", e)))?;
    if !status.trim().is_empty() {
        return Err(named("it holds uncommitted or untracked files"));
    }
    let stash = git
        .output(&["rev-parse", "--verify", "--quiet", "refs/stash"])
        .map_err(|e| named(&git_fail(repo_dir, "a stash", e)))?;
    if stash.ok {
        return Err(named("it holds a stash"));
    }
    let remotes = git
        .text(&["for-each-ref", "--format=%(refname)", "refs/remotes"])
        .map_err(|e| named(&git_fail(repo_dir, "a remote", e)))?;
    if remotes.trim().is_empty() {
        return Err(named("it has no remote branch, so nothing in it is known to be pushed"));
    }
    let linked = std::fs::symlink_metadata(repo_dir.join(".git")).is_ok_and(|m| m.is_file());
    // A linked worktree shares its branches with the primary: only its HEAD is its own. A full repository answers for all its branches.
    let scope = if linked { "HEAD" } else { "--branches" };
    let ahead = git
        .text(&["rev-list", "--count", scope, "--not", "--remotes"])
        .map_err(|e| named(&git_fail(repo_dir, "unpushed commits", e)))?;
    match ahead.trim().parse::<u64>() {
        Ok(0) => {}
        Ok(n) => return Err(named(&format!("it has {n} commit(s) that are on no remote"))),
        Err(_) => return Err(named("git's count of unpushed commits was not a number")),
    }
    if linked {
        let repo = Repo::discover(repo_dir).map_err(|e| named(&git_fail(repo_dir, "its repository", e)))?;
        let me = key(repo_dir);
        let list = worktrees(&repo).map_err(|e| named(&git_fail(repo_dir, "its worktrees", e)))?;
        let entry = list
            .iter()
            .find(|w| key(Path::new(&w.path)) == me)
            .ok_or_else(|| named("git does not list it as a worktree"))?;
        if entry.locked.is_some() {
            return Err(named("it is a locked worktree"));
        }
        let claimed = OwnerStore::open(&repo.common_dir)
            .read()
            .map_err(|e| named(&format!("the owner map cannot be read ({e})")))?
            .get(&me)
            .is_some();
        if claimed {
            return Err(named("an agent has claimed it"));
        }
    }
    Ok(())
}

/// What [`remove`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removed {
    /// The folder.
    pub path: PathBuf,
    /// What was proved.
    pub proof: Proof,
}

/// The lane or landing slot lock held over a removal; keep it while anything else of the worktree is removed.
pub type LaneHeld = Option<crate::worktree::pool::Removed>;

/// Removes `path` if, and only if, [`check`] passes now.
pub fn remove(path: &Path, roots: &[PathBuf]) -> Result<Removed, Refusal> {
    remove_with(path, roots, procs::process_folders())
}

/// [`remove`] with the process list given.
pub fn remove_with(path: &Path, roots: &[PathBuf], processes: ProcessFolders) -> Result<Removed, Refusal> {
    remove_kind(&Kind::Recorded, path, roots, &Seen::with(processes)).map(|(r, _)| r)
}

/// The one removal of a folder that may hold work (the module's text): every question of its class, asked now, then the delete. A
/// linked worktree goes through `git worktree remove` (no force) and leaves the owner map; anything else through `remove_dir_all`.
pub fn remove_kind(kind: &Kind<'_>, path: &Path, roots: &[PathBuf], seen: &Seen<'_>) -> Result<(Removed, LaneHeld), Refusal> {
    // The lane is taken before the questions, so no run starts between the answer and the delete.
    let _build_lane = match kind {
        Kind::BuildOutput { worktree, over_cap: false } => Some(crate::disk::idle::hold_for_removal(worktree)?),
        _ => None,
    };
    let proof = check_kind(kind, path, roots, seen)?;
    let mut lane = None;
    match kind {
        Kind::Worktree { repo, .. } => {
            let k = key(path);
            let locked = worktrees(repo)
                .map_err(|e| format!("its repository's worktrees cannot be listed ({e})"))?
                .into_iter()
                .find(|w| key(Path::new(&w.path)) == k)
                .and_then(|w| w.locked);
            lane = Some(crate::worktree::pool::remove(repo, &k, locked.as_deref()).map_err(|e| e.0)?);
        }
        Kind::Recorded if proof.linked_worktree => {
            let repo = Repo::discover(path).map_err(|e| format!("its repository cannot be found ({e})"))?;
            let k = key(path);
            let _held = crate::worktree::pool::remove(&repo, &k, None).map_err(|e| e.0)?;
            if let Some(warning) = forget_owner(&repo.common_dir, &k) {
                eprintln!("{warning}");
            }
        }
        _ => {
            let delete = || std::fs::remove_dir_all(path); // the one deleting call
            // Our own delete is no use of the worktree: the folder that held the output keeps its time, so the next output of the
            // same idle worktree is still judged by what others wrote.
            let held_in = match kind {
                Kind::BuildOutput { .. } => path.parent().and_then(|p| Some((p, p.metadata().ok()?.modified().ok()?))),
                _ => None,
            };
            let mut gone = delete();
            let scratch = match kind {
                Kind::RunTmp(_) => true,
                Kind::Recorded => class_of_record(path).is_ok_and(|c| matches!(c, Class::Scratch | Class::TestTmp)),
                _ => false,
            };
            if gone.is_err() && scratch {
                unlock(path);
                gone = delete();
            }
            gone.map_err(|e| format!("it could not be removed: {e}"))?;
            if let Some((parent, was)) = held_in
                && let Err(e) = paddock_env::file_time::set_modified(parent, was)
            {
                eprintln!(
                    "note: {} could not get its time back ({e}); its worktree counts as used now",
                    parent.display()
                );
            }
        }
    }
    let removed = Removed {
        path: path.to_path_buf(),
        proof,
    };
    Ok((removed, lane))
}

/// Lifts what a test left at or below `dir` that denies its removal: a folder its owner may not write, and on macOS an access
/// list (`deny delete`). Links are not followed. For folders that are scratch by declaration only.
fn unlock(dir: &Path) {
    #[cfg(target_os = "macos")]
    {
        let mut chmod = paddock_env::command::command("/bin/chmod");
        chmod.args(["-R", "-N"]).arg(dir);
        // Best effort: the removal that follows says what still denies it.
        let _ = paddock_proc::run_bounded(chmod, paddock_proc::Limits::new(Duration::from_secs(60)).max_output(1 << 12));
    }
    #[cfg(unix)]
    owner_may_write(dir);
    #[cfg(not(unix))]
    let _ = dir;
}

#[cfg(unix)]
fn owner_may_write(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = std::fs::symlink_metadata(dir) else { return };
    if !meta.is_dir() {
        return;
    }
    let mut mode = meta.permissions();
    mode.set_mode(mode.mode() | 0o700);
    let _ = std::fs::set_permissions(dir, mode);
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        owner_may_write(&e.path());
    }
}

/// Drops the removed worktree's entry from the owner map. A map that cannot be updated leaves a stale entry behind, which
/// is returned as the `::warning::` line to print (the removal itself already happened).
fn forget_owner(common_dir: &Path, key: &str) -> Option<String> {
    OwnerStore::open(common_dir).update(|m| m.remove(key)).err().map(|e| {
        format!("::warning::the worktree {key} was removed but its owner-map entry could not be dropped ({e}); `./dev worktree list` shows it until the map is repaired")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk::record::{Kind, Record};

    fn recorded(root: &Path, name: &str) -> PathBuf {
        let p = root.join(name);
        std::fs::create_dir_all(&p).unwrap();
        record::write(&p, &Record::new(Kind::Build, "implementer:t")).unwrap();
        p
    }

    fn roots(d: &tempfile::TempDir) -> Vec<PathBuf> {
        vec![d.path().join("root")]
    }

    fn setup() -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("root");
        std::fs::create_dir_all(&root).unwrap();
        (d, root)
    }

    #[test]
    fn a_recorded_folder_with_no_process_and_no_repository_is_removed() {
        let (d, root) = setup();
        let p = recorded(&root, "x");
        std::fs::write(p.join("blob"), b"x").unwrap();
        let r = remove_with(&p, &roots(&d), Ok(vec![])).unwrap();
        assert!(!r.proof.linked_worktree && r.proof.repos.is_empty());
        assert!(!p.exists());
    }

    #[test]
    fn no_record_means_no_removal() {
        let (d, root) = setup();
        std::fs::create_dir_all(root.join("bare")).unwrap();
        assert!(
            remove_with(&root.join("bare"), &roots(&d), Ok(vec![]))
                .unwrap_err()
                .contains("no owner record")
        );
        assert!(root.join("bare").is_dir());
    }

    #[test]
    fn a_folder_outside_every_root_or_a_root_itself_is_never_removed() {
        let (d, root) = setup();
        let outside = recorded(d.path(), "elsewhere");
        assert!(check_with(&outside, &roots(&d), Ok(vec![])).unwrap_err().contains("allowed root"));
        record::write(&root, &Record::new(Kind::Build, "x")).unwrap();
        assert!(check_with(&root, &roots(&d), Ok(vec![])).unwrap_err().contains("allowed root"));
        assert!(outside.is_dir() && root.is_dir());
    }

    #[test]
    fn a_root_that_is_a_drive_root_or_the_home_folder_or_above_it_allows_nothing() {
        let (d, root) = setup();
        let inside = recorded(&root, "build");
        let r = |roots: &[PathBuf], home: Option<&Path>| under_root(&inside, roots, home);
        assert!(r(std::slice::from_ref(&root), None).is_ok(), "a proper root allows its children");
        assert!(r(&[PathBuf::from("/")], None).unwrap_err().contains("allowed root"), "a drive root");
        assert!(
            r(std::slice::from_ref(&d.path().to_path_buf()), Some(&root))
                .unwrap_err()
                .contains("allowed root"),
            "above the home folder"
        );
        assert!(
            r(std::slice::from_ref(&root), Some(&root)).unwrap_err().contains("allowed root"),
            "the home folder itself"
        );
        assert!(
            r(std::slice::from_ref(&root), Some(Path::new("/elsewhere/home"))).is_ok(),
            "a home folder elsewhere"
        );
    }

    #[test]
    fn names_and_drives_compare_as_the_file_system_does_in_the_root_check() {
        // Containment is `strictly_under` under the host's rules: the folding itself is tested in guard.rs for both OS spellings.
        let (_d, root) = setup();
        let inside = recorded(&root, "build");
        assert_eq!(strictly_under(&root, &inside, Rules::host()), Ok(true));
        assert_eq!(strictly_under(&root, &root, Rules::host()), Ok(false));
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_is_never_followed_neither_as_the_folder_nor_in_its_path() {
        let (d, root) = setup();
        let real = recorded(d.path(), "real-outside");
        std::os::unix::fs::symlink(&real, root.join("link")).unwrap();
        assert!(
            check_with(&root.join("link"), &roots(&d), Ok(vec![]))
                .unwrap_err()
                .contains("symlink")
        );
        // A folder reached through a symlinked parent that leads out of the root.
        std::fs::create_dir_all(d.path().join("other/inner")).unwrap();
        record::write(&d.path().join("other/inner"), &Record::new(Kind::Build, "x")).unwrap();
        std::os::unix::fs::symlink(d.path().join("other"), root.join("hop")).unwrap();
        let e = check_with(&root.join("hop/inner"), &roots(&d), Ok(vec![])).unwrap_err();
        assert!(e.contains("symlink") || e.contains("allowed root"), "{e}");
        assert!(real.is_dir() && d.path().join("other/inner").is_dir());
    }

    #[test]
    fn a_process_inside_or_an_unreadable_process_list_refuses() {
        let (d, root) = setup();
        let p = recorded(&root, "busy");
        let inside = vec![p.join("sub")];
        assert!(check_with(&p, &roots(&d), Ok(inside)).unwrap_err().contains("current folder"));
        let e = check_with(&p, &roots(&d), Err("no /proc".into())).unwrap_err();
        assert!(e.contains("process list cannot be read") && e.contains("no /proc"), "{e}");
        assert!(p.is_dir());
    }

    #[test]
    fn a_walk_that_hits_its_limit_refuses_instead_of_guessing() {
        let (d, root) = setup();
        let p = recorded(&root, "big");
        for n in 0..20 {
            std::fs::write(p.join(format!("f{n}")), b"x").unwrap();
        }
        let e = check_limited(&p, &roots(&d), Ok(vec![]), WALK_LIMIT, 5).unwrap_err();
        assert!(e.contains("took too long"), "{e}");
    }

    #[test]
    fn a_git_folder_at_any_depth_is_found() {
        let (_d, root) = setup();
        std::fs::create_dir_all(root.join("a/b/c/.git")).unwrap();
        std::fs::create_dir_all(root.join("a/x")).unwrap();
        std::fs::write(root.join("a/x/.git"), "gitdir: /nowhere").unwrap();
        let found = find_repos(&root, WALK_LIMIT, WALK_ENTRIES).unwrap();
        assert_eq!(found, vec![root.join("a/b/c"), root.join("a/x")]);
    }

    #[test]
    fn an_owner_map_that_cannot_be_updated_is_a_warning_not_a_silent_leftover() {
        let d = tempfile::tempdir().unwrap();
        let not_a_folder = d.path().join("file");
        std::fs::write(&not_a_folder, b"x").unwrap();
        let w = forget_owner(&not_a_folder, "/some/worktree").expect("a warning");
        assert!(w.starts_with("::warning::"), "{w}");
        assert!(w.contains("/some/worktree"), "{w}");
        assert!(forget_owner(d.path(), "/some/worktree").is_none());
    }

    /// Lines of a source file's TEST code (its `#[cfg(test)]` items, read item by item) that call the real process scan: `real_process_folders`, or
    /// `lsof` as a program, without a `// conformance: real-scan — <reason>` comment on the line or the one before. Only the line numbers.
    /// The scan is `lsof` on macOS and took 60 s and more under load (train 16), so a test uses the seam ([`crate::worktree::procs`]) or says why not.
    fn real_scan_lines(text: &str) -> Vec<usize> {
        let tests = crate::check::lex::rust::only_test_items(text);
        let lines: Vec<&str> = tests.lines().collect();
        let needle = [concat!("real_", "process_folders("), concat!("\"l", "sof\"")];
        (0..lines.len())
            .filter(|&i| needle.iter().any(|n| lines[i].contains(n)))
            .filter(|&i| !lines[i].trim_start().starts_with("//"))
            .filter(|&i| {
                let exempt = |l: &str| l.contains("conformance: real-scan") && l.contains('—');
                !(exempt(lines[i]) || i > 0 && exempt(lines[i - 1]))
            })
            .map(|i| i + 1)
            .collect()
    }

    /// No test module in the crate calls the real process scan unless it says why (the seam: `worktree::procs::process_folders` is empty
    /// in this crate's unit tests). The control: the same text with the exemption removed is found, and the scan's own definition and its
    /// one exempt test are not.
    #[test]
    fn no_source_file_calls_the_real_process_scan_in_a_test() {
        fn rs(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    rs(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        rs(&src, &mut files);
        assert!(files.len() > 50, "the scan read {} files: wrong folder?", files.len());
        let mut bad = Vec::new();
        for f in &files {
            for n in real_scan_lines(&std::fs::read_to_string(f).unwrap()) {
                bad.push(format!("{}:{n}", f.strip_prefix(&src).unwrap().display()));
            }
        }
        assert!(
            bad.is_empty(),
            "a test calls the real process scan (lsof): use worktree::procs::process_folders, or add `// conformance: real-scan — <why>`: {bad:?}"
        );
        // Positive control: the exempt test of the scan itself is found once its reason is taken away.
        let procs = std::fs::read_to_string(src.join("worktree/procs.rs")).unwrap();
        assert!(real_scan_lines(&procs).is_empty());
        let without = procs.replace("conformance: real-scan", "reason");
        assert!(
            !real_scan_lines(&without).is_empty(),
            "the check does not see a test that calls the real scan"
        );
        let call = concat!("real_", "process_folders()");
        let sample = format!("fn x() {{}}\n#[cfg(test)]\nmod t {{\n    fn a() {{ let _ = {call}; }}\n}}\n");
        assert_eq!(real_scan_lines(&sample), [4]);
        let exempt = sample.replace("fn a()", "// conformance: real-scan — the scan's own test\n    fn a()");
        assert!(real_scan_lines(&exempt).is_empty());
    }
}
