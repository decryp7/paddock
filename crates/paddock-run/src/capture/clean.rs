//! Takes logs away that nobody has written to for long.

use super::names::{files, folders_in, is_day_log, is_run_log};
use paddock_env::held_lock::{HeldLock, Mode};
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

/// [`clean`], when the last one ended a day ago or longer and none is under way. One that is cut short is done again by the next run.
pub fn clean_when_due(runs: &Path, now: SystemTime) -> Option<Cleaned> {
    let mark = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(runs.join(LAST_CLEAN));
    // Read only once it is held: until then another one may be cleaning up.
    let held = HeldLock::try_lock(mark.ok()?, Mode::Exclusive).ok()??;
    let mark = held.file().metadata().ok()?;
    let last = mark.modified().ok()?;
    if mark.len() > 0 && now.duration_since(last).is_ok_and(|d| d < CLEAN_EVERY) {
        return None;
    }
    let out = clean(runs, now);
    // Its content only tells a new file from one a clean-up has ended with; the time is what counts.
    let _ = (&mut held.file()).write_all(b"cleaned\n");
    let _ = held.file().set_modified(now);
    Some(out)
}

/// Removes every log last written before `now` minus [`MAX_AGE`], and each folder that holds nothing any more: one a log was
/// taken out of, or that nobody has changed for a day. Only names of a log's shape are
/// touched, and never the log of a run that still lives.
pub fn clean(runs: &Path, now: SystemTime) -> Cleaned {
    let mut out = Cleaned::default();
    let (Some(before), Some(yesterday)) = (now.checked_sub(MAX_AGE), now.checked_sub(CLEAN_EVERY))
    else {
        return out;
    };
    for folder in folders_in(runs) {
        // Somebody may have made it just now, to write into it. Read before anything is taken out of it.
        let mut ours = unchanged_since(&folder, yesterday);
        ours |= clean_folder(
            &folder,
            |name| is_run_log(name) || is_day_log(name),
            before,
            &mut out,
        );
        // The record of a run goes when its log is gone, also when an earlier clean-up was cut short between the two.
        for record in folders_in(&folder) {
            let log = record.with_extension("log");
            let name = log
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            if record.extension().is_some_and(|e| e == "record")
                && is_run_log(&name)
                && !log.exists()
                && let Err(e) = std::fs::remove_dir_all(&record)
            {
                out.failed.push((record, e.to_string()));
            }
        }
        // Refused while anything is in it. A run that is about to open its log there makes it again ([`RunLog::create`]).
        out.folders += u64::from(ours && std::fs::remove_dir(&folder).is_ok());
    }
    out
}

fn unchanged_since(path: &Path, then: SystemTime) -> bool {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .is_ok_and(|t| t < then)
}

/// Removes the logs of one folder last written before `before`, those whose name is `ours`; whether one went.
fn clean_folder(
    folder: &Path,
    ours: fn(&str) -> bool,
    before: SystemTime,
    out: &mut Cleaned,
) -> bool {
    let mut any = false;
    for (name, path) in files(folder) {
        if !ours(&name) || !unchanged_since(&path, before) {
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
        assert!(gone.iter().all(|p| !p.exists()));
        assert!(!record_of(&gone[0]).exists() && record_of(&stays[0]).exists());
        assert!(stays.iter().all(|p| p.exists()) && running.path().exists());
        assert!(
            fresh.exists(),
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
        assert_eq!((next.logs, quiet.exists()), (1, false));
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
        assert_eq!((out.logs, files(d.path()).len()), (1, 3));
        assert!(!d.path().join("run.2026-11-01.log").exists());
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
        assert!(!gone.exists());
        for path in &mut stays {
            assert!(path.symlink_metadata().is_ok(), "{}", path.display());
        }
    }
}
