//! Which volume a folder is on, by the volume's own identity: the volume UUID on a Mac, the file system's UUID on Linux, the volume's GUID
//! path with its serial number on Windows. A mount point, a drive letter and a name may belong to another drive a moment later.
//!
//! Two volumes that were copied bit by bit from one another can have the same identity. No system tells them apart.
#![allow(unsafe_code)]

use std::fs::File;
use std::io;
use std::path::Path;

/// The identity of the volume that `open` is on. What was opened stays on its volume, whatever is mounted at its path by then.
///
/// # Errors
/// The volume has none that this system tells (most network drives, memory file systems), or it can't be read. Never an empty text.
pub fn of_open(open: &File) -> io::Result<String> {
    sys::of_open(open)
}

/// The identity of the volume with the folder `path`, which is opened for it.
///
/// # Errors
/// As [`of_open`], and when the folder can't be opened.
pub fn of_folder(path: &Path) -> io::Result<String> {
    of_open(&sys::open_folder(path)?)
}

/// The identity of the volume mounted at `mount`, for a list. On a Mac nothing is opened, because that would ask the person for the right to
/// read each removable drive.
///
/// # Errors
/// As [`of_folder`].
pub fn of_mount(mount: &Path) -> io::Result<String> {
    #[cfg(target_os = "macos")]
    {
        sys::of_path(mount)
    }
    #[cfg(not(target_os = "macos"))]
    {
        of_folder(mount)
    }
}

fn none(why: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        format!("this drive has no identity that the system tells: {why}"),
    )
}

/// Windows: the identity from the path of an open folder with the volume's GUID in front (`\\?\Volume{...}\folder`) and the serial number. The
/// GUID stays through a reformat and, in a card reader, through a change of the card; the serial number changes with both. So it takes both.
#[cfg_attr(not(windows), allow(dead_code))]
fn windows_identity(final_path: &str, serial: u32) -> io::Result<String> {
    let end = final_path.find("}\\").ok_or_else(|| none("no volume GUID"))?;
    if serial == 0 {
        return Err(none("no serial number"));
    }
    Ok(format!("{}|{serial:08x}", &final_path[..end + 2]))
}

/// A UUID as macOS writes it. All zeros is no answer.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn uuid_text(bytes: [u8; 16]) -> io::Result<String> {
    if bytes == [0; 16] {
        return Err(none("no volume UUID"));
    }
    let hex: Vec<String> = bytes.iter().map(|b| format!("{b:02X}")).collect();
    let part = |from: usize, to: usize| hex[from..to].concat();
    Ok([part(0, 4), part(4, 6), part(6, 8), part(8, 10), part(10, 16)].join("-"))
}

#[cfg(target_os = "macos")]
mod sys {
    use super::{none, uuid_text};
    use std::ffi::{c_void, CString};
    use std::fs::File;
    use std::io;
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    /// What `getattrlist(2)` writes: its length, then the attribute that was asked for.
    #[repr(C, packed(4))]
    struct Answer {
        length: u32,
        uuid: [u8; 16],
    }

    fn ask(call: impl FnOnce(*mut c_void, *mut c_void, usize) -> i32) -> io::Result<String> {
        let mut list = libc::attrlist {
            bitmapcount: libc::ATTR_BIT_MAP_COUNT,
            reserved: 0,
            commonattr: 0,
            volattr: libc::ATTR_VOL_INFO | libc::ATTR_VOL_UUID,
            dirattr: 0,
            fileattr: 0,
            forkattr: 0,
        };
        let mut answer = Answer { length: 0, uuid: [0; 16] };
        let size = std::mem::size_of::<Answer>();
        if call((&raw mut list).cast(), (&raw mut answer).cast(), size) != 0 {
            let e = io::Error::last_os_error();
            return Err(match e.raw_os_error() {
                Some(libc::EINVAL | libc::ENOTSUP) => none("no volume UUID"),
                _ => e,
            });
        }
        if (answer.length as usize) < size {
            return Err(none("no volume UUID"));
        }
        uuid_text(answer.uuid)
    }

    pub fn of_open(open: &File) -> io::Result<String> {
        // SAFETY: the descriptor is open for the call; `ask` passes a valid list and a buffer of `size` bytes.
        ask(|list, answer, size| unsafe { libc::fgetattrlist(open.as_raw_fd(), list, answer, size, 0) })
    }

    pub fn of_path(path: &Path) -> io::Result<String> {
        let path = CString::new(path.as_os_str().as_bytes())?;
        // SAFETY: `path` is NUL-terminated and outlives the call; `ask` passes a valid list and a buffer of `size` bytes.
        ask(|list, answer, size| unsafe { libc::getattrlist(path.as_ptr(), list, answer, size, 0) })
    }

