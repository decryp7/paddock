//! The kept build folders of this machine, the one judgement of whether one is in use, and the one way health removes from them.
//!
//! - **In a CI job** the job's own folder (`$PADDOCK_BUILD_FOLDER`, only when `ci isolation owns <folder> target` says it is a
//!   `target-<name>-<slot>` folder of this job's slot). Another slot's folder belongs to a job that may be running: it is never named
//!   here.
//! - **On a developer machine** the folders with an owner record of kind `build` directly in the dev-targets folder (what
//!   `./dev worktree build-dir` makes); not in CI, where that walk is no business of a job (as `self_clean::skip_reason`).
//!
//! **[`in_use`] is the one judgement** (ER-22), called by every removal here, right before it and while it holds the folder's cargo
//! locks: a held cargo lock (a running build; an unreadable folder in the tree counts as held too), a record used within
//! [`IN_USE_SECS`] (the later of the record's `last_used` and the folder's own time), a worktree the folder serves that
//! `disk::state::inspect` calls live (locked, owned, an integrator's, a process inside), a process inside the folder, and anything that cannot be
//! read (ER-33: unknown is busy). A removal is refused when it says busy. A whole folder goes the way the daily clean's do
//! ([`crate::safe_remove::away`]), the incremental caches through [`crate::safe_remove::remove_under`] (only under the folder's root,
//! never through a link), and `tests/it/safe_remove_lint.rs`
//! bans `remove_under` on a kept build folder from anywhere else.

use super::check::{Failed, Found, Ground, Kept};
use crate::ci_host::prune::incremental_folders;
use crate::disk::record::{self, Kind};
use crate::disk::state::{self, Context, State};
use crate::safe_remove::away::{Going, Gone, beside_locks};
use crate::safe_remove::leftover::{Stays, looked_through};
use crate::safe_remove::remove_under;
use paddock_env::held_lock::{HeldLock, Mode};
use paddock_env::{There, there};
use std::collections::HashMap;
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};

/// A kept folder used within this many seconds may have a build running in it.
pub const IN_USE_SECS: u64 = 2 * 3600;

/// A folder found idle, with its cargo locks held: dropping it lets a build start again.
pub struct Idle {
    locks: CargoLocks,
}

/// The one judgement: `Ok` when `k` is idle (its locks are held until the result is dropped, so no build starts meanwhile), else why it
/// is in use or why that could not be established. It re-reads everything now; a [`Kept`] from an earlier listing is only a hint.
pub fn in_use(k: &Kept, now: u64) -> Result<Idle, String> {
    in_use_with(k, now, &|| crate::worktree::procs::process_folders())
}

/// [`in_use`] with the scan of the folders processes are in given (a test gives its own). It is asked only for a folder that is not the
/// job's own, and an `Err` answer means busy.
pub fn in_use_with(k: &Kept, now: u64, process_folders: &dyn Fn() -> Result<Vec<PathBuf>, String>) -> Result<Idle, String> {
    let locks = hold_locks(&k.path)?;
    judge(k, &[&k.path], now, state::mtime(&k.path), process_folders)?;
    Ok(Idle { locks })
}

/// The questions of [`in_use_with`] beside cargo's locks; `paths`: where the folder's content is; `written`: when the folder was last
/// written to.
pub(super) fn judge(
    k: &Kept,
    paths: &[&Path],
    now: u64,
    written: std::io::Result<u64>,
    process_folders: &dyn Fn() -> Result<Vec<PathBuf>, String>,
) -> Result<(), String> {
    if !k.own {
        let way_out = || format!("; give this user the right to look at it, or delete {} by hand", k.path.display());
        let rec = record::read(&k.path)
            .map_err(|e| format!("its owner record cannot be read ({e}){}", way_out()))?
            .ok_or("it has no owner record now")?;
        if rec.kind != Kind::Build {
            return Err("its owner record is no longer a build folder's".into());
        }
        let written = written.map_err(|e| format!("when it was last written to cannot be read ({e}){}", way_out()))?;
        let last_used = rec.last_used.max(written);
        if now.saturating_sub(last_used) < IN_USE_SECS {
            return Err(format!("it was used {} s ago", now.saturating_sub(last_used)));
        }
        let procs = process_folders().map_err(|e| format!("which processes run where cannot be read ({e})"))?;
        if paths.iter().any(|p| crate::worktree::procs::any_inside(&procs, p)) {
            return Err("a process is inside it".into());
        }
        let ctx = Context {
            now,
            live_secs: IN_USE_SECS,
            process_folders: Ok(procs),
        };
        let seen = state::inspect(&k.path, Some(&rec), &ctx);
        if let Some(why) = seen.unread {
            return Err(format!("{why}; or delete {} by hand", k.path.display()));
        }
        if seen.state == State::Live {
            return Err("the worktree it serves is live (locked, owned, an integrator's, used lately, or a process is inside it)".into());
        }
        // A worktree the record names that is there, but whose git state could not be read, is not known to be idle (ER-33): without this
        // a failing git would classify it as work with nothing to lose.
        if !seen.facts.no_git_work && !seen.facts.git_ok {
            return Err(format!("git could not be read for the worktree it serves ({})", rec.link));
        }
    }
    Ok(())
}

