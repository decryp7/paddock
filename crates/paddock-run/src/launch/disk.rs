//! How long the disk takes to answer: a small file is written and flushed again and again beside the record, on a thread of its own, which also
//! asks for the free room of the step's disk. Nobody waits for that thread, so a disk that hangs in one of the two shows as "no answer for so
//! long" and stops nothing here. Not tried: a flush that never ends may keep this process in the system until the disk answers.
//!
//! **The file has a name only while it is made.** On Unix the name is taken away before the first byte is written; on Windows the system
//! deletes the file when it is closed, also when this process is killed. A kill between the two calls on Unix leaves one empty file in the
//! folder of its own run, and it goes with that folder. So nobody has to look for old ones.

use crate::programs::{DiskAnswer, Reading, Unread};
use std::fs::File;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// What is written: one page.
const PIECE: [u8; 4096] = [b'.'; 4096];

/// The test of the disk; it ends with this value.
pub(super) struct Disk {
    seen: Arc<Mutex<Seen>>,
    /// Its thread stops when this is gone. `None`: the system gave no thread.
    on: Option<Sender<()>>,
}

/// What the tests have shown since the last reading.
#[derive(Default)]
struct Seen {
    /// When the test that has no answer yet began.
    open: Option<Instant>,
    /// The longest answer, or that one failed.
    done: Option<Reading<Duration>>,
    /// Why the first one failed, for a person.
    fault: Option<String>,
    /// The free room, the newest answer.
    room: Option<Reading<u64>>,
}

impl Seen {
    /// The test that was open has ended.
    fn ended(&mut self, took: Duration, said: std::io::Result<()>) {
        self.open = None;
        let new = match said {
            Ok(()) => Ok(took),
            Err(e) => {
                self.fault.get_or_insert_with(|| e.to_string());
                Err(match e.kind() {
                    ErrorKind::PermissionDenied => Unread::NotAllowed,
                    _ => Unread::Failed,
                })
            }
        };
        // One that failed is not hidden behind one that did not.
        self.done = Some(match self.done.take() {
            Some(before) => before.and_then(|a| new.map(|b| a.max(b))),
            None => new,
        });
    }

    /// The free room since the last call. While the disk does not answer, there is none.
    fn take_room(&mut self) -> Reading<u64> {
        self.room.take().unwrap_or(Err(Unread::NoLook))
    }

    /// The longest of all since the last call, the one without an answer too.
    fn take(&mut self, now: Instant) -> Reading<DiskAnswer> {
        let micros = |d: Duration| u64::try_from(d.as_micros()).unwrap_or(u64::MAX);
        let open = self.open.map(|at| now.saturating_duration_since(at));
        match (self.done.take(), open) {
            (Some(Err(why)), _) => Err(why),
            (Some(Ok(done)), Some(open)) if open > done => Ok(DiskAnswer::NotYet(micros(open))),
            (Some(Ok(done)), _) => Ok(DiskAnswer::After(micros(done))),
            (None, Some(open)) => Ok(DiskAnswer::NotYet(micros(open))),
            (None, None) => Err(Unread::NoLook),
        }
    }
}

impl Disk {
    /// Tests the disk with the file `path`, which must not be there, and asks for the free room of the disk of `folder`, every `every`. The
    /// first test comes after half of that: before the first reading, and never in a step that is over sooner.
    pub fn start(path: PathBuf, folder: PathBuf, every: Duration) -> Disk {
        let beside = path.clone();
        Disk::asking(
            every,
            // With `flush` instead, the time would be that of the memory. No test sees that: it needs a disk that holds back.
            move || answers(&path, File::sync_data),
            move || room(&folder, &beside),
        )
    }

