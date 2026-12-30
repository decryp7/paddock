//! The file behind `setup.log`.

use crate::log::{Clock, LogFs};
use std::io::Write;
use std::path::PathBuf;

/// `setup.log`, in a folder that only an administrator may change.
pub struct FileLog {
    path: PathBuf,
}

impl FileLog {
    /// The log at `path`.
    pub fn new(path: PathBuf) -> FileLog {
        FileLog { path }
    }
}

impl LogFs for FileLog {
    fn len(&self) -> u64 {
        // conformance: dropped-error — not known counts as empty: the log is not rotated, and the write that follows says what is wrong
        std::fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0)
    }
    fn append(&mut self, text: &str) -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        f.write_all(text.as_bytes())
    }
    fn rotate(&mut self) -> std::io::Result<()> {
        let mut rotated = self.path.clone().into_os_string();
        rotated.push(".1");
        std::fs::rename(&self.path, rotated)
    }
}

/// The system clock.
pub struct SystemClock;

impl Clock for SystemClock {
    fn unix_ms(&self) -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_stands_behind_the_last_one_and_the_old_log_is_kept() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("setup.log");
        let mut log = FileLog::new(path.clone());
        assert!(log.is_empty(), "there is none yet");
        assert!(log.rotate().is_err(), "nothing to move is told");
        for text in ["one\n", "two\n"] {
            log.append(text).unwrap();
        }
        assert_eq!(log.len(), 8);
        log.rotate().unwrap();
        log.append("three\n").unwrap();
        let read = |name: &str| std::fs::read_to_string(folder.path().join(name)).unwrap();
        assert_eq!(read("setup.log"), "three\n");
        assert_eq!(read("setup.log.1"), "one\ntwo\n");
        // 1 January 2020, in case somebody mixes seconds and milliseconds.
        assert!(SystemClock.unix_ms() > 1_577_836_800_000);
    }

    #[test]
    fn a_log_that_cannot_be_written_says_so() {
        let folder = tempfile::tempdir().unwrap();
        let mut log = FileLog::new(folder.path().join("none").join("setup.log"));
        assert!(log.append("one\n").is_err());
        let mut none = None::<FileLog>;
        assert!(none.is_empty() && none.append("one\n").is_err() && none.rotate().is_err());
    }
}
