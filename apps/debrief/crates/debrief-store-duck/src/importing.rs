//! Who holds the store for an import, and that import's progress and Cancel. Both come into being here, together, and nowhere else:
//! a Cancel for one import can't reach another one, and nobody clears it.

use crate::{lock, Inner};
use debrief_core::ports::{ImportReport, ImportSession, StoreError, StoreResult};
use debrief_core::workspace::ImportProgress;
use std::sync::atomic::Ordering;
use std::sync::Arc;

/// The store is taken by an import, until this is dropped, however the import ends.
pub(crate) struct Importing {
    inner: Arc<Inner>,
    progress: Arc<ImportProgress>,
}

impl Importing {
    /// A bulk import (open, reload, open at the end): it also sets `bulk_import`, for which the index writer gives its
    /// heaps back (an import's memory budget and the writer's never add up).
    pub(crate) fn bulk(inner: &Arc<Inner>) -> StoreResult<Importing> {
        let importing = Importing::take(inner, "an import is running; wait for it or cancel it")?;
        inner.bulk_import.store(true, Ordering::SeqCst);
        Ok(importing)
    }

    /// A live refresh: it holds the store for a moment only.
    pub(crate) fn live(inner: &Arc<Inner>) -> StoreResult<Importing> {
        Importing::take(inner, "an import is running; live tail reads the changes afterwards")
    }

