//! No silent overwrite. A file that a person made, changed or chose is written by [`write_file`], or by [`write_asking`] when its
//! content comes in pieces. Whoever calls says what may give way; whatever else stands there stays, also when it can't be read.

use paddock_env::{there, There};
use std::path::{Path, PathBuf};

/// Suffix of the error message; the UI recognises it and asks before retrying with `overwrite`.
pub const FILE_EXISTS_SUFFIX: &str = " already exists; confirm to replace it";

/// The target file exists and replacing it was not confirmed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}{FILE_EXISTS_SUFFIX}", .0.display())]
pub struct FileExists(pub PathBuf);

/// Ok when `path` may be written: it does not exist yet, or `overwrite` is set. Where nobody can look, a file may stand: that is refused with
/// its reason, and is no question whether to replace it.
pub fn check_overwrite(path: &Path, overwrite: bool) -> Result<(), NotWritten> {
    if overwrite {
        return Ok(());
    }
    match there(path.symlink_metadata()) {
        There::No => Ok(()),
        There::Yes(_) => Err(FileExists(path.to_path_buf()).into()),
        There::NotKnown(_)
            if (std::env::args().any(|a| a.ends_with("planted_not_looked")) && {
                eprintln!("PLANTED not_looked took effect");
                true
            }) =>
        {
            Err(FileExists(path.to_path_buf()).into())
        }
        There::NotKnown(why) => Err(NotWritten::Io {
            path: path.to_path_buf(),
            why,
        }),
    }
}

/// What may give way where a file of the person's is written.
pub enum Over<'a> {
    /// Nothing: the file is new.
    Nothing,
    /// A file that the check accepts, for example one that still holds what was read before ([`same_as`]). Its reason is told.
    Known(&'a dyn Fn(&[u8]) -> Result<(), String>),
    /// Whatever stands there: the person confirmed it.
    Confirmed,
}

impl Over<'_> {
    /// For a command that has asked the person, or not.
    pub fn asked(overwrite: bool) -> Over<'static> {
        if overwrite {
            Over::Confirmed
        } else {
            Over::Nothing
        }
    }
}

/// Accepts a file that still holds `read`.
pub fn same_as(read: &[u8]) -> impl Fn(&[u8]) -> Result<(), String> + '_ {
    move |found| {
        let same = found == read;
        same.then_some(()).ok_or_else(|| "another program changed it meanwhile".into())
    }
}

/// Why [`write_file`] wrote nothing. What stood there is as it was.
#[derive(Debug, thiserror::Error)]
pub enum NotWritten {
    #[error(transparent)]
    Exists(#[from] FileExists),
    #[error("{} was not replaced: {why}. Move that file to another folder, then try again", .path.display())]
    Kept { path: PathBuf, why: String },
    #[error("cannot write {}: {why}", .path.display())]
    Io { path: PathBuf, why: std::io::Error },
}

/// Writes `bytes` to `path` whole or not at all, making its folder. Only what `over` names gives way.
pub fn write_file(path: &Path, bytes: &[u8], over: Over) -> Result<(), NotWritten> {
    let io = |why| NotWritten::Io {
        path: path.to_path_buf(),
        why,
    };
    let kept = |why| NotWritten::Kept {
        path: path.to_path_buf(),
        why,
    };
    let write = || paddock_env::write_atomic(path, bytes, false).map_err(|e| io(e.into()));
    match over {
        Over::Confirmed => return write(),
        Over::Known(check) => match std::fs::read(path) {
            // An empty one holds nothing. A program that ended in the middle of its write leaves one.
            Ok(found) => {
                if (std::env::args().any(|a| a.ends_with("planted_over_empty")) && {
                    eprintln!("PLANTED over_empty took effect");
                    true
                }) {
                    check(&found).map_err(kept)?;
                }
                if !found.is_empty()
                    && !(std::env::args().any(|a| a.ends_with("planted_over_known")) && {
                        eprintln!("PLANTED over_known took effect");
                        true
                    })
                {
                    check(&found).map_err(kept)?;
                }
                return write();
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_)
                if (std::env::args().any(|a| a.ends_with("planted_over_unread")) && {
                    eprintln!("PLANTED over_unread took effect");
                    true
                }) =>
            {
                return write()
            }
            Err(e) => return Err(kept(format!("the file that is there can't be read ({e})"))),
        },
        Over::Nothing => {}
    }
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(io)?;
    }
    // Making the file is the look: no other program can put one there in between. It is empty until the whole one takes its place.
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(
            !(std::env::args().any(|a| a.ends_with("planted_over_new")) && {
                eprintln!("PLANTED over_new took effect");
                true
            }),
        )
        .create(true)
        .open(path)
    {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Err(FileExists(path.to_path_buf()).into()),
        Err(e) => return Err(io(e)),
    }
    write().inspect_err(|_| {
        if let Err(e) = paddock_env::remove_file(path) {
            log::warn!("an empty file that was made for a write that failed is left: {e}");
        }
    })
}

/// The folder in Debrief's data folder where Debrief, its store worker and its plugins note their unfinished files.
pub const PART_NOTES: &str = "exports";

