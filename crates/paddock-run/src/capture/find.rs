//! Finds run logs: those of one run, and those that are being written.

#[cfg(not(unix))]
use super::clean::IN_USE;
use super::end::{LOG_HEADER, RunEnd, read_end_of};
use super::names::{STAMP, run_logs};
#[cfg(unix)]
use paddock_env::held_lock::Mode;
use paddock_env::{There, there};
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
    /// How it ended; `None` when no end is written (it still runs, or was killed), an error when that cannot be read.
    pub end: Result<Option<RunEnd>, String>,
}

/// What a look into the folders of the run logs found.
#[derive(Debug, Default, PartialEq)]
pub struct Logs {
    /// By the time they were opened.
    pub found: Vec<Found>,
    /// The folders and logs that could not be read, with the reason: one that belongs here may be among them.
    pub unread: Vec<String>,
}

impl Logs {
    fn not_read(&mut self, what: &Path, why: &std::io::Error) {
        self.unread
            .push(format!("{} cannot be read: {why}", what.display()));
    }

    /// Calls `each` with the agent, the name and the path of every run log under `runs`.
    fn of_every(
        runs: &Path,
        mut each: impl FnMut(&mut Logs, String, &str, PathBuf),
    ) -> std::io::Result<Logs> {
        let mut out = Logs::default();
        // No limit on the folders: a push makes one per row, so there are thousands, and a cut list would leave logs out without a word.
        for folder in std::fs::read_dir(runs)? {
            let folder = folder?;
            let logs = match run_logs(&folder.path()) {
                Ok(logs) => logs,
                // A file beside the folders, the clean-up's own mark for one.
                Err(e) if e.kind() == std::io::ErrorKind::NotADirectory => continue,
                Err(e) => {
                    out.not_read(&folder.path(), &e);
                    continue;
                }
            };
            for (name, path) in logs {
                let agent = folder.file_name().to_string_lossy().into_owned();
                each(&mut out, agent, &name, path);
            }
        }
        out.found
            .sort_by(|a, b| (&a.stamp, &a.path).cmp(&(&b.stamp, &b.path)));
        Ok(out)
    }
}

/// The logs under `runs` that belong to the run `id` and were opened from `from` to `to` (stamps). `Err` when the folder cannot be read.
pub fn logs_of(runs: &Path, id: &str, from: &str, to: &str) -> std::io::Result<Logs> {
    use std::io::Read;
    Logs::of_every(runs, |out, agent, name, path| {
        let stamp = &name[..STAMP];
        if stamp < from || stamp > to {
            return;
        }
        let head = |file: File| {
            let mut head = Vec::new();
            file.take(HEAD_BYTES).read_to_end(&mut head).map(|_| head)
        };
        match there(File::open(&path).and_then(head)) {
            There::Yes(head) if run_of(&String::from_utf8_lossy(&head)) == Some(id) => {
                out.found.push(Found {
                    agent,
                    stamp: stamp.into(),
                    end: read_end_of(&path).map_err(|e| e.to_string()),
                    path,
                });
            }
            There::Yes(_) | There::No => {}
            There::NotKnown(why) => out.not_read(&path, &why),
        }
    })
}

/// The logs under `runs` that were opened from `from` on (a stamp), whoever they belong to, each with how it ended. One without an end still
/// runs ([`running`] knows) or was killed. `Err` when the folder cannot be read.
pub fn opened_since(runs: &Path, from: &str) -> std::io::Result<Logs> {
    Logs::of_every(runs, |out, agent, name, path| {
        let stamp = &name[..STAMP];
        if stamp < from {
            return;
        }
        match there(read_end_of(&path)) {
            There::Yes(end) => out.found.push(Found {
                agent,
                stamp: stamp.into(),
                end: Ok(end),
                path,
            }),
            // The clean-up took it meanwhile.
            There::No => {}
            There::NotKnown(why) => out.not_read(&path, &why),
        }
    })
}

