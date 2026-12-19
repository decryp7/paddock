//! `health check`: judges one reading and, only at the disk's emergency level, prunes the oldest build output.
//!
//! It never turns a code check red (decision 805): the outcome has no failing exit, a problem in reading or pruning is a line of its
//! own, and the caller prints it and goes on.
//!
//! Pruning order at the emergency level, oldest `last_used` first, stopping as soon as the disk is below the prune-to level
//! (`disk-prune-to-percent`, 80: kubelet's 85 to 80):
//! 1. the `incremental` folders of every kept build folder that is not in use (cheap to rebuild);
//! 2. the stale files (untouched for `stale-days`, cargo-sweep style) of every idle kept folder, then of the job's own: cargo never
//!    collects stale dependency builds, so this is what bounds a CI host's folder;
//! 3. the job's own `incremental` folders (a job's own folder is never removed whole);
//! 4. whole kept build folders that are not in use.
//!
//! Every removal asks the ground, which judges the folder again and holds its cargo locks (`folders::in_use`); a disk that cannot be
//! read stops the prune with a note (ER-33).
//!
//! A warning level only names the biggest kept folders and deletes nothing.

use super::config::Config;
use super::judge::{Finding, Item, Level, gib, judge};
use super::read::{Machine, Reading};
use std::path::{Path, PathBuf};

/// One kept build folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    /// Where it is.
    pub path: PathBuf,
    /// The root it may be removed under (a delete never leaves it).
    pub root: PathBuf,
    /// Seconds since the epoch of its last use (an owner record's `last_used`, else the folder's own time).
    pub last_used: u64,
    /// The folder of the job running now.
    pub own: bool,
    /// A build may be running in it: it is never pruned.
    pub in_use: bool,
}

/// What pruning needs from the machine, so a test can give it a fake.
pub trait Ground {
    /// The kept build folders this machine can name, without sizes.
    fn kept(&mut self) -> Vec<Kept>;
    /// The bytes in a folder (the larger of allocated and apparent size).
    fn size_of(&mut self, path: &Path) -> u64;
    /// How full the disk is now, percent.
    fn used_percent(&mut self) -> Result<u8, String>;
    /// Removes the `incremental` folders of a kept folder; the bytes freed.
    fn remove_incremental(&mut self, k: &Kept) -> Result<u64, String>;
    /// Removes the files of a kept folder not written for `older_than`; the bytes freed.
    fn remove_stale(&mut self, k: &Kept, older_than: std::time::Duration) -> Result<u64, String>;
    /// Removes a kept folder whole; the bytes freed.
    fn remove_folder(&mut self, k: &Kept) -> Result<u64, String>;
}

/// What the emergency prune removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removed {
    /// The kept folder.
    pub path: PathBuf,
    /// `incremental caches`, `stale files` or `the folder`.
    pub what: &'static str,
    /// Bytes freed.
    pub bytes: u64,
}

/// The result of one check.
#[derive(Debug, Clone)]
pub struct Outcome {
    /// One finding per resource.
    pub findings: Vec<Finding>,
    /// The biggest kept folders with their sizes, named when the disk is at a warning level or worse.
    pub biggest: Vec<(PathBuf, u64)>,
    /// What the emergency prune removed.
    pub removed: Vec<Removed>,
    /// Lines of its own: a prune that could not remove something, a setting that was ignored.
    pub notes: Vec<String>,
}

impl Outcome {
    /// The exit code: always 0. Health warns and prunes; it never fails the job or the command that asked (decision 805).
    pub fn exit_code(&self) -> i32 {
        0
    }
}

/// How many kept folders a warning names.
pub const NAMED: usize = 5;

/// Judges `reading`; at the emergency disk level and with `prune` set, removes the oldest build output until the disk is below the
/// warning level.
/// `name_from` is the lowest disk level at which the biggest kept folders are measured and named: measuring walks them, so a caller that
/// must be quick asks for `Emergency` only.
pub fn run(reading: &Reading, c: &Config, ground: &mut dyn Ground, prune: bool, name_from: Level) -> Outcome {
    let findings = judge(reading, c);
    let disk_level = findings.iter().find(|f| f.item == Item::Disk).map_or(Level::Ok, |f| f.level);
    let mut out = Outcome {
        findings,
        biggest: Vec::new(),
        removed: Vec::new(),
        notes: Vec::new(),
    };
    if disk_level >= name_from {
        // Sizes only now: walking a 22 GiB folder is not free, and an ok disk needs none.
        let mut sized: Vec<(PathBuf, u64)> = ground
            .kept()
            .into_iter()
            .map(|k| (k.path.clone(), ground.size_of(&k.path)))
            .collect();
        sized.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        sized.truncate(NAMED);
        out.biggest = sized;
    }
    if disk_level == Level::Emergency && prune {
        emergency_prune(c, ground, &mut out);
    }
    out
}

