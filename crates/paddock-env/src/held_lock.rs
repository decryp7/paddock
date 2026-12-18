//! The one way the family holds a kernel file lock (`flock` on macOS and Linux, `LockFileEx` on Windows, through `std::fs::File`'s
//! lock calls): [`HeldLock`] unlocks the file explicitly before it closes. Clippy bans the bare `File` lock calls everywhere else
//! (`disallowed-methods` in `lint/clippy.toml` and every workspace's `clippy.toml`, user decision 747).
//!
//! Why: a lock belongs to the open file, and a program being spawned holds a copy of every descriptor until it execs (macOS and
//! Linux, `posix_spawn` too; the `flock(2)` and `posix_spawn(2)` manual pages). A holder that only closed its file left the lock held
//! by such a copy, so the next claim found a just-released lock held (CI runs 7230 and 10812, paddock-proc's instance lock). An
//! unlock releases the lock on the open file itself, whoever holds a copy; the close still frees it when the process ends, however
//! it ends.

use std::fs::{File, TryLockError};
use std::io;

/// A lock this handle holds on its file. Dropping it unlocks, then closes; [`HeldLock::release`] does the same and says whether
/// the unlock worked.
#[derive(Debug)]
pub struct HeldLock {
    file: Option<File>,
}

/// What [`HeldLock::attempt`] got.
#[derive(Debug)]
pub enum Attempt {
    /// This handle now holds the lock.
    Held(HeldLock),
    /// Another handle holds it: the file, to try again.
    Busy(File),
}

/// How a lock is held: one exclusive holder, or any number of shared ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// One holder; no shared one at the same time.
    Exclusive,
    /// Any number of shared holders; no exclusive one at the same time.
    Shared,
}

impl HeldLock {
    /// Locks `file` in `mode` if no other handle holds it: `Ok(None)` when one does. `Err`: the file system cannot lock or the
    /// call failed (the OS's message).
    pub fn try_lock(file: File, mode: Mode) -> io::Result<Option<HeldLock>> {
        Ok(match HeldLock::attempt(file, mode)? {
            Attempt::Held(held) => Some(held),
            Attempt::Busy(_) => None,
        })
    }

    /// [`HeldLock::try_lock`] that gives the file back when another handle holds it, for a caller that tries again on the same
    /// file (a bounded wait).
    pub fn attempt(file: File, mode: Mode) -> io::Result<Attempt> {
        #[expect(
            clippy::disallowed_methods,
            reason = "the one place that takes a file lock (user decision 747)"
        )]
        let got = match mode {
            Mode::Exclusive => file.try_lock(),
            Mode::Shared => file.try_lock_shared(),
        };
        match got {
            Ok(()) => Ok(Attempt::Held(HeldLock { file: Some(file) })),
            Err(TryLockError::WouldBlock) => Ok(Attempt::Busy(file)),
            Err(TryLockError::Error(e)) => Err(e),
        }
    }

    /// Locks `file` in `mode`, waiting while another handle holds it (the caller bounds the wait, for example by holding the
    /// lock only from a thread it can abandon).
    pub fn lock(file: File, mode: Mode) -> io::Result<HeldLock> {
        #[expect(
            clippy::disallowed_methods,
            reason = "the one place that takes a file lock (user decision 747)"
        )]
        match mode {
            Mode::Exclusive => file.lock()?,
            Mode::Shared => file.lock_shared()?,
        }
        Ok(HeldLock { file: Some(file) })
    }

    /// The locked file (to read or write it while the lock is held).
    pub fn file(&self) -> &File {
        // Only `release` and `drop` take it, and both consume the lock.
        self.file
            .as_ref()
            .unwrap_or_else(|| unreachable!("a HeldLock always has its file until it is released"))
    }

    /// Unlocks and closes now; `Err` when the unlock failed (the close still frees the lock once no copy of the descriptor is left).
    pub fn release(mut self) -> io::Result<()> {
        match self.file.take() {
            Some(f) => unlock(&f),
            None => Ok(()),
        }
    }
}

