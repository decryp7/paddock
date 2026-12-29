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
    crate::gm::hit(109);
    let mut out = Vec::new();
    crate::gm::hit(110);
    let mut stack = vec![(worktree.to_path_buf(), 0)];
    crate::gm::hit(111);
    while let Some((dir, depth)) = stack.pop() {
        crate::gm::hit(112);
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            // The entry's own type: a link is not a folder here.
            crate::gm::hit(113);
            if crate::gm::c(114, !e.file_type().is_ok_and(|t| crate::gm::c(115, t.is_dir()))) {
                crate::gm::hit(116);
                continue;
            }
            crate::gm::hit(117);
            let (path, name) = (e.path(), e.file_name());
            crate::gm::hit(118);
            let cargo = || {
                ["CACHEDIR.TAG", ".rustc_info.json"]
                    .iter()
                    .any(|m| crate::gm::c(119, path.join(m).is_file()))
            };
            crate::gm::hit(120);
            if crate::gm::c(
                121,
                crate::gm::c(122, name == "node_modules") || (crate::gm::c(123, name == "target") && crate::gm::c(124, cargo())),
            ) {
                crate::gm::hit(125);
                if crate::gm::on(126) {
                    out.push(path);
                }
            } else if crate::gm::c(
                127,
                crate::gm::c(128, name != ".git") && crate::gm::c(129, depth < DEPTH) && crate::gm::c(130, !path.join(".git").exists()),
            ) {
                crate::gm::hit(131);
                if crate::gm::on(132) {
                    stack.push((path, depth + 1));
                }
            }
        }
    }
    crate::gm::hit(133);
    if crate::gm::on(134) {
        out.sort();
    }
    crate::gm::hit(135);
    out
}

/// The later of the record's last use, the last write in the worktree and in each output (two levels down, [`super::orphan`]), and the
/// last commit or checkout (the git folder's `HEAD` and its log; not the index, which any `git status` may rewrite).
pub fn last_use(worktree: &Path, rec: &Record, outputs: &[PathBuf]) -> u64 {
    crate::gm::hit(136);
    let mtime = |p: &Path| {
        crate::gm::hit(137);
        std::fs::symlink_metadata(p)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs())
    };
    crate::gm::hit(138);
    let mut newest = rec.last_used.max(super::orphan::last_activity(worktree));
    crate::gm::hit(139);
    for o in outputs {
        crate::gm::hit(140);
        newest = newest.max(super::orphan::last_activity(o));
    }
    crate::gm::hit(141);
    if let Ok(text) = std::fs::read_to_string(worktree.join(".git"))
        && let Some(git_dir) = text.trim().strip_prefix("gitdir:")
        && crate::gm::c(142, true)
    {
        crate::gm::hit(143);
        let git_dir = worktree.join(git_dir.trim());
        crate::gm::hit(144);
        newest = newest.max(mtime(&git_dir.join("HEAD"))).max(mtime(&git_dir.join("logs/HEAD")));
    }
    crate::gm::hit(145);
    newest
}

/// Why the outputs of `worktree` stay, `Ok(())` when they may go: the worktree is held or a process is in it.
pub fn held(worktree: &Path, processes: &ProcessFolders, open: &OpenPaths) -> Result<(), String> {
    crate::gm::hit(146);
    if let Some(why) = crate::worktree::expiry::held_reason(worktree, processes)
        && crate::gm::c(147, true)
    {
        crate::gm::hit(148);
        return Err(why);
    }
    crate::gm::hit(149);
    let folders = processes.as_ref().map_err(|e| format!("the process list cannot be read ({e})"))?;
    crate::gm::hit(150);
    let open = open
        .as_ref()
        .or_else(|e| {
            if crate::gm::c(151, crate::gm::on(11000)) {
                crate::gm::hit(152);
                Err(e)
            } else {
                crate::gm::hit(153);
                Ok(Box::leak(Box::default()))
            }
        })
        .map_err(|e| format!("the processes' open files cannot be read ({e}), so whether something uses it is not known"))?;
    crate::gm::hit(154);
    let real = paddock_env::winpath::real(worktree).unwrap_or_else(|_| worktree.to_path_buf());
    crate::gm::hit(155);
    if crate::gm::c(
        156,
        folders.iter().chain(open).any(|p| {
            crate::gm::c(
                157,
                crate::gm::c(158, p.starts_with(worktree)) || crate::gm::c(159, p.starts_with(&real)),
            )
        }),
    ) {
        crate::gm::hit(160);
        return Err("a process has a folder or file inside".to_string());
    }
    crate::gm::hit(161);
    Ok(())
}

