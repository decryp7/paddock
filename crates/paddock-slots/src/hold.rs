use crate::{FsLocks, Note, OwnerInfo, SlotError, SlotId, SlotLocks};
use paddock_env::{RepeatedFailure, There, there, warned};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Why a hold ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoldEnd {
    /// A release was requested.
    Released,
    /// The owner folder is gone: the job ended.
    OwnerGone,
    /// The holder reached its lifetime cap (a job that never ended and never released).
    Expired,
    /// The slot's lock file was deleted or replaced while the holder held it (a cache cleanup of an old job): the lock no longer
    /// keeps other jobs out, so the holder says so and ends.
    LockLost,
    /// The process whose life bounds the holder (its lifeline: the test that started it, `paddock_env::lifeline`) has ended, so
    /// nobody is left to release the slot or remove the job folder (ER-51).
    LifelineGone,
}

/// What a holder watches. Injected so the loop is testable without files or sleeping.
pub trait HoldProbe {
    /// A release was requested.
    fn release_requested(&mut self) -> bool;
    /// The job's folder still exists.
    fn owner_present(&mut self) -> bool;
    /// The holder has lived as long as it may.
    fn expired(&mut self) -> bool;
    /// The lock file is still the one this holder locked.
    fn lock_intact(&mut self) -> bool {
        true
    }
    /// The lifeline process (if the holder has one) still runs.
    fn lifeline_alive(&mut self) -> bool {
        true
    }
    /// Wait until the next look.
    fn pause(&mut self);
}

/// Waits until the owner is gone, a release is asked for (release wins when both hold) or the lifetime cap is reached.
pub fn hold_until(probe: &mut impl HoldProbe) -> HoldEnd {
    loop {
        if probe.release_requested() {
            return HoldEnd::Released;
        }
        if !probe.lock_intact() {
            return HoldEnd::LockLost;
        }
        if !probe.owner_present() {
            return HoldEnd::OwnerGone;
        }
        if !probe.lifeline_alive() {
            return HoldEnd::LifelineGone;
        }
        if probe.expired() {
            return HoldEnd::Expired;
        }
        probe.pause();
    }
}

struct FsProbe<'a> {
    locks: &'a FsLocks,
    id: SlotId,
    token: &'a str,
    owner: &'a Path,
    poll: Duration,
    until: Option<Instant>,
    guard: &'a crate::FsGuard,
    alive: &'a mut dyn FnMut() -> bool,
    unread: Unread,
}

/// What a holder can't find out now, a line per question, and what stands beside the lock about it.
#[derive(Default)]
struct Unread {
    lock: Option<String>,
    release: Option<String>,
    owner: Option<String>,
    /// The note as it was last written; `None`: there is none.
    written: Option<String>,
    not_written: RepeatedFailure,
}

impl FsProbe<'_> {
    /// The answer, or `unknown` when nobody could say: a holder that can't look goes on holding, because letting go would give the slot to
    /// a second job while the first may still run. [`Note::Unread`] says why it holds. A lifetime cap, when it has one, still ends it.
    fn or_goes_on<E: std::fmt::Display>(
        &mut self,
        which: impl FnOnce(&mut Unread) -> &mut Option<String>,
        what: &str,
        unknown: bool,
        look: Result<bool, E>,
    ) -> bool {
        let (answer, now) = match look {
            Ok(answer) => (answer, None),
            Err(why) => (
                unknown,
                Some(format!("{what}, so its holder keeps the slot: {why}")),
            ),
        };
        *which(&mut self.unread) = now;
        self.note_unread();
        answer
    }

    /// It looks many times a minute: only a change is written, and what could not be written is tried again at the next look.
    fn note_unread(&mut self) {
        let lines: Vec<&str> = [&self.unread.lock, &self.unread.release, &self.unread.owner]
            .into_iter()
            .flatten()
            .map(String::as_str)
            .collect();
        let wanted = (!lines.is_empty()).then(|| lines.join("\n"));
        if wanted == self.unread.written {
            return;
        }
        let done = match &wanted {
            None => self.locks.clear_note(self.id, Note::Unread),
            Some(text) => self.locks.write_note(self.id, Note::Unread, text),
        };
        match done {
            Ok(()) => {
                self.unread.written = wanted;
                self.unread.not_written.over();
            }
            Err(why) => {
                if self.unread.not_written.note(&why) {
                    log::warn!(
                        "What a slot's holder can't find out does not stand beside its lock: {why}"
                    );
                }
            }
        }
    }
}

