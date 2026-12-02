//! One run of a schedule at a time, even across processes (a service and a manual `debrief-agent once`): the run holds an
//! exclusive OS lock on a file per schedule (`File::try_lock`: `flock` on Unix, `LockFileEx` on Windows) for as long as it runs,
//! through the shared single-instance lock `paddock_proc::InstanceLock`. The kernel drops the lock when the process ends, however
//! it ends, so a lock is never stale and nothing reads a pid, a start time or a half-written file to decide that a run is gone
//! (rule NEW-owned-records, 2 and 4; rule 53: hold the thing itself). The file stays in its folder and is never removed: a remove
//! would let a second run lock a new file while the first still holds the old one.

use paddock_proc::{Claim, InstanceLock};
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error, PartialEq)]
pub enum LockError {
    #[error("schedule \"{schedule}\" is already running (another process holds its run lock)")]
    Held { schedule: String },
    #[error("cannot create the lock file {0}: {1}")]
    Io(String, String),
}

/// A held lock; released when dropped or when the process ends.
#[derive(Debug)]
pub struct RunLock {
    path: PathBuf,
    _lock: InstanceLock,
}

impl RunLock {
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Takes the lock of `schedule` in `dir`, or reports that another run holds it. A free lock is taken at once; a refusal takes
    /// about 400 ms (five checks, 100 ms apart) before it counts as held.
    pub fn acquire(dir: &Path, schedule: &str) -> Result<RunLock, LockError> {
        let path = dir.join(format!("{}.lock", debrief_collect::safe_segment(schedule)));
        match InstanceLock::claim(&path) {
            Ok(Claim::Acquired(lock)) => Ok(RunLock { path, _lock: lock }),
            Ok(Claim::Held) => Err(LockError::Held {
                schedule: schedule.to_string(),
            }),
            Ok(Claim::Unsupported) => Err(LockError::Io(
                path.display().to_string(),
                "file locking is not supported on this file system".into(),
            )),
            Err(e) => Err(LockError::Io(e.path.display().to_string(), e.source.to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclusive_while_held_and_free_after_drop() {
        let dir = tempfile::tempdir().unwrap();
        let lock = RunLock::acquire(dir.path(), "nightly").unwrap();
        assert!(lock.path().exists());
        let held = RunLock::acquire(dir.path(), "nightly").unwrap_err();
        assert_eq!(
            held,
            LockError::Held {
                schedule: "nightly".into()
            }
        );
        assert!(held.to_string().contains("already running"));
        // Other schedules are independent.
        let other = RunLock::acquire(dir.path(), "hourly").unwrap();
        drop(lock);
        // The file stays; the kernel lock is what was released.
        assert!(dir.path().join("nightly.lock").exists());
        RunLock::acquire(dir.path(), "nightly").unwrap();
        drop(other);
    }

    /// E8: a taker creates its file and writes the owner a moment later; in between the file is empty. Another run must not take
    /// it over: only the kernel lock says a run is over, never the file's content or age (rule NEW-owned-records 2 and 4).
    #[test]
    fn the_files_content_and_age_never_decide_who_holds_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nightly.lock");
        // A held lock whose file is empty (a taker between its create and its write), then one that holds garbage or a record
        // of a process that does not exist: all held, none taken over, the file stays.
        for content in [
            "",
            "{not json",
            r#"{"pid":999999,"processStart":1,"startedMs":0,"schedule":"nightly"}"#,
        ] {
            std::fs::write(&path, content).unwrap();
            let holder = RunLock::acquire(dir.path(), "nightly").unwrap();
            let second = RunLock::acquire(dir.path(), "nightly");
            assert!(matches!(second, Err(LockError::Held { .. })), "{content:?}: {second:?}");
            assert!(path.exists(), "the holder's file stays");
            drop(holder);
        }
    }

    /// A file left by a run that died holds nothing: the kernel dropped its lock with the process, so the next run takes it at once,
    /// whatever the file says (a stale pid file is no lock).
    #[test]
    fn a_file_left_by_a_run_that_ended_is_taken_at_once() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("nightly.lock"),
            r#"{"pid":42,"processStart":6,"startedMs":0,"schedule":"nightly"}"#,
        )
        .unwrap();
        drop(RunLock::acquire(dir.path(), "nightly").unwrap());
    }

    #[test]
    fn io_errors_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f");
        std::fs::write(&file, "x").unwrap();
        assert!(matches!(RunLock::acquire(&file, "x"), Err(LockError::Io(..))));
        // The lock path is a folder: it cannot be opened as a file.
        std::fs::create_dir_all(dir.path().join("d").join("x.lock")).unwrap();
        let err = RunLock::acquire(&dir.path().join("d"), "x").unwrap_err();
        assert!(matches!(err, LockError::Io(..)), "{err:?}");
    }
}
