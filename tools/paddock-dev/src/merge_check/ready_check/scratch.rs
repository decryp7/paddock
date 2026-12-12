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
//!   lock that is held keeps its folders from every eviction ([`hold`], read by `worktree::expiry::held_reason`), and an eviction takes a
//!   lane's folders as one unit, under its lock (`kept_folders::gen_check::enforce`).

use crate::ci_host::prune;
use crate::git::Git;
use crate::worktree::git::Repo;
use crate::worktree::ops::{self, Agent, Caller};
use paddock_proc::{Claim, InstanceLock};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The size limit of one lane's build folder of one workspace: 20 GiB (user decision 368). Measured 2026-12-12 on the four lanes: `crates`
/// 9.3 to 20 GiB, `tools/paddock-dev` 11 to 15 GiB, `apps/dyno` 7.3 GiB (docs/benchmarks.md, "ready-check lane build folders"); the same as
/// the push gates' kept folders (`pre_push::kept::CAP_GB`). The cap removes the incremental caches first, then the folder.
pub const CAP_BYTES: u64 = 20 * (1 << 30);

/// The prefix of a lane's folder name.
const LANE_PREFIX: &str = "ready-check-lane-";

/// One held lane: the lock and its checkout.
pub struct Lane {
    _lock: InstanceLock,
    path: PathBuf,
}

/// The first line of a failure, for one verdict line.
fn first_line(text: &str) -> String {
    text.lines().find(|l| !l.trim().is_empty()).unwrap_or(text).trim().to_string()
}

/// The folder name of lane `k`.
pub fn lane_name(k: usize) -> String {
    format!("{LANE_PREFIX}{k}")
}

/// The lane index of a worktree folder named [`lane_name`], else `None` (any other worktree).
pub fn lane_index(dir: &Path) -> Option<usize> {
    dir.file_name()?.to_str()?.strip_prefix(LANE_PREFIX)?.parse().ok()
}

/// The Cargo build folders of the lane at `lane`: `<workspace>/target` for each workspace (`crates`, `tools/<name>`, `apps/<name>` with a
/// `Cargo.toml`) that has one. This is where `check --pre-push` builds on a working tree (`pre_push::gates`, `{ws}/target`). Never through a
/// link.
pub fn build_folders(lane: &Path) -> Vec<PathBuf> {
    let mut workspaces = vec![lane.join("crates")];
    for group in ["tools", "apps"] {
        if let Ok(rd) = std::fs::read_dir(lane.join(group)) {
            workspaces.extend(rd.flatten().map(|e| e.path()));
        }
    }
    let real_dir = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink());
    // per-item: two stats per workspace folder of the lane (a few dozen), no process
    let mut out: Vec<PathBuf> = workspaces
        .into_iter()
        .filter(|w| w.join("Cargo.toml").is_file())
        .map(|w| w.join("target"))
        .filter(|t| real_dir(t))
        .collect();
    out.sort();
    out
}

/// The lane's kept build folders outside its checkout, one per workspace: each workspace folder of its gen-check folder
/// (`<dev-targets>/gen-check/<lane key>/<workspace>`) and each of its `worktree build-dir` folders (`<dev-targets>/<lane key>-<workspace>`),
/// found by their owner records ([`crate::kept_folders::folders_of`], the reader `worktree drop` uses). Its test-tmp folder is not a build.
pub fn kept_builds(lane: &Path, dev_targets: &Path) -> Vec<PathBuf> {
    let gen_check = dev_targets.join(crate::kept_folders::gen_check::CONTAINER);
    let real_dir = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink());
    let mut out = Vec::new();
    // per-item: one folder read per recorded folder of the lane (a handful), no process
    for f in crate::kept_folders::folders_of(dev_targets, lane) {
        if f.parent() == Some(gen_check.as_path()) {
            if let Ok(rd) = std::fs::read_dir(&f) {
                out.extend(rd.flatten().map(|e| e.path()).filter(|p| real_dir(p)));
            }
        } else if f.parent() == Some(dev_targets) && real_dir(&f) {
            out.push(f);
        }
    }
    out.sort();
    out
}