/// The logs under `runs` whose run still lives. `over` holds the logs that were found to be over, so that a caller who asks again and again does
/// not look into each of them each time; one that could not be asked is no such log, and is asked again. `Err` when the folder cannot be read.
pub fn running(runs: &Path, over: &mut HashSet<PathBuf>) -> std::io::Result<Logs> {
    Logs::of_every(runs, |out, agent, name, path| {
        if over.contains(&path) {
            return;
        }
        match there(is_open(&path)) {
            There::Yes(true) => out.found.push(Found {
                agent,
                stamp: name[..STAMP].into(),
                end: Ok(None),
                path,
            }),
            // One that is just being removed is over too.
            There::Yes(false) | There::No => {
                over.insert(path);
            }
            There::NotKnown(why) => out.not_read(&path, &why),
        }
    })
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
        let of = |from, to| logs_of(d.path(), "land-1", from, to).unwrap().found;
        let found = of("20261125T072810.000Z", "20261125T072830.000Z");
        let seen: Vec<_> = found
            .iter()
            .map(|f| (f.agent.as_str(), f.path.as_path(), f.end.clone()))
            .collect();
        assert_eq!(
            seen,
            [
                ("B", early.path(), Ok(Some(end))),
                ("A", late.path(), Ok(None))
            ]
        );
        assert!(logs_of(&d.path().join("none"), "land-1", "", "9").is_err());
    }

    #[test]
    fn every_log_since_a_time_is_there_with_how_it_ended() {
        let d = tempfile::tempdir().unwrap();
        let log = |agent: &'static str, second: u32| {
            let stamp = format!("20261125T0728{second:02}.000Z");
            RunLog::create("r", d.path(), &agent.into(), &stamp, &"sh".into(), kept()).unwrap()
        };
        let end = |exit, hung| RunEnd {
            exit,
            hung,
            ..crate::capture::testing::end()
        };
        log("A", 9).finish(&Safe::default(), &end(0, false));
        log("B", 30).finish(&Safe::default(), &end(81, true));
        log("A", 10).finish(&Safe::default(), &end(1, false));
        // Its writer ends without a word: no end is no failure and no success.
        drop(log("A", 20));
        // What a command printed is no end of its log.
        let old = d.path().join("A/20261125T072825.000Z-sh.log");
        let other = end(1, false).record(&d.path().join("A/another.log"));
        std::fs::write(&old, format!("make\n{other}\n")).unwrap();
        let seen = opened_since(d.path(), "20261125T072810.000Z").unwrap();
        let ends: Vec<_> = seen
            .found
            .iter()
            .map(|f| (f.agent.as_str(), f.end.clone()))
            .collect();
        assert_eq!(
            ends,
            [
                ("A", Ok(Some(end(1, false)))),
                ("A", Ok(None)),
                ("A", Ok(None)),
                ("B", Ok(Some(end(81, true)))),
            ]
        );
        assert_eq!(seen.unread, Vec::<String>::new());
        assert!(opened_since(&d.path().join("none"), "").is_err());
    }

    /// One failed look and a running step was over, for this look and for every later one; and the log of a run that could not be read was not
    /// the run's.
    #[cfg(unix)]
    #[test]
    fn a_log_that_cannot_be_read_is_named_and_is_there_again_when_it_can() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let stamp = "20261125T072810.000Z";
        let log = RunLog::create("r-1", d.path(), &"A".into(), stamp, &"sh".into(), kept());
        let log = log.unwrap();
        let folder = log.path().parent().unwrap();
        let may = |path: &Path, mode: u32| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        let mut over = HashSet::new();
        for (locked, open) in [(log.path(), 0o644), (folder, 0o755)] {
            may(locked, 0o000);
            if std::fs::read_dir(locked).is_ok() || File::open(locked).is_ok() {
                may(locked, open);
                paddock_testkit::not_measured!("this user (root) reads what nobody may read");
            }
            let looks = [
                running(d.path(), &mut over).unwrap(),
                logs_of(d.path(), "r-1", "", "9").unwrap(),
                opened_since(d.path(), "").unwrap(),
            ];
            may(locked, open);
            for look in looks {
                let of = format!("{} cannot be read: ", locked.display());
                assert!(look.found.is_empty() && look.unread.len() == 1, "{look:?}");
                assert!(look.unread[0].starts_with(&of), "{look:?}");
            }
            assert!(over.is_empty(), "not known is not over");
            for look in [
                running(d.path(), &mut over).unwrap(),
                logs_of(d.path(), "r-1", "", "9").unwrap(),
                opened_since(d.path(), "").unwrap(),
            ] {
                assert_eq!((look.found.len(), look.unread.len()), (1, 0), "{look:?}");
            }
        }
    }
}
