use crate::{SlotError, SlotId, SlotLocks};
use paddock_env::held_lock::{HeldLock, Mode};
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};

/// The slots over lock files in `<root>/slots/`. `sN.lock` carries the lock (never read or written, because Windows
/// locks block other handles' reads), `sN.owner` says who holds it, `sN.release` asks the holder to let go.
#[derive(Debug, Clone)]
pub struct FsLocks {
    dir: PathBuf,
    /// How long a holder waits to mark its slot live (see `try_lock`).
    live_grace: std::time::Duration,
}

/// A held slot: dropping it unlocks and closes both files ([`HeldLock`]: a program being spawned at that moment holds a copy of
/// the descriptors and would otherwise keep the slot held, user decision 747). `sN.live` goes first and `sN.lock` last: the
/// moment an acquirer can take `sN.lock`, the old holder's `sN.live` is already free, so the new holder never waits for a holder
/// that is still being dropped (the other order left a window the length of a descheduling, and a loaded Windows runner made it
/// 5 s: `LiveBusy`, run 11651).
#[derive(Debug)]
pub struct FsGuard {
    /// `sN.live`, locked exclusively for as long as the slot is held: what a status probe looks at.
    live: Option<HeldLock>,
    /// `sN.lock`; read on Unix to tell that the file is still the one held ([`FsGuard::lock_intact`]).
    #[cfg_attr(not(unix), allow(dead_code))]
    lock: Option<HeldLock>,
}

impl Drop for FsGuard {
    fn drop(&mut self) {
        self.end(|| ());
    }
}

impl FsGuard {
    /// Lets go of the slot: `sN.live` first, then `between`, then `sN.lock` (the one order, see the type). `between` is the seam a
    /// test looks through.
    fn end(&mut self, between: impl FnOnce()) {
        drop(self.live.take());
        between();
        drop(self.lock.take());
    }

    /// The lock file at `path` is still the file this guard holds (the same device and inode on Unix; elsewhere: it exists, since
    /// Windows does not delete an open file). An old job's cache cleanup that deleted the file leaves the holder with a lock on a
    /// file no one else can see, and a new holder would then take "the same" slot on a new file.
    pub fn lock_intact(&self, path: &Path) -> bool {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let Some(lock) = &self.lock else {
                return false;
            };
            match (lock.file().metadata(), std::fs::metadata(path)) {
                (Ok(held), Ok(now)) => held.dev() == now.dev() && held.ino() == now.ino(),
                _ => false,
            }
        }
        #[cfg(not(unix))]
        {
            path.exists()
        }
    }
}

/// Who holds a slot, as written next to its lock for `status`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerInfo {
    /// The job folder whose disappearance ends the hold.
    pub owner: PathBuf,
    /// The holder process.
    pub pid: u32,
    /// The holder's token: only a release that presents it is honoured.
    pub token: String,
}

/// The longest file name a job key becomes.
const LAST_KEY_MAX: usize = 120;

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> SlotError + '_ {
    move |source| SlotError::Io {
        path: path.to_path_buf(),
        source,
    }
}

impl FsLocks {
    /// Slots under `<root>/slots/`.
    pub fn new(root: impl AsRef<Path>) -> FsLocks {
        FsLocks {
            dir: root.as_ref().join("slots"),
            live_grace: crate::hold::ACQUIRE_GRACE,
        }
    }

    /// With another wait for a holder to mark its slot live (tests make it nothing).
    pub fn with_live_grace(mut self, grace: std::time::Duration) -> FsLocks {
        self.live_grace = grace;
        self
    }