impl HoldProbe for FsProbe<'_> {
    fn lock_intact(&mut self) -> bool {
        let look = self.guard.lock_intact(&self.locks.lock_file(self.id));
        self.or_goes_on(
            |unread| &mut unread.lock,
            "It is not known whether the lock file is still the same",
            true,
            look,
        )
    }
    fn release_requested(&mut self) -> bool {
        let look = self.locks.release_requested(self.id, self.token);
        self.or_goes_on(
            |unread| &mut unread.release,
            "It is not known whether a release was asked for",
            false,
            look,
        )
    }
    fn owner_present(&mut self) -> bool {
        let look = match there(self.owner.metadata()) {
            There::Yes(_) => Ok(true),
            There::No => Ok(false),
            There::NotKnown(why) => Err(why),
        };
        self.or_goes_on(
            |unread| &mut unread.owner,
            "It is not known whether the job's folder is still there",
            true,
            look,
        )
    }
    fn lifeline_alive(&mut self) -> bool {
        (self.alive)()
    }
    fn expired(&mut self) -> bool {
        self.until.is_some_and(|t| Instant::now() >= t)
    }
    fn pause(&mut self) {
        std::thread::sleep(self.poll);
    }
}

/// How long a holder keeps trying when every slot looks busy. A status probe no longer takes the lock acquirers contend on
/// ([`FsLocks`] probes `sN.live`), so what is left to wait out is a releaser's `wait_free` poll and an idle sweep
/// ([`crate::with_idle`]) that holds a slot while it deletes the slot's kept folders. 5 s covers a poll (an instant) and a small
/// sweep; a long sweep is not measured, and the refusal says how long it waited so a case shows in the logs (ER-27, ER-28).
pub const ACQUIRE_GRACE: Duration = Duration::from_secs(5);
const ACQUIRE_PAUSE: Duration = Duration::from_millis(10);

/// [`crate::acquire_first`] repeated until `grace` has passed: the first free slot, or `None` when every slot stayed busy for the
/// whole wait. It tries once even with a zero wait and returns at once on an error.
pub fn acquire_within<L: SlotLocks>(
    locks: &L,
    max: u32,
    grace: Duration,
    pause: Duration,
) -> Result<Option<(SlotId, L::Guard)>, SlotError> {
    acquire_within_preferring(locks, max, None, grace, pause)
}

