//! The notes about part files: what [`crate::write_atomic_with`] writes beside the target until it is whole.
//!
//! An error or a panic takes the part file away at once. A kill or a power cut can't, and the file lies in a folder that a person chose.
//! So each running write has a note with the path of its part file in one folder of the app, and holds a lock on the note for as long as
//! it runs. [`watch_parts`] reads the notes at the next start: a note whose lock is free has lost its write, and the one file that it
//! names is removed. No folder of a person is searched, and nothing is removed because of how it is called.

use crate::{There, there};
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// How a part file's name ends, so that a person who meets one knows what it is.
pub(crate) const PART: &str = "part";
/// Longest note that is read; a path is shorter on every system.
const MAX_NOTE_BYTES: u64 = 64 * 1024;

static NOTES: OnceLock<PathBuf> = OnceLock::new();

/// Removes the part files of writes that ended without an answer, and notes those of this process in `dir` from now on. Returns what
/// was removed. Call it once at the start; without it part files of a killed process stay where they are.
pub fn watch_parts(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    std::fs::create_dir_all(dir)?;
    let removed = remove_left_parts(dir)?;
    if NOTES.set(dir.to_path_buf()).is_err() {
        log::debug!("part files are noted already");
    }
    Ok(removed)
}

fn remove_left_parts(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    crate::test_guard::before_removing(dir);
    let mut removed = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let note = entry?.path();
        match left_by(&note) {
            Ok(Some(part)) => {
                if remove_part(&part) {
                    log::info!(
                        "removed {}, left by a write that was cut off",
                        part.display()
                    );
                    removed.push(part);
                }
            }
            Ok(None) => {}
            Err(e) => log::warn!(
                "the note {} can't be used, so it stays: {e}",
                note.display()
            ),
        }
    }
    Ok(removed)
}

/// The part file that `note` names, when the write that made the note is over. The note is gone then.
fn left_by(note: &Path) -> std::io::Result<Option<PathBuf>> {
    let mut file = OpenOptions::new().read(true).write(true).open(note)?;
    match file.try_lock() {
        Ok(()) => {}
        // Its write still runs.
        Err(TryLockError::WouldBlock) => return Ok(None),
        Err(TryLockError::Error(e)) => return Err(e),
    }
    let mut path = String::new();
    (&mut file).take(MAX_NOTE_BYTES).read_to_string(&mut path)?;
    let part = PathBuf::from(path);
    drop(file);
    if matches!(there(part.symlink_metadata()), There::NotKnown(_)) {
        // A drive that isn't connected now may be there at the next start.
        return Ok(None);
    }
    crate::atomic::remove_left(note);
    Ok((part.is_absolute() && part.extension().is_some_and(|e| e == PART)).then_some(part))
}

fn remove_part(part: &Path) -> bool {
    match there(part.symlink_metadata()) {
        There::Yes(found) if found.is_file() => {
            crate::atomic::remove_left(part);
            matches!(there(part.symlink_metadata()), There::No)
        }
        _ => false,
    }
}

/// The note of one running write; it goes when the write is over.
#[derive(Debug)]
pub(crate) struct Note {
    /// Holds the lock.
    file: Option<File>,
    path: PathBuf,
}

impl Note {
    /// Notes `part`. Without a place for notes, or when it can't be written, the write goes on without one.
    pub(crate) fn of(part: &Path) -> Option<Note> {
        NOTES.get().and_then(|dir| Note::in_folder(dir, part))
    }

    fn in_folder(dir: &Path, part: &Path) -> Option<Note> {
        let name = part.file_name()?.to_string_lossy().into_owned();
        let path = dir.join(format!("{name}.note"));
        match Note::write(&path, part) {
            Ok(file) => Some(Note {
                file: Some(file),
                path,
            }),
            Err(e) => {
                log::warn!("the part file {} is not noted: {e}", part.display());
                None
            }
        }
    }

    fn write(path: &Path, part: &Path) -> std::io::Result<File> {
        let text = part.to_str().ok_or(std::io::ErrorKind::InvalidFilename)?;
        let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
        file.lock()?;
        file.write_all(text.as_bytes())?;
        Ok(file)
    }
}

impl Drop for Note {
    fn drop(&mut self) {
        drop(self.file.take());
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

    #[test]
    fn a_part_file_whose_write_was_cut_off_goes_at_the_next_start() {
        let t = tempfile::tempdir().unwrap();
        let (notes, chosen) = (t.path().join("notes"), t.path().join("chosen"));
        std::fs::create_dir_all(&notes).unwrap();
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
        // What a kill leaves: the note without its lock.
        std::fs::write(notes.join("a.note"), cut.to_str().unwrap()).unwrap();
        let running = Note::in_folder(&notes, &runs).unwrap();

        assert_eq!(remove_left_parts(&notes).unwrap(), [cut]);
        assert_eq!(files(&chosen), ["a.csv", "b.csv.1.part", "film.mkv.part"]);
        assert_eq!(files(&notes), ["b.csv.1.part.note"]);
        drop(running);
        assert!(files(&notes).is_empty());
        assert!(remove_left_parts(&notes).unwrap().is_empty());
    }

    #[test]
    fn a_note_removes_nothing_but_a_part_file() {
        let t = tempfile::tempdir().unwrap();
        let notes = t.path().join("notes");
        std::fs::create_dir(&notes).unwrap();
        let (plain, folder) = (t.path().join("letter.txt"), t.path().join("folder.part"));
        std::fs::write(&plain, "x").unwrap();
        std::fs::create_dir(&folder).unwrap();
        for (i, path) in [
            plain.to_str().unwrap(),
            folder.to_str().unwrap(),
            "here.part",
            "",
        ]
        .iter()
        .enumerate()
        {
            std::fs::write(notes.join(format!("{i}.note")), path).unwrap();
        }
        assert!(remove_left_parts(&notes).unwrap().is_empty());
        assert_eq!(files(t.path()), ["folder.part", "letter.txt", "notes"]);
        assert!(files(&notes).is_empty());
    }
}