    fn open(&self, path: &Path) -> Result<File, SlotError> {
        OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path)
            .map_err(io(path))
    }

    /// A status probe: `Some(lock)` when no holder has `sN.live`, with a shared lock on it that ends when it is dropped;
    /// `None` when a holder has it. It never touches `sN.lock`, the lock acquirers contend on, so a probe cannot make an acquirer
    /// skip a slot (a probe that stalls on a loaded machine got `ci slot acquire` refused, 1 run in 25 at load 85). A holder that
    /// is between taking `sN.lock` and `sN.live` looks free for that instant; it is a status, not an arbiter.
    fn live_probe(&self, id: SlotId) -> Result<Option<HeldLock>, SlotError> {
        std::fs::create_dir_all(&self.dir).map_err(io(&self.dir))?;
        let p = self.file(id, "live");
        let file = self.open(&p)?;
        HeldLock::try_lock(file, Mode::Shared).map_err(io(&p))
    }

    /// The path of slot `id`'s lock file.
    pub fn lock_file(&self, id: SlotId) -> PathBuf {
        self.file(id, "lock")
    }

    fn file(&self, id: SlotId, ext: &str) -> PathBuf {
        self.dir.join(format!("{id}.{ext}"))
    }

    /// Records the holder next to the lock.
    pub fn write_owner(&self, id: SlotId, info: &OwnerInfo) -> Result<(), SlotError> {
        let p = self.file(id, "owner");
        let text = format!(
            "pid={}\ntoken={}\nowner={}\n",
            info.pid,
            info.token,
            info.owner.display()
        );
        std::fs::write(&p, text).map_err(io(&p))
    }

    /// The recorded holder, if any (a missing or unreadable record is `None`: it is only information).
    pub fn read_owner(&self, id: SlotId) -> Option<OwnerInfo> {
        let text = std::fs::read_to_string(self.file(id, "owner")).ok()?;
        let field = |k: &str| {
            text.lines()
                .find_map(|l| l.strip_prefix(k).and_then(|v| v.strip_prefix('=')))
        };
        Some(OwnerInfo {
            pid: field("pid")?.parse().ok()?,
            token: field("token")?.to_string(),
            owner: PathBuf::from(field("owner")?),
        })
    }

    /// The file that records the slot a job of kind `key` held last, or `None` when `key` has nothing nameable in it. The key is
    /// written as a file name: letters, digits, `.`, `_` and `-` stay, anything else becomes `_` (so a key never leaves `last/`).
    fn last_file(&self, key: &str) -> Option<PathBuf> {
        let name: String = key
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                    c
                } else {
                    '_'
                }
            })
            .take(LAST_KEY_MAX)
            .collect();
        (!name.trim_matches('.').is_empty()).then(|| self.dir.join("last").join(name))
    }

    /// The slot a job of kind `key` held last, if its record is readable (a missing or unreadable record is `None`: the hint is only
    /// a preference, never required).
    pub fn last_slot(&self, key: &str) -> Option<SlotId> {
        std::fs::read_to_string(self.last_file(key)?)
            .ok()?
            .trim()
            .parse()
            .ok()
    }

    /// Records that a job of kind `key` holds `id`: written to a temporary file and renamed over the record, so a reader sees the old
    /// slot or the new one, never half of one.
    pub fn record_last(&self, key: &str, id: SlotId) -> Result<(), SlotError> {
        let Some(path) = self.last_file(key) else {
            return Ok(());
        };
        // `paddock_env::write_atomic` (C169): a temporary name of its own per write, so two jobs recording one key never share one.
        paddock_env::write_atomic(&path, format!("{id}\n").as_bytes(), false)
            .map_err(|e| io(&path)(std::io::Error::from(e)))
    }

    /// Forgets the holder record.
    pub fn clear_owner(&self, id: SlotId) {
        let _ = std::fs::remove_file(self.file(id, "owner"));
    }

    /// Asks the holder whose token is `token` to release `id`. A holder with another token ignores the request.
    pub fn request_release(&self, id: SlotId, token: &str) -> Result<(), SlotError> {
        let p = self.file(id, "release");
        std::fs::write(&p, token).map_err(io(&p))
    }

    /// Whether a release was asked for with exactly this token.
    pub fn release_requested(&self, id: SlotId, token: &str) -> bool {
        std::fs::read_to_string(self.file(id, "release")).is_ok_and(|t| t.trim() == token)
    }

    /// Removes the release request file, whoever wrote it (a new holder does this before it announces itself).
    pub fn clear_release(&self, id: SlotId) {
        let _ = std::fs::remove_file(self.file(id, "release"));
    }

    /// Removes the release request only if it carries `token` (a releaser withdrawing its own request).
    pub fn withdraw_release(&self, id: SlotId, token: &str) {
        if self.release_requested(id, token) {
            self.clear_release(id);
        }
    }
}

impl SlotLocks for FsLocks {
    type Guard = FsGuard;

