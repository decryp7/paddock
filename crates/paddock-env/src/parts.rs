//! The notes about part files: what [`crate::write_atomic_with`] writes beside the target until it is whole.
//!
//! An error or a panic takes the part file away at once. A kill or a power cut can't, and the file lies in a folder that a person chose.
//! So each running write has a note with the path of its part file in one folder of the app, and holds a lock on the note for as long as
//! it runs. Nobody writes without that folder: [`PartNotes`] is what a write asks for, and making one reads the notes that are there. A
//! note whose lock is free has lost its write, and the one file that it names is removed. No folder of a person is searched, and nothing
//! is removed because of how it is called. Several programs may share one folder.

use crate::held_lock::{HeldLock, Mode};
use crate::{There, there};
use std::fs::OpenOptions;
use std::io::{Read, Result, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

/// How a part file's name ends, so that a person who meets one knows what it is.
pub(crate) const PART: &str = "part";
/// Longest note that is read; a path is shorter on every system.
const MAX_NOTE_BYTES: u64 = 64 * 1024;
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// How long a part file may be out of reach before a person is told: a drive that is connected now and then has come back by then.
const LONG_AWAY: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// Where the writes of this program note their part files. See the module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartNotes {
    dir: PathBuf,
}

/// What reading the notes of earlier writes led to.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct LeftParts {
    /// Part files that were removed.
    pub removed: Vec<PathBuf>,
    /// Part files that nobody could reach for 30 days. Their notes stay; a person can connect the drive, or remove the note.
    pub out_of_reach: Vec<OutOfReach>,
}

/// A part file that can't be reached, and the note that keeps its path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutOfReach {
    pub part: PathBuf,
    pub note: PathBuf,
}

impl PartNotes {
    /// The notes in `dir`, which is made when it isn't there. What earlier writes left is removed on a thread of its own, because a target
    /// may lie on a slow network drive; `then` hears what came of it. Call it once at the start of the program.
    pub fn watch(
        dir: impl Into<PathBuf>,
        then: impl FnOnce(Result<LeftParts>) + Send + 'static,
    ) -> PartNotes {
        let notes = PartNotes { dir: dir.into() };
        let clean = notes.clone();
        let made = std::fs::create_dir_all(&notes.dir);
        let thread = std::thread::Builder::new().name("part-files".into());
        let work = move || then(made.and_then(|()| clean.clean(SystemTime::now())));
        if let Err(e) = thread.spawn(work) {
            log::warn!("what cut-off writes left is not removed before the next start: {e}");
        }
        notes
    }

    /// Notes `part`, until the note is dropped. Without a note nobody would find the file after a kill, so then there is no write.
    pub(crate) fn note(&self, part: &Path) -> Result<Note> {
        Note::make(&self.dir, part).map_err(|e| {
            let why = format!(
                "can't note the unfinished file {} in {}: {e}",
                part.display(),
                self.dir.display()
            );
            std::io::Error::new(e.kind(), why)
        })
    }

    /// Notes in a folder of the test.
    #[cfg(test)]
    pub(crate) fn in_folder(dir: &Path) -> PartNotes {
        PartNotes { dir: dir.into() }
    }

    fn clean(&self, now: SystemTime) -> Result<LeftParts> {
        crate::test_guard::before_removing(&self.dir);
        let mut left = LeftParts::default();
        for entry in std::fs::read_dir(&self.dir)? {
            let note = entry?.path();
            match settle(&note, now) {
                Ok(Settled::Removed(part)) => {
                    log::info!(
                        "removed {}, left by a write that was cut off",
                        part.display()
                    );
                    left.removed.push(part);
                }
                Ok(Settled::LongAway(part)) => {
                    left.out_of_reach.push(OutOfReach { part, note });
                }
                Ok(Settled::Nothing) => {}
                Err(e) => log::warn!(
                    "the note {} can't be used, so it stays: {e}",
                    note.display()
                ),
            }
        }
        Ok(left)
    }
}

/// Writes down what [`PartNotes::watch`] found: for a program without a window of its own.
pub fn log_left_parts(left: Result<LeftParts>) {
    match left {
        Ok(left) => {
            for away in left.out_of_reach {
                log::warn!("{}", away.advice());
            }
        }
        Err(e) => log::warn!("what cut-off writes left can't be looked up, so it stays: {e}"),
    }
}

impl OutOfReach {
    /// What a person can do.
    pub fn advice(&self) -> String {
        format!(
            "{} is the rest of a file that was never finished, and its drive or folder can't be reached. Connect it, and the next \
             start removes the rest. If it is gone for good, delete {}.",
            self.part.display(),
            self.note.display()
        )
    }
}