impl Drop for HeldLock {
    fn drop(&mut self) {
        if let Some(f) = self.file.take()
            && let Err(e) = unlock(&f)
        {
            log::warn!(
                "a file lock could not be unlocked before it closed ({e}); it is free once no spawned program holds a copy"
            );
        }
    }
}

fn unlock(file: &File) -> io::Result<()> {
    #[expect(
        clippy::disallowed_methods,
        reason = "the one place that releases a file lock (user decision 747)"
    )]
    file.unlock()
}

/// Whether another handle holds a lock on `file` now that excludes `mode`: a probe that takes the lock for an instant and
/// releases it at once, so it never makes a holder out of the prober.
pub fn is_held(file: File, mode: Mode) -> io::Result<bool> {
    Ok(match HeldLock::try_lock(file, mode)? {
        Some(held) => {
            held.release()?;
            false
        }
        None => true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::OpenOptions;
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    fn open(p: &Path) -> File {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(p)
            .unwrap()
    }

    #[test]
    fn a_held_lock_excludes_another_handle_and_is_free_after_release_and_drop() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.lock");
        let held = HeldLock::try_lock(open(&p), Mode::Exclusive)
            .unwrap()
            .unwrap();
        // The reads go through the shared wait (C181), though a HeldLock is free at once once released (the spawn test below).
        let path = p.as_path();
        let held_for = |mode| move || is_held(open(path), mode).unwrap();
        paddock_testkit::lock::await_held(
            "a held lock excludes another exclusive handle",
            held_for(Mode::Exclusive),
        );
        paddock_testkit::lock::await_held("and a shared one", held_for(Mode::Shared));
        held.release().unwrap();
        paddock_testkit::lock::await_free("a released lock is free", held_for(Mode::Exclusive));
        let held = HeldLock::lock(open(&p), Mode::Exclusive).unwrap();
        drop(held);
        let a = HeldLock::try_lock(open(&p), Mode::Shared).unwrap().unwrap();
        let b = HeldLock::try_lock(open(&p), Mode::Shared).unwrap().unwrap();
        paddock_testkit::lock::await_held(
            "two shared holders exclude an exclusive one",
            held_for(Mode::Exclusive),
        );
        paddock_testkit::lock::await_free("and admit another shared one", held_for(Mode::Shared));
        drop((a, b));
    }

    /// A program being spawned holds a copy of every descriptor until it execs, so a lock released only by its close stayed held
    /// (CI runs 7230 and 10812). Several threads spawn programs while this one takes and drops the lock; every single look (no
    /// second check, no pace) must find it free. The overlap is counted, so a fast machine cannot pass without it.
    #[cfg(unix)]
    #[test]
    fn a_dropped_lock_is_free_at_once_while_programs_are_being_spawned() {
        const MIN_SPAWNS: usize = 200;
        const MIN_ROUNDS: usize = 2000;
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.lock");
        let stop = Arc::new(AtomicBool::new(false));
        let spawned = Arc::new(AtomicUsize::new(0));
        let spawners: Vec<_> = (0..4)
            .map(|_| {
                let (stop, spawned) = (stop.clone(), spawned.clone());
                std::thread::spawn(move || {
                    while !stop.load(Ordering::SeqCst) {
                        let _ = crate::command::command("true").status();
                        spawned.fetch_add(1, Ordering::SeqCst);
                    }
                })
            })
            .collect();
        let mut round = 0;
        let mut failed = None;
        while round < MIN_ROUNDS || spawned.load(Ordering::SeqCst) < MIN_SPAWNS {
            round += 1;
            match HeldLock::try_lock(open(&p), Mode::Exclusive).unwrap() {
                Some(held) => drop(held),
                None => {
                    failed = Some(round);
                    break;
                }
            }
        }
        stop.store(true, Ordering::SeqCst);
        for s in spawners {
            s.join().unwrap();
        }
        assert_eq!(failed, None, "a dropped lock was still held at this round");
    }
}
