//! The kept build folders of this machine, and the one way health removes from them.
//!
//! - **In a CI job** the job's own folder (`$PADDOCK_BUILD_FOLDER`, only when `ci isolation owns <folder> target` says it is a
//!   `target-<name>-<slot>` folder of this job's slot). Another slot's folder belongs to a job that may be running: it is never named
//!   here.
//! - **On a developer machine** the folders with an owner record of kind `build` directly in the dev-targets folder (what
//!   `./dev worktree build-dir` makes). One whose record was used in the last [`IN_USE_SECS`] seconds, or with a process inside, is
//!   in use and is not pruned.
//!
//! Every delete goes through [`crate::safe_remove::remove_under`] (only under the folder's root, never through a link).

use super::check::{Ground, Kept};
use crate::ci_host::prune::{incremental_folders, sizes};
use crate::disk::record::{self, Kind};
use crate::safe_remove::remove_under;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// A kept folder used within this many seconds may have a build running in it.
pub const IN_USE_SECS: u64 = 2 * 3600;

/// The real machine.
pub struct RealGround<'a> {
    /// The process environment.
    pub env: &'a HashMap<String, String>,
    /// The dev-targets folder, when it can be derived.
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

    fn own(&self) -> Option<Kept> {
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
            in_use: true,
        })
    }

    fn refuse_if_busy(&self, k: &Kept) -> Result<(), String> {
        if k.in_use && !k.own {
            return Err("a build may be running in it".into());
        }
        // A scan of other processes' folders is where one can be told; where the platform has none, the time of last use decides.
        if !k.own
            && let Ok(folders) = crate::worktree::procs::process_folders()
            && folders.iter().any(|f| f.starts_with(&k.path))
        {
            return Err("a process is inside it".into());
        }
        Ok(())
    }
}

impl Ground for RealGround<'_> {
    fn kept(&mut self) -> Vec<Kept> {
        let mut v: Vec<Kept> = self.own().into_iter().collect();
        let Some(dt) = &self.dev_targets else { return v };
        let Ok(entries) = std::fs::read_dir(dt) else { return v };
        for e in entries.flatten() {
            let path = e.path();
            if !e.file_type().is_ok_and(|t| t.is_dir()) || v.iter().any(|k| k.path == path) {
                continue;
            }
            if let Ok(Some(r)) = record::read(&path)
                && r.kind == Kind::Build
            {
                v.push(Kept {
                    root: dt.clone(),
                    path,
                    last_used: r.last_used,
                    own: false,
                    in_use: self.now.saturating_sub(r.last_used) < IN_USE_SECS,
                });
            }
        }
        v
    }

    fn size_of(&mut self, path: &Path) -> u64 {
        let (allocated, apparent) = sizes(path);
        allocated.max(apparent)
    }

    fn used_percent(&mut self) -> Result<u8, String> {
        super::read::used_percent(&self.disk_path, &self.df)
    }

    fn remove_incremental(&mut self, k: &Kept) -> Result<u64, String> {
        self.refuse_if_busy(k)?;
        let home = self.home();
        let mut freed = 0;
        for f in incremental_folders(&k.path) {
            let (a, b) = sizes(&f);
            remove_under(&k.path, &f, home.as_deref()).map_err(|e| e.to_string())?;
            freed += a.max(b);
        }
        Ok(freed)
    }

    fn remove_folder(&mut self, k: &Kept) -> Result<u64, String> {
        if k.own {
            return Err("the job's own folder is never removed whole".into());
        }
        self.refuse_if_busy(k)?;
        let (a, b) = sizes(&k.path);
        remove_under(&k.root, &k.path, self.home().as_deref()).map_err(|e| e.to_string())?;
        Ok(a.max(b))
    }
}