/// The real machine.
pub struct RealGround<'a> {
    /// The process environment.
    pub env: &'a HashMap<String, String>,
    /// The dev-targets folder, or why it is not known; `None` in a CI job.
    pub dev_targets: Result<Option<PathBuf>, String>,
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

    /// The job's own kept folder: only one `ci isolation owns` accepts as this slot's. `None`: there is none, or another's stands there.
    ///
    /// # Errors
    /// Whose it is could not be found out.
    pub fn own(&self) -> Result<Option<Kept>, String> {
        let named = self.env.get(paddock_ci_config::settings::PADDOCK_BUILD_FOLDER.name);
        let Some(dir) = named.filter(|d| !d.is_empty()) else {
            return Ok(None);
        };
        let not = |why: &dyn std::fmt::Display| format!("whether {dir} is this job's own build folder is not known: {why}");
        match crate::ci_host::isolation(self.env, cfg!(windows), &["owns", dir, "target"]) {
            Ok(_) => {}
            // `owns` says no without a word.
            Err(why) if why.is_empty() => return Ok(None),
            Err(why) => return Err(not(&why)),
        }
        let real = match there(paddock_env::winpath::real(Path::new(dir))) {
            There::Yes(real) => real,
            There::No => return Ok(None),
            There::NotKnown(why) => return Err(not(&why)),
        };
        Ok(real.parent().map(Path::to_path_buf).map(|root| Kept {
            root,
            path: real,
            last_used: self.now,
            own: true,
            in_use: false,
        }))
    }

    /// One entry of the dev-targets folder, when it is a build folder with a record.
    fn build_folder(&self, dt: &Path, e: &std::fs::DirEntry) -> Result<Option<Kept>, String> {
        let path = e.path();
        match there(e.file_type()) {
            There::Yes(t) if t.is_dir() => {}
            There::Yes(_) | There::No => return Ok(None),
            There::NotKnown(why) => return Err(format!("{} cannot be looked at ({why})", path.display())),
        }
        let record =
            record::read(&path).map_err(|why| crate::kept_folders::not_known_whose(&path, &why, crate::kept_folders::Next::ByHand))?;
        let Some(r) = record.filter(|r| r.kind == Kind::Build) else {
            return Ok(None);
        };
        // Without the folder's own time the record's puts it in the order; `in_use` then refuses it and says why.
        // conformance: dropped-error — `in_use` reads the time again before anything goes, and says this error there
        let last = state::mtime(&path).map_or(r.last_used, |t| t.max(r.last_used));
        Ok(Some(Kept {
            root: dt.to_path_buf(),
            path,
            last_used: last,
            own: false,
            in_use: self.now.saturating_sub(last) < IN_USE_SECS,
        }))
    }

    /// Removes one incremental cache of `k`; the bytes that went.
    fn remove_cache(k: &Kept, cache: &Path, home: Option<&Path>) -> Result<u64, Failed> {
        // Another volume in it would be emptied, so it is asked for right before.
        let bytes = looked_through(cache)?;
        let Err(e) = remove_under(&k.path, cache, home) else {
            return Ok(bytes);
        };
        // Part of it may be gone: what is left, here or under the name it goes by, is measured, and what went is reported with the error.
        let left = looked_through(cache).and_then(|mut left| {
            for rest in crate::safe_remove::rests(cache) {
                left += looked_through(&rest)?;
            }
            Ok(left)
        });
        Err(match left {
            Ok(left) => Failed {
                freed: bytes.saturating_sub(left),
                why: e.to_string(),
            },
            Err(why) => format!("{e}. How much of it went is not known: {why}").into(),
        })
    }
}

