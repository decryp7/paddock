//! The `merge ready-check` lanes as the host sees them (user decision 368; docs/kept-folders.toml, entry `ready-check-lane-builds`): which
//! worktree is a lane, the lane's lock, and the lane's build folders, so that a removal ([`crate::safe_remove::leftover`])
//! can respect a lane without depending on `merge_check` (layer `ci`, C178). `merge_check::ready_check::scratch` holds and uses the lanes.
//!
//! One build folder per lane and per workspace, never one shared by the lanes: cargo judges a path crate fresh by mtimes, and
//! `reset --hard` keeps the mtime of a file it does not rewrite, so a folder another lane built could pass for this lane's tree (the
//! gen-check defect, train ai).

use super::Folders;
use crate::worktree::git::Repo;
use paddock_env::{There, there};
use paddock_proc::{Claim, InstanceLock};
use std::path::{Path, PathBuf};

/// The prefix of a lane's folder name.
const LANE_PREFIX: &str = "ready-check-lane-";

/// The folder name of lane `k`.
pub fn lane_name(k: usize) -> String {
    format!("{LANE_PREFIX}{k}")
}

/// The prefix of a landing slot's folder name (`land-1`, `land-2`; `./dev land`, `land::slot`): a number after it, so `land-main` is none.
const LAND_PREFIX: &str = "land-";

/// The folder name of landing slot `k`.
pub fn land_slot_name(k: usize) -> String {
    format!("{LAND_PREFIX}{k}")
}

/// The slot index of a worktree folder named [`land_slot_name`], else `None`.
pub fn land_slot_index(dir: &Path) -> Option<usize> {
    dir.file_name()?.to_str()?.strip_prefix(LAND_PREFIX)?.parse().ok()
}

/// The lock file of landing slot `k`: beside the lanes', under the git folder every worktree shares.
pub fn land_lock_path(repo: &Repo, k: usize) -> PathBuf {
    repo.common_dir.join("paddock").join("land").join(format!("slot-{k}.lock"))
}

/// The record of landing slot `k` (`slot-<k>.record`): what its last user did there, read only by `land::slot`; the lock decides, never this file.
pub fn land_record_path(repo: &Repo, k: usize) -> PathBuf {
    land_lock_path(repo, k).with_extension("record")
}

/// The lane index of a worktree folder named [`lane_name`], else `None` (any other worktree).
pub fn lane_index(dir: &Path) -> Option<usize> {
    dir.file_name()?.to_str()?.strip_prefix(LANE_PREFIX)?.parse().ok()
}

/// The Cargo build folders of the lane at `lane`: `<workspace>/target` for each workspace (`crates`, `tools/<name>`, `apps/<name>` with a
/// `Cargo.toml`, or where that is not known) that has one. `check --pre-push` built there before roadmap 1783; now it builds in the lane's recorded folders, and here is what
/// a plain `cargo` leaves. Never through a link.
pub fn build_folders(lane: &Path) -> Folders {
    let mut out = Folders::default();
    let mut workspaces = vec![lane.join("crates")];
    for group in ["tools", "apps"] {
        workspaces.extend(listed(&lane.join(group), &mut out));
    }
    // per-item: two stats per workspace folder of the lane (a few dozen), no process
    for w in workspaces {
        match there(w.join("Cargo.toml").metadata()) {
            There::Yes(m) if m.is_file() => {}
            There::Yes(_) | There::No => continue,
            // A file beside the workspaces.
            There::NotKnown(e) if e.kind() == std::io::ErrorKind::NotADirectory => continue,
            // Its build folder is looked at all the same, and says so when it cannot be.
            There::NotKnown(_) => {}
        }
        add_real_dir(w.join("target"), &mut out);
    }
    out.folders.sort();
    out
}

/// Adds `dir` when it is a real folder, never a link.
fn add_real_dir(dir: PathBuf, out: &mut Folders) {
    match there(dir.symlink_metadata()) {
        There::Yes(m) if m.is_dir() => out.folders.push(dir),
        There::Yes(_) | There::No => {}
        There::NotKnown(e) => out.unread.push((dir, format!("it cannot be looked at ({e})"))),
    }
}