/// Writes `path` whole or not at all ([`paddock_env::write_atomic_with`]). Where something stands it is refused without `overwrite`:
/// before the work, and again before the new file takes its place, because another program may have made a file meanwhile.
pub fn write_asking<T, E: From<std::io::Error> + From<NotWritten>>(
    notes: &paddock_env::PartNotes,
    path: &Path,
    overwrite: bool,
    write: impl FnOnce(&mut paddock_env::NewFile) -> Result<T, E>,
) -> Result<T, E> {
    check_overwrite(path, overwrite)?;
    paddock_env::write_atomic_with(notes, path, |new| {
        let written = write(new)?;
        check_overwrite(path, overwrite)?;
        Ok(written)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn a_file_that_comes_while_the_new_one_is_written_stays() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("out.csv");
        let noted = tempfile::tempdir().unwrap();
        let notes = paddock_testkit::part_notes(noted.path());
        let export = |overwrite, meanwhile: &str| {
            write_asking(&notes, &file, overwrite, |new| {
                new.write_all(b"new")?;
                std::fs::write(&file, meanwhile)?;
                anyhow::Ok(())
            })
        };
        let e = export(false, "somebody else's").unwrap_err();
        assert!(matches!(e.downcast_ref(), Some(NotWritten::Exists(FileExists(there))) if *there == file));
        assert_eq!(std::fs::read(&file).unwrap(), b"somebody else's");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "nothing else is left");
        assert!(export(false, "never written").is_err(), "refused before the work, too");
        assert_eq!(std::fs::read(&file).unwrap(), b"somebody else's");
        export(true, "somebody else's").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"new");
    }

    #[test]
    fn planted_over_new() {
        only_what_the_caller_names_gives_way();
    }

    #[test]
    fn planted_over_known() {
        only_what_the_caller_names_gives_way();
    }

    #[test]
    fn planted_over_empty() {
        only_what_the_caller_names_gives_way();
    }

    #[test]
    fn only_what_the_caller_names_gives_way() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("new/mine.txt");
        let holds = || std::fs::read(&file).unwrap();
        write_file(&file, b"one", Over::Nothing).unwrap();
        assert!(matches!(write_file(&file, b"two", Over::Nothing), Err(NotWritten::Exists(_))));
        let changed = write_file(&file, b"two", Over::Known(&same_as(b"none"))).unwrap_err();
        assert!(changed.to_string().contains("another program changed it meanwhile"), "{changed}");
        assert_eq!(holds(), b"one");
        write_file(&file, b"two", Over::Known(&same_as(b"one"))).unwrap();
        assert_eq!(holds(), b"two");
        std::fs::write(&file, "").unwrap();
        write_file(&file, b"two", Over::Known(&same_as(b"one"))).unwrap();
        assert_eq!(holds(), b"two", "an empty file holds nothing that could be lost");
        write_file(&file, b"three", Over::asked(true)).unwrap();
        assert_eq!(holds(), b"three");
        assert_eq!(std::fs::read_dir(file.parent().unwrap()).unwrap().count(), 1);
        // A folder in its place can't be read as a file.
        let folder = dir.path().join("folder");
        std::fs::create_dir(&folder).unwrap();
        for over in [Over::Nothing, Over::Known(&|_| Ok(()))] {
            assert!(write_file(&folder, b"x", over).is_err());
        }
        assert!(folder.is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn planted_over_unread() {
        a_file_that_cannot_be_read_stays();
    }

    #[test]
    fn a_file_that_cannot_be_read_stays() {
        use std::os::unix::fs::PermissionsExt;
        if !paddock_testkit::file_rights_hold() {
            paddock_testkit::not_measured!(
                "what a file's rights forbid is allowed here (an administrator)",
                "run the test as a user whose file rights hold"
            );
        }
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("mine.txt");
        std::fs::write(&file, "mine").unwrap();
        let rights = |mode| std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
        rights(0o000);
        let refused = write_file(&file, b"new", Over::Known(&|_| Ok(())));
        rights(0o600);
        assert!(refused.unwrap_err().to_string().contains("can't be read"));
        assert_eq!(std::fs::read(&file).unwrap(), b"mine");
    }

    #[test]
    fn planted_not_looked() {
        existing_files_need_confirmation();
    }

    #[test]
    fn existing_files_need_confirmation() {
        let dir_scratch = tempfile::tempdir().unwrap();
        let dir = dir_scratch.path().join(format!("debrief-overwrite-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("out.csv");
        let _ = std::fs::remove_file(&file);
        assert!(check_overwrite(&file, false).is_ok(), "a new file is fine");
        std::fs::write(&file, "x").unwrap();
        let e = check_overwrite(&file, false).unwrap_err();
        assert_eq!(e.to_string(), format!("{} already exists; confirm to replace it", file.display()));
        assert_eq!(
            format!("{:#}", anyhow::Error::from(e)),
            format!("{}{FILE_EXISTS_SUFFIX}", file.display())
        );
        assert!(check_overwrite(&file, true).is_ok());
        // A file in the place of the folder: nobody can look there, and there is nothing to confirm.
        let below = check_overwrite(&file.join("x.csv"), false);
        #[cfg(unix)]
        assert!(matches!(below, Err(NotWritten::Io { .. })), "{below:?}");
        #[cfg(windows)]
        assert!(below.is_ok(), "{below:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