#[derive(Clone, Copy)]
enum Step {
    Incremental,
    Stale,
    Whole,
}

fn emergency_prune(c: &Config, ground: &mut dyn Ground, out: &mut Outcome) {
    let mut kept = ground.kept();
    kept.sort_by(|a, b| a.last_used.cmp(&b.last_used).then_with(|| a.path.cmp(&b.path)));
    let others = || kept.iter().filter(|k| !k.own && !k.in_use);
    let own = || kept.iter().filter(|k| k.own);
    let steps: Vec<(Kept, Step)> = others()
        .map(|k| (k.clone(), Step::Incremental))
        .chain(others().map(|k| (k.clone(), Step::Stale)))
        .chain(own().map(|k| (k.clone(), Step::Stale)))
        .chain(own().map(|k| (k.clone(), Step::Incremental)))
        .chain(others().map(|k| (k.clone(), Step::Whole)))
        .collect();
    let stale = std::time::Duration::from_secs(c.stale_days.saturating_mul(86_400));
    for (k, step) in steps {
        match ground.used_percent() {
            Ok(p) if p < c.disk_prune_to_percent => return,
            Ok(_) => {}
            Err(e) => {
                out.notes.push(format!(
                    "the disk could not be read ({e}): not measured, so the prune stopped before removing anything more"
                ));
                return;
            }
        }
        let (what, result) = match step {
            Step::Incremental => ("incremental caches", ground.remove_incremental(&k)),
            Step::Stale => ("stale files", ground.remove_stale(&k, stale)),
            Step::Whole => ("the folder", ground.remove_folder(&k)),
        };
        match result {
            Ok(0) => {}
            Ok(bytes) => out.removed.push(Removed {
                path: k.path.clone(),
                what,
                bytes,
            }),
            Err(e) => out.notes.push(format!("left {what} of {} alone: {e}", k.path.display())),
        }
    }
    match ground.used_percent() {
        Ok(p) if p >= c.disk_prune_to_percent => out.notes.push(format!(
            "the disk is still {p}% used after the prune: nothing more is safe to remove here. Next: `./dev disk report`, then `./dev disk clean --dry-run`"
        )),
        Ok(_) => {}
        Err(e) => out.notes.push(format!("the disk could not be read after the prune ({e}): not measured")),
    }
}

/// Reads the machine and checks it: the one entry the command, the heavy-step hook and the CI step share.
pub fn check_machine(
    machine: &dyn Machine,
    disk_path: &Path,
    c: &Config,
    ground: &mut dyn Ground,
    prune: bool,
    name_from: Level,
) -> Outcome {
    let reading = machine.read(disk_path);
    run(&reading, c, ground, prune, name_from)
}

/// The lines of an outcome: warnings as `::warning::` annotations (CI shows them), the rest plain. Only what needs a person is
/// printed by `check`; `status` prints every finding.
pub fn lines(o: &Outcome, everything: bool) -> Vec<String> {
    let mut v = Vec::new();
    for f in o.findings.iter().filter(|f| everything || f.item.in_a_job_line()) {
        match f.level {
            Level::Ok if !everything => {}
            Level::Warn | Level::Emergency => v.push(format!("::warning::health: {}: {} {}", f.item.name(), f.level.word(), f.text)),
            _ => v.push(format!("health: {}: {} {}", f.item.name(), f.level.word(), f.text)),
        }
    }
    if !o.biggest.is_empty() {
        v.push("health: the biggest kept build folders:".to_string());
        v.extend(o.biggest.iter().map(|(p, b)| format!("  {:>10}  {}", gib(*b), p.display())));
    }
    for r in &o.removed {
        v.push(format!(
            "::warning::health: removed {} of {} ({})",
            r.what,
            r.path.display(),
            gib(r.bytes)
        ));
    }
    for n in &o.notes {
        v.push(format!("::warning::health: {n}"));
    }
    v
}
