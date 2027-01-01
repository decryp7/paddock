//! When the files of the macOS system log were made: the log begins with its oldest one.

use std::path::Path;
use std::time::SystemTime;

/// When each log file in `folder` was made.
///
/// # Errors
/// The folder, or one of its log files, could not be read.
pub(super) fn made(folder: &Path) -> std::io::Result<Vec<SystemTime>> {
    let mut made = Vec::new();
    for file in std::fs::read_dir(folder)? {
        let name = file?.file_name();
        let Some(name) = name.to_str().filter(|name| name.ends_with(".tracev3")) else {
            continue;
        };
        match std::fs::metadata(folder.join(name)).and_then(|about| about.created()) {
            Ok(at) => made.push(at),
            // The system has just removed it.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(made)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No file is given another time here: only macOS moves the time when a file was made together with its last change.
    #[test]
    fn each_log_file_says_when_it_was_made_and_other_files_do_not_count() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        for name in ["1.tracev3", "2.tracev3", "other"] {
            std::fs::write(dir.path().join(name), "").unwrap();
        }
        let mut expected = ["1.tracev3", "2.tracev3"].map(|name| std::fs::metadata(dir.path().join(name)).unwrap().created().unwrap());
        let mut found = made(dir.path()).unwrap();
        expected.sort();
        found.sort();
        assert_eq!(found, expected);
        assert!(made(&dir.path().join("nope")).is_err());
    }
}
