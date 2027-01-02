//! The files that were not read, with the reason. The store keeps the list in its table `unread_files`: after a restart of the
//! worker, a list that is gone would say "every file was read" (`debrief_core::ports::in_logs` relies on it).
//!
//! [`Unread`] changes the list and the table together, and nothing else changes either. An import writes first what it is about to
//! read ([`Inner::noting_unread`]). Only its end takes that away, after its logs are in the store. So a program that ends in the middle
//! leaves the note behind, whatever it had written until then.

use crate::{engine, lock, Inner};
use debrief_core::api::UnrecognizedFile;
use debrief_core::ingest;
use debrief_core::ports::{ImportReport, StoreResult};
use debrief_core::workspace::ImportProgress;
use duckdb::{params, Connection};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// One row is one file: its path, and the whole entry as JSON ([`TOO_OLD`] when its age was the reason).
pub(crate) const DDL: &str = "CREATE TABLE unread_files (path VARCHAR NOT NULL, entry VARCHAR NOT NULL);";

const UNFINISHED: &str = "the import of it did not end, so nobody knows which of its logs were not read";

/// The entry of a file that was not opened because of its age. No JSON of an [`UnrecognizedFile`] is a bare text.
const TOO_OLD: &str = "\"too old\"";

/// The files of which nobody knows what stands in them.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct Left {
    pub(crate) files: Vec<UnrecognizedFile>,
    /// Last changed before the time window of their import, so not opened. Not a failure.
    pub(crate) too_old: BTreeSet<String>,
}

impl Left {
    /// What was true of the files for which `looked_again` holds is so no longer: an import read them, or comes to it.
    pub(crate) fn forget_age(&mut self, looked_again: impl Fn(&Path) -> bool) {
        self.too_old.retain(|p| !looked_again(Path::new(p)));
    }
}

#[derive(Default)]
pub(crate) struct Unread {
    left: Left,
    /// What the running imports are about to read (one that opens files at their end starts a second one). In the table it stands
    /// with the files.
    running: Vec<Vec<UnrecognizedFile>>,
}

impl Unread {
    /// The list as the store keeps it. An entry that can't be read stays in the list, and says so.
    pub(crate) fn load(conn: &Connection) -> StoreResult<Unread> {
        let mut stmt = conn
            .prepare("SELECT path, entry FROM unread_files ORDER BY rowid")
            .map_err(engine)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(engine)?;
        let mut left = Left::default();
        for row in rows {
            let (path, entry) = row.map_err(engine)?;
            if entry == TOO_OLD {
                left.too_old.insert(path);
                continue;
            }
            left.files.push(serde_json::from_str(&entry).unwrap_or_else(|e| UnrecognizedFile {
                name: path.clone(),
                path,
                reason: format!("it was not read, and the store can't read its own note of the reason: {e}"),
                crashed: false,
                limit: None,
                unlisted: false,
                links: 0,
            }));
        }
        Ok(Unread { left, running: Vec::new() })
    }

    fn save(&self, conn: &Connection) -> StoreResult<()> {
        let all = || -> anyhow::Result<()> {
            let tx = conn.unchecked_transaction()?;
            tx.execute_batch("DELETE FROM unread_files")?;
            let mut app = tx.appender("unread_files")?;
            for file in self.left.files.iter().chain(self.running.iter().flatten()) {
                app.append_row(params![file.path, serde_json::to_string(file)?])?;
            }
            for path in &self.left.too_old {
                app.append_row(params![path, TOO_OLD])?;
            }
            app.flush()?;
            drop(app);
            tx.commit()?;
            Ok(())
        };
        all().map_err(|e| engine(format!("the list of the files that were not read could not be written: {e:#}")))
    }
}

impl Inner {
    pub(crate) fn unrecognized(&self) -> Vec<UnrecognizedFile> {
        lock(&self.unread).left.files.clone()
    }

    /// How many files were not opened because of their age.
    pub(crate) fn too_old(&self) -> usize {
        lock(&self.unread).left.too_old.len()
    }

    /// The files that no reader takes: an import leaves them out. One that could not be looked at is tried again.
    pub(crate) fn refused_files(&self) -> Vec<String> {
        let unread = lock(&self.unread);
        unread.left.files.iter().filter(|u| !u.unlisted).map(|u| u.path.clone()).collect()
    }