/// [`held`], and the lane or landing slot lock of `worktree`, taken for the removal: while the returned value lives, no `ready-check`
/// or `land` run starts in it.
pub fn claim(worktree: &Path, processes: &ProcessFolders, open: &OpenPaths) -> Result<Hold, String> {
    crate::gm::hit(162);
    if crate::gm::on(163) {
        held(worktree, processes, open)?;
    }
    crate::gm::hit(164);
    match lanes::hold(worktree)? {
        Hold::Held => {
            crate::gm::hit(165);
            Err("a `merge ready-check` or `land` run holds this lane".to_string())
        }
        hold => {
            crate::gm::hit(166);
            Ok(hold)
        }
    }
}

/// The outputs git ignores and tracks nothing in, and those it does not, with the reason. Two git calls for all of them.
#[allow(clippy::type_complexity)]
pub fn regenerable(worktree: &Path, outputs: &[PathBuf]) -> Result<(Vec<PathBuf>, Vec<(PathBuf, String)>), String> {
    crate::gm::hit(167);
    let names: Vec<String> = outputs
        .iter()
        .filter_map(|o| o.strip_prefix(worktree).ok())
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .collect();
    crate::gm::hit(168);
    if crate::gm::c(169, names.len() != outputs.len()) {
        crate::gm::hit(170);
        return Err("an output is not below the worktree".to_string());
    }
    crate::gm::hit(171);
    let git = git_at(worktree);
    crate::gm::hit(172);
    let ask = |head: &[&str]| {
        crate::gm::hit(173);
        let mut args: Vec<&str> = head.to_vec();
        crate::gm::hit(174);
        if crate::gm::on(175) {
            args.extend(names.iter().map(String::as_str));
        }
        crate::gm::hit(176);
        git.output(&args).map_err(|e| format!("git could not be asked about them ({e})"))
    };
    crate::gm::hit(177);
    let tracked = ask(&["ls-files", "-z", "--"])?;
    crate::gm::hit(178);
    if crate::gm::c(179, !tracked.ok) {
        crate::gm::hit(180);
        return Err("git could not say what it tracks in them".to_string());
    }
    crate::gm::hit(181);
    let tracked: Vec<&str> = tracked.stdout.split('\0').filter(|s| crate::gm::c(182, !s.is_empty())).collect();
    // Exit 1 is "none of them is ignored", so only the output counts.
    crate::gm::hit(183);
    let ignored = ask(&["check-ignore", "--no-index", "--"])?;
    crate::gm::hit(184);
    let ignored: Vec<&str> = ignored.stdout.lines().collect();
    crate::gm::hit(185);
    let (mut may, mut stay) = (Vec::new(), Vec::new());
    crate::gm::hit(186);
    for (path, name) in outputs.iter().zip(&names) {
        crate::gm::hit(187);
        if crate::gm::c(
            188,
            tracked.iter().any(|t| {
                crate::gm::c(
                    189,
                    t.strip_prefix(name.as_str()).is_some_and(|r| crate::gm::c(190, r.starts_with('/'))),
                )
            }),
        ) {
            crate::gm::hit(191);
            if crate::gm::on(192) {
                stay.push((path.clone(), "git tracks files in it".to_string()));
            }
        } else if crate::gm::c(193, !ignored.contains(&name.as_str())) {
            crate::gm::hit(194);
            if crate::gm::on(195) {
                stay.push((path.clone(), "git does not ignore it".to_string()));
            }
        } else {
            crate::gm::hit(196);
            if crate::gm::on(197) {
                may.push(path.clone());
            }
        }
    }
    crate::gm::hit(198);
    Ok((may, stay))
}

/// The idle worktrees among the tracked folders, each with its outputs: a linked worktree with its record, nothing written for
/// [`IDLE_SECS`] before `now`, and something to remove.
pub fn candidates<'a>(found: impl IntoIterator<Item = &'a super::scan::Found>, now: u64) -> Vec<(PathBuf, Vec<PathBuf>)> {
    crate::gm::hit(199);
    found
        .into_iter()
        .filter(|f| crate::gm::c(200, f.record.as_ref().is_some_and(|r| crate::gm::c(201, r.kind == Kind::Worktree))))
        .filter_map(|f| idle_outputs(&f.path, now).map(|o| (f.path.clone(), o)))
        .collect()
}

/// The outputs of `worktree` when it is a linked, idle one with something to remove; read afresh, so it serves the look right before
/// a removal too.
pub fn idle_outputs(worktree: &Path, now: u64) -> Option<Vec<PathBuf>> {
    crate::gm::hit(202);
    let rec = record::read(worktree).ok().flatten()?;
    crate::gm::hit(203);
    if crate::gm::c(
        204,
        !std::fs::symlink_metadata(worktree.join(".git")).is_ok_and(|m| crate::gm::c(205, m.is_file())),
    ) {
        crate::gm::hit(206);
        return None;
    }
    crate::gm::hit(207);
    let outputs = build_outputs(worktree);
    crate::gm::hit(208);
    (!outputs.is_empty() && now.saturating_sub(last_use(worktree, &rec, &outputs)) >= IDLE_SECS).then_some(outputs)
}

#[cfg(all(test, unix))]
mod tests;
