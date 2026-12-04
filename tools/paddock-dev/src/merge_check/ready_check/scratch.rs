//! The scratch worktree of one branch of `merge ready-check`: made, owned and removed through the project's worktree tool
//! ([`crate::worktree::ops`], ER-2, ER-51), never by a bare `git worktree`.
//!
//! - **Owner:** the [`Scratch`] value, one per branch; it is claimed by a caller id of its own (`ready-check-<pid>-<n>`), so
//!   `ops::drop_own` removes it and no other agent can.
//! - **Where:** `<worktree root>/ready-check-<pid>-<n>`, a detached checkout of the base; the merge commit the rows need is made in it
//!   and is never on any ref (the objects are the repository's, unreachable once the worktree is gone).
//! - **Removal:** [`Scratch::finish`] on the normal path, and the `Drop` of the value on every other (an error, a panic, a cancel
//!   that unwinds): both put the checkout back at the base (`reset --hard`, `clean -fd`, so the tool's "no unpushed commit, no
//!   uncommitted file" check passes), then drop it. A removal that fails is returned or printed with the folder and the next step, never
//!   silent. A process killed outright leaves its folder; it is locked and named `ready-check-*`, so `./dev worktree list` shows it.

use crate::git::Git;
use crate::worktree::git::Repo;
use crate::worktree::ops::{self, Agent, Caller};
use std::path::{Path, PathBuf};

/// One scratch checkout of the base.
pub struct Scratch<'a> {
    repo: &'a Repo,
    caller: Caller,
    path: PathBuf,
    base: String,
    removed: bool,
    /// The git processes the removal started (the budget test counts them).
    starts: usize,
}

/// The first line of a failure, for one verdict line.
fn first_line(text: &str) -> String {
    text.lines().find(|l| !l.trim().is_empty()).unwrap_or(text).trim().to_string()
}

impl<'a> Scratch<'a> {
    /// Makes `<root>/<name>` as a detached copy of `base_sha`, locked with the owner note `ready-check:<name>` and claimed by `name`.
    pub fn make(repo: &'a Repo, root: &Path, name: &str, base_sha: &str) -> Result<Scratch<'a>, String> {
        let caller = Caller {
            agent: Some(Agent {
                id: name.to_string(),
                kind: "ready-check".to_string(),
            }),
        };
        let owner = format!("ready-check:{name}");
        let made = ops::add(
            repo,
            &caller,
            &ops::AddRequest {
                name,
                root,
                branch: None,
                base: base_sha,
                owner: &owner,
                sparse: &[],
            },
        )
        .map_err(|e| format!("the scratch worktree {name} could not be made: {}", first_line(&e.message)))?;
        let path = made.data["path"]
            .as_str()
            .map(PathBuf::from)
            .ok_or_else(|| format!("the scratch worktree {name} was made but its path is unknown"))?;
        Ok(Scratch {
            repo,
            caller,
            path,
            base: base_sha.to_string(),
            removed: false,
            starts: 0,
        })
    }

    /// The checkout.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Removes the scratch worktree; an error names the folder and the next step.
    pub fn finish(mut self) -> (Result<(), String>, usize) {
        let done = self.remove();
        // The caller has the failure: the `Drop` must not try again and print it a second time.
        self.removed = true;
        (done, self.starts)
    }

    fn remove(&mut self) -> Result<(), String> {
        if self.removed {
            return Ok(());
        }
        let folder = self.path.display().to_string();
        let left = |why: String| {
            format!(
                "the scratch worktree {folder} was not removed ({why}). Next step: check it holds nothing you need, then `./dev worktree release {folder}` and `./dev worktree drop {folder}`"
            )
        };
        // Undo the merge and the rows' files: the worktree tool refuses a checkout with an unpushed commit or an uncommitted file.
        let git = Git::new(&self.path);
        // conformance: scoped-cleanup — the checkout is this command's own scratch worktree (made and owned by it), never a shared one
        let undone = git.text(&["reset", "--hard", &self.base]).and_then(|_| git.text(&["clean", "-fd"]));
        self.starts += git.starts();
        undone.map_err(|e| left(first_line(&e.to_string())))?;
        ops::drop_own(self.repo, &self.caller, &self.path).map_err(|e| left(first_line(&e.message)))?;
        self.removed = true;
        Ok(())
    }
}

impl Drop for Scratch<'_> {
    fn drop(&mut self) {
        if let Err(why) = self.remove() {
            eprintln!("::warning::merge ready-check: {why}");
        }
    }
}