    fn take(inner: &Arc<Inner>, busy: &str) -> StoreResult<Importing> {
        // Held until the new one stands there: whoever sees that an import runs can't get the progress of the one before.
        let old_order = std::env::args().any(|a| a.ends_with("planted_a_cancel_while_a_changed_file_still_waits_to_be_replaced_is_heard"));
        let mut current = if old_order { None } else { Some(lock(&inner.progress)) };
        if inner.importing.swap(true, Ordering::SeqCst) {
            return Err(StoreError::Busy(busy.into()));
        }
        if old_order || std::env::args().any(|a| a.ends_with("paused_a_cancel_while_a_changed_file_still_waits_to_be_replaced_is_heard")) {
            println!("PLANTED: a pause, old order {old_order}");
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        let mut current = current.take().unwrap_or_else(|| lock(&inner.progress));
        let progress = Arc::<ImportProgress>::default();
        *current = progress.clone();
        drop(current);
        Ok(Importing {
            inner: inner.clone(),
            progress,
        })
    }

    pub(crate) fn progress(&self) -> &ImportProgress {
        &self.progress
    }

    /// Runs `work` as the session of this import, which ends with it.
    pub(crate) fn run(
        self,
        work: impl FnOnce(&Inner, &ImportProgress) -> StoreResult<ImportReport> + Send + 'static,
    ) -> StoreResult<ImportSession> {
        ImportSession::spawn(self.progress.clone(), move |progress| work(&self.inner, progress))
    }
}

impl Drop for Importing {
    fn drop(&mut self) {
        self.inner.bulk_import.store(false, Ordering::SeqCst);
        self.inner.importing.store(false, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::maintain_tests::Dir;
    use crate::DuckStore;
    use debrief_core::api::WorkspaceState;
    use debrief_core::batch::SourceId;
    use debrief_core::ports::{Ingest, Profiles, Query, Tail};
    use debrief_core::{PluginRegistry, Profile};

    /// A store that has read two logs, and the folder they are in.
    fn with_two_logs(dir: &Dir) -> (DuckStore, std::path::PathBuf) {
        let logs = dir.0.join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        for name in ["a", "b"] {
            std::fs::write(logs.join(format!("{name}.log")), format!("2026-10-14 10:00:00 INFO {name}\n")).unwrap();
        }
        let store = DuckStore::create(&dir.0.join("store"), Profile::default_profile(), PluginRegistry::new()).unwrap();
        store.open(std::slice::from_ref(&logs)).unwrap().wait().unwrap();
        assert_eq!(ids(&store).len(), 2);
        (store, logs)
    }

    /// The ids of the sources (what notes are kept by) and their file names.
    fn ids(store: &DuckStore) -> Vec<(u32, String)> {
        let name = |path: String| std::path::Path::new(&path).file_name().unwrap().to_string_lossy().into_owned();
        store.source_ids().unwrap().into_iter().map(|(id, path)| (id, name(path))).collect()
    }

    fn id_of(ids: &[(u32, String)], name: &str) -> Option<u32> {
        ids.iter().find(|(_, n)| n == name).map(|(id, _)| *id)
    }

    /// Notes are kept by the id of a source. The reload after the Cancel looks for the renamed file, and has to find it.
    #[test]
    fn a_renamed_file_keeps_its_id_after_an_import_that_was_cancelled() {
        let dir = Dir::new("rename-after-cancel");
        let (store, logs) = with_two_logs(&dir);
        let before = ids(&store);
        store.progress().cancel();
        std::fs::rename(logs.join("b.log"), logs.join("renamed.log")).unwrap();
        store.reload().unwrap().wait().unwrap();
        let after = ids(&store);
        assert_eq!(id_of(&after, "renamed.log"), id_of(&before, "b.log"), "{before:?} -> {after:?}");
    }

    #[test]
    fn a_file_is_opened_at_its_end_after_an_import_that_was_cancelled() {
        let dir = Dir::new("at-end-after-cancel");
        let (store, _) = with_two_logs(&dir);
        store.progress().cancel();
        let more = dir.0.join("more.log");
        std::fs::write(&more, "2026-10-14 10:00:00 INFO more\n").unwrap();
        let report = store.open_at_end(std::slice::from_ref(&more)).unwrap().wait().unwrap();
        assert_eq!((report.sources.len(), report.unrecognized.len()), (1, 0), "{report:?}");
    }

    /// A reload first puts the events aside and looks for renamed files. It waits here for the lock until the Cancel has come.
    #[test]
    fn a_cancel_while_a_reload_still_looks_for_files_keeps_what_was_there() {
        let dir = Dir::new("cancel-while-looking");
        let (store, logs) = with_two_logs(&dir);
        let before = ids(&store);
        std::fs::rename(logs.join("b.log"), logs.join("renamed.log")).unwrap();
        let writing = lock(&store.inner.write_lock);
        let session = store.reload().unwrap();
        session.cancel();
        drop(writing);
        session.wait().unwrap();
        assert_eq!(ids(&store), before);
    }

    /// Calls `begin` while another part writes to the store. It has to take the store before it waits for that, so that a Cancel in
    /// this time (a window that closes) reaches it.
    #[track_caller]
    fn cancelled_while_it_waits_to_write(store: &DuckStore, begin: impl FnOnce() -> StoreResult<ImportSession> + Send) -> ImportReport {
        std::thread::scope(|s| {
            let writing = lock(&store.inner.write_lock);
            let begun = s.spawn(begin);
            let taken = paddock_testkit::poll_for(paddock_testkit::HANG_GUARD, || store.inner.is_importing().then_some(()));
            store.progress().cancel();
            drop(writing);
            let report = begun.join().unwrap().unwrap().wait().unwrap();
            assert!(
                taken.is_some(),
                "it waited to write before it took the store, and read {} events",
                report.events
            );
            report
        })
    }

    #[test]
    fn paused_a_cancel_while_a_changed_file_still_waits_to_be_replaced_is_heard() {
        a_cancel_while_a_changed_file_still_waits_to_be_replaced_is_heard();
    }

    #[test]
    fn planted_a_cancel_while_a_changed_file_still_waits_to_be_replaced_is_heard() {
        a_cancel_while_a_changed_file_still_waits_to_be_replaced_is_heard();
    }

    #[test]
    fn a_cancel_while_a_changed_file_still_waits_to_be_replaced_is_heard() {
        let dir = Dir::new("cancel-before-refresh");
        let (store, logs) = with_two_logs(&dir);
        let report = cancelled_while_it_waits_to_write(&store, || store.refresh(&[logs.join("b.log")]));
        assert_eq!(report.events, 0, "{report:?}");
    }

    #[test]
    fn a_cancel_while_a_restore_still_waits_to_empty_the_store_is_heard() {
        let dir = Dir::new("cancel-before-restore");
        let (store, logs) = with_two_logs(&dir);
        let state = WorkspaceState {
            roots: vec![logs.to_string_lossy().into_owned()],
            ..WorkspaceState::default()
        };
        let report = cancelled_while_it_waits_to_write(&store, || store.restore(&state));
        assert_eq!(report.events, 0, "{report:?}");
    }

    #[test]
    fn a_profile_stays_as_it_was_when_another_import_has_the_store() {
        let dir = Dir::new("profile-while-importing");
        let (store, _) = with_two_logs(&dir);
        let before = store.active_profile().unwrap();
        let other = before.with_override("[[extract]]\nname = \"n\"\nregex = '(?P<n>\\d+)'").unwrap();
        let _importing = Importing::bulk(&store.inner).unwrap();
        assert!(matches!(store.set_profile(other), Err(StoreError::Busy(_))));
        assert_eq!(store.active_profile().unwrap().extract.len(), before.extract.len());
    }

    #[test]
    fn encoding_a_choice_for_a_log_stays_as_it_was_when_another_import_has_the_store() {
        a_choice_for_a_log_stays_as_it_was_when_another_import_has_the_store();
    }

    #[test]
    fn parser_a_choice_for_a_log_stays_as_it_was_when_another_import_has_the_store() {
        a_choice_for_a_log_stays_as_it_was_when_another_import_has_the_store();
    }

    #[test]
    fn a_choice_for_a_log_stays_as_it_was_when_another_import_has_the_store() {
        let dir = Dir::new("choice-while-importing");
        let (store, _) = with_two_logs(&dir);
        let source = store.summary().unwrap().sources.remove(0);
        let _importing = Importing::bulk(&store.inner).unwrap();
        assert!(matches!(
            store.assign_parser(SourceId(source.id), Some("generic")),
            Err(StoreError::Busy(_))
        ));
        assert!(matches!(
            store.set_source_encoding(SourceId(source.id), Some("windows-1252")),
            Err(StoreError::Busy(_))
        ));
        assert_eq!(store.inner.parser_set().override_of(&source.path), None);
        assert_eq!(store.summary().unwrap().sources[0].encoding, source.encoding);
    }

    #[test]
    fn a_cancel_before_the_first_step_of_an_import_is_heard() {
        let dir = Dir::new("cancel-at-once");
        let (store, _) = with_two_logs(&dir);
        let more = dir.0.join("more.log");
        std::fs::write(&more, "2026-10-14 10:00:00 INFO more\n").unwrap();
        let importing = Importing::bulk(&store.inner).unwrap();
        store.progress().cancel();
        let report = importing
            .run(move |inner, progress| inner.import(&[more], progress))
            .unwrap()
            .wait()
            .unwrap();
        assert_eq!((report.events, ids(&store).len()), (0, 2), "{report:?}");
        assert!(store.progress().is_cancelled_flag());
    }
}