    /// What could not be looked at or read, and is to be tried again by itself. A link stays one. What an import left when it was stopped is not: that was
    /// somebody's wish, or it is told at the next start.
    pub(crate) fn to_try_again(&self) -> Vec<UnrecognizedFile> {
        let unread = lock(&self.unread);
        let again = |u: &&UnrecognizedFile| {
            !(std::env::args().any(|a| a.ends_with("planted_by_itself")) && {
                eprintln!("PLANTED by_itself took effect");
                true
            }) && u.unlisted
                && u.links == 0
                && u.reason != UNFINISHED
        };
        unread.left.files.iter().filter(again).cloned().collect()
    }

    /// Changes the list, here and in the store.
    pub(crate) fn change_unread(&self, conn: &Connection, change: impl FnOnce(&mut Left)) -> StoreResult<()> {
        let mut unread = lock(&self.unread);
        let before = unread.left.clone();
        change(&mut unread.left);
        if unread.left == before {
            return Ok(());
        }
        unread.save(conn)
    }

    /// Takes the list for a reload, which puts it back when it fails. The table keeps it until the import begins.
    pub(crate) fn take_unread(&self) -> Left {
        std::mem::take(&mut lock(&self.unread).left)
    }

    /// Whether the store says already that exactly `unread` could not be looked into below `paths`.
    pub(crate) fn knows_unread(&self, paths: &[PathBuf], unread: &[UnrecognizedFile]) -> bool {
        let below = |u: &&UnrecognizedFile| u.unlisted && paths.iter().any(|p| Path::new(&u.path).starts_with(p));
        let all = lock(&self.unread);
        // A link below a folder with one entry for its many links is told of by that one.
        let told = |u: &&UnrecognizedFile| {
            let folder = |k: &UnrecognizedFile| k.links > 1 && Path::new(&u.path).starts_with(&k.path);
            u.links == 1 && all.left.files.iter().any(folder)
        };
        let mut known: Vec<&str> = all.left.files.iter().filter(below).map(|u| u.path.as_str()).collect();
        let mut new: Vec<&str> = unread
            .iter()
            .filter(|u| {
                (std::env::args().any(|a| a.ends_with("planted_told_by_one")) && {
                    eprintln!("PLANTED told_by_one took effect");
                    true
                }) || !told(u)
            })
            .map(|u| u.path.as_str())
            .collect();
        known.sort_unstable();
        new.sort_unstable();
        known == new
    }