impl Ground for RealGround<'_> {
    fn kept(&mut self) -> Result<Found, String> {
        let mut found = Found::default();
        match self.own() {
            Ok(own) => found.kept.extend(own),
            Err(why) => found.unread.push(why),
        }
        let dt = match &self.dev_targets {
            Ok(Some(dt)) => dt,
            Ok(None) => return Ok(found),
            Err(why) => return Err(why.clone()),
        };
        for e in crate::look::listing(dt).map_err(|e| format!("{} cannot be listed: {e}", dt.display()))? {
            match self.build_folder(dt, &e) {
                Ok(Some(k)) if found.kept.iter().all(|own| own.path != k.path) => found.kept.push(k),
                Ok(_) => {}
                Err(why) => found.unread.push(why),
            }
        }
        Ok(found)
    }

    fn size_of(&mut self, path: &Path) -> Result<u64, String> {
        looked_through(path)
    }

    fn used_percent(&mut self) -> Result<u8, String> {
        super::read::used_percent(&self.disk_path, &self.df)
    }

    fn remove_incremental(&mut self, k: &Kept) -> Result<u64, Failed> {
        let _idle = in_use(k, self.now)?;
        let home = self.home();
        let (mut freed, mut left) = (0, Vec::new());
        let (caches, unread) = incremental_folders(&k.path);
        for cache in caches {
            match Self::remove_cache(k, &cache, home.as_deref()) {
                Ok(bytes) => freed += bytes,
                Err(e) => {
                    freed += e.freed;
                    left.push(e.why);
                }
            }
        }
        left.extend(unread);
        if left.is_empty() {
            Ok(freed)
        } else {
            Err(Failed {
                freed,
                why: left.join("; "),
            })
        }
    }

    fn remove_folder(&mut self, k: &Kept) -> Result<u64, Failed> {
        if k.own {
            return Err("the job's own folder is never removed whole".to_string().into());
        }
        let mut idle = in_use(k, self.now)?;
        idle.locks.make_missing(&k.path)?;
        let parts = beside_locks(&k.path).map_err(|e| format!("it cannot be listed ({e})"))?;
        if parts.is_empty() {
            return Ok(0);
        }
        let bytes = looked_through(&k.path)?;
        let going = Going {
            path: &k.path,
            root: &k.root,
            bytes,
            parts,
            locks: idle.locks,
            slot: None,
            free: &|paths| judge(k, paths, self.now, state::mtime(&k.path), &crate::worktree::procs::process_folders),
            step: &|_| {},
        };
        match going.remove() {
            Ok(Gone { freed: Some(bytes), .. }) => Ok(bytes),
            Ok(Gone { freed: None, .. }) => Err("it went, but how much that was is not known".to_string().into()),
            Err(Stays::Partly {
                freed: Some(freed), why, ..
            }) => Err(Failed { freed, why }),
            Err(Stays::Partly { freed: None, why, .. }) => Err(format!("{why}. How much went is not known").into()),
            Err(Stays::Kept(why) | Stays::NotOurs(why)) => Err(why.into()),
            Err(Stays::Young | Stays::Empty) => Err("it changed while it was looked at".to_string().into()),
        }
    }
}

/// The lock files cargo takes in the folder of a profile, in its order: `check` the first two, `build` all three. `.cargo-lock` alone keeps
/// every cargo out, also one from before the others came.
pub const LOCK_FILES: [&str; 3] = [".cargo-build-lock", ".cargo-lock", ".cargo-artifact-lock"];

/// Cargo's locks in a build folder, held until this is dropped.
#[derive(Default)]
pub struct CargoLocks {
    files: Vec<PathBuf>,
    _held: Vec<HeldLock>,
}

/// Takes every cargo lock in `ws` alone, without waiting. `Err` names the first one that a build holds or that cannot be read or opened:
/// then the folder is not known to be free.
pub fn hold_locks(ws: &Path) -> Result<CargoLocks, String> {
    let mut locks = CargoLocks::default();
    for lock in lock_files(ws).map_err(|p| format!("{} cannot be read, so whether a build runs is not known", p.display()))? {
        locks.take(lock, false)?;
    }
    Ok(locks)
}