    /// [`Disk::start`] over what asks the disk.
    fn asking(
        every: Duration,
        mut ask: impl FnMut() -> std::io::Result<()> + Send + 'static,
        mut room: impl FnMut() -> Reading<u64> + Send + 'static,
    ) -> Disk {
        let seen = Arc::<Mutex<Seen>>::default();
        let (on, off) = channel::<()>();
        let of = Arc::clone(&seen);
        let thread = std::thread::Builder::new().name("launch-disk".into());
        let thread = thread.spawn(move || {
            let mut wait = every / 2;
            // clock: matter — how often the disk is measured; it ends nothing
            while let Err(RecvTimeoutError::Timeout) = off.recv_timeout(wait) {
                let begun = Instant::now();
                lock(&of).open = Some(begun);
                let said = ask();
                let took = begun.elapsed();
                {
                    let mut seen = lock(&of);
                    seen.ended(took, said);
                    seen.open = Some(Instant::now());
                }
                let free = room();
                {
                    let mut seen = lock(&of);
                    seen.open = None;
                    seen.room = Some(free);
                }
                let took = begun.elapsed();
                // A slow disk has as long a pause as it needed for the answers.
                wait = every.saturating_sub(took).max(took);
            }
        });
        let on = match thread {
            Ok(_) => Some(on),
            Err(why) => {
                lock(&seen).fault = Some(format!("there is no thread for it: {why}"));
                None
            }
        };
        Disk { seen, on }
    }

    /// What the disk answered since the last call, and its free room. Never waits for it.
    pub fn read(&self) -> (Reading<DiskAnswer>, Reading<u64>) {
        if self.on.is_none() {
            return (Err(Unread::Failed), Err(Unread::Failed));
        }
        let mut seen = lock(&self.seen);
        (seen.take(Instant::now()), seen.take_room())
    }

    /// No test any more; one that has no answer yet is left alone. Gives why the first one failed, if one did.
    pub fn end(self) -> Option<String> {
        lock(&self.seen).fault.take()
    }
}

/// Held only to read or change a few values, never while the disk is asked.
fn lock(seen: &Mutex<Seen>) -> MutexGuard<'_, Seen> {
    seen.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The bytes a program can still write on the disk of `folder`; the test's file is at `beside`.
#[cfg_attr(
    not(test),
    expect(unused_variables, reason = "a test finds its disk by `beside`")
)]
fn room(folder: &Path, beside: &Path) -> Reading<u64> {
    #[cfg(test)]
    drop(tests::instead(tests::Asked::Room, beside));
    crate::machine::disk_bytes(folder)
        .map(|(free, _)| free)
        .map_err(|_| Unread::Failed)
}

/// Writes a small file at `path` and waits until the disk has it.
fn answers(path: &Path, flush: impl FnOnce(&File) -> std::io::Result<()>) -> std::io::Result<()> {
    #[cfg(test)]
    if let Some(answer) = tests::instead(tests::Asked::File, path) {
        return answer;
    }
    let mut file = nameless(path)?;
    file.write_all(&PIECE)?;
    flush(&file)
}

/// A new file that has no name any more.
#[cfg(unix)]
fn nameless(path: &Path) -> std::io::Result<File> {
    let file = File::options().write(true).create_new(true).open(path)?;
    // The call above has just made it, in the folder of this run: it is no file of anybody else.
    std::fs::remove_file(path)?;
    Ok(file)
}

