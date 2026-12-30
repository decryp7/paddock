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
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use paddock_env::{There, there};
use paddock_proc::{Claim, InstanceLock};
use std::path::{Path, PathBuf};

/// The lock file of the repository at `root`.
pub fn lock_path(root: &Path) -> PathBuf {
    crate::git::state_dir(crate::kept_names::For::Kept(crate::kept_names::Kept::LandLock), root).join("land.lock")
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
    /// A dry run: it changes nothing, so it holds nothing and makes no file.
    DryRun,
}

/// Takes the landing lock of the repository at `root` for a landing of `branches` (a dry run takes none), as [`take_at`].
pub fn take(root: &Path, branches: &[String], dry_run: bool) -> Taken {
    take_at(&lock_path(root), branches, dry_run)
}

/// How long a landing that finds the lock held waits for it before it is refused: a landing that is just ending frees it within a
/// moment, and a refusal then would be a false alarm.
pub const RETRY: std::time::Duration = std::time::Duration::from_secs(1);

/// [`take`], asking again for [`RETRY`] while another landing holds the lock.
pub fn take_retrying(root: &Path, branches: &[String], dry_run: bool) -> Taken {
    take_retrying_at(&lock_path(root), branches, dry_run, RETRY)
}

/// [`take_at`], asking again every 50 ms for at most `wait` while another landing holds the lock; any other answer is final.
pub fn take_retrying_at(path: &Path, branches: &[String], dry_run: bool, wait: std::time::Duration) -> Taken {
    take_retrying_seen(path, branches, dry_run, wait, &mut |_| ())
}

/// [`take_retrying_at`], calling `refused(n)` after the n-th refusal, before it waits to ask again (a test holds the lock until then).
fn take_retrying_seen(path: &Path, branches: &[String], dry_run: bool, wait: std::time::Duration, refused: &mut dyn FnMut(u32)) -> Taken {
    let mut asked = 0;
    let began = std::time::Instant::now();
    loop {
        let taken = take_at(path, branches, dry_run);
        // clock: matter — the caller's time, and the answer names the holder
        if !matches!(taken, Taken::Other(_)) || began.elapsed() >= wait {
            return taken;
        }
        asked += 1;
        refused(asked);
        std::thread::sleep(std::time::Duration::from_millis(50).min(wait));
    }
}

/// The one choice of whether a run holds the lock: a dry run does not (it writes nothing, and a dispatch need not wait for it); any
/// other run takes the lock at `path` and writes who holds it beside it.
pub fn take_at(path: &Path, branches: &[String], dry_run: bool) -> Taken {
    if dry_run { Taken::DryRun } else { hold_at(path, branches) }
}

fn hold_at(path: &Path, branches: &[String]) -> Taken {
    let path = path.to_path_buf();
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
    probe_at(&lock_path(root))
}

/// [`probe`] of the lock file at `path`: a lock that cannot be opened or locked there (a file where its folder should be, a read-only
/// folder) is [`Landing::Unreadable`], never "no landing".
pub fn probe_at(path: &Path) -> Landing {
    let path = path.to_path_buf();
    match InstanceLock::claim(&path) {
        Ok(Claim::Acquired(_free)) => Landing::None,
        Ok(Claim::Held) => Landing::Running(holder_name(&path)),
        Ok(Claim::Unsupported) => Landing::Unreadable(format!("{}: file locking is not supported on this file system", path.display())),
        Err(e) => Landing::Unreadable(e.to_string()),
    }
}

/// The branches that the running landing wrote down; `None` when it wrote none or they cannot be read.
pub fn branches(root: &Path) -> Option<Vec<String>> {
    // conformance: dropped-error — "not said" is the answer then, and the caller takes it for any branch
    let text = std::fs::read_to_string(info_path(&lock_path(root))).ok()?;
    let names: Vec<String> = text.split_whitespace().map(str::to_string).collect();
    (!names.is_empty()).then_some(names)
}

fn info_path(lock: &Path) -> PathBuf {
    let mut s = lock.as_os_str().to_os_string();
    s.push(".info");
    PathBuf::from(s)
}

fn describe(branches: &[String]) -> String {
    branches.join(" ")
}

