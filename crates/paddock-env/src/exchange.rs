//! Two files or folders change places in one step of the system (macOS).
#![allow(unsafe_code)]

use std::ffi::CString;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

/// Gives `one` the place of `other` and the other way round. Both have to be there, on the same disk. A program that ends at any
/// moment leaves the names either as they were or exchanged, never one missing.
///
/// This is about the names only. Whether what is in them is on the disk already is the caller's matter: after a power cut a file that was
/// never flushed can be empty under its new name.
///
/// # Errors
/// Nothing was changed: one is missing, a folder can't be written, or the disk's format has no such step ([`io::ErrorKind::Unsupported`]).
pub fn exchange(one: &Path, other: &Path) -> io::Result<()> {
    let text = |path: &Path| {
        CString::new(path.as_os_str().as_bytes())
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
    };
    let (one, other) = (text(one)?, text(other)?);
    // SAFETY: both are texts with an end, and live until the call returns. It writes to neither.
    let done = unsafe { libc::renamex_np(one.as_ptr(), other.as_ptr(), libc::RENAME_SWAP) };
    if done == 0 {
        return Ok(());
    }
    Err(io::Error::last_os_error())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_folders_change_places_and_a_missing_one_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (one, other) = (dir.path().join("one"), dir.path().join("other"));
        for folder in [&one, &other] {
            std::fs::create_dir(folder).unwrap();
            std::fs::write(folder.join("name"), folder.file_name().unwrap().as_bytes()).unwrap();
        }
        exchange(&one, &other).unwrap();
        assert_eq!(std::fs::read(one.join("name")).unwrap(), b"other");
        assert_eq!(std::fs::read(other.join("name")).unwrap(), b"one");
        let e = exchange(&one, &dir.path().join("none")).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
        assert_eq!(std::fs::read(one.join("name")).unwrap(), b"other");
    }
}
