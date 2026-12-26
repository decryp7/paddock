use crate::{SlotError, SlotId, SlotLocks};
use paddock_env::held_lock::{HeldLock, Mode};
use paddock_env::{There, known, there, warned};
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};

/// The slots over lock files in `<root>/slots/`. `sN.lock` carries the lock (never read or written, because Windows
/// locks block other handles' reads), `sN.owner` says who holds it, `sN.release` asks the holder to let go.
#[derive(Debug, Clone)]
pub struct FsLocks {
    dir: PathBuf,
}

/// A held slot: dropping it unlocks and closes both files ([`HeldLock`]: a program being spawned at that moment holds a copy of
/// the descriptors and would otherwise keep the slot held, user decision 747). `HeldLock` unlocks and closes on drop and Rust drops
/// fields in the order they are declared, so `live` stays above `lock`: `sN.live` is let go first and `sN.lock` last, and the moment
/// an acquirer can take `sN.lock` the old holder's `sN.live` is already free. With `lock` first the next holder met the old one's
/// `sN.live` for as long as that thread needed to unlock and close it, and on a loaded Windows runner a descheduling made it the
/// whole 5 s: a refused take in run 11651. This is true for a guard that is dropped; a killed holder's files are freed by the OS in
/// its own order, which the grace covers.
#[derive(Debug)]
pub struct FsGuard {
    /// `sN.live`, locked exclusively for as long as the slot is held: what a status probe looks at. Declared first, dropped first.
    _live: HeldLock,
    /// `sN.lock`; read on Unix to tell that the file is still the one held ([`FsGuard::lock_intact`]).
    #[cfg_attr(not(unix), allow(dead_code))]
    lock: HeldLock,
}

impl FsGuard {
    /// The lock file at `path` is still the file this guard holds (the same device and inode on Unix; elsewhere: it exists, since
    /// Windows does not delete an open file). An old job's cache cleanup that deleted the file leaves the holder with a lock on a
    /// file no one else can see, and a new holder would then take "the same" slot on a new file.
    ///
    /// # Errors
    /// The file at `path` could not be looked at, so it is not known whether it is still the same one.
    pub fn lock_intact(&self, path: &Path) -> Result<bool, SlotError> {
        let now = match there(std::fs::metadata(path)) {
            There::Yes(now) => now,
            There::No => return Ok(false),
            There::NotKnown(why) => return Err(io(path)(why)),
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let held = self.lock.file().metadata().map_err(io(path))?;
            Ok(held.dev() == now.dev() && held.ino() == now.ino())
        }
        #[cfg(not(unix))]
        {
            Ok(now.is_file())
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

/// What a holder writes beside its lock. The next holder of the slot removes both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Note {
    /// Why it let go although the job may still run (`sN.lost`).
    Lost,
    /// What it cannot find out and therefore goes on holding (`sN.unread`).
    Unread,
}

impl Note {
    fn extension(self) -> &'static str {
        match self {
            Note::Lost => "lost",
            Note::Unread => "unread",
        }
    }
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
        }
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

    /// The recorded holder. `None`: no record, or one that is not whole (a holder writes it in place, so a reader can meet half of it).
    ///
    /// # Errors
    /// The record is there and could not be read.
    pub fn read_owner(&self, id: SlotId) -> Result<Option<OwnerInfo>, SlotError> {
        let path = self.file(id, "owner");
        match there(std::fs::read_to_string(&path)) {
            There::Yes(text) => Ok(Self::parse_owner(&text)),
            There::No => Ok(None),
            There::NotKnown(why) => Err(io(&path)(why)),
        }
    }

