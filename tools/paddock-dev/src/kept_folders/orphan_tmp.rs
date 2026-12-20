//! The test temp folder of a worktree that no longer exists (decision of 2026-12-20, in chat): `<dev-targets>/tt/<hash>` is removed
//! when our tool recorded it as a test temp folder of a worktree that is gone, and nothing else. Until then the clean-up kept it,
//! because [`crate::safe_remove`]'s git proof takes the test repositories inside (the `full-checkout-*` clones) for real work: 105 of
//! them were left under `tt` after 9 of 9 landings. `safe_remove`'s proof is unchanged for every other caller; this module is the one
//! place that judges these folders, and `worktree drop`, the landing's clean-up and `disk clean` all call it (ER-22).
//!
//! A folder is removed only when ALL of these hold ([`judge`]); anything else is kept with the reason:
//!
//! 1. it is a real folder (not a link) directly under the `tt` folder of the dev-targets folder, which is itself not a link;
//! 2. its name is 8 lowercase hex digits and its owner record is readable, written by the tool for a test temp folder
//!    ([`TEST_TMP_OWNER`]) and names a worktree, and that worktree's name hash is the folder's name (the record and the name agree);
//! 3. that worktree is gone: its folder does not exist (its parent does, so an unmounted disk is not read as gone) and the
//!    repository's `git worktree list` does not name it (a list that cannot be read keeps everything), and the nearest folder above it
//!    that exists is on the dev-targets disk (a disk that is not mounted does not read as gone);
//! 4. no process has its current folder or an open file inside it (a list that cannot be read keeps everything).
//!
//! Removal goes through [`crate::safe_remove::remove_under`] with the `tt` folder as root: it follows no link and refuses a link on
//! the way. [`ACTIVE`] is off: [`remove`] and the callers that apply do nothing until the user has seen the list of a dry run
//! (`./dev disk clean --dry-run`); `disk clean --apply --orphan-test-temp` turns it on for one run, and the self-scheduled clean never passes it.

use super::{TEST_TMP_CONTAINER, TEST_TMP_OWNER, test_tmp_folder, worktree_key};
use crate::disk::measure::folder_size;
use crate::disk::record::{self, Kind};
use crate::worktree::git::{Repo, key, worktrees};
use crate::worktree::procs;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Whether the callers that apply (`worktree drop`, the landing's clean-up, `disk clean --apply`) remove these folders without being
/// told to. Off until the user has seen the list of a dry run; then this one constant is the change that turns the rule on.
pub const ACTIVE: bool = false;

/// How long the size of one folder is measured for the list.
const MEASURE_LIMIT: Duration = Duration::from_secs(120);

/// What the judgement reads from the machine: the worktrees git lists and what the processes hold. Built once per run.
pub struct Facts {
    /// The keys of the worktrees git lists, or why they cannot be read.
    pub listed: Result<HashSet<String>, String>,
    /// The current folders of the processes, or why they cannot be read.
    pub folders: Result<Vec<PathBuf>, String>,
    /// Every path a process has open, or why that cannot be read.
    pub open: Result<Vec<PathBuf>, String>,
}

impl Facts {
    /// The live facts, for the repositories at `commons` (their git common dirs); one `git worktree list` per repository. No
    /// repository at all is a list that cannot be read.
    pub fn live(commons: &[PathBuf]) -> Facts {
        Facts {
            listed: listed_of(commons),
            folders: procs::process_folders(),
            open: procs::open_paths(),
        }
    }
}

/// The keys of the worktrees of every repository in `commons`; any repository that cannot be read makes the list unreadable.
pub fn listed_of(commons: &[PathBuf]) -> Result<HashSet<String>, String> {
    if commons.is_empty() {
        return Err("no repository is known, so which worktrees exist is not known".into());
    }
    let mut out = HashSet::new();
    let mut read = 0;
    for c in commons {
        // A repository whose folder is gone (an old disk's) lists nothing; its worktrees are judged by the disk check below, which
        // keeps a link on a disk that is not the dev-targets disk. One that is there and cannot be read makes the list unreadable.
        if c.symlink_metadata().is_err() {
            continue;
        }
        // per-item: one `git worktree list` per repository (one or two repositories, never one per folder)
        let repo = Repo::discover(c).map_err(|e| format!("the repository {} cannot be read ({e})", c.display()))?;
        let list = worktrees(&repo).map_err(|e| format!("the worktrees of {} cannot be listed ({e:?})", c.display()))?;
        out.extend(list.into_iter().map(|w| key(Path::new(&w.path))));
        read += 1;
    }
    if read == 0 {
        return Err("no repository could be read, so which worktrees exist is not known".into());
    }
    Ok(out)
}

/// A folder that may go, with why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Orphan {
    /// The folder.
    pub path: PathBuf,
    /// The worktree it belonged to (the owner record's link).
    pub worktree: String,
    /// Why it may go.
    pub why: String,
}