    fn try_lock(&self, id: SlotId) -> Result<Option<FsGuard>, SlotError> {
        std::fs::create_dir_all(&self.dir).map_err(io(&self.dir))?;
        let p = self.file(id, "lock");
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&p)
            .map_err(io(&p))?;
        let Some(lock) = HeldLock::try_lock(file, Mode::Exclusive).map_err(io(&p))? else {
            return Ok(None);
        };
        // The holder has the slot; it now says so on `sN.live`. A probe holds that file for an instant only, but flock and
        // LockFileEx let new shared locks in ahead of a waiting exclusive one, so a stream of probes could starve a blocking
        // `lock()` for good (ER-32): the holder tries for at most ACQUIRE_GRACE and then says so.
        let live_path = self.file(id, "live");
        let mut live = None;
        let got = lock_within(self.live_grace, LIVE_PAUSE, || {
            let file = OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(&live_path)?;
            live = HeldLock::try_lock(file, Mode::Exclusive)?;
            Ok(live.is_some())
        })
        .map_err(io(&live_path))?;
        let (true, Some(live)) = (got, live) else {
            return Err(SlotError::LiveBusy {
                slot: id.to_string(),
                waited_ms: u64::try_from(self.live_grace.as_millis()).unwrap_or(u64::MAX),
            });
        };
        Ok(Some(FsGuard {
            lock: Some(lock),
            live: Some(live),
        }))
    }

    fn is_held(&self, id: SlotId) -> Result<bool, SlotError> {
        Ok(self.live_probe(id)?.is_none())
    }
}

const LIVE_PAUSE: std::time::Duration = std::time::Duration::from_millis(5);