/// What became of one note.
enum Settled {
    Removed(PathBuf),
    LongAway(PathBuf),
    /// Its write still runs, its part file is gone or can't be reached at the moment, or it names none of ours.
    Nothing,
}

/// Removes the part file that `note` names when its write is over, and then the note: in this order, so that a kill in between leaves the
/// note for the next start.
fn settle(note: &Path, now: SystemTime) -> Result<Settled> {
    let file = match OpenOptions::new().read(true).write(true).open(note) {
        Ok(file) => file,
        // Its write has ended meanwhile, or another program has settled it.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Settled::Nothing),
        Err(e) => return Err(e),
    };
    let Some(held) = HeldLock::try_lock(file, Mode::Exclusive)? else {
        return Ok(Settled::Nothing);
    };
    let mut path = Vec::new();
    held.file().take(MAX_NOTE_BYTES).read_to_end(&mut path)?;
    let age = now.duration_since(held.file().metadata()?.modified()?);
    // conformance: dropped-error — a note from the future is new
    let age = age.unwrap_or_default();
    if path.is_empty() && age < DAY {
        // Its write has made it and not locked it yet.
        return Ok(Settled::Nothing);
    }
    let part = path_of(path)?;
    let ours = part.is_absolute() && part.extension().is_some_and(|e| e == PART);
    let settled = match reach(&part) {
        _ if !ours => Settled::Nothing,
        Reach::NotNow if age > LONG_AWAY => return Ok(Settled::LongAway(part)),
        Reach::NotNow => return Ok(Settled::Nothing),
        Reach::Gone | Reach::SomethingElse => Settled::Nothing,
        Reach::There => {
            crate::remove_file(&part)?;
            Settled::Removed(part)
        }
    };
    // Windows removes no file that is open.
    drop(held);
    crate::atomic::remove_left(note);
    Ok(settled)
}

#[derive(Debug, PartialEq, Eq)]
enum Reach {
    There,
    /// It is not in its folder, and the folder is there.
    Gone,
    /// Its drive isn't connected, its folder isn't there, or nobody may look.
    NotNow,
    /// Something has its name that is no file.
    SomethingElse,
}

fn reach(part: &Path) -> Reach {
    match there(part.symlink_metadata()) {
        There::Yes(found) if found.is_file() => Reach::There,
        There::Yes(_) => Reach::SomethingElse,
        There::NotKnown(_) => Reach::NotNow,
        There::No => {
            let folder = part.parent().map(|folder| there(folder.metadata()));
            match folder {
                Some(There::Yes(found)) if found.is_dir() => Reach::Gone,
                _ => Reach::NotNow,
            }
        }
    }
}

#[cfg(unix)]
fn bytes_of(path: &Path) -> Result<Vec<u8>> {
    use std::os::unix::ffi::OsStrExt;
    Ok(path.as_os_str().as_bytes().to_vec())
}

#[cfg(unix)]
fn path_of(bytes: Vec<u8>) -> Result<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    Ok(std::ffi::OsString::from_vec(bytes).into())
}

#[cfg(not(unix))]
fn bytes_of(path: &Path) -> Result<Vec<u8>> {
    let text = path.to_str().ok_or(std::io::ErrorKind::InvalidFilename)?;
    Ok(text.as_bytes().to_vec())
}

#[cfg(not(unix))]
fn path_of(bytes: Vec<u8>) -> Result<PathBuf> {
    let text = String::from_utf8(bytes).map_err(|_| std::io::ErrorKind::InvalidData)?;
    Ok(text.into())
}

/// The note of one running write; it goes when the write is over.
#[derive(Debug)]
pub(crate) struct Note {
    held: Option<HeldLock>,
    path: PathBuf,
}

impl Note {
    fn make(dir: &Path, part: &Path) -> Result<Note> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let bytes = bytes_of(part)?;
        std::fs::create_dir_all(dir)?;
        let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
        // conformance: dropped-error — before 1970 the numbers beside it still make the name a new one
        let now = since.map_or(0, |d| d.as_nanos());
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("{now:x}-{}-{n}.note", std::process::id()));
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        // From here on the note goes again when something fails.
        let mut note = Note { held: None, path };
        let held = HeldLock::lock(file, Mode::Exclusive)?;
        held.file().write_all(&bytes)?;
        // On the disk before the part file is made: a power cut may not leave the file without its note.
        held.file().sync_all()?;
        note.held = Some(held);
        Ok(note)
    }
}

