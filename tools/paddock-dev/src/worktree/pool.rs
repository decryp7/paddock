//! What a pool of fixed worktrees shares (`merge ready-check` lanes, `land` slots; ER-22): take one under its lock, make it when it is not
//! there, and clean the untracked files of an earlier user. The lock is an exclusive OS lock ([`paddock_proc::InstanceLock`]): the kernel
//! drops it when the holder ends, however it ends, so nothing is judged from a pid read earlier (rule 53).

use super::git::Repo;
use super::ops::{self, Agent, Caller};
use crate::git::Git;
use paddock_proc::{Claim, InstanceLock};
use std::path::{Path, PathBuf};

/// What taking a pool worktree came to.
pub enum Taken {
    /// Another holder has the lock.
    Held,
    /// The folder of that name is there and is no worktree: not ours to touch, the reason says what it is.
    Foreign(String),
    /// The lock is held; `made` says the worktree was made by this call (detached at the base).
    Ready {
        /// The held lock, until dropped.
        lock: InstanceLock,
        /// The worktree.
        path: PathBuf,
        /// It was made now.
        made: bool,
    },
}

/// Takes worktree `name` under `root`: the lock first (`Held` when another holder has it), then the folder: a folder that is no worktree is
/// `Foreign`; a missing one is made through the worktree tool (detached at `base`, locked, owner `<kind>:<name>`, no session) after
/// `before_make` ran, so a record can be written before anything is made; an existing worktree is returned as it is.
pub fn take(
    repo: &Repo,
    root: &Path,
    name: &str,
    lock_file: &Path,
    kind: &str,
    base: &str,
    before_make: &mut dyn FnMut() -> Result<(), String>,
) -> Result<Taken, String> {
    let lock = match InstanceLock::claim(lock_file) {
        Ok(Claim::Acquired(l)) => l,
        Ok(Claim::Held) => return Ok(Taken::Held),
        Ok(Claim::Unsupported) => {
            return Err(format!(
                "the lock of {name} cannot be taken on this file system, so it cannot be held"
            ));
        }
        Err(e) => return Err(e.to_string()),
    };
    let wanted = root.join(name);
    if wanted.join(".git").exists() {
        return Ok(Taken::Ready {
            lock,
            path: wanted,
            made: false,
        });
    }
    if std::fs::symlink_metadata(&wanted).is_ok() {
        return Ok(Taken::Foreign(format!("{} exists and is no worktree", wanted.display())));
    }
    before_make()?;
    let owner = format!("{kind}:{name}");
    let caller = Caller {
        agent: Some(Agent {
            id: name.to_string(),
            kind: kind.to_string(),
        }),
    };
    let req = ops::AddRequest {
        name,
        root,
        branch: None,
        base,
        owner: &owner,
        sparse: &[],
        // A pool worktree belongs to the tool, not to an agent's session (released after 7 days idle, decision 380, unless it is a slot).
        session: None,
    };
    let made =
        ops::add(repo, &caller, &req).map_err(|e| format!("{name} could not be made: {}", e.message.lines().next().unwrap_or("")))?;
    let path = made.data["path"]
        .as_str()
        .map(PathBuf::from)
        .ok_or_else(|| format!("{name} was made but its path is unknown"))?;
    Ok(Taken::Ready { lock, path, made: true })
}

/// Removes the untracked files that are not ignored, nested repositories included (`-ffd`: two starts of the same flag remove a folder with
/// its own `.git`); ignored files stay. One start. The caller owns the checkout and holds its lock.
pub fn clean_untracked(git: &Git) -> Result<(), String> {
    // conformance: scoped-cleanup — only a checkout a pool user holds under its lock and has judged its own (lane reset, land slot switch).
    git.text(&["clean", "-ffdq"]).map(|_| ()).map_err(|e| format!("git clean: {e}"))
}