/// The branches the holder wrote, or "a landing" when it wrote none, with the reason when they cannot be read.
fn holder_name(lock: &Path) -> String {
    match there(std::fs::read_to_string(info_path(lock))) {
        There::Yes(text) if !text.trim().is_empty() => text.trim().to_string(),
        There::Yes(_) | There::No => "a landing".to_string(),
        There::NotKnown(e) => format!("a landing (its branches are not known: {e})"),
    }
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
        let Taken::Held(hold) = take(d.path(), &["fix/a".to_string(), "feat/b".to_string()], false) else {
            panic!("the lock was free");
        };
        paddock_testkit::lock::await_held("the landing lock", || matches!(probe(d.path()), Landing::Running(_)));
        assert_eq!(probe(d.path()), Landing::Running("fix/a feat/b".to_string()));
        drop(hold);
        paddock_testkit::lock::await_free("the landing lock", || probe(d.path()) != Landing::None);
    }

    #[test]
    fn a_holder_whose_branches_cannot_be_read_is_a_landing_and_says_why() {
        let d = repo();
        let Taken::Held(_hold) = take(d.path(), &["fix/a".to_string()], false) else {
            panic!("the lock was free");
        };
        // A folder stands where the names belong.
        let info = info_path(&lock_path(d.path()));
        std::fs::remove_file(&info).unwrap();
        std::fs::create_dir(&info).unwrap();
        let Landing::Running(who) = probe(d.path()) else {
            panic!("it is held")
        };
        assert!(who.starts_with("a landing (its branches are not known: "), "{who}");
    }

    #[test]
    fn a_second_landing_is_told_who_holds_it_and_the_probe_never_takes_the_lock_for_good() {
        let d = repo();
        let Taken::Held(first) = take(d.path(), &["fix/a".to_string()], false) else {
            panic!("free")
        };
        paddock_testkit::lock::await_held("the landing lock", || matches!(probe(d.path()), Landing::Running(_)));
        assert!(matches!(take(d.path(), &["fix/b".to_string()], false), Taken::Other(who) if who == "fix/a"));
        drop(first);
        paddock_testkit::lock::await_free("the landing lock", || probe(d.path()) != Landing::None);
        // A probe that found it free let go again: a landing can still take it.
        assert!(matches!(take(d.path(), &["fix/b".to_string()], false), Taken::Held(_)));
    }

    /// A lock that cannot be opened is "unreadable", not "no landing": a file stands where the state folder should be.
    #[test]
    fn a_probe_that_cannot_open_the_lock_is_unreadable_never_no_landing() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("state"), "a file, not a folder").unwrap();
        let lock = d.path().join("state").join("land.lock");
        assert!(matches!(probe_at(&lock), Landing::Unreadable(why) if why.contains("land.lock")));
        // The same cause when taking it: said, not hidden, and the landing goes on without the lock.
        assert!(matches!(take_at(&lock, &["fix/a".to_string()], false), Taken::Unavailable(why) if why.contains("land.lock")));
    }

    /// A dry run holds nothing and makes no file; a real run holds (the control: the same call with `dry_run` false does).
    #[test]
    fn a_dry_run_holds_nothing_and_makes_no_file() {
        let d = tempfile::tempdir().unwrap();
        let lock = d.path().join("land.lock");
        assert!(matches!(take_at(&lock, &["fix/a".to_string()], true), Taken::DryRun));
        assert!(!lock.try_exists().unwrap() && !d.path().join("land.lock.info").try_exists().unwrap());
        assert_eq!(probe_at(&lock), Landing::None);
        let held = take_at(&lock, &["fix/a".to_string()], false);
        assert!(matches!(held, Taken::Held(_)) && lock.try_exists().unwrap());
    }

    /// A landing that finds the lock held for a moment gets it when the other lets go within the wait; one that waits out the wait is told
    /// who holds it.
    #[test]
    fn a_held_lock_is_asked_again_before_it_is_refused() {
        let d = repo();
        let path = lock_path(d.path());
        let Taken::Held(first) = take_at(&path, &["fix/a".to_string()], false) else {
            panic!("free")
        };
        let waited = std::time::Duration::from_millis(200);
        assert!(matches!(
            take_retrying_at(&path, &["fix/b".to_string()], false, waited),
            Taken::Other(who) if who == "fix/a"
        ));
        let (refusals, refused) = std::sync::mpsc::channel();
        let letter = std::thread::spawn({
            let path = path.clone();
            move || {
                let began = std::time::Instant::now();
                let wait = std::time::Duration::from_secs(60);
                let taken = take_retrying_seen(&path, &["fix/b".to_string()], false, wait, &mut |n| {
                    let _ = refusals.send(n);
                });
                (taken, began.elapsed())
            }
        });
        // The holder lets go only after the second landing has been refused once, so it must ask again to get the lock: a landing that
        // asks only once is refused for good and this test fails.
        assert_eq!(refused.recv().unwrap(), 1);
        drop(first);
        let (taken, took) = letter.join().unwrap();
        assert!(matches!(taken, Taken::Held(_)), "the second landing took the lock once it was free");
        // It stopped asking as soon as it had the lock; it did not go on to the end of its wait.
        assert!(took < std::time::Duration::from_secs(30), "took {took:?} of a 60 s wait");
    }
}
