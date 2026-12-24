//! The size limit of the gen-check kept folders (`docs/kept-folders.toml`, entry `gen-check`; user decision 380, ER-51).
//!
//! `<root>/gen-check/<worktree key>/` holds one build folder set per worktree ([`super::worktree_key`]). Nothing capped them, and on
//! 2026-12-11 they held 654 GiB in 59 folders (median 5.5 GiB, largest 51 GiB; docs/benchmarks.md, "gen-check cap"). [`enforce`] keeps
//! the container under [`CAP_BYTES`]: it removes the least recently used folders first (the owner record's `last_used`, which every
//! `gen check` moves), never one whose worktree is held (locked by a live owner, or a process works in it: [`held`]), until the total
//! fits or nothing else may go. A held folder counts toward the total, so a container full of live folders is reported, not emptied.
//! It runs inside `./dev disk clean`, which the disk's self-clean starts when the disk is above 70% (ER-24, ER-62).
//!
//! A `merge ready-check` lane goes as one unit (user decision 368): its folder here is removed only under the lane's own lock, taken
//! without waiting (a run that holds it keeps everything), and the lane's build folders go with it (`<lane>/<workspace>/target`,
//! [`super::lanes::build_folders`]); the checkout stays, and the next run builds it again.

use super::lanes::{self, Hold};
use crate::disk::measure::folder_size;
use crate::disk::record::{self, Kind};
use crate::safe_remove::{self, ProcessFolders, Refusal};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The container's name under a root.
pub const CONTAINER: &str = "gen-check";

/// The cap of the whole container: 200 GiB. Measured 2026-12-11: median folder 5.5 GiB, 90th percentile 26.8 GiB, largest 51 GiB, so
/// 200 GiB keeps about 36 median folders (or the four largest) while the 654 GiB that had piled up shrinks to a third.
pub const CAP_BYTES: u64 = 200 * (1 << 30);

/// How long one folder's size is measured.
const MEASURE_LIMIT: Duration = Duration::from_secs(120);

/// One per-worktree folder of the container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    /// The folder.
    pub path: PathBuf,
    /// The worktree it serves (its record's link).
    pub worktree: PathBuf,
    /// Its size in bytes.
    pub bytes: u64,
    /// The record's last use, seconds since the epoch.
    pub last_used: u64,
    /// Why it must stay now (`None`: nobody holds it).
    pub held: Option<String>,
}

/// What an enforcement did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    /// The total before, in bytes.
    pub total: u64,
    /// The folders removed (or, in a dry run, to be removed), oldest first, with their size.
    pub removed: Vec<(PathBuf, u64)>,
    /// The folders a removal was tried on and refused, with the reason (the process check and the record check of `safe_remove`).
    pub kept: Vec<(PathBuf, Refusal)>,
    /// The total is still above the cap: the held folders and the refused ones alone exceed it.
    pub still_over: bool,
}

/// Which folders to remove: the unheld ones, least recently used first (ties by path), until the rest fits `cap`. Pure.
pub fn plan(folders: &[Folder], cap: u64) -> Vec<usize> {
    let mut total: u64 = folders.iter().map(|f| f.bytes).sum();
    let mut order: Vec<usize> = (0..folders.len()).filter(|&i| folders[i].held.is_none()).collect();
    order.sort_by(|&a, &b| (folders[a].last_used, &folders[a].path).cmp(&(folders[b].last_used, &folders[b].path)));
    let mut out = Vec::new();
    for i in order {
        if total <= cap {
            break;
        }
        total -= folders[i].bytes;
        out.push(i);
    }
    out
}

/// The record of a folder as the gen check wrote it: a build folder that names its worktree.
fn worktree_of(dir: &Path) -> Option<(PathBuf, u64)> {
    let rec = record::read(dir).ok().flatten()?;
    (rec.kind == Kind::Build && !rec.link.is_empty()).then(|| (PathBuf::from(&rec.link), rec.last_used))
}

/// Why the folder's worktree is held, for [`Folder::held`].
pub fn held(worktree: &Path, processes: &ProcessFolders) -> Option<String> {
    crate::worktree::expiry::held_reason(worktree, processes)
}

/// The per-worktree folders under `roots` (a folder with no record of ours is not counted here: `disk clean` judges orphans).
pub fn gather(roots: &[PathBuf], processes: &ProcessFolders) -> Vec<Folder> {
    let mut out = Vec::new();
    for root in roots {
        let Ok(rd) = std::fs::read_dir(root.join(CONTAINER)) else {
            continue;
        };
        for e in rd.flatten().filter(|e| e.path().is_dir()) {
            let Some((worktree, last_used)) = worktree_of(&e.path()) else {
                continue;
            };
            out.push(Folder {
                bytes: folder_size(&e.path(), MEASURE_LIMIT).bytes,
                last_used,
                held: held(&worktree, processes),
                path: e.path(),
                worktree,
            });
        }
    }
    out
}

