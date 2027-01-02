//! Setting the modification time of a folder or a file, the same on every OS: the one implementation (ER-22) behind production code
//! that marks a folder as used (`paddock-dev`'s tool cache and store) and behind the test kit's `file_time::set_folder_time`.

use std::path::Path;
use std::time::SystemTime;

/// Sets the modification time of `path`, a folder or a file.
///
/// A plain `File::open` cannot do it on Windows: `CreateFileW` opens a folder only with `FILE_FLAG_BACKUP_SEMANTICS` ("You must set
/// this flag to obtain a handle to a directory", the CreateFileW documentation, learn.microsoft.com), and setting a time
/// (`SetFileInformationByHandle`, `FileBasicInfo`) needs `FILE_WRITE_ATTRIBUTES`, which a read-only open does not ask for: the
/// result is `ERROR_ACCESS_DENIED` (os error 5). So on Windows the path is opened for attribute writes only, with that flag (a file
/// opens with it too); elsewhere a plain open is enough. The error says what failed and is for the caller to report: a caller whose
/// behaviour depends on the time (an eviction order, an age) must not discard it.
pub fn set_modified(path: &Path, time: SystemTime) -> std::io::Result<()> {
    open(path)?.set_modified(time)
}

/// Sets when `path`, a folder or a file, came into being: for a test of what goes by that. Linux lets nobody set it.
///
/// # Errors
/// As [`set_modified`].
#[cfg(all(any(test, feature = "test-support"), any(target_os = "macos", windows)))]
pub fn set_created(path: &Path, time: SystemTime) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    use std::os::darwin::fs::FileTimesExt as _;
    #[cfg(windows)]
    use std::os::windows::fs::FileTimesExt as _;
    open(path)?.set_times(std::fs::FileTimes::new().set_created(time))
}

/// Opens `path` so that its times can be set (see [`set_modified`]).
fn open(path: &Path) -> std::io::Result<std::fs::File> {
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
    file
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
            set_modified(p, t).unwrap();
            assert_eq!(
                std::fs::metadata(p).unwrap().modified().unwrap(),
                t,
                "{}",
                p.display()
            );
        }
    }

    #[test]
    fn a_missing_path_is_an_error_not_a_silent_miss() {
        let d = tempfile::tempdir().unwrap();
        assert!(set_modified(&d.path().join("gone"), SystemTime::now()).is_err());
    }
}
