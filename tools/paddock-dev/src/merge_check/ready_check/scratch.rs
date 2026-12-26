//! The lanes of `merge ready-check`: a few stable scratch worktrees, kept between branches and between runs, so their build and
//! gen-check folders stay warm (a cold lane built `debrief-app` for 40 minutes; docs/benchmarks.md, "ready-check lanes").
//!
//! - **Owner:** the [`Lane`] value, one per lane index `k < MAX_LANES`; the worktree is `<worktree root>/ready-check-lane-<k>`, made
//!   through the worktree tool ([`crate::worktree::ops::add`]: detached at the base, locked, owner `ready-check:ready-check-lane-<k>`, claimed
//!   by that same name on every run), never by a bare `git worktree` (ER-2, ER-51).
//! - **Lock:** a lane is held under ONE lock for its whole use (make, merge, rows, reset): an exclusive OS lock on
//!   `<git common dir>/paddock/ready-check/lane-<k>.lock` ([`paddock_proc::InstanceLock`]). The kernel drops it when the holder ends, however
//!   it ends, so a dead holder is taken over by the next run and nothing is judged from a pid read earlier (rule 53). A lane that is held
//!   is skipped; with every lane held the run says so and measures nothing.
//! - **Reset:** before each branch, `reset --hard <base>` and a clean of untracked files (not of ignored ones: build folders and
//!   `node_modules` stay), so nothing of the previous branch is in the next one.
//! - **Eviction:** at most [`super::MAX_LANES`] folders, kept on purpose; remove one with `./dev worktree release <path>` and `./dev worktree
//!   drop <path>` when it is not wanted. A run that was killed leaves its lane, which the next run reuses: no new leftover.
//! - **Build folders (user decision 368, docs/kept-folders.toml entry `ready-check-lane-builds`):** the rows build each workspace in
//!   folders of the lane's own, kept between branches and runs so only a lane's first build is cold: its `<workspace>/target`
//!   ([`build_folders`]), and, outside the checkout, its gen-check folder's workspace folders and its `worktree build-dir` folders
//!   ([`kept_builds`], found by their owner records). One folder
//!   per lane and workspace, never one shared by the lanes: cargo judges a path crate fresh by mtimes, and `reset --hard` keeps the mtime of
//!   a file it does not rewrite, so a folder another lane built could pass for this lane's tree (the gen-check defect, train ai). They are
//!   used only under the lane's lock; when the lane is done, still under it, each is cut to [`CAP_BYTES`] ([`Lane::cap_builds`]). A lane's
//!   lock that is held keeps its folders from every clean ([`hold`], taken by `safe_remove::leftover`).

use crate::ci_host::prune;
use crate::git::Git;
pub use crate::kept_folders::lanes::{Hold, build_folders, hold, info_path, kept_builds, lane_index, lane_name, lock_path};
use crate::worktree::git::Repo;
use crate::worktree::pool;
use paddock_ci_config::settings::PADDOCK_PRUNE_UNIT;
use paddock_proc::InstanceLock;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The size limit of one lane's build folder of one workspace: 20 GiB (user decision 368). Measured 2026-12-12 on the four lanes: `crates`
/// 9.3 to 20 GiB, `tools/paddock-dev` 11 to 15 GiB, `apps/dyno` 7.3 GiB (docs/benchmarks.md, "ready-check lane build folders"); the same as
/// the push gates' kept folders (`pre_push::kept::CAP_GB`). The cap removes the incremental caches first, then the folder.
pub const CAP_BYTES: u64 = 20 * (1 << 30);

/// One held lane: the lock and its checkout.
pub struct Lane {
    _lock: InstanceLock,
    path: PathBuf,
    /// What this holder wrote about itself beside the lock (`lane-<k>.info`), removed with the lane if still ours.
    info: PathBuf,
    mine: String,
}

/// The first line of a failure, for one verdict line.
fn first_line(text: &str) -> String {
    text.lines().find(|l| !l.trim().is_empty()).unwrap_or(text).trim().to_string()
}

/// Who holds lane `k` now, in words (`ready-check pid <pid>, <what it checks>`), when its holder wrote it; the caller has just found the
/// lock held, so the file belongs to the holder (a free lane's file is removed with it). The file is [`info_path`]: the holder writes it
/// after the claim (decision 386: a run that waits names the run it waits behind, as `./dev wait` names its lock holder), and only this
/// reader names the holder from it; the lock decides, never the file.
pub fn holder(repo: &Repo, k: usize) -> Option<String> {
    let text = std::fs::read_to_string(info_path(repo, k)).ok()?;
    let mut lines = text.lines();
    let pid = lines.next()?.trim();
    let note = lines.next().unwrap_or("").trim();
    Some(if note.is_empty() {
        format!("ready-check pid {pid}")
    } else {
        format!("ready-check pid {pid} ({note})")
    })
}