/// What a scan found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    /// The folders that may go, with their size in bytes.
    pub orphans: Vec<(Orphan, u64)>,
    /// The folders that stay, with the reason.
    pub kept: Vec<(PathBuf, String)>,
}

impl Found {
    /// The bytes of the folders that may go.
    pub fn bytes(&self) -> u64 {
        self.orphans.iter().map(|(_, b)| b).sum()
    }
}

/// The `tt` folder of a dev-targets folder.
pub fn container(dev_targets: &Path) -> PathBuf {
    dev_targets.join(TEST_TMP_CONTAINER)
}

fn is_hash(name: &str) -> bool {
    name.len() == 8 && name.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Whether `dir` may go: the one judgement. Reads, removes nothing.
pub fn judge(dev_targets: &Path, dir: &Path, facts: &Facts) -> Result<Orphan, String> {
    let tt = container(dev_targets);
    let tt_meta = tt
        .symlink_metadata()
        .map_err(|e| format!("the test temp container {} cannot be read ({e})", tt.display()))?;
    if tt_meta.file_type().is_symlink() || !tt_meta.is_dir() {
        return Err("the test temp container is a link or not a folder".into());
    }
    if dir.parent() != Some(tt.as_path()) {
        return Err("it is not directly under the test temp container".into());
    }
    let meta = dir.symlink_metadata().map_err(|e| format!("it cannot be read ({e})"))?;
    if meta.file_type().is_symlink() {
        return Err("it is a link".into());
    }
    if !meta.is_dir() {
        return Err("it is not a folder".into());
    }
    let name = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    if !is_hash(&name) {
        return Err("its name is not a test temp folder's (8 hex digits)".into());
    }
    let rec = match record::read(dir) {
        Ok(Some(r)) => r,
        Ok(None) => return Err("it has no owner record".into()),
        Err(e) => return Err(format!("its owner record is unreadable ({e})")),
    };
    if rec.owner != TEST_TMP_OWNER || rec.kind != Kind::Build {
        return Err(format!(
            "its owner record names {} ({}), not a test temp folder",
            rec.owner,
            rec.kind.word()
        ));
    }
    if rec.link.is_empty() {
        return Err("its owner record names no worktree".into());
    }
    let wt = Path::new(&rec.link);
    if !wt.is_absolute() {
        return Err(format!("its worktree {} is not an absolute path", rec.link));
    }
    let expected = worktree_key(wt);
    if expected.rsplit('-').next() != Some(name.as_str()) {
        return Err(format!("its name does not match the hash of its worktree {}", rec.link));
    }
    // The worktree is gone on disk: its folder is not there, while its parent is (a disk that is not mounted reads as gone otherwise).
    match wt.symlink_metadata() {
        Ok(_) => return Err(format!("its worktree {} still exists", rec.link)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("whether its worktree {} exists cannot be read ({e})", rec.link)),
    }
    // A worktree on a disk that is not mounted reads as gone: the nearest folder that exists above it must be on the dev-targets disk.
    if !on_same_disk(dev_targets, wt) {
        return Err(format!(
            "the nearest folder above its worktree {} that exists is not on the dev-targets disk, so it may be a disk that is not mounted",
            rec.link
        ));
    }
    let listed = facts
        .listed
        .as_ref()
        .map_err(|e| format!("git's worktree list cannot be read ({e})"))?;
    if listed.contains(&key(wt)) || listed.contains(&rec.link) {
        return Err(format!("git still lists its worktree {}", rec.link));
    }
    let folders = facts
        .folders
        .as_ref()
        .map_err(|e| format!("the process list cannot be read ({e}), so whether something uses it is not known"))?;
    let open = facts
        .open
        .as_ref()
        .map_err(|e| format!("the open files cannot be read ({e}), so whether something uses it is not known"))?;
    if procs::any_inside(folders, dir) || procs::any_inside(open, dir) {
        return Err("a process has its current folder or a file inside".into());
    }
    Ok(Orphan {
        path: dir.to_path_buf(),
        worktree: rec.link.clone(),
        why: format!(
            "recorded as the test temp folder of {}, which is gone from disk and from git's list; no process uses it",
            rec.link
        ),
    })
}

/// Whether the nearest existing folder above `path` is on the same disk as `dev_targets` (unix: the same device; elsewhere not known,
/// so no).
fn on_same_disk(dev_targets: &Path, path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let Ok(base) = dev_targets.metadata() else { return false };
        let mut cur = path.parent();
        while let Some(p) = cur {
            if let Ok(m) = p.symlink_metadata() {
                return m.is_dir() && m.dev() == base.dev();
            }
            cur = p.parent();
        }
        false
    }
    #[cfg(not(unix))]
    {
        let _ = (dev_targets, path);
        false
    }
}

