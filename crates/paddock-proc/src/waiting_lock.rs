//! The one wait for a kernel file lock that another program holds. The kernel frees a lock when its holder ends, so a wait for an honest
//! holder ends by itself, however slow the machine is. [`LockWait`] names the holder at once and then every minute, and gives up when the
//! same one has held the lock for [`HOLDER_LIMIT`]: whether that one still works is not known then.
//!
//! Who holds it stands in `<lock>.holder` beside the lock, because on Windows nobody can read a locked file. The note is only for the
//! message: the kernel alone decides who holds the lock, so a missing, old or wrong note changes nothing.
//!
//! # The order
//!
//! Two programs that each wait for the other's lock wait until the limit: neither ends. So whoever holds one of these locks takes a second one
//! only further down in this list, and that holds for a program it starts, too:
//!
//! 1. the shared clone of a trial (`trials/clone.lock`)
//! 2. a worktree's preparation (`paddock-ready/ready.lock`)
//! 3. an entry of the shared npm cache (`<name>.lock`), one at a time
//! 4. the set-up of the Windows compiler files (`xwin-cache.lock`) and a build folder (`build-locks/`), one after the other
//! 5. the folder of a look with Clippy (`look.lock`), the installed `run` (`front.lock`), the kept tools of CI (`.lock` of the store)
//! 6. the remote's refs, the owners of the worktrees, the notes of a landing, the roadmap, the watched session (`next/place.lock`): nobody takes another lock while holding one, but for the owners
//! 7. the removal of a worktree (`paddock-worktree-removal.lock`), also while holding the owners: nobody takes another lock while holding it
//!
//! Known pair (27 December 2026): `./dev worktree ready` holds 2 and starts `./dev deps`, which waits for 3. Cargo's own locks lie below all
//! of these.
//!
//! Not here: `SQLite`'s own locks, the slots (`paddock-slots`), where "all taken" is an answer, and `paddock-run`'s wait for a free machine.

use crate::{Presence, ProcessId, StartTime};
use paddock_env::held_lock::{Attempt, HeldLock, Mode};
use std::fmt;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How long one holder is waited for. A new holder is waited for as long again, so a queue of honest ones is never cut. The whole wait has no end
/// of its own then, and those who wait have no order among them: whoever needs an end gives [`LockWait::at_most`].
pub const HOLDER_LIMIT: Duration = Duration::from_secs(60 * 60);
/// How often the wait says again whom it waits for.
const NEXT_WORD: Duration = Duration::from_secs(60);
/// The longest pause between two tries.
const PAUSE: Duration = Duration::from_millis(250);
/// The most that is read of a note.
const NOTE_BYTES: u64 = 1024;

/// Who holds a lock, as it says itself.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Note {
    id: ProcessId,
    /// Seconds since the Unix epoch.
    since: u64,
    shared: bool,
    what: String,
}

impl Note {
    fn to_text(&self) -> String {
        format!(
            "{} {} {} {} {}\n",
            self.id.pid(),
            self.id.started().as_micros(),
            self.since,
            if self.shared { "shared" } else { "alone" },
            self.what
        )
    }

    /// `None` for what is no whole note, such as one that is being written.
    fn parse(text: &str) -> Option<Note> {
        let mut parts = text.strip_suffix('\n')?.splitn(5, ' ');
        let mut number = || parts.next()?.parse::<u64>().ok();
        let (pid, started, since) = (number()?, number()?, number()?);
        let pid = u32::try_from(pid).ok()?;
        let shared = match parts.next()? {
            "shared" => true,
            "alone" => false,
            _ => return None,
        };
        // Another program may have written it: nothing that could steer a terminal goes on.
        let what = parts.next()?.chars().filter(|c| !c.is_control()).collect();
        Some(Note {
            id: ProcessId::new(pid, StartTime::from_micros(started)),
            since,
            shared,
            what,
        })
    }

    fn read(file: &Path) -> Option<Note> {
        use std::io::Read;
        let mut text = String::new();
        // conformance: dropped-error — a note is only for a message, and `None` says that the holder is not known
        let file = File::open(file).ok()?;
        // conformance: dropped-error — as above
        file.take(NOTE_BYTES).read_to_string(&mut text).ok()?;
        Note::parse(&text)
    }
}

/// A lock that this program holds. Dropping it takes the note away first and unlocks then.
#[derive(Debug)]
pub struct NamedLock {
    /// The note and its file; `None` when it could not be written.
    note: Option<(PathBuf, Note)>,
    _lock: HeldLock,
}