/// Calls `attempt` (`Ok(true)`: it took the lock) until it succeeds or `grace` has passed: `Ok(false)` then. It tries once even
/// with no grace, and an error ends it at once. The pause between tries is a short sleep.
fn lock_within(
    grace: std::time::Duration,
    pause: std::time::Duration,
    mut attempt: impl FnMut() -> Result<bool, std::io::Error>,
) -> Result<bool, std::io::Error> {
    let deadline = std::time::Instant::now() + grace;
    loop {
        if attempt()? {
            return Ok(true);
        }
        if std::time::Instant::now() >= deadline {
            return Ok(false);
        }
        std::thread::sleep(pause);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// A stream of probes that never lets the holder's lock through must end in an answer, not a wait with no end: the fake lock
    /// is busy forever and the grace is nothing, so the holder gives up after exactly one try. (A blocking `lock()` hangs here.)
    #[test]
    fn a_live_file_that_stays_locked_ends_the_holders_wait() {
        let mut tries = 0;
        let got = lock_within(Duration::ZERO, Duration::ZERO, || {
            tries += 1;
            Ok(false)
        })
        .unwrap();
        assert!(!got);
        assert_eq!(tries, 1);
        // A lock that frees after 50 tries is taken within a long grace, with no sleep in the test.
        let mut left = 50;
        let got = lock_within(paddock_testkit::HANG_GUARD, Duration::ZERO, || {
            left -= 1;
            Ok(left < 0)
        })
        .unwrap();
        assert!(got);
        // An error ends it at once.
        assert!(
            lock_within(paddock_testkit::HANG_GUARD, Duration::ZERO, || Err(
                std::io::Error::other("disk")
            ))
            .is_err()
        );
    }

    /// The real files: probes that keep `sN.live` locked make the holder's take end in an error that says so, instead of waiting
    /// for ever (a blocking `lock()` never returns here), and the slot is free again for the next try.
    #[test]
    fn probes_that_keep_the_live_file_locked_end_a_holders_take_with_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let locks = FsLocks::new(dir.path()).with_live_grace(Duration::ZERO);
        let s1 = SlotId::new(1).unwrap();
        let _probe = locks
            .live_probe(s1)
            .unwrap()
            .expect("a free slot looks free");
        let err = locks.try_lock(s1).unwrap_err();
        assert!(matches!(err, SlotError::LiveBusy { .. }), "{err}");
        drop(_probe);
        paddock_testkit::lock::await_free("the slot is not left locked by the failed take", || {
            locks.try_lock(s1).unwrap().is_none()
        });
    }

    /// The cause of run 11651: while the old holder is being dropped, an acquirer that can already take `sN.lock` must find
    /// `sN.live` free, so its take never waits (a wait here was 5 s and `LiveBusy` on a loaded runner). The seam stops the drop
    /// between its two unlocks: no thread, no sleep, no timing, the same on every run.
    #[test]
    fn a_slot_whose_lock_can_be_taken_has_its_live_file_free_already() {
        let dir = tempfile::tempdir().unwrap();
        let locks = FsLocks::new(dir.path()).with_live_grace(Duration::ZERO);
        let s1 = SlotId::new(1).unwrap();
        let mut old = locks.try_lock(s1).unwrap().unwrap();
        let mut seen = None;
        old.end(|| {
            let live_free = locks.live_probe(s1).unwrap().is_some();
            seen = Some((live_free, locks.try_lock(s1)));
        });
        // Between the two unlocks `sN.live` is free already, and the next holder either finds the lock still held (nobody let in)
        // or gets the slot whole: it never meets the old holder's live file.
        let (live_free, next) = seen.expect("the seam ran");
        assert!(live_free, "sN.live is let go before sN.lock");
        if let Err(e) = next {
            panic!("the next holder met the old holder's live file: {e}");
        }
    }

    /// A status probe in flight (it has `sN.live` locked shared) leaves the lock acquirers contend on alone: no sleep, no timing.
    #[test]
    fn a_probe_in_flight_does_not_touch_the_lock_acquirers_take() {
        let dir = tempfile::tempdir().unwrap();
        let locks = FsLocks::new(dir.path());
        let s1 = SlotId::new(1).unwrap();
        let _probe = locks
            .live_probe(s1)
            .unwrap()
            .expect("a free slot looks free");
        paddock_testkit::lock::await_free("the probe does not take sN.lock", || {
            let file = locks.open(&locks.file(s1, "lock")).unwrap();
            HeldLock::try_lock(file, Mode::Exclusive).unwrap().is_none()
        });
    }

    #[test]
    fn a_held_slot_looks_held_to_a_probe_and_a_released_one_free() {
        let dir = tempfile::tempdir().unwrap();
        let locks = FsLocks::new(dir.path());
        let s1 = SlotId::new(1).unwrap();
        paddock_testkit::lock::await_free("a fresh slot is free", || locks.is_held(s1).unwrap());
        let guard = locks.try_lock(s1).unwrap().unwrap();
        paddock_testkit::lock::await_held("a taken slot is held", || locks.is_held(s1).unwrap());
        paddock_testkit::lock::await_held("a second acquirer is refused by sN.lock", || {
            locks.try_lock(s1).unwrap().is_none()
        });
        drop(guard);
        paddock_testkit::lock::await_free("a released slot is free", || locks.is_held(s1).unwrap());
    }

    #[test]
    fn the_last_slot_of_a_kind_is_recorded_replaced_and_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let locks = FsLocks::new(dir.path());
        let (s1, s2) = (SlotId::new(1).unwrap(), SlotId::new(2).unwrap());
        assert_eq!(locks.last_slot("CI/crate/macOS"), None, "no record yet");
        locks.record_last("CI/crate/macOS", s2).unwrap();
        assert_eq!(locks.last_slot("CI/crate/macOS"), Some(s2));
        locks.record_last("CI/crate/macOS", s1).unwrap();
        assert_eq!(
            locks.last_slot("CI/crate/macOS"),
            Some(s1),
            "the newer record replaces the older"
        );
        assert_eq!(
            locks.last_slot("CI/other/macOS"),
            None,
            "another kind has its own record"
        );
        let left: Vec<_> = std::fs::read_dir(dir.path().join("slots/last"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left.len(), 1, "no temporary file is left behind: {left:?}");
    }

    #[test]
    fn a_key_never_leaves_the_last_folder_and_an_unreadable_record_is_no_record() {
        let dir = tempfile::tempdir().unwrap();
        let locks = FsLocks::new(dir.path());
        let s1 = SlotId::new(1).unwrap();
        locks.record_last("../../escape", s1).unwrap();
        assert!(!dir.path().join("escape").exists() && !dir.path().join("slots/escape").exists());
        assert_eq!(locks.last_slot("../../escape"), Some(s1));
        // A key with nothing nameable in it records nothing and reads nothing.
        locks.record_last("..", s1).unwrap();
        assert_eq!(locks.last_slot(".."), None);
        locks.record_last("", s1).unwrap();
        assert_eq!(locks.last_slot(""), None);
        // Garbage, a bad slot name, and a folder in the record's place: each is no record.
        let file = locks.last_file("k").unwrap();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        for bad in ["", "s0", "x", "s9999999999999999999"] {
            std::fs::write(&file, bad).unwrap();
            assert_eq!(locks.last_slot("k"), None, "{bad:?}");
        }
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert_eq!(locks.last_slot("k"), None);
        assert!(
            locks.record_last("k", s1).is_err(),
            "a record that cannot be written is an error the holder ignores"
        );
    }
}