/// Judges every entry directly under the `tt` folder of `dev_targets`, measuring the ones that may go. A missing `tt` folder is
/// nothing to do.
pub fn scan(dev_targets: &Path, facts: &Facts) -> Found {
    let mut out = Found::default();
    let tt = container(dev_targets);
    let Ok(rd) = std::fs::read_dir(&tt) else { return out };
    let mut entries: Vec<PathBuf> = rd.filter_map(Result::ok).map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        match judge(dev_targets, &p, facts) {
            Ok(o) => {
                let bytes = folder_size(&p, MEASURE_LIMIT).bytes;
                out.orphans.push((o, bytes));
            }
            Err(why) => out.kept.push((p, why)),
        }
    }
    out
}

/// The folder of `worktree` alone (for a drop): judged like every other, so a drop and a clean never disagree.
pub fn for_worktree(dev_targets: &Path, worktree: &Path, facts: &Facts) -> Found {
    let dir = test_tmp_folder(dev_targets, worktree);
    let mut out = Found::default();
    if dir.symlink_metadata().is_err() {
        return out;
    }
    match judge(dev_targets, &dir, facts) {
        Ok(o) => {
            let bytes = folder_size(&dir, MEASURE_LIMIT).bytes;
            out.orphans.push((o, bytes));
        }
        Err(why) => out.kept.push((dir, why)),
    }
    out
}

/// Removes `dir` when [`judge`] says so now, through [`crate::safe_remove::remove_under`] with the `tt` folder as root. Call it only
/// when the caller is allowed to remove (see [`ACTIVE`]).
pub fn remove(dev_targets: &Path, dir: &Path, facts: &Facts) -> Result<Orphan, String> {
    let o = judge(dev_targets, dir, facts)?;
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match crate::safe_remove::remove_under(&container(dev_targets), dir, home.as_deref()) {
        Ok(_) => Ok(o),
        Err(e) => Err(format!("it could not be removed: {e}")),
    }
}

#[cfg(test)]
mod tests;
