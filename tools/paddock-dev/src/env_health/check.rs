//! `health check`: judges one reading and, only at the disk's emergency level, prunes the oldest build output.
//!
//! It never turns a code check red (decision 805): the outcome has no failing exit, a problem in reading or pruning is a line of its
//! own, and the caller prints it and goes on.
//!
//! Pruning order at the emergency level, oldest `last_used` first, stopping as soon as the disk is below the warning level again:
//! 1. the `incremental` folders of every kept build folder that is not in use (cheap to rebuild);
//! 2. the folder of the job running now, its `incremental` folders last (a job's own folder is never removed whole);
//! 3. whole kept build folders that are not in use.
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
    /// Removes a kept folder whole; the bytes freed.
    fn remove_folder(&mut self, k: &Kept) -> Result<u64, String>;
}

/// What the emergency prune removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removed {
    /// The kept folder.
    pub path: PathBuf,
    /// `incremental caches` or `the folder`.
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
pub fn run(reading: &Reading, c: &Config, ground: &mut dyn Ground, prune: bool) -> Outcome {
    let findings = judge(reading, c);
    let disk_level = findings.iter().find(|f| f.item == Item::Disk).map_or(Level::Ok, |f| f.level);
    let mut out = Outcome {
        findings,
        biggest: Vec::new(),
        removed: Vec::new(),
        notes: Vec::new(),
    };
    if disk_level >= Level::Warn {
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

fn emergency_prune(c: &Config, ground: &mut dyn Ground, out: &mut Outcome) {
    let mut kept = ground.kept();
    kept.sort_by(|a, b| a.last_used.cmp(&b.last_used).then_with(|| a.path.cmp(&b.path)));
    let below = |ground: &mut dyn Ground| matches!(ground.used_percent(), Ok(p) if p < c.disk_warn_percent);
    let steps: Vec<(Kept, bool)> = kept
        .iter()
        .filter(|k| !k.own && !k.in_use)
        .map(|k| (k.clone(), false))
        .chain(kept.iter().filter(|k| k.own).map(|k| (k.clone(), false)))
        .chain(kept.iter().filter(|k| !k.own && !k.in_use).map(|k| (k.clone(), true)))
        .collect();
    for (k, whole) in steps {
        if below(ground) {
            return;
        }
        let (what, result) = if whole {
            ("the folder", ground.remove_folder(&k))
        } else {
            ("incremental caches", ground.remove_incremental(&k))
        };
        match result {
            Ok(0) => {}
            Ok(bytes) => out.removed.push(Removed {
                path: k.path.clone(),
                what,
                bytes,
            }),
            Err(e) => out.notes.push(format!("could not remove {what} of {}: {e}", k.path.display())),
        }
    }
    if let Ok(p) = ground.used_percent()
        && p >= c.disk_warn_percent
    {
        out.notes.push(format!(
            "the disk is still {p}% used after the prune: nothing more is safe to remove here. Next: `./dev disk report`, then `./dev disk clean --dry-run`"
        ));
    }
}

/// Reads the machine and checks it: the one entry the command, the heavy-step hook and the CI step share.
pub fn check_machine(machine: &dyn Machine, disk_path: &Path, c: &Config, ground: &mut dyn Ground, prune: bool) -> Outcome {
    let reading = machine.read(disk_path);
    run(&reading, c, ground, prune)
}

/// The lines of an outcome: warnings as `::warning::` annotations (CI shows them), the rest plain. Only what needs a person is
/// printed by `check`; `status` prints every finding.
pub fn lines(o: &Outcome, everything: bool) -> Vec<String> {
    let mut v = Vec::new();
    for f in o.findings.iter().filter(|f| everything || f.item != Item::Cpu) {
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
