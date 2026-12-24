//! The kept build folders of this machine, the one judgement of whether one is in use, and the one way health removes from them.
//!
//! - **In a CI job** the job's own folder (`$PADDOCK_BUILD_FOLDER`, only when `ci isolation owns <folder> target` says it is a
//!   `target-<name>-<slot>` folder of this job's slot). Another slot's folder belongs to a job that may be running: it is never named
//!   here.
//! - **On a developer machine** the folders with an owner record of kind `build` directly in the dev-targets folder (what
//!   `./dev worktree build-dir` makes) or in its `gen-check`; not in CI, where that walk is no business of a job (as `self_clean::skip_reason`).
//!
//! **[`in_use`] is the one judgement** (ER-22), called by every removal here, right before it and while it holds the folder's cargo
//! locks: a held `.cargo-build-lock` or `.cargo-lock` (a running build; an unreadable folder in the tree counts as held too), a record used within
//! [`IN_USE_SECS`] (the later of the record's `last_used` and the folder's own time), a worktree the folder serves that
//! `disk::state::inspect` calls live (locked, owned, a train, a process inside), a process inside the folder, and anything that cannot be
//! read (ER-33: unknown is busy). A removal is refused when it says busy. Every delete goes through
//! [`crate::safe_remove::remove_under`] (only under the folder's root, never through a link), and `tests/it/safe_remove_lint.rs`
//! bans `remove_under` on a kept build folder from anywhere else.

use super::check::{Failed, Ground, Kept};
use crate::ci_host::prune::{incremental_folders, sizes};
use crate::disk::record::{self, Kind};
use crate::disk::state::{self, Context, State};
use crate::safe_remove::remove_under;
use paddock_env::held_lock::{HeldLock, Mode};
use std::collections::HashMap;
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};

/// A kept folder used within this many seconds may have a build running in it.
pub const IN_USE_SECS: u64 = 2 * 3600;

/// A folder found idle, with its cargo locks held: dropping it lets a build start again.
pub struct Idle {
    _locks: Vec<HeldLock>,
}

/// The one judgement: `Ok` when `k` is idle (its locks are held until the result is dropped, so no build starts meanwhile), else why it
/// is in use or why that could not be established. It re-reads everything now; a [`Kept`] from an earlier listing is only a hint.
pub fn in_use(k: &Kept, now: u64) -> Result<Idle, String> {
    in_use_with(k, now, &|| crate::worktree::procs::process_folders())
}

/// [`in_use`] with the scan of the folders processes are in given (a test gives its own). It is asked only for a folder that is not the
/// job's own, and an `Err` answer means busy.
pub fn in_use_with(k: &Kept, now: u64, process_folders: &dyn Fn() -> Result<Vec<PathBuf>, String>) -> Result<Idle, String> {
    let locks = hold_locks(&k.path).map_err(|lock| format!("{} is held by a build", lock.display()))?;
    if !k.own {
        let rec = record::read(&k.path)
            .map_err(|e| format!("its owner record cannot be read ({e})"))?
            .ok_or("it has no owner record now")?;
        if rec.kind != Kind::Build {
            return Err("its owner record is no longer a build folder's".into());
        }
        let last_used = rec.last_used.max(state::mtime(&k.path));
        if now.saturating_sub(last_used) < IN_USE_SECS {
            return Err(format!("it was used {} s ago", now.saturating_sub(last_used)));
        }
        let procs = process_folders().map_err(|e| format!("which processes run where cannot be read ({e})"))?;
        if crate::worktree::procs::any_inside(&procs, &k.path) {
            return Err("a process is inside it".into());
        }
        let ctx = Context {
            now,
            live_secs: IN_USE_SECS,
            process_folders: Some(procs),
        };
        let seen = state::inspect(&k.path, Some(&rec), &ctx);
        if seen.state == State::Live {
            return Err("the worktree it serves is live (locked, owned, a train, used lately, or a process is inside it)".into());
        }
        // A worktree the record names that is there, but whose git state could not be read, is not known to be idle (ER-33): without this
        // a failing git would classify it as work with nothing to lose.
        if !rec.link.is_empty() && !crate::worktree::expiry::is_gone(Path::new(&rec.link)) && !seen.facts.git_ok {
            return Err(format!("git could not be read for the worktree it serves ({})", rec.link));
        }
    }
    Ok(Idle { _locks: locks })
}

