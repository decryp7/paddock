//! The one way a build folder, a `node_modules` or a folder of test leftovers goes, for the daily clean and for the prune at 85 %: its
//! parts are moved to a new test leftover below `tt`, it is asked once more whether somebody uses it, and only then they are deleted there.
//! A move takes milliseconds and a delete minutes, so nobody meets half of a folder.
//!
//! - **Cargo's lock files stay in the folder** and are held until the last question is answered. A build that starts meanwhile waits, and
//!   the next one waits for it. Cargo locks the file it has opened: with a new file under the old name two builds would write into the
//!   folder at once. A profile folder that lacks one gets it first. Cargo's marks and our owner record stay too.
//! - **Cargo's notes of what is finished go first**, so a removal that stops never leaves something that cargo takes for finished.
//! - **What was moved is an ordinary test leftover** with an owner record: a clean finishes it a week after a removal that stopped.
//! - **An entry that cannot be deleted keeps only itself:** the others go, and the message names it ([`super::rest`]).
//!
//! The questions before the first move belong to the caller ([`super::leftover`], [`crate::env_health::folders`]).

use super::leftover::{Stays, bytes_in};
use super::made_again::CARGO_MARKS;
use super::rest::Away;
use super::{home_dir, remove_under};
use crate::disk::record::{self, Kind, Record};
use crate::env_health::folders::{CargoLocks, LOCK_FILES};
use crate::kept_folders::{TEST_TMP_CONTAINER, TEST_TMP_OWNER};
use std::path::{Path, PathBuf};

/// How deep below a build folder a profile folder may be: `xwin/<target>/debug`.
const DEPTH: usize = 4;

/// What a removal did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gone {
    /// The bytes that went; `None`: not known.
    pub freed: Option<u64>,
    /// The bytes still in the folder; `None`: not known.
    pub left: Option<u64>,
}

/// A folder whose questions are answered.
pub struct Going<'a> {
    /// The folder.
    pub path: &'a Path,
    /// The allowed root it lies under; `tt` is directly below it.
    pub root: &'a Path,
    /// The bytes in it now, from [`super::leftover::looked_through`] or the same walk: it refuses a folder with another volume in it.
    pub bytes: u64,
    /// What goes: [`beside_locks`], or the folder itself.
    pub parts: Vec<PathBuf>,
    /// Cargo's locks in it.
    pub locks: CargoLocks,
    /// The lock of the landing slot it belongs to; it goes with cargo's.
    pub slot: Option<paddock_proc::InstanceLock>,
    /// The last question, for the folder and the place its parts are in by then: `Err` says who uses it, or why that is not known.
    pub free: &'a dyn Fn(&[&Path]) -> Result<(), String>,
    /// Called with each part right before it is moved, with the place of the moved ones before the last question, and with each path right
    /// before it is deleted (a test acts there).
    pub step: &'a dyn Fn(&Path),
}

/// Everything in the build folder `dir` but cargo's locks and marks, the owner record and the folders around them; cargo's notes of what
/// is finished first (`.fingerprint`, and `build` since cargo 1.100).
pub fn beside_locks(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    list(dir, DEPTH, &mut out)?;
    let rank = |p: &Path| match p.file_name().and_then(|n| n.to_str()) {
        Some(".fingerprint") => 0,
        Some("build") => 1,
        _ => 2,
    };
    out.sort_by_key(|p| (rank(p), p.clone()));
    // PLANTED, never for main: `build` goes piece by piece, results before cargo's notes of them.
    let under = |p: &PathBuf| {
        std::fs::read_dir(p)?
            .map(|e| e.map(|e| e.path()))
            .collect::<std::io::Result<Vec<_>>>()
    };
    let mut pieces = Vec::new();
    for part in out {
        if part.ends_with("build") {
            for package in under(&part)? {
                if !package.is_dir() {
                    pieces.push(package);
                    continue;
                }
                for unit in under(&package)? {
                    if unit.is_dir() {
                        pieces.extend(under(&unit)?);
                    } else {
                        pieces.push(unit);
                    }
                }
            }
        } else {
            pieces.push(part);
        }
    }
    // The result of a build script's run first. Cargo's notes of that run are `run` and `fingerprint` beside it.
    pieces.sort_by_key(|p| (!(p.ends_with("out") && p.with_file_name("run").is_dir()), p.clone()));
    Ok(pieces)
}

/// Adds what goes at `dir`. Whether something in it stays.
fn list(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) -> std::io::Result<bool> {
    let mut stays = false;
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        let (path, name) = (e.path(), e.file_name());
        let is = |names: &[&str]| names.iter().any(|n| name == *n);
        let at = out.len();
        let stay = if e.file_type()?.is_dir() {
            depth > 0 && !is(&["incremental", "build", "deps"]) && list(&path, depth - 1, out)?
        } else {
            is(&LOCK_FILES) || is(&CARGO_MARKS) || name == record::FILE
        };
        if !stay {
            out.truncate(at);
            out.push(path);
        }
        stays |= stay;
    }
    Ok(stays)
}