    fn parse_owner(text: &str) -> Option<OwnerInfo> {
        let field = |k: &str| {
            text.lines()
                .find_map(|l| l.strip_prefix(k).and_then(|v| v.strip_prefix('=')))
        };
        Some(OwnerInfo {
            // a record whose number is no number is a record that is not whole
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

    /// The slot a job of kind `key` held last, if its record is readable (a missing record is `None`, and so is one that cannot be used,
    /// which is said in the log: the hint is only a preference, never required).
    pub fn last_slot(&self, key: &str) -> Option<SlotId> {
        const UNKNOWN: &str =
            "The slot this kind of job had last is not known, so it takes any free one";
        let path = self.last_file(key)?;
        let text = match there(std::fs::read_to_string(&path)) {
            There::Yes(text) => text,
            There::No => return None,
            There::NotKnown(why) => return known(UNKNOWN, Err(io(&path)(why))),
        };
        known(UNKNOWN, text.trim().parse())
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

    /// Forgets the holder record. One that stays is said in the log: it is only information, and the next holder writes over it.
    pub fn clear_owner(&self, id: SlotId) {
        Self::forget(&self.file(id, "owner"));
    }

    fn forget(path: &Path) {
        warned("A record of a slot stays", Self::remove(path));
    }

    /// Nothing there is as good as removed.
    fn remove(path: &Path) -> Result<(), SlotError> {
        match there(std::fs::remove_file(path)) {
            There::Yes(()) | There::No => Ok(()),
            There::NotKnown(why) => Err(io(path)(why)),
        }
    }

    /// Writes what a holder has to say beside its lock: its own output reaches nobody.
    pub fn write_note(&self, id: SlotId, note: Note, text: &str) -> Result<(), SlotError> {
        let p = self.file(id, note.extension());
        std::fs::write(&p, text).map_err(io(&p))
    }

    /// What the holder said, or `None`.
    ///
    /// # Errors
    /// A note is there and could not be read.
    pub fn read_note(&self, id: SlotId, note: Note) -> Result<Option<String>, SlotError> {
        let path = self.file(id, note.extension());
        match there(std::fs::read_to_string(&path)) {
            There::Yes(text) => Ok(Some(text.trim().to_string())),
            There::No => Ok(None),
            There::NotKnown(why) => Err(io(&path)(why)),
        }
    }

    /// Removes a note that no longer holds.
    ///
    /// # Errors
    /// The note stays.
    pub fn clear_note(&self, id: SlotId, note: Note) -> Result<(), SlotError> {
        Self::remove(&self.file(id, note.extension()))
    }

    /// Asks the holder whose token is `token` to release `id`. A holder with another token ignores the request.
    pub fn request_release(&self, id: SlotId, token: &str) -> Result<(), SlotError> {
        let p = self.file(id, "release");
        std::fs::write(&p, token).map_err(io(&p))
    }

    /// Whether a release was asked for with exactly this token.
    ///
    /// # Errors
    /// A request is there and could not be read, so it is not known whose it is.
    pub fn release_requested(&self, id: SlotId, token: &str) -> Result<bool, SlotError> {
        let path = self.file(id, "release");
        match there(std::fs::read_to_string(&path)) {
            There::Yes(text) => Ok(text.trim() == token),
            There::No => Ok(false),
            There::NotKnown(why) => Err(io(&path)(why)),
        }
    }

    /// Removes the release request file, whoever wrote it (a new holder does this before it announces itself). One that stays is said
    /// in the log: it carries an old token, which no new holder honours.
    pub fn clear_release(&self, id: SlotId) {
        Self::forget(&self.file(id, "release"));
    }

    /// Removes the release request only if it carries `token` (a releaser withdrawing its own request). One that cannot be read may be
    /// another releaser's: it stays, and the log says so.
    pub fn withdraw_release(&self, id: SlotId, token: &str) {
        if known(
            "A request to release a slot stays",
            self.release_requested(id, token),
        ) == Some(true)
        {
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
        // The holder has the slot; it now says so on `sN.live`, once, and never waits for it: a busy `sN.live` (a status probe in
        // flight, or a holder still ending its files) means the slot is busy right now: the lock is let go and the
        // answer is `None`, as for a held slot, so every caller retries or takes another slot. No wall-clock bound sits here.
        let live_path = self.file(id, "live");
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&live_path)
            .map_err(io(&live_path))?;
        let Some(live) = HeldLock::try_lock(file, Mode::Exclusive).map_err(io(&live_path))? else {
            return Ok(None);
        };
        Ok(Some(FsGuard { lock, _live: live }))
    }

    fn is_held(&self, id: SlotId) -> Result<bool, SlotError> {
        Ok(self.live_probe(id)?.is_none())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real files: a probe that keeps `sN.live` locked makes the slot look busy (`None`, the lock let go), never an error and never
    /// a wait, and the slot is taken on the next try once the probe is gone.
    #[test]
    fn a_probe_on_the_live_file_makes_the_take_read_busy_and_leaves_the_slot_free() {
        let dir = tempfile::tempdir().unwrap();
        let locks = FsLocks::new(dir.path());
        let s1 = SlotId::new(1).unwrap();
        let probe = locks
            .live_probe(s1)
            .unwrap()
            .expect("a free slot looks free");
        paddock_testkit::lock::await_held("a probe on the live file reads busy", || {
            locks.try_lock(s1).unwrap().is_none()
        });
        drop(probe);
        paddock_testkit::lock::await_free("the failed take left nothing locked", || {
            locks.try_lock(s1).unwrap().is_none()
        });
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
        assert!(
            !dir.path().join("escape").try_exists().unwrap()
                && !dir.path().join("slots/escape").try_exists().unwrap()
        );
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