/// The real machine.
pub struct RealGround<'a> {
    /// The process environment.
    pub env: &'a HashMap<String, String>,
    /// The dev-targets folder, when it can be derived (and this is not a CI job).
    pub dev_targets: Option<PathBuf>,
    /// Now, seconds since the epoch.
    pub now: u64,
    /// The folder whose disk is judged, for the re-read.
    pub disk_path: PathBuf,
    /// The `df` program.
    pub df: String,
}

impl RealGround<'_> {
    fn home(&self) -> Option<PathBuf> {
        self.env
            .get("HOME")
            .or_else(|| self.env.get("USERPROFILE"))
            .filter(|h| !h.is_empty())
            .map(PathBuf::from)
    }

    /// The job's own kept folder: only one `ci isolation owns` accepts as this slot's.
    pub fn own(&self) -> Option<Kept> {
        let dir = self
            .env
            .get(paddock_ci_config::settings::PADDOCK_BUILD_FOLDER.name)
            .filter(|d| !d.is_empty())?;
        crate::ci_host::isolation(self.env, cfg!(windows), &["owns", dir, "target"]).ok()?;
        let real = paddock_env::winpath::real(Path::new(dir)).ok()?;
        Some(Kept {
            root: real.parent()?.to_path_buf(),
            path: real,
            last_used: self.now,
            own: true,
            in_use: false,
        })
    }
}

impl Ground for RealGround<'_> {
    fn kept(&mut self) -> Result<Vec<Kept>, String> {
        let mut v: Vec<Kept> = self.own().into_iter().collect();
        let Some(dt) = &self.dev_targets else { return Ok(v) };
        let list = |dir: &Path| {
            std::fs::read_dir(dir)
                .and_then(Iterator::collect::<std::io::Result<Vec<_>>>)
                .map_err(|e| (e.kind(), format!("{} cannot be listed: {e}", dir.display())))
        };
        let mut entries = list(dt).map_err(|(_, why)| why)?;
        // A machine without a `./dev gen check` has no container.
        match list(&dt.join(crate::disk::config::GEN_CHECK)) {
            Ok(keyed) => entries.extend(keyed),
            Err((std::io::ErrorKind::NotFound, _)) => {}
            Err((_, why)) => return Err(why),
        }
        for e in entries {
            let path = e.path();
            if !e.file_type().is_ok_and(|t| t.is_dir()) || v.iter().any(|k| k.path == path) {
                continue;
            }
            if let Ok(Some(r)) = record::read(&path)
                && r.kind == Kind::Build
            {
                let last = r.last_used.max(state::mtime(&path));
                v.push(Kept {
                    root: dt.clone(),
                    path,
                    last_used: last,
                    own: false,
                    in_use: self.now.saturating_sub(last) < IN_USE_SECS,
                });
            }
        }
        Ok(v)
    }

    fn size_of(&mut self, path: &Path) -> u64 {
        let (allocated, apparent) = sizes(path);
        allocated.max(apparent)
    }

    fn used_percent(&mut self) -> Result<u8, String> {
        super::read::used_percent(&self.disk_path, &self.df)
    }

    fn remove_incremental(&mut self, k: &Kept) -> Result<u64, Failed> {
        let _idle = in_use(k, self.now)?;
        let home = self.home();
        let mut freed = 0;
        for f in incremental_folders(&k.path) {
            let (a, b) = sizes(&f);
            if let Err(e) = remove_under(&k.path, &f, home.as_deref()) {
                // Part of it may be gone: what is left is measured, and what went is reported with the error.
                let (a2, b2) = sizes(&f);
                return Err(Failed {
                    freed: freed + (a.max(b)).saturating_sub(a2.max(b2)),
                    why: e.to_string(),
                });
            }
            freed += a.max(b);
        }
        Ok(freed)
    }

    fn remove_folder(&mut self, k: &Kept) -> Result<u64, Failed> {
        if k.own {
            return Err("the job's own folder is never removed whole".to_string().into());
        }
        if cfg!(windows) {
            return Err(
                "a folder is not removed whole on Windows: its open cargo lock files cannot be deleted"
                    .to_string()
                    .into(),
            );
        }
        let _idle = in_use(k, self.now)?;
        let (a, b) = sizes(&k.path);
        let before = a.max(b);
        // Renamed aside under its root while the locks are held, then deleted: a build that starts the moment the locks go finds no
        // folder, not half of one. The owner record goes with it, and a leftover after an error is still a folder with its record in the
        // dev-targets folder, which `./dev disk clean` finds and cleans.
        let aside = aside_path(&k.path);
        std::fs::rename(&k.path, &aside).map_err(|e| format!("it could not be set aside ({e}); nothing was removed"))?;
        // Everything but the owner record first, the record last: a delete that is killed or fails leaves a folder `disk clean` still
        // recognises as a build folder (its record), never a record-less orphan.
        let home = self.home();
        let result = (|| -> Result<(), String> {
            let mut children: Vec<PathBuf> = std::fs::read_dir(&aside)
                .map_err(|e| e.to_string())?
                .map(|e| e.map(|e| e.path()).map_err(|e| e.to_string()))
                .collect::<Result<_, _>>()?;
            children.sort();
            let rec_path = record::path_of(&aside);
            for c in children.iter().filter(|c| **c != rec_path) {
                remove_under(&aside, c, home.as_deref()).map_err(|e| e.to_string())?;
            }
            remove_under(&k.root, &aside, home.as_deref())
                .map(|_| ())
                .map_err(|e| e.to_string())
        })();
        match result {
            Ok(()) => Ok(before),
            Err(e) => {
                let (a2, b2) = sizes(&aside);
                Err(Failed {
                    freed: before.saturating_sub(a2.max(b2)),
                    why: format!(
                        "it was set aside as {} and is left there for `./dev disk clean`: {e}",
                        aside.display()
                    ),
                })
            }
        }
    }
}