impl Drop for Note {
    fn drop(&mut self) {
        drop(self.held.take());
        crate::atomic::remove_left(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// The folder of the test, and the notes in it.
    fn notes() -> (tempfile::TempDir, PartNotes) {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("notes");
        std::fs::create_dir(&dir).unwrap();
        (t, PartNotes { dir })
    }

    /// What a kill leaves: the note without its lock.
    fn left(notes: &PartNotes, name: &str, part: &Path) -> PathBuf {
        let note = notes.dir.join(name);
        std::fs::write(&note, bytes_of(part).unwrap()).unwrap();
        note
    }

    fn removed(parts: impl Into<Vec<PathBuf>>) -> LeftParts {
        LeftParts {
            removed: parts.into(),
            out_of_reach: Vec::new(),
        }
    }

    #[test]
    fn a_part_file_whose_write_was_cut_off_goes_at_the_next_start() {
        let (t, notes) = notes();
        let chosen = t.path().join("chosen");
        std::fs::create_dir(&chosen).unwrap();
        let file = |name: &str| {
            let path = chosen.join(name);
            std::fs::write(&path, "x").unwrap();
            path
        };
        let (cut, runs) = (file("a.csv.1.part"), file("b.csv.1.part"));
        file("a.csv");
        // Nobody noted this one: it belongs to somebody else.
        file("film.mkv.part");
        left(&notes, "a.note", &cut);
        let running = notes.note(&runs).unwrap();

        let (say, heard) = std::sync::mpsc::channel();
        PartNotes::watch(&notes.dir, move |left| say.send(left.unwrap()).unwrap());
        let found = heard.recv_timeout(crate::hang_guard::HANG_GUARD).unwrap();
        assert_eq!(found, removed([cut]));
        assert_eq!(files(&chosen), ["a.csv", "b.csv.1.part", "film.mkv.part"]);
        assert_eq!(files(&notes.dir).len(), 1);
        drop(running);
        assert!(files(&notes.dir).is_empty());
        assert_eq!(notes.clean(SystemTime::now()).unwrap(), removed([]));
    }

    #[test]
    fn a_note_removes_nothing_but_a_part_file() {
        let (t, notes) = notes();
        let (plain, folder) = (t.path().join("letter.txt"), t.path().join("folder.part"));
        std::fs::write(&plain, "x").unwrap();
        std::fs::create_dir(&folder).unwrap();
        for (i, path) in [&plain, &folder, Path::new("here.part")].iter().enumerate() {
            left(&notes, &format!("{i}.note"), path);
        }
        assert_eq!(notes.clean(SystemTime::now()).unwrap(), removed([]));
        assert_eq!(files(t.path()), ["folder.part", "letter.txt", "notes"]);
        assert!(files(&notes.dir).is_empty());
    }

    /// A drive that isn't connected answers as a folder that isn't there.
    #[test]
    fn a_note_stays_until_its_part_file_is_gone_from_a_folder_that_is_there() {
        let (t, notes) = notes();
        let drive = t.path().join("drive");
        let part = drive.join("a.csv.1.part");
        let note = left(&notes, "a.note", &part);
        let now = std::fs::metadata(&note).unwrap().modified().unwrap();
        assert_eq!(notes.clean(now).unwrap(), removed([]));
        assert_eq!(notes.clean(now + LONG_AWAY).unwrap(), removed([]));
        let long = OutOfReach {
            part: part.clone(),
            note: note.clone(),
        };
        let found = notes.clean(now + LONG_AWAY + DAY).unwrap();
        assert_eq!((found.removed, found.out_of_reach), (vec![], vec![long]));
        assert_eq!(files(&notes.dir), ["a.note"], "it is named and stays");

        std::fs::create_dir(&drive).unwrap();
        std::fs::write(&part, "x").unwrap();
        assert_eq!(notes.clean(now).unwrap(), removed([part.clone()]));
        assert!(files(&notes.dir).is_empty() && files(&drive).is_empty());

        left(&notes, "b.note", &part);
        assert_eq!(notes.clean(now).unwrap(), removed([]));
        assert!(files(&notes.dir).is_empty(), "the part file is gone");
    }

    /// Another program is about to write its path into it.
    #[test]
    fn an_empty_note_stays_for_a_day() {
        let (_t, notes) = notes();
        let note = left(&notes, "a.note", Path::new(""));
        let now = std::fs::metadata(&note).unwrap().modified().unwrap();
        notes.clean(now).unwrap();
        assert_eq!(files(&notes.dir), ["a.note"]);
        notes.clean(now + DAY).unwrap();
        assert!(files(&notes.dir).is_empty());
    }

    #[test]
    fn without_a_place_for_its_note_nothing_is_written() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("notes");
        std::fs::write(&dir, "a file").unwrap();
        let target = t.path().join("a.csv");
        let write = |new: &mut crate::NewFile| new.write_all(b"x");
        let e = crate::write_atomic_with(&PartNotes { dir }, &target, write).unwrap_err();
        assert!(
            e.to_string().contains("can't note the unfinished file"),
            "{e}"
        );
        assert_eq!(files(t.path()), ["notes"]);
    }
}
