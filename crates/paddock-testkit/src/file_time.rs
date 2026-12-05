//! Setting a file's or folder's modification time in a test (a test ages a folder this way), the same on every OS.

use std::path::Path;
use std::time::SystemTime;

/// Sets the modification time of `path`, a folder or a file; panics with the path and the OS error when it cannot.
///
/// A plain `File::open` cannot do it on Windows: `CreateFileW` opens a folder only with `FILE_FLAG_BACKUP_SEMANTICS` ("You must set
/// this flag to obtain a handle to a directory", the CreateFileW documentation, learn.microsoft.com), and setting a time
/// (`SetFileInformationByHandle`, `FileBasicInfo`) needs `FILE_WRITE_ATTRIBUTES`, which a read-only open does not ask for: the
/// result is `ERROR_ACCESS_DENIED` (os error 5). So on Windows the path is opened for attribute writes only, with that flag (a file
/// opens with it too); elsewhere a plain open is enough. Before this one setter, three copies of the plain open failed on the Windows
/// runner: CI runs 7904 and 8976 and nightly 9727. The member audit `folder_time_lint` of paddock-dev flags a test that does it by hand.
pub fn set_folder_time(path: &Path, time: SystemTime) {
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_WRITE_ATTRIBUTES: u32 = 0x0100;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        std::fs::OpenOptions::new()
            .access_mode(FILE_WRITE_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
    };
    #[cfg(not(windows))]
    let file = std::fs::File::open(path);
    file.and_then(|f| f.set_modified(time))
        .unwrap_or_else(|e| panic!("cannot set the time of {}: {e}", path.display()));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_folder_and_a_file_get_the_time_they_are_given() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("f");
        std::fs::write(&file, b"x").unwrap();
        let t = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        for p in [d.path(), file.as_path()] {
            set_folder_time(p, t);
            assert_eq!(
                std::fs::metadata(p).unwrap().modified().unwrap(),
                t,
                "{}",
                p.display()
            );
        }
    }

    #[test]
    #[should_panic(expected = "cannot set the time of")]
    fn a_missing_path_panics_with_its_name() {
        let d = tempfile::tempdir().unwrap();
        set_folder_time(&d.path().join("gone"), SystemTime::now());
    }
}
