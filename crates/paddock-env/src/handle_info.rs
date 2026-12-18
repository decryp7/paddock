//! What an open file is, read from its handle on every OS (the one reader, review P2-1 of the paddock-secrets link rule): how many
//! names it has, its size, its size on disk, whether it is a folder, and its volume and file number. The handle, not the path: a
//! path can name another file by the time it is read again, and a caller that judges a file it opened (a secret, a downloaded
//! installer) judges that very file.
//!
//! - Unix: `fstat` through [`std::fs::File::metadata`] (`st_nlink`, `st_size`, `st_blocks`, `st_dev`, `st_ino`).
//! - Windows: `GetFileInformationByHandle` (`nNumberOfLinks`, `dwVolumeSerialNumber`, `nFileIndexHigh`/`Low`) and
//!   `GetFileInformationByHandleEx(FileStandardInfo)` (`EndOfFile`, `AllocationSize`, `Directory`). Microsoft Learn:
//!   "GetFileInformationByHandle function (fileapi.h)", "BY_HANDLE_FILE_INFORMATION structure", "FILE_STANDARD_INFO structure".
//!
//! A file renamed over after it was opened has at most its one pending name (Windows) or none (Unix, `nlink` 0); a hard link made
//! elsewhere is a second name.

use std::fs::File;
use std::io;

/// What [`HandleInfo::of`] read from an open file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HandleInfo {
    /// How many names (hard links) the file has; 0 once every name is gone while it is still open (Unix).
    pub links: u64,
    /// Its length in bytes.
    pub size: u64,
    /// The bytes it takes on disk (Unix: 512-byte blocks; Windows: `AllocationSize`).
    pub allocated: u64,
    /// Whether it is a folder.
    pub directory: bool,
    /// The volume (Unix `st_dev`, Windows the volume serial number).
    pub volume: u64,
    /// The file's number on its volume (Unix `st_ino`, Windows the file index): two names of one file have the same pair.
    pub index: u64,
}

impl HandleInfo {
    /// Reads `file`'s facts from its handle.
    pub fn of(file: &File) -> io::Result<HandleInfo> {
        imp::of(file)
    }

    /// Whether the file has a second name (a hard link someone made): the refusal of a trust-bearing file. One name, or none (a
    /// writer renamed the next value over it after it was opened), is not.
    pub fn has_second_name(&self) -> bool {
        self.links > 1
    }
}

#[cfg(unix)]
mod imp {
    use super::HandleInfo;
    use std::fs::File;
    use std::io;
    use std::os::unix::fs::MetadataExt;

    pub(super) fn of(file: &File) -> io::Result<HandleInfo> {
        let m = file.metadata()?;
        Ok(HandleInfo {
            links: m.nlink(),
            size: m.len(),
            allocated: m.blocks().saturating_mul(512),
            directory: m.is_dir(),
            volume: m.dev(),
            index: m.ino(),
        })
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod imp {
    use super::HandleInfo;
    use std::fs::File;
    use std::io;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_STANDARD_INFO, FileStandardInfo,
        GetFileInformationByHandle, GetFileInformationByHandleEx,
    };

    pub(super) fn of(file: &File) -> io::Result<HandleInfo> {
        let h = file.as_raw_handle() as HANDLE;
        // SAFETY: both structs are plain C data the calls fill; each size passed is the struct's own; the handle is open for the
        // whole call (borrowed from `file`).
        let mut by_handle: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { GetFileInformationByHandle(h, &raw mut by_handle) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut standard: FILE_STANDARD_INFO = unsafe { std::mem::zeroed() };
        let size = u32::try_from(std::mem::size_of::<FILE_STANDARD_INFO>()).unwrap_or(u32::MAX);
        if unsafe {
            GetFileInformationByHandleEx(h, FileStandardInfo, (&raw mut standard).cast(), size)
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(HandleInfo {
            links: u64::from(by_handle.nNumberOfLinks),
            size: u64::try_from(standard.EndOfFile).unwrap_or(0),
            allocated: u64::try_from(standard.AllocationSize).unwrap_or(0),
            directory: standard.Directory,
            volume: u64::from(by_handle.dwVolumeSerialNumber),
            index: (u64::from(by_handle.nFileIndexHigh) << 32) | u64::from(by_handle.nFileIndexLow),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_has_one_name_its_size_and_a_hard_link_is_a_second_name_of_the_same_file() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a");
        std::fs::write(&p, b"12345").unwrap();
        let f = File::open(&p).unwrap();
        let one = HandleInfo::of(&f).unwrap();
        assert_eq!((one.links, one.size, one.directory), (1, 5, false));
        assert!(!one.has_second_name());
        let other = d.path().join("b");
        // conformance: not-a-program — a data file the test links to count its names, never run
        std::fs::hard_link(&p, &other).unwrap();
        let two = HandleInfo::of(&f).unwrap();
        assert_eq!(two.links, 2);
        assert!(two.has_second_name());
        let via_other = HandleInfo::of(&File::open(&other).unwrap()).unwrap();
        assert_eq!(
            (via_other.volume, via_other.index),
            (two.volume, two.index),
            "one file, two names"
        );
        std::fs::remove_file(&other).unwrap();
        assert_eq!(HandleInfo::of(&f).unwrap().links, 1);
    }

    /// A file renamed over after it was opened has no second name: its handle holds a whole earlier file.
    #[test]
    fn a_file_replaced_after_it_was_opened_has_no_second_name() {
        let d = tempfile::tempdir().unwrap();
        let (p, next) = (d.path().join("a"), d.path().join("a.next"));
        std::fs::write(&p, b"old").unwrap();
        let f = File::open(&p).unwrap();
        std::fs::write(&next, b"new").unwrap();
        std::fs::rename(&next, &p).unwrap();
        let info = HandleInfo::of(&f).unwrap();
        assert!(!info.has_second_name(), "{info:?}");
        assert_eq!(info.size, 3);
    }

    /// A folder opens for reading on Unix (Windows needs backup semantics to open one, which std's `File::open` does not ask for).
    #[cfg(unix)]
    #[test]
    fn a_folder_reads_as_one() {
        let d = tempfile::tempdir().unwrap();
        let f = File::open(d.path()).unwrap();
        assert!(HandleInfo::of(&f).unwrap().directory);
    }
}