impl Lane {
    /// Takes lane `k`: `Ok(None)` when another run holds it. Makes the worktree (detached at `base_sha`) when the lane has none yet;
    /// a lane that exists is used as it is.
    pub fn claim(repo: &Repo, root: &Path, k: usize, base_sha: &str, note: &str) -> Result<Option<Lane>, String> {
        let name = lane_name(k);
        // The one function a pool's lock and make go through (`worktree::pool`, shared with the landing slots).
        let (lock, path) = match pool::take(repo, root, &name, &lock_path(repo, k), "ready-check", base_sha, &mut || Ok(()))? {
            pool::Taken::Held => return Ok(None),
            pool::Taken::Foreign(why) => return Err(format!("the lane {name} cannot be used: {why}")),
            pool::Taken::Ready { lock, path, .. } => (lock, path),
        };
        let info = info_path(repo, k);
        let mine = format!("{}\n{}\n", std::process::id(), note.lines().next().unwrap_or(""));
        // Written whole and renamed in, so a reader sees the old holder's text or this one's, never half of it.
        paddock_env::write_atomic(&info, mine.as_bytes(), false).map_err(|e| format!("{}: {e}", info.display()))?;
        Ok(Some(Lane {
            _lock: lock,
            path,
            info,
            mine,
        }))
    }

    /// The checkout.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Cuts each build folder of the lane ([`build_folders`], and [`kept_builds`] under `dev_targets` when it is known) to `cap` bytes (the incremental caches first, then the folder: `ci_host::prune::cap_folder`,
    /// the push gates' and the CI runners' cap). Run while this value holds the lane, when its rows are done, so no build is in it. The
    /// lines it printed, and a warning per folder it could not cut.
    pub fn cap_builds(&self, cap: u64, dev_targets: Option<&Path>) -> Vec<String> {
        cap_builds_of(&self.path, cap, dev_targets)
    }

    /// Puts the lane at `base_sha` with no file of an earlier branch (two git starts, counted by `git`).
    pub fn reset(&self, git: &Git, base_sha: &str) -> Result<(), String> {
        let lane = self.path.display();
        let fail = |what: &str, e: crate::git::GitError| {
            format!(
                "the lane {lane} could not be reset ({what}: {}). Next step: look at it, then `./dev worktree release {lane}` and `./dev worktree drop {lane}`; the next run makes it again",
                first_line(&e.to_string())
            )
        };
        git.text(&["reset", "--hard", base_sha]).map_err(|e| fail("reset", e))?;
        // conformance: scoped-cleanup — the checkout is this command's own lane worktree (made and held by it under its lock), never a shared one; `-ff` also removes a nested repository a row left
        pool::clean_untracked(&|a| git.text(a).map_err(|e| e.to_string())).map_err(|e| format!("the lane {lane} could not be reset (clean: {e}). Next step: look at it, then `./dev worktree release {lane}` and `./dev worktree drop {lane}`; the next run makes the lane again."))?;
        Ok(())
    }
}

/// [`Lane::cap_builds`] for any held checkout (a landing slot too): cuts each build folder of `path` to `cap` bytes.
pub fn cap_builds_of(path: &Path, cap: u64, dev_targets: Option<&Path>) -> Vec<String> {
    // The cap in KiB (the prune unit setting set to `kb`) and the home folder the removal guard refuses.
    let mut env: HashMap<String, String> = HashMap::from([(PADDOCK_PRUNE_UNIT.name.to_string(), "kb".to_string())]);
    if let Ok(home) = std::env::var("HOME") {
        env.insert("HOME".to_string(), home);
    }
    let mut said = Vec::new();
    let of = |found: crate::kept_folders::Folders, said: &mut Vec<String>| {
        said.extend(found.unread.iter().map(|(p, why)| {
            format!(
                "::warning::merge ready-check: {} is not cut to its cap: {why}. Next step: give this user the right to read it",
                p.display()
            )
        }));
        found.folders
    };
    let mut folders = of(build_folders(path), &mut said);
    folders.extend(of(dev_targets.map(|d| kept_builds(path, d)).unwrap_or_default(), &mut said));
    // per-item: one size walk per build folder of the lane (a handful), no process
    for dir in folders {
        let mut out = Vec::new();
        if let Err(e) = prune::cap_folder(&env, &dir, cap.div_ceil(1024), &mut out) {
            said.push(format!(
                "::warning::merge ready-check: {} could not be cut to its cap: {e}",
                dir.display()
            ));
        }
        said.extend(String::from_utf8_lossy(&out).lines().map(str::to_string));
    }
    said
}

impl Drop for Lane {
    fn drop(&mut self) {
        // Only this holder's own description is removed; the lock file stays (removing it would split the lock in two).
        if std::fs::read_to_string(&self.info).is_ok_and(|t| t == self.mine) {
            let _ = std::fs::remove_file(&self.info);
        }
    }
}
