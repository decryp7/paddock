//! `health check`: judges one reading and, only at the disk's emergency level, prunes the oldest build output.
//!
//! It never turns a code check red (decision 805): the outcome has no failing exit, a problem in reading or pruning is a line of its
//! own, and the caller prints it and goes on.
//!
//! Pruning order at the emergency level, oldest `last_used` first, stopping as soon as the disk is below the prune-to level
//! (`disk-prune-to-percent`, 80: kubelet's 85 to 80):
//! 1. the `incremental` folders of every kept build folder that is not in use (cheap to rebuild);
//! 2. the job's own `incremental` folders (a job's own folder is never removed whole);
//! 3. whole kept build folders that are not in use.
//!
//! A CI host's folders are bounded by the slot acquire, not here (`ci_isolation/slotflow.rs`): it
//! sweeps folders unused for 14 days, evicts idle slots under 50 GiB free and refuses a job when that was not enough. In CI health prunes only
//! the job's own incremental data at the emergency level, and warns. It deletes no file inside a folder by age: a build script's
//! `OUT_DIR` that cargo still believes fresh would be left without its files.
//!
//! Every removal asks the ground, which judges the folder again and holds its cargo locks (`folders::in_use`); a disk that cannot be
//! read stops the prune with a note (ER-33). Nor is anything pruned when the machine's limits are not known.
//!
//! A warning level only names the biggest kept folders and deletes nothing.

use super::config::{Config, Limits};
use super::judge::{Finding, Item, Level, gib, judge_by};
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

/// The kept build folders, and a line for each thing beside them that could not be looked at: it may be one more.
#[derive(Debug, Default)]
pub struct Found {
    /// The folders.
    pub kept: Vec<Kept>,
    /// What could not be looked at, and why.
    pub unread: Vec<String>,
}

/// What pruning needs from the machine, so a test can give it a fake.
pub trait Ground {
    /// The kept build folders this machine can name, without sizes.
    /// An error when they cannot be listed: "none found" and "could not look" are not the same answer (ER-33).
    fn kept(&mut self) -> Result<Found, String>;
    /// The bytes in a folder, or why that is not known.
    fn size_of(&mut self, path: &Path) -> Result<u64, String>;
    /// How full the disk is now, percent.
    fn used_percent(&mut self) -> Result<u8, String>;
    /// Removes the `incremental` folders of a kept folder; the bytes freed.
    fn remove_incremental(&mut self, k: &Kept) -> Result<u64, Failed>;
    /// Removes a kept folder whole; the bytes freed.
    fn remove_folder(&mut self, k: &Kept) -> Result<u64, Failed>;
}

/// A removal that stopped: why, and what it had removed before it did (a half-made removal is reported, never hidden).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failed {
    /// Bytes freed before the error.
    pub freed: u64,
    /// The cause.
    pub why: String,
}

impl From<String> for Failed {
    fn from(why: String) -> Failed {
        Failed { freed: 0, why }
    }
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
    /// Lines of its own: a prune that could not remove something, limits that are not known.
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
/// `name_from` is the lowest disk level at which the biggest kept folders are measured and named (`None`: never): measuring walks them,
/// so a caller that must be quick asks for nothing.
pub fn run(reading: &Reading, limits: &Limits, ground: &mut dyn Ground, prune: bool, name_from: Option<Level>) -> Outcome {
    let findings = judge_by(reading, limits);
    let disk_level = findings.iter().find(|f| f.item == Item::Disk).map_or(Level::Ok, |f| f.level);
    let mut out = Outcome {
        findings,
        biggest: Vec::new(),
        removed: Vec::new(),
        notes: Vec::new(),
    };
    if name_from.is_some_and(|from| disk_level >= from) {
        // Sizes only now: walking a 22 GiB folder is not free, and an ok disk needs none.
        match ground.kept() {
            Ok(found) => {
                out.notes.extend(found.unread);
                let mut sized: Vec<(PathBuf, u64)> = Vec::new();
                for k in found.kept {
                    match ground.size_of(&k.path) {
                        Ok(bytes) => sized.push((k.path, bytes)),
                        Err(why) => out.notes.push(format!(
                            "how much {} holds is not known ({why}), so it may be one of the biggest",
                            k.path.display()
                        )),
                    }
                }
                sized.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                sized.truncate(NAMED);
                out.biggest = sized;
            }
            Err(e) => out.notes.push(format!(
                "the kept build folders could not be listed ({e}): not measured, so none are named"
            )),
        }
    }
    match limits {
        Ok(c) if disk_level == Level::Emergency && prune => emergency_prune(c, ground, &mut out),
        Ok(_) => {}
        Err(why) => out.notes.push(format!(
            "the limits set on this machine are not known, so nothing is judged by them and nothing is pruned: {why}"
        )),
    }
    out
}

#[derive(Clone, Copy)]
enum Step {
    Incremental,
    Whole,
}

fn emergency_prune(c: &Config, ground: &mut dyn Ground, out: &mut Outcome) {
    let mut kept = match ground.kept() {
        Ok(found) => {
            // What was named with the biggest folders is not said again.
            let new: Vec<String> = found.unread.into_iter().filter(|l| !out.notes.contains(l)).collect();
            out.notes.extend(new);
            found.kept
        }
        Err(e) => {
            out.notes.push(format!(
                "the kept build folders could not be listed ({e}): not measured, so nothing was pruned"
            ));
            return;
        }
    };
    kept.sort_by(|a, b| a.last_used.cmp(&b.last_used).then_with(|| a.path.cmp(&b.path)));
    let others = || kept.iter().filter(|k| !k.own && !k.in_use);
    let own = || kept.iter().filter(|k| k.own);
    let steps: Vec<(Kept, Step)> = others()
        .map(|k| (k.clone(), Step::Incremental))
        .chain(own().map(|k| (k.clone(), Step::Incremental)))
        .chain(others().map(|k| (k.clone(), Step::Whole)))
        .collect();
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
            Step::Whole => ("the folder", ground.remove_folder(&k)),
        };
        let (bytes, error) = match result {
            Ok(bytes) => (bytes, None),
            Err(Failed { freed, why }) => (freed, Some(why)),
        };
        if bytes > 0 {
            out.removed.push(Removed {
                path: k.path.clone(),
                what,
                bytes,
            });
        }
        if let Some(why) = error {
            out.notes.push(if bytes > 0 {
                format!(
                    "removed {} of {what} of {}; the rest of it remains: {why}",
                    gib(bytes),
                    k.path.display()
                )
            } else {
                format!("could not remove {what} of {}: {why}", k.path.display())
            });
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
    limits: &Limits,
    ground: &mut dyn Ground,
    prune: bool,
    name_from: Option<Level>,
) -> Outcome {
    let reading = machine.read(disk_path);
    run(&reading, limits, ground, prune, name_from)
}

/// One short line for what was read and is fine, so a reader of a job's log can tell `ok` from `not looked at` (`health check` prints it;
/// a heavy step does not).
pub fn ok_line(o: &Outcome) -> Option<String> {
    let ok: Vec<String> = o
        .findings
        .iter()
        .filter(|f| f.item.in_a_job_line() && f.level == Level::Ok)
        .map(|f| format!("{} {}", f.item.name(), f.text))
        .collect();
    (!ok.is_empty()).then(|| format!("health: ok: {}", ok.join("; ")))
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
