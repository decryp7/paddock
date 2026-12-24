//! The build output of idle worktrees (roadmap 1116): in a linked worktree nothing has used for seven days, `disk clean` removes
//! cargo's `target` folders and `node_modules`, and leaves the worktree, its branch and its sources. Both are made again by the next
//! build or `./dev deps install`; `wt/` held 959 GiB on 23 December 2026, and the clean only ever removed whole worktrees.
//!
//! This module finds them. Whether one may go is the removal's decision: [`crate::safe_remove::remove_kind`], the build output row
//! of [`crate::safe_remove::rules`].

use super::record::{self, Kind};
use crate::kept_folders::lanes::{self, Hold};
use crate::safe_remove::ProcessFolders;
use crate::safe_remove::rules::{self, IDLE};
use crate::worktree::git::{Repo, git_at, key, worktrees};
use crate::worktree::owners::OwnerStore;
use std::path::{Path, PathBuf};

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

/// Whether `output` is a build output of the linked worktree `worktree` that the next build makes again (the "ours" question of
/// [`crate::safe_remove::Kind::BuildOutput`]): a `.git` file, untracked and ignored, and one of [`build_outputs`] of a worktree with its
/// record, or (`over_cap`) one of the lane's [`lanes::build_folders`], whose size cap takes it.
pub fn ours(worktree: &Path, output: &Path, over_cap: bool) -> Result<(), String> {
    let listed = if over_cap {
        lanes::build_folders(worktree)
    } else {
        let rec = record::read(worktree).map_err(|e| format!("its worktree's owner record is unreadable ({e})"))?;
        if rec.is_none_or(|r| r.kind != Kind::Worktree) {
            return Err("its worktree has no worktree record".to_string());
        }
        build_outputs(worktree)
    };
    if !std::fs::symlink_metadata(worktree.join(".git")).is_ok_and(|m| m.is_file()) {
        return Err("it is not in a linked worktree".to_string());
    }
    if !listed.iter().any(|o| o == output) {
        return Err("it is no cargo or node output of its worktree".to_string());
    }
    match regenerable(worktree, std::slice::from_ref(&output.to_path_buf()))?.1.pop() {
        Some((_, why)) => Err(why),
        None => Ok(()),
    }
}

/// Who holds the worktree of a build output: a lock that still holds, a claim in the owner map, or a `merge ready-check` or `land`
/// run (not asked when `lane_taken`: the caller holds that lock). `over_cap`, the lane's size cap, asks only that it is a lane.
pub fn holder(worktree: &Path, processes: &ProcessFolders, over_cap: bool, lane_taken: bool) -> Result<(), String> {
    let repo = Repo::discover(worktree).map_err(|e| format!("its repository cannot be read ({e})"))?;
    let me = key(worktree);
    let list = worktrees(&repo).map_err(|e| format!("its repository's worktrees cannot be listed ({e})"))?;
    if !list.iter().any(|w| key(Path::new(&w.path)) == me) {
        return Err("git does not list its worktree".to_string());
    }
    // The lane's size cap: the caller holds the lane's lock, which is what says nobody else is in it.
    if over_cap {
        return match lanes::lane_index(worktree) {
            Some(_) => Ok(()),
            None => Err("it is not a lane".to_string()),
        };
    }
    let owners = OwnerStore::open(&repo.common_dir)
        .read()
        .map_err(|e| format!("the owner map cannot be read ({e})"))?;
    if owners.get(&me).is_some() {
        return Err("an agent has claimed the worktree".to_string());
    }
    crate::worktree::expiry::held_reason_in(worktree, processes, lane_taken).map_or(Ok(()), Err)
}

/// The lane or landing slot lock of `worktree`, taken for a removal: while the returned value lives, no `ready-check` or `land` run
/// starts in it.
pub fn hold_for_removal(worktree: &Path) -> Result<Hold, String> {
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
    record::read(worktree).ok().flatten()?;
    if !std::fs::symlink_metadata(worktree.join(".git")).is_ok_and(|m| m.is_file()) {
        return None;
    }
    let outputs = build_outputs(worktree);
    // A walk that cannot finish leaves the worktree a candidate: the removal asks again, and keeps it with the reason.
    let since = now.saturating_sub(IDLE.as_secs());
    let young = rules::last_sign(worktree, since + 1).is_ok_and(|at| at > since);
    (!outputs.is_empty() && !young).then_some(outputs)
}

#[cfg(all(test, unix))]
mod tests;
