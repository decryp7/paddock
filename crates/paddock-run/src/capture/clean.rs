//! Takes logs away that nobody has written to for long.

use super::names::{files, folders_in, is_day_log, is_run_log};
use paddock_env::held_lock::{HeldLock, Mode};
use paddock_env::{There, there};
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Logs not written to for this long are removed.
pub const MAX_AGE: Duration = Duration::from_secs(14 * 86_400);

/// What one clean-up removed and what it could not.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Cleaned {
    /// How many logs were removed.
    pub logs: u64,
    /// How many folders were left empty and removed.
    pub folders: u64,
    /// What could not be removed, with the reason.
    pub failed: Vec<(PathBuf, String)>,
}

/// What stands before the day in the name of the troubleshooting log.
pub const OWN_LOG: &str = "run.";

/// The file whose time says when the last clean-up ended, and whose lock keeps a second one out.
const LAST_CLEAN: &str = ".last-clean";

/// How often the folder is cleaned.
const CLEAN_EVERY: Duration = Duration::from_secs(86_400);

impl Cleaned {
    /// What `look` at `path` found; nothing, and the reason beside it, when it cannot be told.
    fn told<T: Default>(&mut self, path: &Path, look: std::io::Result<T>) -> T {
        look.unwrap_or_else(|why| {
            self.failed.push((path.into(), why.to_string()));
            T::default()
        })
    }
}

/// [`clean`], when the last one ended a day ago or longer and none is under way. One that is cut short is done again by the next run. When
/// nobody can tell whether it is due, that stands among what failed.
pub fn clean_when_due(runs: &Path, now: SystemTime) -> Option<Cleaned> {
    let mark = runs.join(LAST_CLEAN);
    let file = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&mark);
    let cleaned = match there(file) {
        There::Yes(file) => clean_under(runs, now, file, &mark),
        // The folder itself is not there, so no log is.
        There::No => return None,
        There::NotKnown(why) => Err(why),
    };
    cleaned.unwrap_or_else(|why| {
        let mut out = Cleaned::default();
        out.failed.push((mark, why.to_string()));
        Some(out)
    })
}

/// [`clean_when_due`] with the file whose lock keeps a second one out.
fn clean_under(
    runs: &Path,
    now: SystemTime,
    file: File,
    mark: &Path,
) -> std::io::Result<Option<Cleaned>> {
    // Read only once it is held: until then another one may be cleaning up.
    let Some(held) = HeldLock::try_lock(file, Mode::Exclusive)? else {
        return Ok(None);
    };
    let meta = held.file().metadata()?;
    let last = meta.modified()?;
    if meta.len() > 0 && now.duration_since(last).is_ok_and(|d| d < CLEAN_EVERY) {
        return Ok(None);
    }
    let mut out = clean(runs, now);
    // Its content only tells a new file from one a clean-up has ended with; the time is what counts.
    let ended = (&mut held.file()).write_all(b"cleaned\n");
    out.told(mark, ended.and_then(|()| held.file().set_modified(now)));
    Ok(Some(out))
}

/// Removes every log last written before `now` minus [`MAX_AGE`], and each folder that holds nothing any more: one a log was
/// taken out of, or that nobody has changed for a day. Only names of a log's shape are
/// touched, and never the log of a run that still lives. What cannot be read stays, and is named.
pub fn clean(runs: &Path, now: SystemTime) -> Cleaned {
    clean_by(runs, now, |log| log.symlink_metadata().map(drop))
}

