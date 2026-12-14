//! One run of a schedule at a time, even across processes (a service and a manual `debrief-agent once`): a kernel lock
//! on a file per schedule (`paddock_proc::InstanceLock`: `flock` on Unix, `LockFileEx` on Windows), held for the run. The
//! kernel drops it when the process ends, however it ends, so a lock is never stale and nothing reclaims it or removes the
//! file (rule 105 (2) and (4): an exclusive create and a takeover judged by a pid raced, and a file read while its holder
//! was still writing it looked abandoned).

use paddock_proc::{Claim, InstanceLock};
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error, PartialEq)]
pub enum LockError {
    #[error("schedule \"{schedule}\" is already running")]
    Held { schedule: String },
    #[error("cannot create the lock file {0}: {1}")]
    Io(String, String),
}

/// A held lock; released when dropped (or when the process ends). The file stays: it only carries the kernel lock.
#[derive(Debug)]
pub struct RunLock {
    path: PathBuf,
    _lock: InstanceLock,
}

impl RunLock {
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Takes the lock of `schedule` in `dir`, or says it is held. A refusal takes about 400 ms (five checks, the shared
    /// settled claim) before it counts as held.
    pub fn acquire(dir: &Path, schedule: &str) -> Result<RunLock, LockError> {
        let path = dir.join(format!("{}.lock", debrief_collect::safe_segment(schedule)));
        match InstanceLock::claim(&path) {
            Ok(Claim::Acquired(_lock)) => Ok(RunLock { path, _lock }),
            Ok(Claim::Held) => Err(LockError::Held {
                schedule: schedule.to_string(),
            }),
            Ok(Claim::Unsupported) => Err(LockError::Io(
                path.display().to_string(),
                "file locking is not supported here".into(),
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
        RunLock::acquire(dir.path(), "nightly").unwrap();
        drop(other);
    }

    /// Rule 105 (2), (4): the file's content is no part of the decision. A file that reads empty (a holder's record cut short, or
    /// read between its create and its write) is no proof that its holder is gone.
    #[cfg(unix)]
    #[test]
    fn a_lock_whose_record_reads_empty_is_still_held() {
        let dir = tempfile::tempdir().unwrap();
        let held = RunLock::acquire(dir.path(), "nightly").unwrap();
        std::fs::write(held.path(), "").unwrap();
        let again = RunLock::acquire(dir.path(), "nightly");
        assert!(matches!(again, Err(LockError::Held { .. })), "{again:?}");
    }

    #[test]
    fn a_file_left_by_an_ended_holder_is_free() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("nightly.lock"), r#"{"pid":42,"processStart":7}"#).unwrap();
        drop(RunLock::acquire(dir.path(), "nightly").unwrap());
        std::fs::write(dir.path().join("nightly.lock"), "{not json").unwrap();
        drop(RunLock::acquire(dir.path(), "nightly").unwrap());
    }

    #[test]
    fn io_errors_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f");
        std::fs::write(&file, "x").unwrap();
        assert!(matches!(RunLock::acquire(&file, "x"), Err(LockError::Io(..))));
        // The lock path is a folder: cannot be opened as a file.
        std::fs::create_dir_all(dir.path().join("d").join("x.lock")).unwrap();
        let err = RunLock::acquire(&dir.path().join("d"), "x").unwrap_err();
        assert!(matches!(err, LockError::Io(..)), "{err:?}");
    }
}
