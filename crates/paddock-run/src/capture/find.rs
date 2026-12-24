//! Finds run logs: those of one run, and those that are being written.

#[cfg(not(unix))]
use super::clean::IN_USE;
use super::end::{LOG_HEADER, RunEnd, read_end_of};
use super::names::{STAMP, run_logs};
#[cfg(unix)]
use paddock_env::held_lock::Mode;
use std::collections::HashSet;
use std::fs::File;
use std::path::{Path, PathBuf};

/// What stands before the run's id in a log's second line.
pub(super) const RUN_LINE: &str = "throttle: run ";

/// The run ([`crate::programs::RUN_ID_VAR`]) a log belongs to, from its first bytes. `None` for a log without the line (an older one).
pub fn run_of(head: &str) -> Option<&str> {
    let mut lines = head.lines();
    lines.next().filter(|l| *l == LOG_HEADER)?;
    lines.next()?.strip_prefix(RUN_LINE)
}

/// One run log, as [`logs_of`] finds it.
#[derive(Debug, PartialEq)]
pub struct Found {
    /// The folder it is in: who started the command.
    pub agent: String,
    /// The log.
    pub path: PathBuf,
    /// When it was opened, as its name says ([`crate::timefmt::stamp_text`]).
    pub stamp: String,
    /// How it ended; `None` when no end is written (it still runs, or was killed).
    pub end: Option<RunEnd>,
}

/// The logs under `runs` that belong to the run `id` and were opened from `from` to `to` (stamps), by time. `Err` when the folder cannot be
/// read.
pub fn logs_of(runs: &Path, id: &str, from: &str, to: &str) -> std::io::Result<Vec<Found>> {
    use std::io::Read;
    let mut out = Vec::new();
    // No limit on the folders: a push makes one per row, so there are thousands, and a cut list would leave logs out without a word.
    for folder in std::fs::read_dir(runs)? {
        let folder = folder?;
        for (name, path) in run_logs(&folder.path()) {
            let stamp = &name[..STAMP];
            if stamp < from || stamp > to {
                continue;
            }
            let mut head = Vec::new();
            // One that is gone or cannot be read now is a log without the line.
            let _ = File::open(&path).and_then(|f| f.take(HEAD_BYTES).read_to_end(&mut head));
            if run_of(&String::from_utf8_lossy(&head)) == Some(id) {
                out.push(Found {
                    agent: folder.file_name().to_string_lossy().into_owned(),
                    stamp: stamp.into(),
                    end: read_end_of(&path),
                    path,
                });
            }
        }
    }
    out.sort_by(|a, b| (&a.stamp, &a.path).cmp(&(&b.stamp, &b.path)));
    Ok(out)
}

/// The logs under `runs` whose run still lives, by the time they were opened. `over` holds the logs that were found to be over, so that a caller
/// who asks again and again does not look into each of them each time. `Err` when the folder cannot be read.
pub fn running(runs: &Path, over: &mut HashSet<PathBuf>) -> std::io::Result<Vec<Found>> {
    let mut out = Vec::new();
    for folder in std::fs::read_dir(runs)? {
        let folder = folder?;
        for (name, path) in run_logs(&folder.path()) {
            if over.contains(&path) {
                continue;
            }
            // One that is just being removed is over too.
            if !is_open(&path).unwrap_or(false) {
                over.insert(path);
                continue;
            }
            out.push(Found {
                agent: folder.file_name().to_string_lossy().into_owned(),
                stamp: name[..STAMP].into(),
                end: None,
                path,
            });
        }
    }
    out.sort_by(|a, b| (&a.stamp, &a.path).cmp(&(&b.stamp, &b.path)));
    Ok(out)
}

/// Whether a run still writes the log.
#[cfg(unix)]
fn is_open(path: &Path) -> std::io::Result<bool> {
    paddock_env::held_lock::is_held(File::open(path)?, Mode::Shared)
}

/// See the Unix version: here the right to delete is asked for, which its writer does not share.
#[cfg(not(unix))]
fn is_open(path: &Path) -> std::io::Result<bool> {
    use std::os::windows::fs::OpenOptionsExt;
    /// DELETE
    const TO_DELETE: u32 = 0x0001_0000;
    match File::options().access_mode(TO_DELETE).open(path) {
        Err(e) if e.raw_os_error() == Some(IN_USE) => Ok(true),
        other => other.map(|_| false),
    }
}

/// More than a log's own two lines.
const HEAD_BYTES: u64 = 1024;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::testing::kept;
    use crate::capture::*;
    use crate::safe::Safe;

    #[test]
    fn the_logs_of_a_run_are_found_by_its_id_and_time_in_every_folder() {
        let d = tempfile::tempdir().unwrap();
        let log = |id: &str, agent: &'static str, second: u32| {
            let stamp = format!("20261125T0728{second:02}.000Z");
            RunLog::create(id, d.path(), &agent.into(), &stamp, &"sh".into(), kept()).unwrap()
        };
        let (late, early) = (log("land-1", "A", 30), log("land-1", "B", 10));
        log("land-11", "A", 20);
        log("land-1", "A", 50);
        let end = RunEnd {
            exit: 3,
            seconds: 1.0,
            hung: false,
            class: None,
            quiet_max_secs: None,
            held_secs: None,
        };
        early.finish(&Safe::default(), &end);
        // An older log, whose command printed the line itself.
        let old = d.path().join("A/20261125T072821.000Z-sh.log");
        std::fs::write(&old, format!("make\n{RUN_LINE}land-1\n")).unwrap();
        let of = |from, to| logs_of(d.path(), "land-1", from, to).unwrap();
        let found = of("20261125T072810.000Z", "20261125T072830.000Z");
        let seen: Vec<_> = found
            .iter()
            .map(|f| (f.agent.as_str(), f.path.as_path(), f.end.clone()))
            .collect();
        assert_eq!(
            seen,
            [("B", early.path(), Some(end)), ("A", late.path(), None)]
        );
        assert!(logs_of(&d.path().join("none"), "land-1", "", "9").is_err());
    }
}