/// [`acquire_within`] that tries `prefer` first at every attempt ([`crate::acquire_preferring`]).
pub fn acquire_within_preferring<L: SlotLocks>(
    locks: &L,
    max: u32,
    prefer: Option<SlotId>,
    grace: Duration,
    pause: Duration,
) -> Result<Option<(SlotId, L::Guard)>, SlotError> {
    // clock: matter — the caller's time, and the answer is that every slot is taken
    let deadline = Instant::now() + grace;
    loop {
        if let Some(got) = crate::acquire_preferring(locks, max, prefer)? {
            return Ok(Some(got));
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        std::thread::sleep(pause);
    }
}

/// A token no other holder has had: process id, clock and a counter, in hex.
pub fn fresh_token() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!(
        "{:x}-{nanos:x}-{:x}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

/// What a holder tells its starter on one line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Announcement {
    /// It holds this slot; release it with this token.
    Slot(SlotId, String),
    /// Every slot was busy.
    None,
}

impl Announcement {
    /// The line written to the starter: `sN <token>` or `none`.
    pub fn line(&self) -> String {
        match self {
            Announcement::Slot(id, token) => format!("{id} {token}\n"),
            Announcement::None => "none\n".to_string(),
        }
    }

    /// Reads a line written by [`Announcement::line`].
    pub fn parse(line: &str) -> Result<Announcement, SlotError> {
        let line = line.trim();
        if line == "none" {
            return Ok(Announcement::None);
        }
        match line.split_once(' ') {
            Some((id, token)) if !token.is_empty() && !token.contains(char::is_whitespace) => {
                Ok(Announcement::Slot(id.parse()?, token.to_string()))
            }
            _ => Err(SlotError::Invalid(line.to_string())),
        }
    }
}

/// The holder process's whole job: take the first free slot of `max` (retrying for [`ACQUIRE_GRACE`], see [`acquire_within`]), write
/// [`Announcement`] to `announce`, then keep the slot until `owner` disappears or a release with the holder's token is
/// requested, or `max_hold` has passed (`None`: no cap), and let go. If the process is killed, the kernel releases the lock; the owner and release files left behind
/// are only information and are overwritten by the next holder.
pub fn hold(
    locks: &FsLocks,
    max: u32,
    owner: &Path,
    poll: Duration,
    max_hold: Option<Duration>,
    announce: &mut dyn Write,
) -> Result<Option<(SlotId, HoldEnd)>, SlotError> {
    hold_with(locks, max, owner, poll, max_hold, ACQUIRE_GRACE, announce)
}

/// [`hold`] with its own wait for a free slot (a test, or a caller that knows better than [`ACQUIRE_GRACE`]).
pub fn hold_with(
    locks: &FsLocks,
    max: u32,
    owner: &Path,
    poll: Duration,
    max_hold: Option<Duration>,
    grace: Duration,
    announce: &mut dyn Write,
) -> Result<Option<(SlotId, HoldEnd)>, SlotError> {
    hold_while(
        locks,
        max,
        owner,
        poll,
        max_hold,
        grace,
        None,
        &mut || true,
        announce,
    )
}

/// [`hold_with`] that also lets go when `alive` answers false ([`HoldEnd::LifelineGone`]): asked once per look, it says whether the
/// process whose life bounds the holder still runs (the caller reads its identity; this crate reads no processes). With a `key`
/// (the kind of job: workflow, job and OS) it first tries the slot that kind held last and, once it holds a slot, records it as the
/// kind's last (`FsLocks::last_slot`, `FsLocks::record_last`); a busy preferred slot means the first free one, as without a key.
#[allow(clippy::too_many_arguments)]
pub fn hold_while(
    locks: &FsLocks,
    max: u32,
    owner: &Path,
    poll: Duration,
    max_hold: Option<Duration>,
    grace: Duration,
    key: Option<&str>,
    alive: &mut dyn FnMut() -> bool,
    announce: &mut dyn Write,
) -> Result<Option<(SlotId, HoldEnd)>, SlotError> {
    let prefer = key.and_then(|k| locks.last_slot(k));
    let Some((id, guard)) = acquire_within_preferring(locks, max, prefer, grace, ACQUIRE_PAUSE)?
    else {
        tell(announce, &Announcement::None);
        return Ok(None);
    };
    // Only a hint: a record that cannot be written costs the next job a cold slot, never this job its slot.
    if let Some(k) = key {
        warned(
            "The next job of this kind may get another slot, with cold folders",
            locks.record_last(k, id),
        );
    }
    let token = fresh_token();
    locks.clear_release(id);
    // What the holder before said is about its job, not this one.
    warned(
        "This job will be told that it lost its slot, as the one before",
        locks.clear_note(id, Note::Lost),
    );
    let unread = Unread {
        // One that stays is taken away at the next look that can.
        written: locks
            .clear_note(id, Note::Unread)
            .err()
            .map(|why| why.to_string()),
        ..Unread::default()
    };
    locks.write_owner(
        id,
        &OwnerInfo {
            owner: owner.to_path_buf(),
            pid: std::process::id(),
            token: token.clone(),
        },
    )?;
    tell(announce, &Announcement::Slot(id, token.clone()));
    let end = hold_until(&mut FsProbe {
        locks,
        id,
        token: &token,
        owner,
        poll,
        // clock: matter — the caller asked for a longest hold, so that a forgotten slot comes free
        until: max_hold.map(|d| Instant::now() + d),
        guard: &guard,
        alive,
        unread,
    });
    locks.clear_owner(id);
    locks.withdraw_release(id, &token);
    drop(guard);
    Ok(Some((id, end)))
}

/// Tells the starter. It may have gone already, and the hold does not depend on it: a line that could not be written is said in the log.
fn tell(announce: &mut dyn Write, what: &Announcement) {
    warned(
        "Whoever started this holder was not told which slot it has",
        announce
            .write_all(what.line().as_bytes())
            .and_then(|()| announce.flush()),
    );
}

/// The release protocol's side of a lock store: who holds a slot and the request channel to the holder. A port, so
/// [`release`] can be tested with a store whose locks fail on demand.
pub trait ReleaseLocks: SlotLocks {
    /// Who holds the slot (`None`: no whole record).
    ///
    /// # Errors
    /// The record is there and could not be read.
    fn read_owner(&self, id: SlotId) -> Result<Option<OwnerInfo>, SlotError>;
    /// Asks the holder with `token` to let go.
    fn request_release(&self, id: SlotId, token: &str) -> Result<(), SlotError>;
    /// Takes back a request carrying `token`.
    fn withdraw_release(&self, id: SlotId, token: &str);
}

impl ReleaseLocks for FsLocks {
    fn read_owner(&self, id: SlotId) -> Result<Option<OwnerInfo>, SlotError> {
        FsLocks::read_owner(self, id)
    }
    fn request_release(&self, id: SlotId, token: &str) -> Result<(), SlotError> {
        FsLocks::request_release(self, id, token)
    }
    fn withdraw_release(&self, id: SlotId, token: &str) {
        FsLocks::withdraw_release(self, id, token);
    }
}

/// Waits (up to `timeout`) until slot `id` can be locked, that is, its holder is gone. Returns whether it is free.
pub fn wait_free(
    locks: &impl SlotLocks,
    id: SlotId,
    timeout: Duration,
    poll: Duration,
) -> Result<bool, SlotError> {
    // clock: matter — the caller's time, and the answer is whether it was free
    let deadline = Instant::now() + timeout;
    loop {
        if locks.try_lock(id)?.is_some() {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        std::thread::sleep(poll);
    }
}

/// Lets go of the slot held under `token` and waits until it is free. It returns at once when the slot is free, and also
/// when the slot is now held by somebody else (a record naming another token): that holder is not the caller's to release.
///
/// A slot that is locked with no readable record is a holder between two steps, not another job: an ending holder clears its
/// record before it lets go of the lock (`hold_while`), and a new one locks before it writes its record. So a missing record is
/// waited out, never read as "somebody else" (CI nightly 10167: `release` returned while the ending holder still had the lock,
/// and the next job found the slot busy). A record that cannot be read is waited out in the same way (Windows refuses to read a file
/// that is just being deleted), and its cause is the error when the wait ends without the slot being free.
pub fn release(
    locks: &impl ReleaseLocks,
    id: SlotId,
    token: &str,
    timeout: Duration,
    poll: Duration,
) -> Result<(), SlotError> {
    let mut unread = None;
    let mut theirs = || match locks.read_owner(id) {
        Ok(record) => {
            unread = None;
            record.is_some_and(|o| o.token != token)
        }
        Err(why) => {
            unread = Some(why);
            false
        }
    };
    if wait_free(locks, id, Duration::ZERO, poll)? || theirs() {
        return Ok(());
    }
    locks.request_release(id, token)?;
    // clock: matter — the caller's time; after it the error says that the holder has not let go
    let deadline = Instant::now() + timeout;
    loop {
        if wait_free(locks, id, Duration::ZERO, poll)? {
            locks.withdraw_release(id, token);
            return Ok(());
        }
        if theirs() {
            // Our holder ended by itself and the slot was taken again meanwhile: the request is stale.
            locks.withdraw_release(id, token);
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(unread.unwrap_or_else(|| SlotError::ReleaseTimeout(id.to_string())));
        }
        std::thread::sleep(poll);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A lock that looks busy for the first `busy` tries and then free: a releaser's or sweep's instant, with no timer.
    struct BusyThenFree {
        busy: u32,
        tries: std::cell::Cell<u32>,
    }

    impl SlotLocks for BusyThenFree {
        type Guard = ();
        fn try_lock(&self, _: SlotId) -> Result<Option<()>, SlotError> {
            self.tries.set(self.tries.get() + 1);
            Ok((self.tries.get() > self.busy).then_some(()))
        }
    }

    #[test]
    fn acquire_keeps_trying_within_its_wait_while_the_slot_looks_busy() {
        let locks = BusyThenFree {
            busy: 50,
            tries: 0.into(),
        };
        // An hour of grace and no pause: it ends by the 51st try succeeding, not by a clock.
        let got = acquire_within(&locks, 1, paddock_testkit::HANG_GUARD, Duration::ZERO).unwrap();
        assert!(got.is_some());
        assert_eq!(locks.tries.get(), 51);
    }

    /// A full house that stays full is refused once the wait is over; a zero wait is exactly one try.
    #[test]
    fn a_full_house_is_refused_after_the_wait() {
        let locks = BusyThenFree {
            busy: u32::MAX,
            tries: 0.into(),
        };
        assert!(
            acquire_within(&locks, 1, Duration::ZERO, Duration::ZERO)
                .unwrap()
                .is_none()
        );
        assert_eq!(locks.tries.get(), 1);
        let dir = tempfile::tempdir().unwrap();
        let fs = FsLocks::new(dir.path());
        let _held = fs.try_lock(SlotId::new(1).unwrap()).unwrap().unwrap();
        let owner = dir.path().join("job");
        std::fs::create_dir(&owner).unwrap();
        let mut said = Vec::new();
        let got = hold_with(
            &fs,
            1,
            &owner,
            Duration::from_millis(5),
            None,
            Duration::ZERO,
            &mut said,
        )
        .unwrap();
        assert!(got.is_none());
        assert_eq!(String::from_utf8_lossy(&said), "none\n");
    }

    /// A holder that is ending: its record is already cleared (`clear_owner`) but it still holds the lock for `held_looks` more
    /// looks, the order `hold_while` ends in (record, request, then the lock). Counts looks, no clock.
    struct EndingHolder {
        held_looks: std::cell::Cell<u32>,
        record: Option<OwnerInfo>,
    }

    impl SlotLocks for EndingHolder {
        type Guard = ();
        fn try_lock(&self, _: SlotId) -> Result<Option<()>, SlotError> {
            let left = self.held_looks.get();
            self.held_looks.set(left.saturating_sub(1));
            Ok((left == 0).then_some(()))
        }
    }

    impl ReleaseLocks for EndingHolder {
        fn read_owner(&self, _: SlotId) -> Result<Option<OwnerInfo>, SlotError> {
            Ok(self.record.clone())
        }
        fn request_release(&self, _: SlotId, _: &str) -> Result<(), SlotError> {
            Ok(())
        }
        fn withdraw_release(&self, _: SlotId, _: &str) {}
    }

    /// CI nightly 10167 (Linux): `release` returned while the ending holder still had the lock, because the cleared record read as
    /// "somebody else holds it"; the next job then found s1 busy and took s2. A missing record is a holder between two steps, never
    /// another job: `release` waits until the lock is free.
    #[test]
    fn release_waits_out_a_holder_that_cleared_its_record_but_still_holds_the_lock() {
        let locks = EndingHolder {
            held_looks: 5.into(),
            record: None,
        };
        let id = SlotId::new(1).unwrap();
        release(
            &locks,
            id,
            "ours",
            paddock_testkit::HANG_GUARD,
            Duration::ZERO,
        )
        .unwrap();
        assert_eq!(
            locks.held_looks.get(),
            0,
            "release returned while the lock was still held"
        );
    }

    /// Positive control: a record that names another token is another job's hold, which is not the caller's to wait for.
    #[test]
    fn release_returns_at_once_when_another_job_holds_the_slot() {
        let locks = EndingHolder {
            held_looks: u32::MAX.into(),
            record: Some(OwnerInfo {
                owner: std::path::PathBuf::from("job"),
                pid: 1,
                token: "theirs".into(),
            }),
        };
        release(
            &locks,
            SlotId::new(1).unwrap(),
            "ours",
            paddock_testkit::HANG_GUARD,
            Duration::ZERO,
        )
        .unwrap();
        assert!(
            locks.held_looks.get() > u32::MAX - 3,
            "it looked only once or twice"
        );
    }

    /// A slot that stays busy for `held_looks` looks and whose record can never be read.
    struct UnreadableRecord(EndingHolder);

    impl SlotLocks for UnreadableRecord {
        type Guard = ();
        fn try_lock(&self, id: SlotId) -> Result<Option<()>, SlotError> {
            self.0.try_lock(id)
        }
    }

    impl ReleaseLocks for UnreadableRecord {
        fn read_owner(&self, _: SlotId) -> Result<Option<OwnerInfo>, SlotError> {
            Err(SlotError::Io {
                path: "s1.owner".into(),
                source: std::io::Error::other("no access"),
            })
        }
        fn request_release(&self, _: SlotId, _: &str) -> Result<(), SlotError> {
            Ok(())
        }
        fn withdraw_release(&self, _: SlotId, _: &str) {}
    }

    #[test]
    fn a_record_that_cannot_be_read_is_waited_out_and_its_cause_is_the_error_at_the_end() {
        let held = |looks: u32| {
            UnreadableRecord(EndingHolder {
                held_looks: looks.into(),
                record: None,
            })
        };
        let id = SlotId::new(1).unwrap();
        let go =
            |locks: &UnreadableRecord, timeout| release(locks, id, "ours", timeout, Duration::ZERO);
        let ending = held(5);
        go(&ending, paddock_testkit::HANG_GUARD).unwrap();
        assert_eq!(
            ending.0.held_looks.get(),
            0,
            "it waited until the slot was free"
        );
        let why = go(&held(u32::MAX), Duration::ZERO).unwrap_err().to_string();
        assert!(why.contains("no access"), "{why}");
    }

    /// What can't be looked at ends no hold: the lock file and the job's folder count as there, a request as not made.
    #[cfg(unix)]
    #[test]
    fn a_holder_that_cannot_look_goes_on_holding() {
        let dir = tempfile::tempdir().unwrap();
        let locks = FsLocks::new(dir.path());
        let id = SlotId::new(1).unwrap();
        let guard = locks.try_lock(id).unwrap().unwrap();
        let owner = dir.path().join("job");
        std::fs::remove_file(locks.lock_file(id)).unwrap();
        // The first note can't be written either: a folder is in its place.
        let in_the_way = dir.path().join("slots/s1.unread");
        std::fs::create_dir(&in_the_way).unwrap();
        for unreadable in [&locks.lock_file(id), &owner] {
            std::os::unix::fs::symlink(unreadable, unreadable).unwrap();
        }
        std::fs::create_dir(dir.path().join("slots/s1.release")).unwrap();
        let mut probe = FsProbe {
            locks: &locks,
            id,
            token: "ours",
            owner: &owner,
            poll: Duration::ZERO,
            until: None,
            guard: &guard,
            alive: &mut || true,
            unread: Unread::default(),
        };
        assert!(probe.lock_intact(), "not known is not lost");
        assert!(probe.owner_present(), "not known is not gone");
        assert!(!probe.release_requested(), "not known is not asked for");
        std::fs::remove_dir(&in_the_way).unwrap();
        assert!(!probe.release_requested(), "the cause is still the same");
        let note = locks.read_note(id, Note::Unread).unwrap().unwrap();
        for what in ["the lock file", "a release was asked", "the job's folder"] {
            assert!(note.contains(what), "{what}: {note}");
        }
        std::fs::remove_file(&owner).unwrap();
        assert!(!probe.owner_present());
        let note = locks.read_note(id, Note::Unread).unwrap().unwrap();
        assert!(
            !note.contains("the job's folder") && note.contains("the lock file"),
            "{note}"
        );
        std::fs::remove_file(locks.lock_file(id)).unwrap();
        std::fs::remove_dir(dir.path().join("slots/s1.release")).unwrap();
        // The note can't be taken away at the first look.
        std::fs::remove_file(&in_the_way).unwrap();
        std::fs::create_dir(&in_the_way).unwrap();
        assert!(!probe.lock_intact() && !probe.release_requested());
        std::fs::remove_dir(&in_the_way).unwrap();
        locks.write_note(id, Note::Unread, "an old cause").unwrap();
        assert!(!probe.release_requested());
        assert_eq!(locks.read_note(id, Note::Unread).unwrap(), None);
    }

    #[test]
    fn a_new_holder_removes_what_the_one_before_said() {
        let dir = tempfile::tempdir().unwrap();
        let locks = FsLocks::new(dir.path());
        let id = SlotId::new(1).unwrap();
        drop(locks.try_lock(id).unwrap());
        for note in [Note::Lost, Note::Unread] {
            locks.write_note(id, note, "an earlier job").unwrap();
        }
        // The job's folder is gone already: it ends at its first look.
        let gone = dir.path().join("job");
        hold(&locks, 1, &gone, Duration::ZERO, None, &mut Vec::new())
            .unwrap()
            .unwrap();
        for note in [Note::Lost, Note::Unread] {
            assert_eq!(locks.read_note(id, note).unwrap(), None, "{note:?}");
        }
    }

    #[test]
    fn a_note_of_the_holder_before_goes_as_soon_as_it_can() {
        let dir = tempfile::tempdir().unwrap();
        let locks = FsLocks::new(dir.path());
        let id = SlotId::new(1).unwrap();
        // A folder in its place: nobody can take it away as a file.
        let note = dir.path().join("slots/s1.unread");
        std::fs::create_dir_all(&note).unwrap();
        let mut looks = 0;
        let ended = hold_while(
            &locks,
            1,
            dir.path(),
            Duration::ZERO,
            None,
            Duration::ZERO,
            None,
            &mut || {
                looks += 1;
                if looks == 1 {
                    std::fs::remove_dir(&note).unwrap();
                    std::fs::write(&note, "an earlier job").unwrap();
                }
                looks == 1
            },
            &mut Vec::new(),
        );
        assert_eq!(ended.unwrap(), Some((id, HoldEnd::LifelineGone)));
        assert_eq!(locks.read_note(id, Note::Unread).unwrap(), None);
    }

    struct Script {
        release_after: Option<u32>,
        owner_gone_after: Option<u32>,
        expires_after: Option<u32>,
        lifeline_gone_after: Option<u32>,
        looks: u32,
    }

    impl HoldProbe for Script {
        fn release_requested(&mut self) -> bool {
            self.release_after.is_some_and(|n| self.looks >= n)
        }
        fn owner_present(&mut self) -> bool {
            !self.owner_gone_after.is_some_and(|n| self.looks >= n)
        }
        fn expired(&mut self) -> bool {
            self.expires_after.is_some_and(|n| self.looks >= n)
        }
        fn lifeline_alive(&mut self) -> bool {
            !self.lifeline_gone_after.is_some_and(|n| self.looks >= n)
        }
        fn pause(&mut self) {
            self.looks += 1;
        }
    }

    #[test]
    fn the_loop_ends_on_release_or_owner_and_release_wins_a_tie() {
        let s = |r, o| Script {
            release_after: r,
            owner_gone_after: o,
            expires_after: None,
            lifeline_gone_after: None,
            looks: 0,
        };
        assert_eq!(hold_until(&mut s(Some(2), None)), HoldEnd::Released);
        assert_eq!(hold_until(&mut s(None, Some(3))), HoldEnd::OwnerGone);
        assert_eq!(hold_until(&mut s(Some(1), Some(1))), HoldEnd::Released);
        let mut capped = s(None, None);
        capped.expires_after = Some(4);
        assert_eq!(hold_until(&mut capped), HoldEnd::Expired);
        assert_eq!(capped.looks, 4);
    }

    /// ER-51: a holder whose lifeline ended lets go at its next look; a release or a vanished job folder on the same look still wins
    /// (they say more), and without a lifeline (the control: it answers alive) only the other ends end it.
    #[test]
    fn the_loop_ends_when_the_lifeline_ends_and_not_before() {
        let s = |lifeline, release, expires| Script {
            release_after: release,
            owner_gone_after: None,
            expires_after: expires,
            lifeline_gone_after: lifeline,
            looks: 0,
        };
        let mut gone = s(Some(3), None, None);
        assert_eq!(hold_until(&mut gone), HoldEnd::LifelineGone);
        assert_eq!(gone.looks, 3, "at the first look after it ended");
        assert_eq!(
            hold_until(&mut s(Some(2), Some(2), None)),
            HoldEnd::Released
        );
        let mut alive = s(None, None, Some(50));
        assert_eq!(
            hold_until(&mut alive),
            HoldEnd::Expired,
            "a live lifeline never ends the hold"
        );
        assert_eq!(alive.looks, 50);
    }
}