impl NamedLock {
    fn new(lock: HeldLock, wait: &LockWait<'_>) -> NamedLock {
        let note = ProcessId::of(std::process::id()).map(|id| Note {
            id,
            since: unix_now(),
            shared: wait.mode == Mode::Shared,
            what: wait.what.to_string(),
        });
        let file = note_file(wait.path);
        let note = note.and_then(|note| match std::fs::write(&file, note.to_text()) {
            Ok(()) => Some((file, note)),
            Err(e) => {
                log::debug!("the holder of {} is not named: {e}", wait.path.display());
                None
            }
        });
        NamedLock { note, _lock: lock }
    }
}

impl Drop for NamedLock {
    fn drop(&mut self) {
        // With several holders the note is the last one's, and stays when it isn't this one's.
        if let Some((file, note)) = self.note.take()
            && Note::read(&file).as_ref() == Some(&note)
            && let Err(e) = std::fs::remove_file(&file)
        {
            // An old note does no harm: whoever reads it sees that its program has ended or let go.
            log::debug!("the note {} stays: {e}", file.display());
        }
    }
}

/// Where the holder of the lock at `path` names itself.
pub fn note_file(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".holder");
    name.into()
}

fn unix_now() -> u64 {
    // A clock before 1970 only makes the message say "for 0 s".
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Why a lock was not taken.
#[derive(Debug, thiserror::Error)]
pub enum NotTaken {
    /// The lock file can't be opened or locked.
    #[error("the lock {} cannot be taken: {why}. Next: make its folder writable, on a disk of this computer", path.display())]
    Unusable {
        /// The lock file.
        path: PathBuf,
        /// What the system said.
        why: std::io::Error,
    },
    /// Another program still holds it.
    #[error(
        "the lock {} is {holder}, and it was not free after {}. Whether that program still works is not known. Next: look at it; the lock is free when it ends, and then run this again",
        path.display(),
        said_time(*waited)
    )]
    Held {
        /// The lock file.
        path: PathBuf,
        /// Who holds it, in words.
        holder: String,
        /// How long it was waited for.
        waited: Duration,
    },
    /// The caller stopped the wait ([`LockWait::until`]).
    #[error("the wait for the lock {} was stopped", path.display())]
    Stopped {
        /// The lock file.
        path: PathBuf,
    },
}

/// A lock to be waited for. The lock file is made when it is missing and never removed: two could lock one that is.
pub struct LockWait<'a> {
    path: &'a Path,
    what: &'a str,
    mode: Mode,
    holder_limit: Duration,
    at_most: Option<Duration>,
    stop: Option<&'a dyn Fn() -> bool>,
}