/// [`clean`], where `ask_for_log` says whether the log of a record is there.
fn clean_by(
    runs: &Path,
    now: SystemTime,
    ask_for_log: fn(&Path) -> std::io::Result<()>,
) -> Cleaned {
    let mut out = Cleaned::default();
    let (Some(before), Some(yesterday)) = (now.checked_sub(MAX_AGE), now.checked_sub(CLEAN_EVERY))
    else {
        return out;
    };
    for folder in out.told(runs, folders_in(runs)) {
        // Somebody may have made it just now, to write into it. Read before anything is taken out of it.
        let mut ours = out.told(&folder, unchanged_since(&folder, yesterday));
        ours |= clean_folder(
            &folder,
            |name| is_run_log(name) || is_day_log(name),
            before,
            &mut out,
        );
        // The record of a run goes when its log is gone, also when an earlier clean-up was cut short between the two.
        for record in out.told(&folder, folders_in(&folder)) {
            let log = record.with_extension("log");
            let name = log
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            if record.extension().is_none_or(|e| e != "record") || !is_run_log(&name) {
                continue;
            }
            match there(ask_for_log(&log)) {
                There::Yes(()) => {}
                There::No => out.told(&record, std::fs::remove_dir_all(&record)),
                There::NotKnown(why) => out.failed.push((log, why.to_string())),
            }
        }
        // Refused while anything is in it. A run that is about to open its log there makes it again ([`RunLog::create`]).
        if ours {
            use std::io::ErrorKind::{DirectoryNotEmpty, NotFound};
            match std::fs::remove_dir(&folder) {
                Ok(()) => out.folders += 1,
                Err(why) if matches!(why.kind(), DirectoryNotEmpty | NotFound) => {}
                Err(why) => out.failed.push((folder, why.to_string())),
            }
        }
    }
    out
}

/// Whether nobody has changed it since `then`; `false` for one that is gone.
fn unchanged_since(path: &Path, then: SystemTime) -> std::io::Result<bool> {
    match there(std::fs::metadata(path).and_then(|m| m.modified())) {
        There::Yes(at) => Ok(at < then),
        There::No => Ok(false),
        There::NotKnown(why) => Err(why),
    }
}

