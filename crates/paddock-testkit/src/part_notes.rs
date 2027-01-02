//! [`part_notes`]: the notes about unfinished files, for a test.

use paddock_env::PartNotes;
use std::path::PathBuf;

/// The notes in `folder`, as a program has them, and back only when the clean-up of earlier writes is over. A program goes on beside that
/// clean-up; a test's folder may go at the end of the test, and the clean-up would then look at a folder that is being removed.
///
/// # Panics
/// The clean-up ended without saying what came of it.
#[must_use]
pub fn part_notes(folder: impl Into<PathBuf>) -> PartNotes {
    let (say, heard) = std::sync::mpsc::channel();
    let notes = PartNotes::watch(folder, move |left| {
        // conformance: dropped-error — the receiver waits below for exactly this, so it is there
        let _ = say.send(left.map(drop));
    });
    heard
        .recv()
        .expect("the clean-up of unfinished files says when it is over")
        .expect("the test's folder for notes can be read");
    notes
}

// A note holds the path as the system writes it; the plain bytes of it are easy to write on Unix only.
#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn what_an_earlier_write_left_is_gone_when_the_notes_are_handed_out() {
        use std::os::unix::ffi::OsStrExt;
        let dir = crate::tempdir();
        let (part, folder) = (dir.path().join("out.csv.part"), dir.path().join("notes"));
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(&part, "half").unwrap();
        std::fs::write(folder.join("note"), part.as_os_str().as_bytes()).unwrap();
        let _notes = part_notes(&folder);
        let gone = std::fs::read(&part).unwrap_err().kind();
        assert_eq!(gone, std::io::ErrorKind::NotFound);
    }
}