    pub fn open_folder(path: &Path) -> io::Result<File> {
        File::open(path)
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod sys {
    use super::none;
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::Path;

    pub fn of_open(open: &File) -> io::Result<String> {
        // The mount of what is open, not the mount at a path. A device number alone would also be the next stick's.
        let info = std::fs::read_to_string(format!("/proc/self/fdinfo/{}", open.as_raw_fd()))?;
        let id = info.lines().find_map(|l| l.strip_prefix("mnt_id:")).map(str::trim);
        let mounts = std::fs::read_to_string("/proc/self/mountinfo")?;
        let mount = id.and_then(|id| dyno_core::disk::volume::mount_with_id(&mounts, id));
        let mount = mount.ok_or_else(|| none("its mount is not in the list"))?;
        crate::volumes::linux_identity(Path::new("/dev/disk/by-uuid"), &mount).ok_or_else(|| none(&format!("no UUID for {}", mount.source)))
    }

    pub fn open_folder(path: &Path) -> io::Result<File> {
        // Needs no right to read the folder.
        let flags = libc::O_PATH | libc::O_DIRECTORY;
        OpenOptions::new().read(true).custom_flags(flags).open(path)
    }
}

#[cfg(windows)]
mod sys {
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        GetFinalPathNameByHandleW, GetVolumeInformationByHandleW, FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES, VOLUME_NAME_GUID,
    };

    pub fn of_open(open: &File) -> io::Result<String> {
        let handle = HANDLE(open.as_raw_handle());
        // The longest path that Windows has.
        let mut path = vec![0u16; 32 * 1024];
        // SAFETY: the handle is open for the call and the buffer is valid for its length.
        let n = unsafe { GetFinalPathNameByHandleW(handle, &mut path, VOLUME_NAME_GUID) } as usize;
        if n == 0 {
            return Err(io::Error::last_os_error());
        }
        let path = path.get(..n).ok_or_else(|| super::none("its path is too long"))?;
        let mut serial = 0u32;
        // SAFETY: the handle is open for the call and `serial` is valid for it.
        unsafe { GetVolumeInformationByHandleW(handle, None, Some(&raw mut serial), None, None, None) }
            .map_err(|e| io::Error::from_raw_os_error(e.code().0 & 0xFFFF))?;
        super::windows_identity(&String::from_utf16_lossy(path), serial)
    }

    pub fn open_folder(path: &Path) -> io::Result<File> {
        OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES.0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
            .open(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_windows_identity_needs_the_guid_and_the_serial_number() {
        let v = r"\\?\Volume{11111111-2222-3333-4444-555555555555}\";
        let one = windows_identity(&format!("{v}folder"), 0x00ab_cdef).unwrap();
        assert_eq!(one, format!("{v}|00abcdef"));
        assert_eq!(windows_identity(v, 0x00ab_cdef).unwrap(), one, "the folder is no part of it");
        assert_ne!(windows_identity(v, 7).unwrap(), one, "another card in the same reader");
        assert!(windows_identity(v, 0).is_err());
        assert!(windows_identity(r"\\?\UNC\nas\media", 7).is_err());
    }

    #[test]
    fn a_uuid_is_written_as_macos_writes_it_and_zeros_are_no_answer() {
        let bytes = [0x6f, 0x0a, 0x1b, 0x2c, 0, 1, 0x4a, 0, 0x80, 0, 0, 0, 0, 0, 0, 0xff];
        assert_eq!(uuid_text(bytes).unwrap(), "6F0A1B2C-0001-4A00-8000-0000000000FF");
        assert!(uuid_text([0; 16]).is_err());
    }

    /// Against this computer. A container's file system has no identity, and then nothing is measured here.
    #[test]
    fn an_open_file_a_folder_and_the_mount_have_one_identity() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let folder = match of_folder(dir.path()) {
            Ok(id) => id,
            // Windows tells it of every drive of its own.
            Err(e) if e.kind() == io::ErrorKind::Unsupported && !cfg!(windows) => {
                paddock_testkit::not_measured!(&format!("the folder for temporary files has no identity ({e})"))
            }
            Err(e) => panic!("{e}"),
        };
        assert!(!folder.is_empty());
        assert_eq!(of_mount(dir.path()).unwrap(), folder);
        let file = File::create_new(dir.path().join("file")).unwrap();
        assert_eq!(of_open(&file).unwrap(), folder);
        assert!(of_folder(&dir.path().join("missing")).is_err());
    }
}
