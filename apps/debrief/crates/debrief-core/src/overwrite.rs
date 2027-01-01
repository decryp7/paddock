//! No silent overwrite: every command that writes a file the user chose
//! refuses to replace an existing file unless the user confirmed it.

use std::path::{Path, PathBuf};

/// Suffix of the error message; the UI recognises it and asks before retrying with `overwrite`.
pub const FILE_EXISTS_SUFFIX: &str = " already exists; confirm to replace it";

/// The target file exists and replacing it was not confirmed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}{FILE_EXISTS_SUFFIX}", .0.display())]
pub struct FileExists(pub PathBuf);

/// Ok when `path` may be written: it does not exist yet, or `overwrite` is set.
pub fn check_overwrite(path: &Path, overwrite: bool) -> Result<(), FileExists> {
    if !overwrite && std::fs::symlink_metadata(path).is_ok() {
        return Err(FileExists(path.to_path_buf()));
    }
    Ok(())
}

/// The folder in Debrief's data folder where Debrief, its store worker and its plugins note their unfinished files.
pub const PART_NOTES: &str = "exports";

/// Writes `path` whole or not at all ([`paddock_env::write_atomic_with`]). Where something stands it is refused without `overwrite`:
/// before the work, and again before the new file takes its place, because another program may have made a file meanwhile.
pub fn write_asking<T, E: From<std::io::Error> + From<FileExists>>(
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
        let notes = paddock_env::PartNotes::watch(noted.path(), |_| ());
        let export = |overwrite, meanwhile: &str| {
            write_asking(&notes, &file, overwrite, |new| {
                new.write_all(b"new")?;
                std::fs::write(&file, meanwhile)?;
                anyhow::Ok(())
            })
        };
        let e = export(false, "somebody else's").unwrap_err();
        assert_eq!(e.downcast_ref::<FileExists>(), Some(&FileExists(file.clone())));
        assert_eq!(std::fs::read(&file).unwrap(), b"somebody else's");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "nothing else is left");
        assert!(export(false, "never written").is_err(), "refused before the work, too");
        assert_eq!(std::fs::read(&file).unwrap(), b"somebody else's");
        export(true, "somebody else's").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"new");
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
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