/// Whether a `merge ready-check` run holds a worktree's lane.
pub enum Hold {
    /// The worktree is not a lane (or is gone).
    NotALane,
    /// A run holds the lane: nothing of it may go.
    Held,
    /// Nobody held it; the caller holds it now, until the value is dropped.
    Taken(InstanceLock),
}

/// Takes the lane lock of the worktree at `dir` when it is a lane, without waiting. An error says why it could not be told (a caller
/// counts that as held, ER-33).
pub fn hold(dir: &Path) -> Result<Hold, String> {
    let Some(k) = lane_index(dir).filter(|_| dir.exists()) else {
        return Ok(Hold::NotALane);
    };
    let repo = Repo::discover(dir).map_err(|e| e.to_string())?;
    match InstanceLock::claim(&lock_path(&repo, k)) {
        Ok(Claim::Acquired(l)) => Ok(Hold::Taken(l)),
        Ok(Claim::Held) => Ok(Hold::Held),
        Ok(Claim::Unsupported) => Err("the lane's lock cannot be taken on this file system".into()),
        Err(e) => Err(e.to_string()),
    }
}

/// The lock file of lane `k`: under the repository's git folder, which every worktree shares.
pub fn lock_path(repo: &Repo, k: usize) -> PathBuf {
    repo.common_dir.join("paddock").join("ready-check").join(format!("lane-{k}.lock"))
}

impl Lane {
    /// Takes lane `k`: `Ok(None)` when another run holds it. Makes the worktree (detached at `base_sha`) when the lane has none yet;
    /// a lane that exists is used as it is.
    pub fn claim(repo: &Repo, root: &Path, k: usize, base_sha: &str) -> Result<Option<Lane>, String> {
        let name = lane_name(k);
        let lock = match InstanceLock::claim(&lock_path(repo, k)) {
            Ok(Claim::Acquired(l)) => l,
            Ok(Claim::Held) => return Ok(None),
            Ok(Claim::Unsupported) => {
                return Err(format!(
                    "the lock of {name} cannot be taken on this file system, so a lane cannot be held"
                ));
            }
            Err(e) => return Err(e.to_string()),
        };
        let wanted = root.join(&name);
        if wanted.join(".git").exists() {
            return Ok(Some(Lane { _lock: lock, path: wanted }));
        }
        let owner = format!("ready-check:{name}");
        let caller = Caller {
            agent: Some(Agent {
                id: name.clone(),
                kind: "ready-check".to_string(),
            }),
        };
        let made = ops::add(
            repo,
            &caller,
            &ops::AddRequest {
                name: &name,
                root,
                branch: None,
                base: base_sha,
                owner: &owner,
                sparse: &[],
                // A lane belongs to the tool, not to an agent's session: no session is named (released after 7 days idle, decision 380).
                session: None,
            },
        )
        .map_err(|e| format!("the lane {name} could not be made: {}", first_line(&e.message)))?;
        let path = made.data["path"]
            .as_str()
            .map(PathBuf::from)
            .ok_or_else(|| format!("the lane {name} was made but its path is unknown"))?;
        Ok(Some(Lane { _lock: lock, path }))
    }

    /// The checkout.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Cuts each build folder of the lane ([`build_folders`], and [`kept_builds`] under `dev_targets` when it is known) to `cap` bytes (the incremental caches first, then the folder: `ci_host::prune::cap_folder`,
    /// the push gates' and the CI runners' cap). Run while this value holds the lane, when its rows are done, so no build is in it. The
    /// lines it printed, and a warning per folder it could not cut.
    pub fn cap_builds(&self, cap: u64, dev_targets: Option<&Path>) -> Vec<String> {
        // The cap in KiB (`PADDOCK_PRUNE_UNIT=kb`) and the home folder the removal guard refuses.
        let mut env: HashMap<String, String> = HashMap::from([("PADDOCK_PRUNE_UNIT".to_string(), "kb".to_string())]);
        if let Ok(home) = std::env::var("HOME") {
            env.insert("HOME".to_string(), home);
        }
        let mut said = Vec::new();
        // per-item: one size walk per build folder of the lane (a handful), no process
        let mut folders = build_folders(&self.path);
        folders.extend(dev_targets.map(|d| kept_builds(&self.path, d)).unwrap_or_default());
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
        git.text(&["clean", "-ffd"]).map_err(|e| fail("clean", e))?;
        Ok(())
    }
}