/// Keeps the container under `cap` ([`CAP_BYTES`] in production). `dry_run` removes nothing. Removal goes through
/// [`safe_remove`] (the owner record proves the folder is ours; a folder a process works in is kept).
pub fn enforce(roots: &[PathBuf], cap: u64, dry_run: bool, processes: &ProcessFolders) -> Outcome {
    let folders = gather(roots, processes);
    let mut out = Outcome {
        total: folders.iter().map(|f| f.bytes).sum(),
        ..Outcome::default()
    };
    let mut left = out.total;
    for i in plan(&folders, cap) {
        let f = &folders[i];
        // A lane is held for the whole removal (`_lane`), so no run starts in it meanwhile; one a run holds is kept whole.
        let _lane = match lanes::hold(&f.worktree) {
            Ok(Hold::Held) => {
                out.kept.push((
                    f.path.clone(),
                    "a `merge ready-check` or `land` run holds its lane".to_string().into(),
                ));
                continue;
            }
            Err(why) => {
                out.kept.push((
                    f.path.clone(),
                    format!("whether a `merge ready-check` run holds its lane is not known ({why})").into(),
                ));
                continue;
            }
            Ok(h) => h,
        };
        let lane_builds = match &_lane {
            Hold::Taken(_) => lanes::build_folders(&f.worktree),
            _ => Vec::new(),
        };
        if dry_run {
            if let Err(why) = safe_remove::check_with(&f.path, roots, processes.clone()) {
                out.kept.push((f.path.clone(), why.into()));
                continue;
            }
            out.removed.push((f.path.clone(), f.bytes));
            left -= f.bytes;
            // per-item: one size walk per build folder of the lane (a handful)
            out.removed.extend(lane_builds.into_iter().map(|b| {
                let bytes = folder_size(&b, MEASURE_LIMIT).bytes;
                (b, bytes)
            }));
            continue;
        }
        match safe_remove::remove_with(&f.path, roots, processes.clone()) {
            Ok(_) => {
                out.removed.push((f.path.clone(), f.bytes));
                left -= f.bytes;
                remove_lane_builds(&f.worktree, lane_builds, &mut out);
                if matches!(_lane, Hold::Taken(_)) {
                    // The rest of the lane's unit: its other recorded folders (its `worktree build-dir` folders, its test-tmp folder).
                    // per-item: one eviction per configured root (one or two)
                    for root in roots {
                        let e = super::evict_with(root, &f.worktree, processes.clone());
                        out.removed.extend(e.removed.into_iter().map(|r| (r.path, r.bytes)));
                        out.kept.extend(e.kept);
                    }
                }
            }
            Err(why) => {
                if let Refusal::Partly(p) = &why {
                    left -= f.bytes.saturating_sub(p.left);
                }
                out.kept.push((f.path.clone(), why));
            }
        }
    }
    out.still_over = left > cap;
    out
}

/// The build folders of a lane whose lock the caller holds, with their size; a refusal of the guard is kept with its reason.
fn remove_lane_builds(lane: &Path, builds: Vec<PathBuf>, out: &mut Outcome) {
    // per-item: one size walk and one removal per build folder of the lane (a handful)
    for b in builds {
        let bytes = folder_size(&b, MEASURE_LIMIT).bytes;
        let kind = safe_remove::Kind::BuildOutput {
            worktree: lane,
            over_cap: true,
        };
        let seen = safe_remove::Seen::with(crate::worktree::procs::process_folders());
        match safe_remove::remove_kind(&kind, &b, std::slice::from_ref(&lane.to_path_buf()), &seen) {
            Ok(_) => out.removed.push((b, bytes)),
            Err(why) => out.kept.push((b, why)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str, gib: u64, last_used: u64, held: bool) -> Folder {
        Folder {
            path: PathBuf::from(name),
            worktree: PathBuf::from(format!("wt/{name}")),
            bytes: gib << 30,
            last_used,
            held: held.then(|| "locked by a live owner".to_string()),
        }
    }

    #[test]
    fn the_oldest_unheld_folders_go_first_until_the_rest_fits() {
        let f = [
            folder("a", 60, 300, false),
            folder("b", 60, 100, false),
            folder("c", 60, 200, false),
            folder("d", 60, 400, false),
        ];
        // 240 GiB against a 200 GiB cap: only the oldest goes.
        assert_eq!(plan(&f, CAP_BYTES), vec![1]);
        // 100 GiB cap: the three oldest.
        assert_eq!(plan(&f, 100 << 30), vec![1, 2, 0]);
        assert!(plan(&f, 240 << 30).is_empty(), "at the cap nothing goes");
    }

    #[test]
    fn a_held_folder_is_never_planned_however_old_and_the_total_still_counts_it() {
        let f = [
            folder("live-oldest", 150, 1, true),
            folder("b", 40, 100, false),
            folder("c", 40, 200, false),
        ];
        // 230 GiB: dropping the oldest unheld one (40) leaves 190.
        assert_eq!(plan(&f, CAP_BYTES), vec![1]);
        // A tiny cap: every unheld folder goes, the held one stays.
        assert_eq!(plan(&f, 1), vec![1, 2]);
    }
}
