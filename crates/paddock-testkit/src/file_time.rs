//! Setting a file's or folder's modification time in a test (a test ages a folder this way), the same on every OS.

use std::path::Path;
use std::time::SystemTime;

/// Sets the modification time of `path`, a folder or a file; panics with the path and the OS error when it cannot.
///
/// The one implementation is `paddock_env::file_time::set_modified` (why a plain `File::open` fails on Windows is documented there:
/// CI runs 7904 and 8976 and nightly 9727 failed on three hand-made copies). The member audit `folder_time_lint` of paddock-dev flags
/// code that does it by hand.
pub fn set_folder_time(path: &Path, time: SystemTime) {
    paddock_env::file_time::set_modified(path, time)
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