impl<'a> LockWait<'a> {
    /// The lock file `path`, for one holder alone. `what` names this program to those who wait, such as "`./dev deps install`"; it holds no
    /// secret and no arguments.
    pub fn new(path: &'a Path, what: &'a str) -> LockWait<'a> {
        LockWait {
            path,
            what,
            mode: Mode::Exclusive,
            holder_limit: HOLDER_LIMIT,
            at_most: None,
            stop: None,
        }
    }

    /// Together with others that take it so.
    #[must_use]
    pub fn shared(mut self) -> LockWait<'a> {
        self.mode = Mode::Shared;
        self
    }

    /// For a holder that may honestly take longer than [`HOLDER_LIMIT`].
    #[must_use]
    pub fn holder_limit(mut self, limit: Duration) -> LockWait<'a> {
        self.holder_limit = limit;
        self
    }

    /// The longest the whole wait takes, however often the holder changes: a person's `--max`, or no wait at all in a test. `None` sets none.
    #[must_use]
    pub fn at_most(mut self, limit: impl Into<Option<Duration>>) -> LockWait<'a> {
        self.at_most = limit.into();
        self
    }

    /// Ends the wait when `stop` says so.
    #[must_use]
    pub fn until(mut self, stop: &'a dyn Fn() -> bool) -> LockWait<'a> {
        self.stop = Some(stop);
        self
    }

    /// Waits for the lock and takes it. `say` hears at once whom it waits for, and then every minute.
    ///
    /// # Errors
    ///
    /// [`NotTaken`], which says what to do next.
    pub fn take(self, say: &mut dyn FnMut(&str)) -> Result<NamedLock, NotTaken> {
        let unusable = |why| NotTaken::Unusable {
            path: self.path.to_path_buf(),
            why,
        };
        let mut options = File::options();
        options.read(true).write(true).create(true).truncate(false);
        let file = options.open(self.path).map_err(unusable)?;
        let door = RealDoor {
            mode: self.mode,
            file: Some(file),
            note: note_file(self.path),
            began: Instant::now(),
        };
        let lock = self.wait_on(door, say)?;
        Ok(NamedLock::new(lock, &self))
    }

    /// The wait at this machine's lock or a test's.
    fn wait_on<D: Door>(
        &self,
        mut door: D,
        say: &mut dyn FnMut(&str),
    ) -> Result<D::Held, NotTaken> {
        let began = door.now();
        let (mut looked, mut held_for) = (began, Duration::ZERO);
        let mut known: Option<Note> = None;
        let mut next_word = began;
        let mut pause = Duration::from_millis(5);
        loop {
            match door.attempt() {
                Ok(Some(held)) => return Ok(held),
                Ok(None) => {}
                Err(why) => {
                    return Err(NotTaken::Unusable {
                        path: self.path.to_path_buf(),
                        why,
                    });
                }
            }
            if self.stop.is_some_and(|stop| stop()) {
                return Err(NotTaken::Stopped {
                    path: self.path.to_path_buf(),
                });
            }
            let now = door.now();
            let holder = door.holder();
            // One that doesn't name itself is not taken for a new one.
            if holder.is_some() && holder != known {
                known.clone_from(&holder);
                held_for = Duration::ZERO;
            } else {
                // Counted look by look: a machine that stood still, with everybody on it, uses none of the holder's time.
                held_for += now.saturating_sub(looked).min(pause * 2);
            }
            looked = now;
            let waited = now.saturating_sub(began);
            let words = || {
                said_holder(
                    holder.as_ref().ok_or_else(|| door.note()),
                    self.mode,
                    door.unix_now(),
                )
            };
            if held_for >= self.holder_limit || self.at_most.is_some_and(|most| waited >= most) {
                return Err(NotTaken::Held {
                    path: self.path.to_path_buf(),
                    holder: words(),
                    waited,
                });
            }
            if now >= next_word {
                say(&format!(
                    "waiting for the lock {}, {}",
                    self.path.display(),
                    words()
                ));
                next_word = now + NEXT_WORD;
            }
            pause = (pause * 2).min(PAUSE);
            let left = self
                .at_most
                .map_or(pause, |most| most.saturating_sub(waited));
            door.pause(pause.min(left));
        }
    }
}

/// What a wait asks of the machine. A test has one with a clock of its own.
trait Door {
    type Held;
    /// Takes the lock if it is free.
    fn attempt(&mut self) -> std::io::Result<Option<Self::Held>>;
    /// What the last holder that named itself wrote.
    fn note(&self) -> Option<Note>;
    /// The same, when that program has not ended.
    fn holder(&self) -> Option<Note> {
        self.note()
            .filter(|note| note.id.presence() != Presence::Gone)
    }
    /// The time since some fixed moment.
    fn now(&self) -> Duration;
    /// Seconds since the Unix epoch.
    fn unix_now(&self) -> u64;
    fn pause(&self, pause: Duration);
}

struct RealDoor {
    mode: Mode,
    /// `None` once the lock is taken.
    file: Option<File>,
    note: PathBuf,
    began: Instant,
}

impl Door for RealDoor {
    type Held = HeldLock;

    fn attempt(&mut self) -> std::io::Result<Option<HeldLock>> {
        let Some(file) = self.file.take() else {
            return Err(std::io::Error::other("the lock was taken before"));
        };
        Ok(match HeldLock::attempt(file, self.mode)? {
            Attempt::Held(held) => Some(held),
            Attempt::Busy(back) => {
                self.file = Some(back);
                None
            }
        })
    }

    fn note(&self) -> Option<Note> {
        Note::read(&self.note)
    }

    fn now(&self) -> Duration {
        self.began.elapsed()
    }

    fn unix_now(&self) -> u64 {
        unix_now()
    }

    fn pause(&self, pause: Duration) {
        std::thread::sleep(pause);
    }
}

/// "held by pid 7 (`./dev deps install`) for 3 minutes". A holder that is not found (`Err`) can run in another container, with process numbers of its
/// own: the last note is shown then, and for no more than it is.
fn said_holder(holder: Result<&Note, Option<Note>>, wanted: Mode, now: u64) -> String {
    let note = match holder {
        Ok(note) => note,
        Err(None) => return "held by another program; which one is not known".into(),
        Err(Some(last)) => {
            return format!(
                "held by another program; which one is not known (the last note says `{}`, and that program is not found here)",
                last.what
            );
        }
    };
    let several = match (note.shared, wanted) {
        // Whoever takes it together with others doesn't wait for those.
        (true, Mode::Exclusive) => ", one of several",
        _ => "",
    };
    format!(
        "held by pid {} (`{}`{several}) for {}",
        note.id.pid(),
        note.what,
        said_time(Duration::from_secs(now.saturating_sub(note.since)))
    )
}