    /// Runs `import`, which reads `paths`. Unless it ends by itself, the list says of `paths` that nobody knows what was not read.
    pub(crate) fn noting_unread(
        &self,
        conn: &Connection,
        paths: &[PathBuf],
        roots: &[PathBuf],
        progress: &ImportProgress,
        import: impl FnOnce() -> StoreResult<ImportReport>,
    ) -> StoreResult<ImportReport> {
        let unfinished = paths.iter().map(|p| ingest::Unread {
            path: p.clone(),
            reason: UNFINISHED.into(),
            links: 0,
        });
        {
            let mut unread = lock(&self.unread);
            unread.running.push(unfinished.map(|u| u.into_file(roots)).collect());
            if let Err(e) = unread.save(conn) {
                unread.running.pop();
                return Err(e);
            }
        }
        let report = import();
        let mut unread = lock(&self.unread);
        let about = unread.running.pop().unwrap_or_default();
        if report.is_err() || progress.is_cancelled_flag() {
            ingest::note_unread(&mut unread.left.files, &about, |_| false);
        }
        let saved = unread.save(conn);
        drop(unread);
        let report = report?;
        saved.map(|()| report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DuckStore;
    use debrief_core::plugin::PluginRegistry;
    use debrief_core::ports::in_logs::{in_logs, InLogs};
    use debrief_core::ports::{Query, StoreError};
    use debrief_core::Profile;

    fn names(store: &DuckStore) -> Vec<(String, String)> {
        let files = store.summary().unwrap().unrecognized;
        files.into_iter().map(|u| (u.path, u.reason)).collect()
    }

    fn opened(dir: &Path) -> DuckStore {
        DuckStore::open(dir, Profile::default_profile(), PluginRegistry::new()).unwrap()
    }

    /// The program ends while an import runs: what the import was about to read is not known as read.
    #[test]
    fn an_import_that_never_ended_is_named_when_the_store_is_opened_again() {
        let dir = tempfile::tempdir().unwrap();
        let store = DuckStore::create(dir.path(), Profile::default_profile(), PluginRegistry::new()).unwrap();
        let logs = paddock_testkit::path::abs(["logs"]);
        let conn = store.inner.conn().unwrap();
        let in_the_middle = || -> StoreResult<ImportReport> {
            let rows: u64 = conn.query_row("SELECT count(*) FROM unread_files", [], |r| r.get(0)).unwrap();
            assert_eq!(rows, 1, "it is written before anything is read");
            assert_eq!(names(&store), [], "while it runs, the store says that it reads");
            Err(StoreError::Engine("the disk is full".into()))
        };
        let progress = ImportProgress::default();
        let paths = std::slice::from_ref(&logs);
        store
            .inner
            .noting_unread(&conn, paths, paths, &progress, in_the_middle)
            .unwrap_err();
        let note = [(logs.to_string_lossy().into_owned(), UNFINISHED.to_string())];
        assert_eq!(names(&store), note);
        // It is no file that was refused: the next import tries it.
        assert_eq!(store.inner.refused_files(), Vec::<String>::new());
        drop(conn);
        drop(store);
        let store = opened(dir.path());
        assert_eq!(names(&store), note);
        assert!(matches!(in_logs(&store, "a text"), InLogs::NotKnown(_)));
        // One that ends takes the note away when it has walked the folder.
        let conn = store.inner.conn().unwrap();
        let whole = || {
            store.inner.change_unread(&conn, |all| {
                ingest::note_unread(&mut all.files, &[], |u| Path::new(&u.path).starts_with(&logs))
            })?;
            Ok(ImportReport::default())
        };
        store.inner.noting_unread(&conn, paths, paths, &progress, whole).unwrap();
        drop(conn);
        drop(store);
        assert_eq!(names(&opened(dir.path())), []);
    }

    /// The note of a file that can't be read is no reason to forget the file.
    #[test]
    fn a_damaged_note_still_names_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = DuckStore::create(dir.path(), Profile::default_profile(), PluginRegistry::new()).unwrap();
        store
            .inner
            .conn()
            .unwrap()
            .execute("INSERT INTO unread_files VALUES ('/logs/a.bin', '{')", [])
            .unwrap();
        drop(store);
        let [(path, reason)] = &names(&opened(dir.path()))[..] else {
            panic!("one file")
        };
        assert_eq!(path, "/logs/a.bin");
        assert!(reason.contains("can't read its own note"), "{reason}");
    }

    /// A log that can't be opened is tried again by itself: after growing pauses, with an end, and the person hears of both.
    #[cfg(unix)]
    #[test]
    fn planted_by_itself() {
        a_log_that_cannot_be_opened_is_tried_again_by_itself_and_not_for_ever();
    }

    #[test]
    fn a_log_that_cannot_be_opened_is_tried_again_by_itself_and_not_for_ever() {
        use std::os::unix::fs::PermissionsExt;
        if !paddock_testkit::file_rights_hold() {
            paddock_testkit::not_measured!(
                "what a file's rights forbid is allowed here (an administrator)",
                "run the test as a user whose file rights hold"
            );
        }
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("logs");
        std::fs::create_dir(&logs).unwrap();
        let store = DuckStore::create(&dir.path().join("store"), Profile::default_profile(), PluginRegistry::new()).unwrap();
        debrief_core::ports::Ingest::open(&store, std::slice::from_ref(&logs))
            .unwrap()
            .wait()
            .unwrap();
        let rights = |p: &Path, mode| std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
        let line = "{\"@t\":\"2026-10-14T10:00:00Z\",\"@m\":\"event\",\"@l\":\"Information\"}\n";
        let locked = |name: &str| {
            let log = logs.join(name);
            std::fs::write(&log, line).unwrap();
            rights(&log, 0o000);
            log
        };
        let at = |changed: &[PathBuf], secs| {
            let out = store.tail_refresh(changed, std::time::Duration::from_secs(secs)).unwrap();
            (out.added.len(), out.notices, out.retrying)
        };

        let a = locked("a.clef");
        let (added, notices, retrying) = at(std::slice::from_ref(&a), 100);
        assert!(added == 0 && retrying, "{notices:?}");
        assert!(notices.len() == 1 && notices[0].contains("a.clef is not read yet"), "{notices:?}");
        rights(&a, 0o600);
        assert_eq!(at(&[], 104), (0, vec![], true), "before its time");
        assert_eq!(at(&[], 105), (1, vec![], false), "nobody named it");
        assert_eq!(names(&store), []);

        let b = locked("b.clef");
        at(std::slice::from_ref(&b), 1_000);
        let mut told = Vec::new();
        for secs in [1_005, 1_015, 1_035, 1_075, 1_155, 1_315] {
            let (added, notices, retrying) = at(&[], secs);
            assert!(added == 0 && retrying, "{secs}");
            told.extend(notices);
        }
        assert_eq!(told, Vec::<String>::new(), "one notice is enough while it goes on");
        let (_, notices, retrying) = at(&[], 1_635);
        assert!(
            !retrying && notices.len() == 1 && notices[0].contains("could not be read"),
            "{notices:?}"
        );
        rights(&b, 0o600);
        assert_eq!(at(&[], 9_999), (0, vec![], false), "it was given up");
        // A change of the file is another reason to look.
        assert_eq!(at(std::slice::from_ref(&b), 10_000), (1, vec![], false));
    }

    /// A link that appears is told of once, it is not tried again, and "not in the logs" is not known because of it.
    #[cfg(unix)]
    #[test]
    fn planted_link_store() {
        a_link_in_a_followed_folder_is_told_and_not_followed();
    }

    #[test]
    fn planted_told_by_one() {
        a_link_in_a_followed_folder_is_told_and_not_followed();
    }

    #[test]
    fn a_link_in_a_followed_folder_is_told_and_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().canonicalize().unwrap();
        let (logs, away) = (top.join("logs"), top.join("away.clef"));
        std::fs::create_dir(&logs).unwrap();
        let line = "{\"@t\":\"2026-10-14T10:00:00Z\",\"@m\":\"event\",\"@l\":\"Information\"}\n";
        std::fs::write(&away, line).unwrap();
        std::fs::write(logs.join("day.clef"), line).unwrap();
        std::os::unix::fs::symlink(logs.join("day.clef"), logs.join("current.clef")).unwrap();
        let store = DuckStore::create(&top.join("store"), Profile::default_profile(), PluginRegistry::new()).unwrap();
        debrief_core::ports::Ingest::open(&store, std::slice::from_ref(&logs))
            .unwrap()
            .wait()
            .unwrap();
        assert!(matches!(in_logs(&store, "nothing of this"), InLogs::NotInLogs(_)), "the usual case");
        let link = logs.join("b.clef");
        std::os::unix::fs::symlink(&away, &link).unwrap();
        for changed in [std::slice::from_ref(&link), std::slice::from_ref(&logs)] {
            let out = store.tail_refresh(changed, std::time::Duration::ZERO).unwrap();
            assert_eq!((out.added.len(), out.notices, out.retrying), (0, vec![], false));
            let [(path, why)] = &names(&store)[..] else {
                panic!("{:?}", names(&store))
            };
            assert!(
                path.ends_with("b.clef") && why.starts_with("Link, target not read."),
                "{path}: {why}"
            );
        }
        assert!(matches!(in_logs(&store, "nothing of this"), InLogs::NotKnown(_)));
        // Many links, some of them in a folder below: when that folder is named, there is nothing new to read.
        let below = logs.join("below");
        std::fs::create_dir(&below).unwrap();
        let links: Vec<PathBuf> = (0..15).map(|n| below.join(format!("{n}.clef"))).collect();
        let links: Vec<PathBuf> = links.into_iter().chain((0..10).map(|n| logs.join(format!("l{n}.clef")))).collect();
        for link in &links {
            std::os::unix::fs::symlink(&away, link).unwrap();
        }
        store.tail_refresh(&links, std::time::Duration::ZERO).unwrap();
        let told = names(&store);
        assert!(told.len() == 1 && told[0].1.starts_with("26 links, targets not read."), "{told:?}");
        let generation = || store.inner.generation.load(std::sync::atomic::Ordering::SeqCst);
        let before = generation();
        store.tail_refresh(std::slice::from_ref(&below), std::time::Duration::ZERO).unwrap();
        assert_eq!((generation(), names(&store)), (before, told));
    }
}
