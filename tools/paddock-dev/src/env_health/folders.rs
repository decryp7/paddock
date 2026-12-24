//! The kept build folders of this machine, and the one way health removes from them.
//!
//! - **In a CI job** the job's own folder (`$PADDOCK_BUILD_FOLDER`, only when `ci isolation owns <folder> target` says it is a
//!   `target-<name>-<slot>` folder of this job's slot). Another slot's folder belongs to a job that may be running: it is never named
//!   here.
//! - **On a developer machine** the folders with an owner record of kind `build` directly in the dev-targets folder (what
//!   `./dev worktree build-dir` makes) or in its `gen-check`; not in CI, where that walk is no business of a job (as `self_clean::skip_reason`).
//!
//! Whether one is in use is the one removal's to say ([`crate::safe_remove::remove_kind`], the kept build row of
//! [`crate::safe_remove::rules`]): cargo's locks, two hours without a write at any depth, no process or open file in it, nobody holds the
//! worktree it serves, no repository in what goes; not known is in use (ER-33).

use super::check::{Failed, Ground, Kept};
use crate::ci_host::prune::{incremental_folders, sizes};
use crate::disk::record::{self, Kind};
use crate::disk::{state, tally};
use crate::safe_remove;
use crate::worktree::procs;
use paddock_env::held_lock::{HeldLock, Mode};
use std::cell::OnceCell;
use std::collections::HashMap;
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};

/// A kept folder used within this many seconds may have a build running in it.
pub const IN_USE_SECS: u64 = 2 * 3600;

/// The real machine.
pub struct RealGround<'a> {
    /// The process environment.
    pub env: &'a HashMap<String, String>,
    /// The dev-targets folder, when it can be derived (and this is not a CI job).
    pub dev_targets: Option<PathBuf>,
    /// The folder the command stands in: its repository may have worktrees set aside elsewhere.
    pub started_in: Option<PathBuf>,
    /// Now, seconds since the epoch.
    pub now: u64,
    /// The folder whose disk is judged, for the re-read.
    pub disk_path: PathBuf,
    /// The `df` program.
    pub df: String,
}

impl RealGround<'_> {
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
        let kind = if k.own {
            safe_remove::Kind::OwnCache { build: &k.path }
        } else {
            safe_remove::Kind::KeptBuild { build: &k.path }
        };
        let open = OnceCell::new();
        let open = || open.get_or_init(procs::open_paths).clone();
        let seen = safe_remove::Seen {
            open: &open,
            ..safe_remove::Seen::with(procs::process_folders())
        };
        let mut freed = 0;
        for f in incremental_folders(&k.path) {
            freed += remove(&kind, &f, k, &seen).map_err(|why| Failed { freed, why })?;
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
        let kind = safe_remove::Kind::KeptBuild { build: &k.path };
        Ok(remove(&kind, &k.path, k, &safe_remove::Seen::with(procs::process_folders()))?)
    }

    fn waiting(&mut self) -> Option<String> {
        let get = |k: &str| self.env.get(k).cloned();
        crate::disk::aside::waiting(&crate::disk::aside::homes_near(
            self.dev_targets.as_deref()?,
            self.started_in.as_deref(),
            &get,
        ))
    }
}

/// Removes `path`, which is `k`'s folder or a cache in it, through the one removal; the bytes freed, which only a folder that is all gone
/// did.
fn remove(kind: &safe_remove::Kind<'_>, path: &Path, k: &Kept, seen: &safe_remove::Seen<'_>) -> Result<u64, String> {
    let (a, b) = sizes(path);
    match safe_remove::remove_kind(kind, path, std::slice::from_ref(&k.root), seen)?.did {
        safe_remove::Did::Deleted => Ok(a.max(b)),
        did => Err(format!("it is {}{}", tally::word(&did), tally::after(&did))),
    }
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
