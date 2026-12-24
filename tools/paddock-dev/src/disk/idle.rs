//! The build output of idle worktrees (roadmap 1116): in a linked worktree nothing has used for [`IDLE_SECS`], `disk clean` removes
//! cargo's `target` folders and `node_modules`, and leaves the worktree, its branch and its sources. Both are made again by the next
//! build or `./dev deps install`; `wt/` held 959 GiB on 23 December 2026, and the clean only ever removed whole worktrees.
//!
//! An output goes only on proof, worked out again right before the removal:
//!
//! - the worktree has an owner record of kind worktree and is a linked one (its `.git` is a file), never the primary checkout;
//! - nothing in it was written for [`IDLE_SECS`] ([`last_use`]);
//! - nobody holds it: no lock with a live owner, no landing or `ready-check` lane, no process with a folder or file inside;
//! - the folder is a real folder (no link), git ignores it and tracks nothing in it.

use super::record::{self, Kind, Record};
use crate::kept_folders::lanes::{self, Hold};
use crate::safe_remove::ProcessFolders;
use crate::worktree::git::git_at;
use std::path::{Path, PathBuf};

/// A worktree is idle when nothing in it was written for this long: seven days, the orphan rule's age.
pub const IDLE_SECS: u64 = super::orphan::MIN_IDLE_SECS;

/// How deep the walk looks for build outputs: `apps/<app>/app/src-tauri/target` is five below the worktree.
const DEPTH: usize = 7;

/// The paths processes have open, or why that cannot be read.
pub type OpenPaths = Result<Vec<PathBuf>, String>;

/// The build outputs below `worktree`, sorted: folders named `node_modules`, and folders named `target` that cargo marked as its own
/// (a source folder of that name has no mark). Links are not followed, neither `.git` nor a repository of its own is entered, and an
/// output is not looked into.
pub fn build_outputs(worktree: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![(worktree.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            // The entry's own type: a link is not a folder here.
            if !e.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let (path, name) = (e.path(), e.file_name());
            let cargo = || ["CACHEDIR.TAG", ".rustc_info.json"].iter().any(|m| path.join(m).is_file());
            if name == "node_modules" || (name == "target" && cargo()) {
                out.push(path);
            } else if name != ".git" && depth < DEPTH && !path.join(".git").exists() {
                stack.push((path, depth + 1));
            }
        }
    }
    out.sort();
    out
}

/// The later of the record's last use, the last write in the worktree and in each output (two levels down, [`super::orphan`]), and the
/// last commit or checkout (the git folder's `HEAD` and its log; not the index, which any `git status` may rewrite).
pub fn last_use(worktree: &Path, rec: &Record, outputs: &[PathBuf]) -> u64 {
    let mtime = |p: &Path| {
        std::fs::symlink_metadata(p)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs())
    };
    let mut newest = rec.last_used.max(super::orphan::last_activity(worktree));
    for o in outputs {
        newest = newest.max(super::orphan::last_activity(o));
    }
    if let Ok(text) = std::fs::read_to_string(worktree.join(".git"))
        && let Some(git_dir) = text.trim().strip_prefix("gitdir:")
    {
        let git_dir = worktree.join(git_dir.trim());
        newest = newest.max(mtime(&git_dir.join("HEAD"))).max(mtime(&git_dir.join("logs/HEAD")));
    }
    newest
}

/// Why the outputs of `worktree` stay, `Ok(())` when they may go: the worktree is held or a process is in it.
pub fn held(worktree: &Path, processes: &ProcessFolders, open: &OpenPaths) -> Result<(), String> {
    if let Some(why) = crate::worktree::expiry::held_reason(worktree, processes) {
        return Err(why);
    }
    let folders = processes.as_ref().map_err(|e| format!("the process list cannot be read ({e})"))?;
    let open = open
        .as_ref()
        .map_err(|e| format!("the processes' open files cannot be read ({e}), so whether something uses it is not known"))?;
    let real = paddock_env::winpath::real(worktree).unwrap_or_else(|_| worktree.to_path_buf());
    if folders.iter().chain(open).any(|p| p.starts_with(worktree) || p.starts_with(&real)) {
        return Err("a process has a folder or file inside".to_string());
    }
    Ok(())
}

