//! The local hold of a landing: `./dev land` takes a kernel lock in the repository's state folder from its first second to its end, and
//! a dispatch that yields to landings ([`crate::ci_runs::dispatch`]) probes it without blocking. A landing's own CI run exists only
//! after its local checks and its push (22:52 against 22:53 on 2026-12-22: a stress run was dispatched during the landing's local
//! check and took the single Windows runner before the landing's run was even sent), and the run list cannot show what has not been
//! sent; this lock covers that gap, for every landing on this machine.
//!
//! The lock is [`paddock_proc::InstanceLock`] on `<state>/land.lock` (the kind `dev wait` holds for a wait, rule 105 (2)): held by the open
//! file for the whole landing and freed by the kernel on any exit, a crash or a signal included, so there is no stale lock to judge. Who
//! holds it is written beside it (`land.lock.info`) and is only read to name the landing in a log line. A probe that cannot tell (the file
//! system cannot lock, the folder cannot be written) is "unreadable", and a dispatch treats that as a landing (ER-33: fail closed).
//!
//! It does not stop a run that is already on the runner: a dispatch that was sent before the landing started keeps its place.

use paddock_proc::{Claim, InstanceLock};
use std::path::{Path, PathBuf};

/// The lock file of the repository at `root`.
pub fn lock_path(root: &Path) -> PathBuf {
    crate::git::state_dir(root).join("land.lock")
}

/// The landing that holds the lock: dropping it (or the process ending) frees it.
#[derive(Debug)]
pub struct Hold {
    _lock: InstanceLock,
}

/// What taking the lock came to.
#[derive(Debug)]
pub enum Taken {
    /// This landing holds it from now on.
    Held(Hold),
    /// Another landing holds it (named); this one runs on, and the dispatch guard already sees that one.
    Other(String),
    /// The lock could not be taken (why): this landing is not visible to the guard, so it is said.
    Unavailable(String),
}

/// Takes the landing lock for a landing of `branches`, writing who holds it beside the lock.
pub fn hold(root: &Path, branches: &[String]) -> Taken {
    let path = lock_path(root);
    match InstanceLock::claim(&path) {
        Ok(Claim::Acquired(lock)) => {
            let who = format!("{}\n", describe(branches));
            // A name that cannot be written leaves the lock held; the probe then says "a landing" without the branches.
            if let Err(e) = paddock_env::write_atomic(&info_path(&path), who.as_bytes(), false) {
                eprintln!(
                    "::warning::land: {} cannot be written ({e}); a dispatch will not name this landing",
                    info_path(&path).display()
                );
            }
            Taken::Held(Hold { _lock: lock })
        }
        Ok(Claim::Held) => Taken::Other(holder_name(&path)),
        Ok(Claim::Unsupported) => Taken::Unavailable(format!("{}: file locking is not supported on this file system", path.display())),
        Err(e) => Taken::Unavailable(e.to_string()),
    }
}

/// What a probe saw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Landing {
    /// No landing holds the lock.
    None,
    /// A landing holds it (its branches).
    Running(String),
    /// The lock could not be read (why): treated as a landing.
    Unreadable(String),
}

/// Looks at the lock without waiting for it: it is taken and let go at once when free.
pub fn probe(root: &Path) -> Landing {
    let path = lock_path(root);
    match InstanceLock::claim(&path) {
        Ok(Claim::Acquired(_free)) => Landing::None,
        Ok(Claim::Held) => Landing::Running(holder_name(&path)),
        Ok(Claim::Unsupported) => Landing::Unreadable(format!("{}: file locking is not supported on this file system", path.display())),
        Err(e) => Landing::Unreadable(e.to_string()),
    }
}

fn info_path(lock: &Path) -> PathBuf {
    let mut s = lock.as_os_str().to_os_string();
    s.push(".info");
    PathBuf::from(s)
}

fn describe(branches: &[String]) -> String {
    branches.join(" ")
}

/// The branches the holder wrote, or "a landing" when they cannot be read.
fn holder_name(lock: &Path) -> String {
    std::fs::read_to_string(info_path(lock))
        .ok()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "a landing".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        let out = crate::git_env::git().arg("-C").arg(d.path()).args(["init", "-q"]).output().unwrap();
        assert!(out.status.success());
        d
    }

    #[test]
    fn a_free_repository_has_no_landing_and_a_held_one_names_its_branches() {
        let d = repo();
        assert_eq!(probe(d.path()), Landing::None);
        let Taken::Held(hold) = hold(d.path(), &["fix/a".to_string(), "feat/b".to_string()]) else {
            panic!("the lock was free");
        };
        paddock_testkit::lock::await_held("the landing lock", || matches!(probe(d.path()), Landing::Running(_)));
        assert_eq!(probe(d.path()), Landing::Running("fix/a feat/b".to_string()));
        drop(hold);
        paddock_testkit::lock::await_free("the landing lock", || probe(d.path()) != Landing::None);
    }

    #[test]
    fn a_second_landing_is_told_who_holds_it_and_the_probe_never_takes_the_lock_for_good() {
        let d = repo();
        let Taken::Held(first) = hold(d.path(), &["fix/a".to_string()]) else {
            panic!("free")
        };
        paddock_testkit::lock::await_held("the landing lock", || matches!(probe(d.path()), Landing::Running(_)));
        assert!(matches!(hold(d.path(), &["fix/b".to_string()]), Taken::Other(who) if who == "fix/a"));
        drop(first);
        paddock_testkit::lock::await_free("the landing lock", || probe(d.path()) != Landing::None);
        // A probe that found it free let go again: a landing can still take it.
        assert!(matches!(hold(d.path(), &["fix/b".to_string()]), Taken::Held(_)));
    }
}