impl Going<'_> {
    /// Moves the parts away, asks the last question and deletes them.
    pub fn remove(self) -> Result<Gone, Stays> {
        super::only_a_tests_own(self.path).map_err(Stays::Kept)?;
        let away = self.place()?;
        let mut moved = Vec::new();
        let mut stop = self.parts.iter().find_map(|p| self.move_one(p, &away, &mut moved).err());
        if stop.is_none() {
            (self.step)(&away.parts());
            stop = self.nobody(away.path()).err();
        }
        if let Some(why) = stop {
            return Err(self.back(why, away.path(), &moved));
        }
        let (path, root, step) = (self.path, self.root, self.step);
        let went = bytes_in(path).map(|stays| self.bytes.saturating_sub(stays));
        drop((self.locks, self.slot));
        if let Err(why) = away.delete(root, home_dir().as_deref(), step) {
            let rest = bytes_in(away.path());
            return Err(Stays::Partly {
                freed: went.zip(rest).map(|(w, r)| w.saturating_sub(r)),
                left: rest,
                why,
            });
        }
        Ok(Gone {
            freed: went,
            left: bytes_in(path),
        })
    }

    /// A new test leftover for the parts.
    fn place(&self) -> Result<Away, Stays> {
        let no = |at: &Path, e: String| Stays::Kept(format!("there is no place to move it to: {} ({e})", at.display()));
        let away = Away::new(&self.root.join(TEST_TMP_CONTAINER)).map_err(|(at, e)| no(&at, e.to_string()))?;
        record::write(away.path(), &Record::new(Kind::Build, TEST_TMP_OWNER)).map_err(|e| no(away.path(), e.to_string()))?;
        Ok(away)
    }

    fn move_one(&self, part: &Path, away: &Away, moved: &mut Vec<(PathBuf, PathBuf)>) -> Result<(), String> {
        (self.step)(part);
        let mut to = away.parts();
        to.extend(part.strip_prefix(self.path).unwrap_or(part));
        let not = |e: std::io::Error| format!("{} cannot be moved away ({e})", part.display());
        std::fs::create_dir_all(to.parent().unwrap_or(away.path())).map_err(not)?;
        same_time(part, || std::fs::rename(part, &to)).map_err(not)?;
        moved.push((part.to_path_buf(), to));
        Ok(())
    }

    /// The last question.
    fn nobody(&self, away: &Path) -> Result<(), String> {
        if let Some(new) = self.locks.new_in(self.path)? {
            return Err(format!("a build has started in it ({})", new.display()));
        }
        (self.free)(&[self.path, away])
    }

    /// Puts the parts back because of `why`.
    fn back(&self, why: String, away: &Path, moved: &[(PathBuf, PathBuf)]) -> Stays {
        let mut not = Vec::new();
        for (from, to) in moved.iter().rev() {
            // A rename would replace a file that is there.
            let done = match from.symlink_metadata() {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    same_time(from, || std::fs::rename(to, from)).map_err(|e| e.to_string())
                }
                Err(e) => Err(e.to_string()),
                Ok(_) => Err("there is a new one".into()),
            };
            if let Err(e) = done {
                not.push(format!("{} ({e})", from.display()));
            }
        }
        if !not.is_empty() {
            return Stays::Partly {
                freed: Some(0),
                left: bytes_in(away),
                why: format!(
                    "{why}. Not put back: {}. The old ones are in {}; a clean in a week deletes them, or tries to",
                    not.join(", "),
                    away.display()
                ),
            };
        }
        match remove_under(self.root, away, home_dir().as_deref()) {
            Ok(_) => Stays::Kept(why),
            Err(e) => Stays::Kept(format!("{why}. Everything is back; the empty {} stays ({e})", away.display())),
        }
    }
}

/// Runs `change`, which takes `p` out of its folder or puts it there, and gives the folder its time back: a clean is no use of it, or the
/// other outputs of an idle worktree would wait 7 more days.
pub fn same_time<T>(p: &Path, change: impl FnOnce() -> T) -> T {
    let dir = p.parent().unwrap_or(p);
    let time = dir.symlink_metadata().and_then(|m| m.modified());
    let done = change();
    if let Err(e) = time.and_then(|t| paddock_env::file_time::set_modified(dir, t)) {
        crate::disk::say_timed(&format!(
            "::warning::{} counts as used now, and waits 7 more days: its time could not be set back ({e})",
            dir.display()
        ));
    }
    done
}