/// A new file that the system deletes when it is closed.
#[cfg(windows)]
fn nameless(path: &Path) -> std::io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Foundation::GENERIC_WRITE;
    use windows_sys::Win32::Storage::FileSystem::{DELETE, FILE_FLAG_DELETE_ON_CLOSE};
    File::options()
        .write(true)
        .create_new(true)
        .access_mode(GENERIC_WRITE | DELETE)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
        .open(path)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use paddock_testkit::wait::wait_for;

    /// What the disk is asked.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Asked {
        File,
        Room,
    }

    /// What the disk of the folder `.1` does instead of answering: it hangs until its sender is dropped, or gives the error that is sent.
    static HANGS: Mutex<Vec<(Asked, PathBuf, std::sync::mpsc::Receiver<ErrorKind>)>> =
        Mutex::new(Vec::new());

    /// Lets the disk below `folder` hang until the value is dropped or has an error for it. When it is to hang at the free room, the file
    /// before it is answered at once: a real disk that is busy with other work would be the one without an answer.
    pub fn hang(asked: Asked, folder: &Path) -> Sender<ErrorKind> {
        let (goes_on, waits) = channel();
        let mut all = HANGS.lock().unwrap();
        all.push((asked, folder.to_path_buf(), waits));
        goes_on
    }

    /// Whether the test of the disk below `folder` has met the hang.
    pub fn is_met(folder: &Path) -> bool {
        !HANGS.lock().unwrap().iter().any(|(_, f, _)| f == folder)
    }

    pub(super) fn instead(asked: Asked, path: &Path) -> Option<std::io::Result<()>> {
        let mut all = HANGS.lock().unwrap();
        let at = all.iter().position(|(_, f, _)| path.starts_with(f))?;
        if all[at].0 != asked {
            return (asked == Asked::File).then_some(Ok(()));
        }
        let (_, _, waits) = all.remove(at);
        drop(all);
        Some(match waits.recv() {
            Ok(kind) => Err(kind.into()),
            // The test has let go.
            Err(_) => Ok(()),
        })
    }

    const MS: fn(u64) -> Duration = Duration::from_millis;

    /// What the disk answers, however long it takes: a reading can come before the first test and in the middle of one.
    fn answer_of(disk: &Disk) -> Reading<DiskAnswer> {
        wait_for("an answer of the disk", || match disk.read().0 {
            Err(Unread::NoLook) | Ok(DiskAnswer::NotYet(_)) => None,
            said => Some(said),
        })
    }

    /// What each history since the last reading says. The times are given, none is waited for.
    #[test]
    fn a_reading_says_the_longest_answer_and_the_one_that_is_missing() {
        let begun = Instant::now();
        // clock: data — the moment of the reading that is judged
        let now = begun + MS(12_000);
        let failed = || Err(std::io::Error::other("full"));
        let refused = || Err(ErrorKind::PermissionDenied.into());
        type Said = (u64, std::io::Result<()>);
        let table: Vec<(Vec<Said>, bool, Reading<DiskAnswer>)> = vec![
            (vec![], false, Err(Unread::NoLook)),
            (vec![], true, Ok(DiskAnswer::NotYet(12_000_000))),
            (vec![(3, Ok(()))], false, Ok(DiskAnswer::After(3_000))),
            (
                vec![(3, Ok(())), (90, Ok(())), (5, Ok(()))],
                false,
                Ok(DiskAnswer::After(90_000)),
            ),
            (vec![(3, Ok(()))], true, Ok(DiskAnswer::NotYet(12_000_000))),
            (
                vec![(60_000, Ok(()))],
                true,
                Ok(DiskAnswer::After(60_000_000)),
            ),
            (vec![(3, Ok(())), (1, failed())], false, Err(Unread::Failed)),
            (vec![(1, failed()), (3, Ok(()))], false, Err(Unread::Failed)),
            (vec![(1, failed())], true, Err(Unread::Failed)),
            (vec![(1, refused())], false, Err(Unread::NotAllowed)),
        ];
        for (n, (ended, open, says)) in table.into_iter().enumerate() {
            let mut seen = Seen::default();
            for (took, said) in ended {
                // clock: data — an answer that is judged
                seen.ended(MS(took), said);
            }
            seen.open = open.then_some(begun);
            assert_eq!(seen.take(now), says, "case {n}");
            // What was said once is not said again.
            seen.open = None;
            assert_eq!(seen.take(now), Err(Unread::NoLook), "case {n}");
        }
    }

    #[test]
    fn only_the_first_fault_is_kept_for_a_person() {
        let mut seen = Seen::default();
        seen.ended(MS(1), Err(std::io::Error::other("first")));
        seen.ended(MS(1), Err(std::io::Error::other("second")));
        assert_eq!(seen.fault.as_deref(), Some("first"));
    }

    #[test]
    fn the_free_room_is_said_once() {
        let mut seen = Seen {
            room: Some(Ok(5)),
            ..Seen::default()
        };
        assert_eq!(seen.take_room(), Ok(5));
        assert_eq!(
            seen.take_room(),
            Err(Unread::NoLook),
            "an old answer is no new one"
        );
    }

    #[test]
    fn a_real_disk_answers_and_nothing_stays_in_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("disk.tmp");
        // clock: data — how often it asks; the test waits for the answer
        let disk = Disk::start(path, dir.path().into(), MS(2));
        let answer = answer_of(&disk);
        assert!(
            matches!(answer, Ok(DiskAnswer::After(micros)) if micros > 0),
            "{answer:?}"
        );
        let free = wait_for("the free room", || match disk.read().1 {
            Err(Unread::NoLook) => None,
            said => Some(said),
        });
        assert!(free.is_ok_and(|bytes| bytes > 0), "{free:?}");
        assert_eq!(disk.end(), None);
        // The last test may still be on its way; then its file is gone with it.
        wait_for("an empty folder", || {
            (std::fs::read_dir(dir.path()).unwrap().count() == 0).then_some(())
        });
    }

    /// Without the flush the time would be that of the memory. It comes when the whole file is written, and what it says is the answer.
    #[test]
    fn the_file_is_flushed_when_it_is_written() {
        let dir = tempfile::tempdir().unwrap();
        for full in [false, true] {
            let mut flushed = None;
            let said = answers(&dir.path().join("disk.tmp"), |file| {
                flushed = Some(file.metadata()?.len());
                if full {
                    return Err(ErrorKind::StorageFull.into());
                }
                Ok(())
            });
            assert_eq!(flushed, Some(PIECE.len() as u64));
            assert_eq!(said.is_err(), full);
        }
    }

    /// While it is written the file is one that nobody finds (Unix) or that goes when it is closed (Windows).
    #[test]
    fn the_file_is_gone_with_its_handle() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("disk.tmp");
        let mut file = nameless(&path).unwrap();
        let names = || std::fs::read_dir(dir.path()).unwrap().count();
        assert!(cfg!(windows) || names() == 0);
        file.write_all(&PIECE).unwrap();
        file.sync_data().unwrap();
        drop(file);
        assert_eq!(names(), 0);
    }

    /// A file that is there is somebody's: it is neither written nor deleted, and the reading says that it failed. The disk is always slow here:
    /// it goes on only when a reading has met the test that has no answer yet, and that reading is not the answer.
    #[test]
    fn a_file_that_is_there_already_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("disk.tmp");
        std::fs::write(&path, "mine").unwrap();
        assert!(answers(&path, File::sync_data).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "mine");
        let (goes_on, waits) = channel::<()>();
        let ask = move || {
            assert!(waits.recv().is_err());
            answers(&path, File::sync_data)
        };
        // clock: data — how often it asks; the test waits for the answer
        let disk = Disk::asking(MS(2), ask, || Ok(1));
        wait_for("a test without an answer", || {
            matches!(disk.read().0, Ok(DiskAnswer::NotYet(_))).then_some(())
        });
        drop(goes_on);
        assert_eq!(answer_of(&disk), Err(Unread::Failed));
        assert!(disk.end().is_some());
    }

    /// One test at a time, and none while one is open: a disk that hangs is asked once.
    #[test]
    fn a_disk_that_hangs_is_asked_once_and_holds_nobody() {
        let (asked, met) = channel();
        let (goes_on, waits) = channel::<()>();
        // clock: data — how often it would ask, if the first one ended
        let every = MS(2);
        let ask = move || {
            asked.send(()).unwrap();
            assert!(waits.recv().is_err());
            Ok(())
        };
        let disk = Disk::asking(every, ask, || Ok(1));
        met.recv().unwrap();
        // Each reading comes at once, and the time without an answer only grows.
        let mut last = 0;
        for _ in 0..3 {
            let (Ok(DiskAnswer::NotYet(micros)), Err(Unread::NoLook)) = disk.read() else {
                panic!("an answer from a disk that hangs")
            };
            assert!(micros >= last);
            last = micros;
        }
        assert!(met.try_recv().is_err(), "a second test beside the first");
        assert_eq!(disk.end(), None, "the end does not wait for it");
        drop(goes_on);
    }
}