fn said_time(time: Duration) -> impl fmt::Display {
    match time.as_secs() {
        secs @ 0..120 => format!("{secs} s"),
        secs => format!("{} minutes", secs / 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const fn mins(n: u64) -> Duration {
        Duration::from_secs(60 * n)
    }

    fn note(pid: u32) -> Note {
        Note {
            id: ProcessId::new(pid, StartTime::from_micros(u64::from(pid))),
            since: 0,
            shared: false,
            what: format!("job {pid}"),
        }
    }

    /// A lock without a file: each holder has it until its time on the test's own clock, and `None` doesn't name itself. After the last one it
    /// is free. Every pause moves the clock, by `slow` more than it asks for.
    struct Script {
        clock: Cell<Duration>,
        slow: Duration,
        holders: Vec<(Duration, Option<Note>)>,
    }

    impl Script {
        fn new(holders: &[(u64, Option<u32>)]) -> Script {
            Script {
                clock: Cell::default(),
                slow: Duration::ZERO,
                holders: holders
                    .iter()
                    .map(|(until, pid)| (mins(*until), pid.map(note)))
                    .collect(),
            }
        }

        fn at(&self) -> Option<&(Duration, Option<Note>)> {
            self.holders
                .iter()
                .find(|(until, _)| self.clock.get() < *until)
        }
    }

    impl Door for Script {
        type Held = Duration;
        fn attempt(&mut self) -> std::io::Result<Option<Duration>> {
            Ok(self.at().is_none().then(|| self.clock.get()))
        }
        fn note(&self) -> Option<Note> {
            self.at().and_then(|(_, note)| note.clone())
        }
        fn holder(&self) -> Option<Note> {
            self.note()
        }
        fn now(&self) -> Duration {
            self.clock.get()
        }
        fn unix_now(&self) -> u64 {
            self.clock.get().as_secs()
        }
        fn pause(&self, pause: Duration) {
            self.clock.set(self.clock.get() + pause + self.slow);
        }
    }

    /// The minute at which the wait ended (whether it got the lock, and how it says no), and what it said meanwhile.
    fn wait(wait: LockWait<'_>, door: Script) -> (Result<u64, String>, Vec<String>) {
        let mut said = Vec::new();
        let got = wait.wait_on(door, &mut |line| said.push(line.to_string()));
        let minute = |at: Duration| at.as_secs() / 60;
        (got.map(minute).map_err(|no| no.to_string()), said)
    }

    fn lock() -> LockWait<'static> {
        LockWait::new(Path::new("x.lock"), "me")
    }

    #[test]
    fn a_wait_ends_with_the_holder_and_names_it_at_once_and_every_minute() {
        let (got, said) = wait(lock(), Script::new(&[(3, Some(7))]));
        assert_eq!(got, Ok(3));
        assert_eq!(said.len(), 3, "{said:?}");
        assert_eq!(
            said[0],
            "waiting for the lock x.lock, held by pid 7 (`job 7`) for 0 s"
        );
        assert!(said[2].ends_with("for 2 minutes"), "{said:?}");
    }

    #[test]
    fn a_queue_of_honest_holders_is_waited_for_and_one_that_keeps_the_lock_is_not() {
        let queue = [(50, Some(7)), (100, Some(8)), (150, Some(9))];
        assert_eq!(wait(lock(), Script::new(&queue)).0, Ok(150));
        // The second one never lets go: an hour from when it took the lock.
        let (got, _) = wait(lock(), Script::new(&[(50, Some(7)), (900, Some(8))]));
        let no = got.unwrap_err();
        assert!(
            no.contains("held by pid 8 (`job 8`)") && no.contains("after 110 minutes"),
            "{no}"
        );
        assert!(no.contains("not known") && no.contains("Next:"), "{no}");
        // One that can honestly take longer.
        let longer = lock().holder_limit(mins(95));
        assert_eq!(wait(longer, Script::new(&[(90, Some(7))])).0, Ok(90));
    }

    #[test]
    fn a_holder_that_is_not_known_is_said_to_be_so_and_is_no_new_one() {
        let (got, said) = wait(lock(), Script::new(&[(900, None)]));
        assert!(said[0].contains("not known"), "{said:?}");
        assert!(got.unwrap_err().contains("after 60 minutes"));
        // A holder whose note is unreadable for a moment is still the same one.
        let flickers = [(20, Some(7)), (30, None), (900, Some(7))];
        let no = wait(lock(), Script::new(&flickers)).0.unwrap_err();
        assert!(no.contains("after 60 minutes"), "{no}");
    }

    #[test]
    fn a_limit_of_the_caller_holds_however_often_the_holder_changes() {
        let queue: Vec<_> = (1..60).map(|n| (n, Some(n as u32))).collect();
        let no = wait(lock().at_most(mins(10)), Script::new(&queue)).0;
        assert!(no.unwrap_err().contains("after 10 minutes"));
        let (no, said) = wait(lock().at_most(Duration::ZERO), Script::new(&queue));
        assert!(no.is_err() && said.is_empty(), "{no:?} {said:?}");
        let stopped = lock().until(&|| true);
        let no = wait(stopped, Script::new(&queue)).0.unwrap_err();
        assert!(no.contains("was stopped"), "{no}");
    }

    /// A machine that stands still lets nobody work, so that time is not the holder's.
    #[test]
    fn a_machine_that_stands_still_uses_none_of_the_holders_time() {
        let mut door = Script::new(&[(600, Some(7))]);
        door.slow = Duration::from_secs(10);
        assert_eq!(wait(lock(), door).0, Ok(600));
    }

    #[test]
    fn whoever_waits_for_several_holders_hears_that_it_sees_one_of_them() {
        let mut shared = note(7);
        shared.shared = true;
        let said = |wanted| said_holder(Ok(&shared), wanted, 60);
        assert!(said(Mode::Exclusive).contains("one of several"));
        assert!(!said(Mode::Shared).contains("one of several"));
    }

    #[test]
    fn a_note_reads_back_and_half_of_one_is_none() {
        let mine = Note {
            shared: true,
            what: "./dev deps install".into(),
            ..note(7)
        };
        let text = mine.to_text();
        assert_eq!(Note::parse(&text), Some(mine));
        for end in 0..text.len() {
            assert_eq!(Note::parse(&text[..end]), None, "{end}");
        }
        for broken in [
            "",
            "\n",
            "x 1 2 alone a\n",
            "1 2 3 perhaps a\n",
            "9999999999 2 3 alone a\n",
        ] {
            assert_eq!(Note::parse(broken), None, "{broken:?}");
        }
        let steers = Note::parse("1 2 3 alone a\u{1b}[2J\n").unwrap();
        assert_eq!(steers.what, "a[2J");
    }

    /// The real lock: this program holds it and names itself, and the note goes with the lock.
    #[test]
    fn the_holder_of_a_real_lock_is_named_beside_it_while_it_holds_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.lock");
        let take = |what| {
            LockWait::new(&path, what)
                .at_most(Duration::ZERO)
                .take(&mut |_| {})
        };
        let held = take("the first").unwrap();
        let no = take("the second").unwrap_err().to_string();
        let me = format!("held by pid {} (`the first`)", std::process::id());
        assert!(no.contains(&me), "{no}");
        drop(held);
        assert!(!note_file(&path).try_exists().unwrap());
        assert!(path.try_exists().unwrap(), "the lock file stays");
        // What a holder that was killed left behind names nobody, and stops nobody.
        let gone = Note {
            id: ProcessId::new(std::process::id(), StartTime::from_micros(1)),
            ..note(7)
        };
        std::fs::write(note_file(&path), gone.to_text()).unwrap();
        let other = HeldLock::try_lock(File::create(&path).unwrap(), Mode::Exclusive).unwrap();
        let no = take("the second").unwrap_err().to_string();
        assert!(no.contains("which one is not known"), "{no}");
        assert!(no.contains("the last note says `job 7`"), "{no}");
        drop(other);
        take("the second").unwrap();
    }

    #[test]
    fn several_hold_a_shared_lock_and_the_last_note_stays_until_its_holder_goes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.lock");
        let share = |what| {
            LockWait::new(&path, what)
                .shared()
                .at_most(Duration::ZERO)
                .take(&mut |_| {})
        };
        let (first, second) = (share("the first").unwrap(), share("the second").unwrap());
        drop(first);
        let alone = LockWait::new(&path, "me").at_most(Duration::ZERO);
        let no = alone.take(&mut |_| {}).unwrap_err().to_string();
        assert!(no.contains("`the second`, one of several"), "{no}");
        drop(second);
        assert!(!note_file(&path).try_exists().unwrap());
    }
}