/// [`held`], and the lane or landing slot lock of `worktree`, taken for the removal: while the returned value lives, no `ready-check`
/// or `land` run starts in it.
pub fn claim(worktree: &Path, processes: &ProcessFolders, open: &OpenPaths) -> Result<Hold, String> {
    held(worktree, processes, open)?;
    match lanes::hold(worktree)? {
        Hold::Held => Err("a `merge ready-check` or `land` run holds this lane".to_string()),
        hold => Ok(hold),
    }
}

/// The outputs git ignores and tracks nothing in, and those it does not, with the reason. Two git calls for all of them.
#[allow(clippy::type_complexity)]
pub fn regenerable(worktree: &Path, outputs: &[PathBuf]) -> Result<(Vec<PathBuf>, Vec<(PathBuf, String)>), String> {
    let names: Vec<String> = outputs
        .iter()
        .filter_map(|o| o.strip_prefix(worktree).ok())
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .collect();
    if names.len() != outputs.len() {
        return Err("an output is not below the worktree".to_string());
    }
    let git = git_at(worktree);
    let ask = |head: &[&str]| {
        let mut args: Vec<&str> = head.to_vec();
        args.extend(names.iter().map(String::as_str));
        git.output(&args).map_err(|e| format!("git could not be asked about them ({e})"))
    };
    let tracked = ask(&["ls-files", "-z", "--"])?;
    if !tracked.ok {
        return Err("git could not say what it tracks in them".to_string());
    }
    let tracked: Vec<&str> = tracked.stdout.split('\0').filter(|s| !s.is_empty()).collect();
    // Exit 1 is "none of them is ignored", so only the output counts.
    let ignored = ask(&["check-ignore", "--no-index", "--"])?;
    let ignored: Vec<&str> = ignored.stdout.lines().collect();
    let (mut may, mut stay) = (Vec::new(), Vec::new());
    for (path, name) in outputs.iter().zip(&names) {
        if tracked
            .iter()
            .any(|t| t.strip_prefix(name.as_str()).is_some_and(|r| r.starts_with('/')))
        {
            stay.push((path.clone(), "git tracks files in it".to_string()));
        } else if !ignored.contains(&name.as_str()) {
            stay.push((path.clone(), "git does not ignore it".to_string()));
        } else {
            may.push(path.clone());
        }
    }
    Ok((may, stay))
}

/// The idle worktrees among the tracked folders, each with its outputs: a linked worktree with its record, nothing written for
/// [`IDLE_SECS`] before `now`, and something to remove.
pub fn candidates<'a>(found: impl IntoIterator<Item = &'a super::scan::Found>, now: u64) -> Vec<(PathBuf, Vec<PathBuf>)> {
    found
        .into_iter()
        .filter(|f| f.record.as_ref().is_some_and(|r| r.kind == Kind::Worktree))
        .filter_map(|f| idle_outputs(&f.path, now).map(|o| (f.path.clone(), o)))
        .collect()
}

/// The outputs of `worktree` when it is a linked, idle one with something to remove; read afresh, so it serves the look right before
/// a removal too.
pub fn idle_outputs(worktree: &Path, now: u64) -> Option<Vec<PathBuf>> {
    let rec = record::read(worktree).ok().flatten()?;
    if !std::fs::symlink_metadata(worktree.join(".git")).is_ok_and(|m| m.is_file()) {
        return None;
    }
    let outputs = build_outputs(worktree);
    (!outputs.is_empty() && now.saturating_sub(last_use(worktree, &rec, &outputs)) >= IDLE_SECS).then_some(outputs)
}

#[cfg(all(test, unix))]
mod tests;