impl CargoLocks {
    fn take(&mut self, file: PathBuf, make: bool) -> Result<(), String> {
        let not = |e: std::io::Error| format!("{} cannot be opened ({e}), so whether a build runs is not known", file.display());
        let f = OpenOptions::new().read(true).write(true).create(make).open(&file).map_err(not)?;
        let held = HeldLock::try_lock(f, Mode::Exclusive).map_err(not)?;
        let held = held.ok_or_else(|| format!("{} is held by a build", file.display()))?;
        self._held.push(held);
        self.files.push(file);
        Ok(())
    }

    /// Makes and takes the lock files that a profile folder in `ws` lacks: without them a build could start in it unseen. They and their
    /// folder keep the folder's time.
    pub fn make_missing(&mut self, ws: &Path) -> Result<(), String> {
        let not = |p: &Path, e: &dyn std::fmt::Display| format!("cargo's lock in {} cannot be made ({e})", p.display());
        let mut profiles = Vec::new();
        profile_folders(ws, &mut |dir, _| profiles.push(dir.to_path_buf())).map_err(|p| not(&p, &"it cannot be read"))?;
        let missing: Vec<PathBuf> = (profiles.iter().flat_map(|d| LOCK_FILES.map(|l| d.join(l))))
            .filter(|f| !self.files.contains(f))
            .collect();
        for file in &missing {
            let time = file.parent().unwrap_or(ws).symlink_metadata().and_then(|m| m.modified());
            let time = time.map_err(|e| not(file, &e))?;
            crate::safe_remove::away::same_time(file, || self.take(file.clone(), true))?;
            paddock_env::file_time::set_modified(file, time).map_err(|e| not(file, &e))?;
        }
        Ok(())
    }

    /// A cargo lock file in `ws` that was not there when these were taken: a build has started in a new profile.
    pub fn new_in(&self, ws: &Path) -> Result<Option<PathBuf>, String> {
        // A folder that was moved away whole is not there, unless somebody has made a new one.
        let gone = ws.symlink_metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        if self.files.is_empty() || gone {
            return Ok(None);
        }
        let now = lock_files(ws).map_err(|p| format!("{} cannot be read, so whether a build has started is not known", p.display()))?;
        Ok(now.into_iter().find(|f| !self.files.contains(f)))
    }
}

/// The cargo lock files below `ws`, never through a link. `Err` names a folder (or entry) that could not be read: a lock inside it may
/// exist, so the folder is in use until it can be read.
pub fn lock_files(ws: &Path) -> Result<Vec<PathBuf>, PathBuf> {
    let mut found = Vec::new();
    profile_folders(ws, &mut |dir, names| {
        found.extend(LOCK_FILES.iter().filter(|l| names.contains(&l.to_string())).map(|l| dir.join(l)));
    })?;
    found.sort();
    Ok(found)
}

/// Calls `each` with every profile folder at and below `ws` (at most four levels down: `xwin/<target>/debug`) and the names in it.
fn profile_folders(ws: &Path, each: &mut dyn FnMut(&Path, &[String])) -> Result<(), PathBuf> {
    const OUTPUT: [&str; 4] = [".fingerprint", "build", "deps", "incremental"];
    // `doc` may hold a `build` too, the pages of a crate of that name.
    let named = |d: &Path| d.file_name().is_some_and(|n| n == "debug" || n == "release");
    let mut stack = vec![(ws.to_path_buf(), 0usize)];
    while let Some((d, depth)) = stack.pop() {
        let mut names = Vec::new();
        for e in std::fs::read_dir(&d).map_err(|_| d.clone())? {
            let e = e.map_err(|_| d.clone())?;
            let t = e.file_type().map_err(|_| e.path())?;
            let name = e.file_name().to_string_lossy().into_owned();
            let output = OUTPUT.contains(&name.as_str());
            if t.is_dir() && depth < 4 && !output {
                stack.push((e.path(), depth + 1));
            }
            if (t.is_dir() && output) || (t.is_file() && LOCK_FILES.contains(&name.as_str())) {
                names.push(name);
            }
        }
        if names.iter().any(|n| n == OUTPUT[0] || LOCK_FILES.contains(&n.as_str())) || (named(&d) && !names.is_empty()) {
            each(&d, &names);
        }
    }
    Ok(())
}
