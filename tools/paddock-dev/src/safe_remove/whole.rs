//! A folder goes whole or stays whole: it is renamed away first and deleted there.
//!
//! A delete that stops half way (the job is cancelled; on Windows somebody has one file open) leaves half a folder under its name, and the next
//! build trusts it: with a build script's output gone and its fingerprint still there, cargo fails, and fails again in every later run until
//! somebody deletes the folder by hand (review of roadmap 1714, 28 December 2026). A rename is one step, and Windows refuses it as long as a
//! file inside is open.

use super::{delete_folder, only_a_tests_own};
use std::io::Error;
use std::path::{Path, PathBuf};

/// What a removal left.
#[derive(Debug)]
pub enum Left {
    /// The folder as it was, under its name.
    Whole(Error),
    /// The rest of it, here. Nobody uses this name, and the next sweep of the place takes it.
    Rest(PathBuf, Error),
}

impl std::fmt::Display for Left {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Left::Whole(why) => write!(f, "it could not be moved away and is as it was: {why}"),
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
    let away = if folder.parent() == Some(going) {
        folder.to_path_buf()
    } else {
        only_a_tests_own(folder).map_err(|why| Left::Whole(Error::other(why)))?;
        let now = std::time::SystemTime::now();
        let nanos = now.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let away = going.join(format!("{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(going)
            .and_then(|()| std::fs::rename(folder, &away))
            .map_err(Left::Whole)?;
        away
    };
    delete_folder(&away).map_err(|why| Left::Rest(away, why))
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