/// The paths in `dir`; none when it is not there.
fn listed(dir: &Path, out: &mut Folders) -> Vec<PathBuf> {
    let read = std::fs::read_dir(dir).and_then(|rd| rd.map(|e| e.map(|e| e.path())).collect::<std::io::Result<Vec<_>>>());
    match there(read) {
        There::Yes(paths) => paths,
        There::No => Vec::new(),
        There::NotKnown(e) => {
            out.unread.push((dir.to_path_buf(), format!("it cannot be listed ({e})")));
            Vec::new()
        }
    }
}

/// The lane's kept build folders outside its checkout, one per workspace: each workspace folder of its gen-check folder
/// (`<dev-targets>/gen-check/<lane key>/<workspace>`) and each of its `worktree build-dir` folders (`<dev-targets>/<lane key>-<workspace>`),
/// found by their owner records ([`super::folders_of`], the reader `worktree drop` uses). Its test-tmp folder is not a build.
pub fn kept_builds(lane: &Path, dev_targets: &Path) -> Folders {
    let gen_check = dev_targets.join(super::GEN_CHECK_CONTAINER);
    let found = super::folders_of(dev_targets, lane);
    let mut out = Folders {
        folders: Vec::new(),
        unread: found.unread,
    };
    // per-item: one folder read per recorded folder of the lane (a handful), no process
    for f in found.folders {
        if f.parent() == Some(gen_check.as_path()) {
            for p in listed(&f, &mut out) {
                add_real_dir(p, &mut out);
            }
        } else if f.parent() == Some(dev_targets) {
            add_real_dir(f, &mut out);
        }
    }
    out.folders.sort();
    out
}

/// Whether a run holds a worktree's lane or landing slot (`merge ready-check`, `land`).
pub enum Hold {
    /// The worktree is not a lane (or is gone).
    NotALane,
    /// A run holds the lane: nothing of it may go.
    Held,
    /// Nobody held it; the caller holds it now, until the value is dropped.
    Taken(InstanceLock),
}

/// Takes the lane lock of the worktree at `dir` when it is a lane, without waiting. An error says why it could not be told (a caller
/// counts that as held, ER-33).
pub fn hold(dir: &Path) -> Result<Hold, String> {
    // The name first: only a lane or a slot needs the repository (no git start for any other folder).
    let (lane, slot) = (lane_index(dir), land_slot_index(dir));
    if lane.is_none() && slot.is_none() {
        return Ok(Hold::NotALane);
    }
    match there(dir.metadata()) {
        There::Yes(_) => {}
        There::No => return Ok(Hold::NotALane),
        There::NotKnown(e) => {
            return Err(format!(
                "{} cannot be looked at ({e}); give this user the right to look at it, then try again",
                dir.display()
            ));
        }
    }
    let repo = Repo::discover(dir).map_err(|e| e.to_string())?;
    let lock = match (lane, slot) {
        (Some(k), _) => lock_path(&repo, k),
        (None, Some(k)) => land_lock_path(&repo, k),
        (None, None) => return Ok(Hold::NotALane),
    };
    match InstanceLock::claim(&lock) {
        Ok(Claim::Acquired(l)) => Ok(Hold::Taken(l)),
        Ok(Claim::Held) => Ok(Hold::Held),
        Ok(Claim::Unsupported) => Err("the lane's lock cannot be taken on this file system".into()),
        Err(e) => Err(e.to_string()),
    }
}

/// The lock file of lane `k`: under the repository's git folder, which every worktree shares.
pub fn lock_path(repo: &Repo, k: usize) -> PathBuf {
    repo.common_dir.join("paddock").join("ready-check").join(format!("lane-{k}.lock"))
}

/// The file beside lane `k`'s lock in which its holder says who it is (`lane-<k>.info`, decision 386): written after the claim, removed with
/// the lane, read only to name the holder. The lock decides, never this file.
pub fn info_path(repo: &Repo, k: usize) -> PathBuf {
    lock_path(repo, k).with_extension("info")
}