/// Removes the logs of one folder last written before `before`, those whose name is `ours`; whether one went.
fn clean_folder(
    folder: &Path,
    ours: fn(&str) -> bool,
    before: SystemTime,
    out: &mut Cleaned,
) -> bool {
    let mut any = false;
    for (name, path) in out.told(folder, files(folder)) {
        if !ours(&name) || !out.told(&path, unchanged_since(&path, before)) {
            continue;
        }
        match remove_unless_open(&path) {
            Ok(gone) => {
                out.logs += u64::from(gone);
                any |= gone;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => out.failed.push((path, e.to_string())),
        }
    }
    any
}

/// Removes the troubleshooting log's days ([`crate::config::Config::log_path`]) that are older than [`MAX_AGE`] from their folder.
pub fn clean_own_logs(folder: &Path, now: SystemTime, out: &mut Cleaned) {
    let day = |name: &str| name.strip_prefix(OWN_LOG).is_some_and(is_day_log);
    if let Some(before) = now.checked_sub(MAX_AGE) {
        clean_folder(folder, day, before, out);
    }
}

/// Removes a log nobody writes; `false` for one whose run still lives.
#[cfg(unix)]
fn remove_unless_open(path: &Path) -> std::io::Result<bool> {
    let Some(_held) = HeldLock::try_lock(File::open(path)?, Mode::Exclusive)? else {
        return Ok(false);
    };
    std::fs::remove_file(path).map(|()| true)
}

/// ERROR_SHARING_VIOLATION
#[cfg(not(unix))]
pub(super) const IN_USE: i32 = 32;

/// Removes a log nobody writes; `false` for one whose run still lives: its writer does not share the right to delete it. A lock would stop
/// readers here.
#[cfg(not(unix))]
fn remove_unless_open(path: &Path) -> std::io::Result<bool> {
    match std::fs::remove_file(path) {
        Err(e) if e.raw_os_error() == Some(IN_USE) => Ok(false),
        other => other.map(|()| true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::testing::{end, kept};
    use crate::capture::*;
    use crate::safe::Safe;
    use paddock_env::file_time::set_modified;
    use std::collections::HashSet;

    #[test]
    fn the_clean_up_reaches_every_old_log_and_no_young_or_running_one() {
        let d = tempfile::tempdir().unwrap();
        let runs = d.path();
        // A push makes a new folder for each of its rows.
        let many = 40;
        for i in 0..many {
            std::fs::create_dir(runs.join(format!("pre-push-{i}-0"))).unwrap();
        }
        // The folders are as old as a day, all but one.
        // clock: data — the time of day the sweep is told
        let now = SystemTime::now() + CLEAN_EVERY + Duration::from_secs(60);
        let fresh = runs.join("int-az");
        std::fs::create_dir(&fresh).unwrap();
        set_modified(&fresh, now).unwrap();
        // clock: data — the age a file is given
        let old = now - MAX_AGE - Duration::from_secs(60);
        let put = |name: &str, at: SystemTime| {
            let path = runs.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let f = File::create(&path).unwrap();
            f.set_modified(at).unwrap();
            path
        };
        let gone = [
            put("pre-push-7-0/20261101T000000.000Z-x.log", old),
            put("pre-push-39-0/20261101T000000.000Z-x.log", old),
            put("shim/2026-11-01.log", old),
        ];
        let stays = [
            put("pre-push-7-1/20261101T000000.000Z-x.log", now),
            put("shim/2026-12-23.log", now),
            put("notes/mine.log", old),
        ];
        let running = RunLog::create(
            "r-1",
            runs,
            &"quiet".into(),
            "20261101T000000.000Z",
            &"sh".into(),
            kept(),
        )
        .unwrap();
        let f = File::options().append(true).open(running.path()).unwrap();
        f.set_modified(old).unwrap();
        for log in gone.iter().chain(&stays) {
            std::fs::create_dir_all(record_of(log).join("r-1")).unwrap();
        }
        // Changed just now, but the clean-up empties it itself.
        set_modified(&runs.join("pre-push-7-0"), now).unwrap();
        let mut over = HashSet::new();
        let lives = |over: &mut HashSet<PathBuf>| -> Vec<PathBuf> {
            crate::capture::running(runs, over)
                .unwrap()
                .found
                .into_iter()
                .map(|f| f.path)
                .collect()
        };
        assert_eq!(
            lives(&mut over),
            [running.path()],
            "the others were written, and nobody writes them now"
        );
        assert_eq!(over.len(), 3);
        let first = clean_when_due(runs, now).unwrap();
        let want = Cleaned {
            logs: 3,
            folders: many,
            failed: vec![],
        };
        assert_eq!(first, want);
        assert!(gone.iter().all(|p| !p.try_exists().unwrap()));
        assert!(
            !record_of(&gone[0]).try_exists().unwrap()
                && record_of(&stays[0]).try_exists().unwrap()
        );
        assert!(
            stays.iter().all(|p| p.try_exists().unwrap()) && running.path().try_exists().unwrap()
        );
        assert!(
            fresh.try_exists().unwrap(),
            "somebody has just made it, to write into it"
        );
        // Once a day is enough, and the next day it is due again; the log is old now and its run is over.
        assert_eq!(clean_when_due(runs, now + CLEAN_EVERY / 2), None);
        let quiet = running.path().to_path_buf();
        running.finish(&Safe::default(), &end());
        drop(running);
        // The clean-up below removes it; before, it is a log like any other.
        assert_eq!(lives(&mut HashSet::new()).len(), 0);
        File::options()
            .append(true)
            .open(&quiet)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let next = clean_when_due(runs, now + CLEAN_EVERY).unwrap();
        assert_eq!((next.logs, quiet.try_exists().unwrap()), (1, false));
    }

    /// The log is there, only what it leads to is not: `exists()` follows a link and says no to both, and the record went.
    #[cfg(unix)]
    #[test]
    fn a_record_stays_while_its_log_is_there_whatever_can_be_read_of_it() {
        let d = tempfile::tempdir().unwrap();
        let folder = d.path().join("A");
        let log = |name: &str| folder.join(format!("20261101T000000.000Z-{name}.log"));
        for name in ["nowhere", "itself", "gone"] {
            std::fs::create_dir_all(record_of(&log(name)).join("r-1")).unwrap();
        }
        std::os::unix::fs::symlink("not-there", log("nowhere")).unwrap();
        std::os::unix::fs::symlink(log("itself"), log("itself")).unwrap();
        // clock: data — the time of day the sweep is told
        clean(d.path(), SystemTime::now());
        let left =
            ["nowhere", "itself", "gone"].map(|name| record_of(&log(name)).try_exists().unwrap());
        assert_eq!(left, [true, true, false]);
    }

    /// A record goes only when the system says that its log is not there, on every system: any other answer keeps it, and the log is named.
    #[test]
    fn a_record_goes_only_when_its_log_is_known_to_be_gone() {
        use std::io::ErrorKind::{NotFound, PermissionDenied, TimedOut};
        type Look = fn(&Path) -> std::io::Result<()>;
        let looks: [(&str, Look, bool, bool); 4] = [
            ("there", |_| Ok(()), true, false),
            (
                "no permission",
                |_| Err(PermissionDenied.into()),
                true,
                true,
            ),
            ("timed out", |_| Err(TimedOut.into()), true, true),
            ("not found", |_| Err(NotFound.into()), false, false),
        ];
        for (what, look, stays, named) in looks {
            let d = tempfile::tempdir().unwrap();
            let log = d.path().join("A").join("20261101T000000.000Z-x.log");
            std::fs::create_dir_all(record_of(&log).join("r-1")).unwrap();
            // clock: data — the time of day the sweep is told
            let said = clean_by(d.path(), SystemTime::now(), look);
            assert_eq!(
                record_of(&log).join("r-1").try_exists().unwrap(),
                stays,
                "{what}"
            );
            let failed: Vec<&Path> = said.failed.iter().map(|(p, _)| p.as_path()).collect();
            assert_eq!(failed == [log.as_path()], named, "{what}: {failed:?}");
            assert_eq!(failed.is_empty(), !named, "{what}: {failed:?}");
        }
    }

    /// A clean-up that cannot even ask whether it is due looked like one that is not due, day after day.
    #[test]
    fn a_clean_up_that_cannot_look_says_so() {
        let d = tempfile::tempdir().unwrap();
        // clock: data — the time of day the sweep is told
        let now = SystemTime::now();
        assert_eq!(
            clean_when_due(&d.path().join("none"), now),
            None,
            "no folder, no logs"
        );
        std::fs::create_dir(d.path().join(LAST_CLEAN)).unwrap();
        let said = clean_when_due(d.path(), now).unwrap();
        assert_eq!(said.failed.len(), 1, "{said:?}");
        assert_eq!(said.failed[0].0, d.path().join(LAST_CLEAN));
        // A file stands where the folder of the logs should be.
        let file = d.path().join("taken");
        std::fs::write(&file, "").unwrap();
        assert_eq!(clean(&file, now).failed.len(), 1);
    }

    #[test]
    fn the_troubleshooting_logs_old_days_go_and_nothing_else_does() {
        let d = tempfile::tempdir().unwrap();
        let now = SystemTime::now();
        for (name, age) in [
            // clock: data — the age a file is given
            ("run.2026-11-01.log", MAX_AGE + Duration::from_secs(60)),
            ("run.2026-12-23.log", MAX_AGE / 2),
            ("other.2026-11-01.log", MAX_AGE * 2),
            ("run.notes.log", MAX_AGE * 2),
        ] {
            std::fs::write(d.path().join(name), "x").unwrap();
            set_modified(&d.path().join(name), now - age).unwrap();
        }
        let mut out = Cleaned::default();
        clean_own_logs(d.path(), now, &mut out);
        assert_eq!((out.logs, files(d.path()).unwrap().len()), (1, 3));
        assert!(!d.path().join("run.2026-11-01.log").try_exists().unwrap());
    }

    /// A link leads out of the folder, and a folder that only looks like a record is somebody else's.
    #[test]
    fn the_clean_up_follows_no_link_and_takes_no_other_folder() {
        let (d, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let now = SystemTime::now();
        // clock: data — the age a file is given
        let old = now - MAX_AGE - Duration::from_secs(60);
        let name = "20261101T000000.000Z-x.log";
        let put = |path: PathBuf| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "x").unwrap();
            set_modified(&path, old).unwrap();
            path
        };
        let agent = d.path().join("agent");
        let mut stays = vec![
            put(agent.join("20261101T000000.000Z-z.data").join("mine")),
            put(agent.join("below").join(name)),
            put(outside.path().join(name)),
        ];
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink(outside.path(), d.path().join("linked")).unwrap();
            symlink(&stays[2], agent.join(name)).unwrap();
            stays.push(agent.join(name));
        }
        let gone = put(agent.join("20261101T000000.000Z-y.log"));
        let want = Cleaned {
            logs: 1,
            ..Cleaned::default()
        };
        assert_eq!(clean(d.path(), now), want);
        assert!(!gone.try_exists().unwrap());
        for path in &mut stays {
            assert!(path.symlink_metadata().is_ok(), "{}", path.display());
        }
    }
}
