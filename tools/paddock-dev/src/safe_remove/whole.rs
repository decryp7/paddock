//! A folder goes whole or stays whole: it is renamed away first and deleted there.
//!
//! A delete that stops half way (the job is cancelled; on Windows somebody has one file open) leaves half a folder under its name, and the next
//! build trusts it: with a build script's output gone and its fingerprint still there, cargo fails, and fails again in every later run until
//! somebody deletes the folder by hand (review of roadmap 1714, 28 December 2026). A rename is one step, and Windows refuses it as long as a
//! file inside is open.

use super::{delete_folder, only_a_tests_own};
use std::io::Error;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// What a removal left.
#[derive(Debug)]
pub enum Left {
    /// The folder as it was, under its name.
    Whole(Error),
    /// What makes it valid has gone, and at least this part is still under its name.
    Part(PathBuf, Error),
    /// The rest of it, here. Nobody uses this name, and the next sweep of the place takes it.
    Rest(PathBuf, Error),
}

impl std::fmt::Display for Left {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Left::Whole(why) => write!(f, "it could not be moved away and is as it was: {why}"),
            Left::Part(at, why) => write!(
                f,
                "{} could not be moved away, but what makes it valid has gone, so a build makes it again: {why}",
                at.display()
            ),
            Left::Rest(at, why) => write!(f, "its rest is in {} and goes with the next sweep: {why}", at.display()),
        }
    }
}

/// Deletes `folder` by way of `going`, a place on the same volume for folders that are being deleted. What lies in `going` already, the rest
/// of a removal that stopped, is deleted where it is.
///
/// The caller holds what keeps others out of both, and deletes what [`leftovers`] finds there later.
///
/// # Errors
/// What is left, and why.
pub fn delete_whole(folder: &Path, going: &Path) -> Result<(), Left> {
    if folder.parent() == Some(going) {
        return delete_folder(folder).map_err(|why| Left::Rest(folder.to_path_buf(), why));
    }
    delete_together(&[folder.to_path_buf()], going)
}

/// [`delete_whole`] for a thing of several files and folders. The first one is what makes the others valid: it goes first, and as long as it
/// can't be moved away, all of them stay.
///
/// # Errors
/// What is left, and why.
pub fn delete_together(parts: &[PathBuf], going: &Path) -> Result<(), Left> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    for part in parts {
        only_a_tests_own(part).map_err(|why| Left::Whole(Error::other(why)))?;
    }
    let now = std::time::SystemTime::now();
    let nanos = now.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let away = going.join(format!("{}-{nanos}-{n}", std::process::id()));
    std::fs::create_dir_all(going)
        .and_then(|()| std::fs::create_dir(&away))
        .map_err(Left::Whole)?;
    let mut stays = None;
    for (n, part) in parts.iter().enumerate() {
        match std::fs::rename(part, away.join(n.to_string())) {
            Ok(()) => {}
            Err(why) if n == 0 => {
                return Err(Left::Whole(match std::fs::remove_dir(&away) {
                    Ok(()) => why,
                    Err(also) => Error::other(format!("{why}; the empty folder {} stays too: {also}", away.display())),
                }));
            }
            Err(why) => stays = Some(Left::Part(part.clone(), why)),
        }
    }
    delete_folder(&away).map_err(|why| Left::Rest(away, why))?;
    stays.map_or(Ok(()), Err)
}

/// What removals that stopped have left in `going`.
///
/// # Errors
/// The place can't be read, so there may be something.
pub fn leftovers(going: &Path) -> std::io::Result<Vec<PathBuf>> {
    match std::fs::read_dir(going) {
        Ok(entries) => entries.map(|e| e.map(|e| e.path())).collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder with a file in it, and the place for what goes.
    fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let folder = d.path().join("target");
        std::fs::create_dir_all(folder.join("inside")).unwrap();
        std::fs::write(folder.join("inside/a"), "a").unwrap();
        let going = d.path().join(".going");
        (d, folder, going)
    }

    #[test]
    fn a_folder_goes_and_leaves_nothing() {
        let (_d, folder, going) = setup();
        assert!(leftovers(&going).unwrap().is_empty(), "no such place is no leftover");
        delete_whole(&folder, &going).unwrap();
        assert!(!folder.try_exists().unwrap() && leftovers(&going).unwrap().is_empty());
    }

    /// Without the rename the delete would begin in the folder itself.
    #[test]
    fn a_folder_that_cannot_be_renamed_stays_whole() {
        let (_d, folder, going) = setup();
        std::fs::write(&going, "a file in the place's name").unwrap();
        let left = delete_whole(&folder, &going).unwrap_err();
        assert!(
            matches!(left, Left::Whole(_)) && left.to_string().contains("is as it was"),
            "{left}"
        );
        assert_eq!(std::fs::read_to_string(folder.join("inside/a")).unwrap(), "a");
        assert!(leftovers(&going).is_err(), "not known, never none");
    }

    /// Windows deletes the other files of a folder in which one is open, and then stops.
    #[cfg(windows)]
    #[test]
    fn a_folder_with_an_open_file_stays_whole() {
        let (_d, folder, going) = setup();
        std::fs::write(folder.join("open"), "o").unwrap();
        let open = std::fs::File::open(folder.join("open")).unwrap();
        let left = delete_whole(&folder, &going).unwrap_err();
        assert!(matches!(left, Left::Whole(_)), "{left}");
        assert!(folder.join("inside/a").try_exists().unwrap() && folder.join("open").try_exists().unwrap());
        drop(open);
        delete_whole(&folder, &going).unwrap();
    }

    #[test]
    fn parts_go_together_and_all_stay_when_the_first_one_cannot_go() {
        let (d, folder, going) = setup();
        let file = d.path().join("file");
        let parts = [folder.clone(), file.clone()];
        std::fs::write(&file, "f").unwrap();
        delete_together(&parts, &going).unwrap();
        assert!(!folder.try_exists().unwrap() && !file.try_exists().unwrap() && leftovers(&going).unwrap().is_empty());
        // The first one isn't there.
        std::fs::write(&file, "f").unwrap();
        assert!(matches!(delete_together(&parts, &going).unwrap_err(), Left::Whole(_)));
        assert!(file.try_exists().unwrap() && leftovers(&going).unwrap().is_empty());
        // The second one isn't there: what makes it valid goes, and it is named.
        std::fs::create_dir(&folder).unwrap();
        std::fs::remove_file(&file).unwrap();
        let left = delete_together(&parts, &going).unwrap_err();
        assert!(matches!(&left, Left::Part(at, _) if *at == file), "{left}");
        assert!(!folder.try_exists().unwrap() && leftovers(&going).unwrap().is_empty());
    }

    #[test]
    fn the_rest_of_a_removal_that_stopped_is_found_and_goes() {
        let (_d, folder, going) = setup();
        std::fs::create_dir(&going).unwrap();
        std::fs::rename(&folder, going.join("1-1")).unwrap();
        let found = leftovers(&going).unwrap();
        assert_eq!(found, [going.join("1-1")]);
        delete_whole(&found[0], &going).unwrap();
        assert!(leftovers(&going).unwrap().is_empty());
    }
}