/// Where a folder is set aside while it is deleted: a sibling under the same root (one file system, so the rename is atomic), named
/// after the folder and this process.
pub fn aside_path(dir: &Path) -> PathBuf {
    let name = dir.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    dir.with_file_name(format!("{name}.removing-{}", std::process::id()))
}

/// The cargo lock files cargo takes in a build folder.
pub const LOCK_FILES: [&str; 2] = [".cargo-build-lock", ".cargo-lock"];

/// Takes every cargo lock in `ws` exclusively, without waiting; the first one another process holds is the error, and so is a folder
/// that cannot be read (what is in it cannot be proved free).
pub fn hold_locks(ws: &Path) -> Result<Vec<HeldLock>, PathBuf> {
    let mut held = Vec::new();
    for lock in lock_files(ws)? {
        let Ok(f) = OpenOptions::new().read(true).write(true).open(&lock) else {
            // It went away (another prune) or cannot be opened: then it cannot be proved free.
            return Err(lock);
        };
        match HeldLock::try_lock(f, Mode::Exclusive) {
            Ok(Some(h)) => held.push(h),
            Ok(None) | Err(_) => return Err(lock),
        }
    }
    Ok(held)
}

/// The cargo lock files below `ws` (a profile folder is at most four levels down: `xwin/<target>/debug`), never through a link. `Err`
/// names a folder (or entry) that could not be read: a lock inside it may exist, so the folder is in use until it can be read.
pub fn lock_files(ws: &Path) -> Result<Vec<PathBuf>, PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![(ws.to_path_buf(), 0usize)];
    while let Some((d, depth)) = stack.pop() {
        let entries = std::fs::read_dir(&d).map_err(|_| d.clone())?;
        for e in entries {
            let e = e.map_err(|_| d.clone())?;
            let t = e.file_type().map_err(|_| e.path())?;
            let name = e.file_name();
            if t.is_file() && LOCK_FILES.iter().any(|l| name == *l) {
                found.push(e.path());
            } else if t.is_dir() && depth < 4 && name != "incremental" && name != "build" && name != "deps" {
                stack.push((e.path(), depth + 1));
            }
        }
    }
    found.sort();
    Ok(found)
}
