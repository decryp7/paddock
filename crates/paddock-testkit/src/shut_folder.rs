//! A folder without some of its rights for a part of a test, on Unix.

use std::fs::{File, Permissions};
use std::path::{Path, PathBuf};

/// Gives the folder its rights back when it is dropped, also after a panic. Without them nobody can delete it: the test's temp folder stayed on
/// the machine, and `TempDir` says nothing about it.
///
/// It holds the folder open and never looks for it by its name: a delete renames a folder first, and then the name leads to nothing. The rights
/// did not come back, and the temp folder of a CI job on the Mac stayed (run 13110, 28 December 2026).
#[derive(Debug)]
#[must_use = "the folder gets its rights back when this is dropped"]
pub struct ShutFolder {
    path: PathBuf,
    folder: File,
    before: Permissions,
}

/// Gives `path` the rights `mode` (0o000: nobody may look; 0o555: nobody may write) until the returned value is dropped. Make it after the
/// `TempDir` around it, so that it is dropped first. Root may pass over the rights: ask [`file_rights_hold`] first.
///
/// # Panics
///
/// When the rights cannot be read or set (the test cannot run).
pub fn shut_folder(path: &Path, mode: u32) -> ShutFolder {
    use std::os::unix::fs::PermissionsExt;
    let cannot =
        |e: std::io::Error| -> ! { panic!("cannot set the rights of {}: {e}", path.display()) };
    let folder = File::open(path).unwrap_or_else(|e| cannot(e));
    let before = folder
        .metadata()
        .unwrap_or_else(|e| cannot(e))
        .permissions();
    folder
        .set_permissions(Permissions::from_mode(mode))
        .unwrap_or_else(|e| cannot(e));
    ShutFolder {
        path: path.to_path_buf(),
        folder,
        before,
    }
}

/// Whether the system refuses this process what the rights of a folder forbid. It tries: root may pass over them, but not where that right was
/// taken from it (`setpriv` in CI's Linux jobs), so the user's number says nothing.
///
/// # Panics
///
/// When the folder to try it on cannot be made.
pub fn file_rights_hold() -> bool {
    let d = crate::tempdir();
    let folder = d.path().join("shut");
    std::fs::create_dir(&folder)
        .unwrap_or_else(|e| panic!("cannot make {}: {e}", folder.display()));
    let _shut = shut_folder(&folder, 0o000);
    std::fs::read_dir(&folder).is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied)
}

impl Drop for ShutFolder {
    fn drop(&mut self) {
        // It works too when the code under test has renamed or removed the folder.
        if let Err(e) = self.folder.set_permissions(self.before.clone()) {
            let said = format!("cannot give {} its rights back: {e}", self.path.display());
            if std::thread::panicking() {
                eprintln!("{said}");
            } else {
                panic!("{said}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_shut_folder_is_open_again_at_the_end_and_after_a_panic() {
        let d = crate::tempdir();
        let folder = d.path().join("folder");
        std::fs::create_dir(&folder).unwrap();
        let mode = || std::fs::metadata(&folder).unwrap().permissions().mode() & 0o777;
        let before = mode();
        for panics in [false, true] {
            let at = std::panic::catch_unwind(|| {
                let _shut = shut_folder(&folder, 0o000);
                assert_eq!(mode(), 0o000);
                assert!(!panics);
            });
            assert_eq!(at.is_err(), panics);
            assert_eq!(mode(), before, "panics: {panics}");
        }
        // What this process may do to a folder that lost its rights is what `file_rights_hold` says.
        let shut = shut_folder(&folder, 0o555);
        let refused = std::fs::write(folder.join("file"), "x").is_err();
        assert_eq!(refused, file_rights_hold());
        if !refused {
            std::fs::remove_file(folder.join("file")).unwrap();
        }
        std::fs::remove_dir(&folder).unwrap();
        drop(shut);
        d.close().unwrap();
    }

    /// The delete under test renames the folder, or one around it, before it deletes.
    #[test]
    fn a_shut_folder_gets_its_rights_back_where_it_is_now() {
        for moved in ["build", "build/secret"] {
            let d = crate::tempdir();
            let folder = d.path().join("build/secret");
            std::fs::create_dir_all(folder.join("in")).unwrap();
            let shut = shut_folder(&folder, 0o000);
            let moved_to = d.path().join(format!("{moved}.going"));
            std::fs::rename(d.path().join(moved), moved_to).unwrap();
            drop(shut);
            d.close()
                .unwrap_or_else(|e| panic!("{moved}: the test's folder stays: {e}"));
        }
    }
}
