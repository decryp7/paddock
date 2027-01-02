//! Which store folders are open in this process. A second database on one folder would write over the first, so each folder has one
//! store: whoever opens a store or makes one takes the folder here first. The list ends with the process, so a crash blocks no folder;
//! another process is kept out by the lock on the database file.

use crate::Inner;
use debrief_core::ports::{StoreError, StoreResult};
use debrief_core::wait_log;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

/// How long an open waits at most for the store before it to close. The wait ends when that store is closed; this is for a closing that
/// hangs. It is a time, because the progress of the process says nothing about one closing: the other stores go on. Its end only refuses
/// the open and deletes nothing. Shorter than the time that Debrief waits for the store worker's answer, so that the reason arrives.
pub(crate) const LONGEST_CLOSING: Duration = Duration::from_secs(60);

/// Folder (links resolved) -> its store. One that cannot be reached is being opened or closed.
static OPEN: Mutex<Option<HashMap<PathBuf, Weak<Inner>>>> = Mutex::new(None);
static GIVEN_BACK: Condvar = Condvar::new();

/// What stands in the list is whole at every moment, also when its holder panicked.
fn list() -> MutexGuard<'static, Option<HashMap<PathBuf, Weak<Inner>>>> {
    OPEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A folder that is one store's own. The store keeps it as its last field, so it is given back when the database is closed.
pub(crate) struct Claim {
    dir: PathBuf,
}

pub(crate) enum Folder {
    Free(Claim),
    Open(Arc<Inner>),
}

/// Takes the folder `dir`, or gives the store that is open in it. While that one is being opened or closed it waits, for `longest`.
pub(crate) fn take(dir: &Path, longest: Duration) -> StoreResult<Folder> {
    let dir = std::fs::canonicalize(dir)?;
    let mut open = list();
    // The loop below decides; this is only the wait. Nobody's `Arc` ends in here: that would give a folder back under the lock.
    let mut waiting = None;
    loop {
        match open.get_or_insert_default().get(&dir).map(Weak::upgrade) {
            None => {
                open.get_or_insert_default().insert(dir.clone(), Weak::new());
                return Ok(Folder::Free(Claim { dir }));
            }
            Some(Some(store)) => return Ok(Folder::Open(store)),
            Some(None) => {}
        }
        let (since, _watch) = waiting.get_or_insert_with(|| (std::time::Instant::now(), wait_log::watch("a store that is being closed")));
        let Some(left) = longest.checked_sub(since.elapsed()).filter(|left| !left.is_zero()) else {
            return Err(StoreError::Busy(
                "Debrief is still closing these logs. Wait a moment, then open them again.".into(),
            ));
        };
        #[cfg(test)]
        tests::WAITING.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        open = GIVEN_BACK.wait_timeout(open, left).unwrap_or_else(PoisonError::into_inner).0;
    }
}

impl Claim {
    /// From now on whoever takes the folder gets `store`.
    pub(crate) fn opened(&self, store: &Arc<Inner>) {
        list().get_or_insert_default().insert(self.dir.clone(), Arc::downgrade(store));
        GIVEN_BACK.notify_all();
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        list().get_or_insert_default().remove(&self.dir);
        GIVEN_BACK.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DuckStore;
    use debrief_core::{PluginRegistry, Profile};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// The opens that have begun to wait: whoever sees one and then gets the list knows that it waits.
    pub(super) static WAITING: AtomicUsize = AtomicUsize::new(0);

    fn free(dir: &Path, longest: Duration) -> StoreResult<Claim> {
        match take(dir, longest)? {
            Folder::Free(claim) => Ok(claim),
            Folder::Open(_) => panic!("no store is open here"),
        }
    }

    #[test]
    fn debrief_still_waits_when_a_closing_took_too_long() {
        assert!(LONGEST_CLOSING < debrief_store_client::client::worker_patience().stall);
    }

    /// The claim is held by hand, as by a store whose threads have not ended yet.
    #[test]
    fn a_folder_whose_store_is_being_closed_is_not_opened_a_second_time() {
        let tmp = tempfile::tempdir().unwrap();
        drop(DuckStore::create(tmp.path(), Profile::default_profile(), PluginRegistry::new()).unwrap());
        let closing = free(tmp.path(), LONGEST_CLOSING).unwrap();
        let refused = take(tmp.path(), Duration::ZERO).map(drop).unwrap_err();
        assert!(
            matches!(&refused, StoreError::Busy(why) if why.contains("still closing")),
            "{refused}"
        );
        // Its own time is far longer than this test's wait: only the end of the closing can wake it.
        let dir = tmp.path().to_path_buf();
        let waits = std::thread::spawn(move || take(&dir, LONGEST_CLOSING * 60).map(drop));
        paddock_testkit::wait_until("the open to wait", || WAITING.load(Ordering::SeqCst) > 0);
        drop(closing);
        paddock_testkit::wait_until("the open to go on when the closing has ended", || waits.is_finished());
        waits.join().unwrap().unwrap();
        DuckStore::open(tmp.path(), Profile::default_profile(), PluginRegistry::new()).unwrap();
    }

    #[test]
    fn a_store_that_does_not_open_and_one_that_ends_in_a_panic_give_their_folder_back() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join(crate::DB_FILE), "no database").unwrap();
        for _ in 0..2 {
            let failed = DuckStore::open(tmp.path(), Profile::default_profile(), PluginRegistry::new())
                .map(drop)
                .unwrap_err();
            assert!(!matches!(failed, StoreError::Busy(_)), "{failed}");
        }
        let ended = std::panic::catch_unwind(|| {
            let _closing = free(tmp.path(), Duration::ZERO).unwrap();
            panic!("the closing failed");
        });
        assert!(ended.is_err());
        drop(free(tmp.path(), Duration::ZERO).unwrap());
    }
}
