//! A folder without some of its rights for a part of a test, on Unix.

use std::path::{Path, PathBuf};

/// Gives the folder its rights back when it is dropped, also after a panic. Without them nobody can delete it: the test's temp folder stayed on
/// the machine, and `TempDir` says nothing about it.
#[derive(Debug)]
#[must_use = "the folder gets its rights back when this is dropped"]
pub struct ShutFolder {
    path: PathBuf,
    before: std::fs::Permissions,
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
    let before = std::fs::metadata(path)
        .unwrap_or_else(|e| cannot(e))
        .permissions();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .unwrap_or_else(|e| cannot(e));
    ShutFolder {
        path: path.to_path_buf(),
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
        match std::fs::set_permissions(&self.path, self.before.clone()) {
            // The code under test may have removed it (root can).
            Err(e) if e.kind() != std::io::ErrorKind::NotFound && !std::thread::panicking() => {
                panic!("cannot give {} its rights back: {e}", self.path.display())
            }
            _ => {}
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
}
