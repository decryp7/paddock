//! Which volume a folder is on, by the volume's own identity: the volume UUID on a Mac, the file system's UUID on Linux, the volume's GUID
//! path with its serial number on Windows; for a network drive its server and share. A mount point, a drive letter and a name may belong to another drive a moment later.
//!
//! Two volumes that were copied bit by bit from one another can have the same identity. No system tells them apart.
#![allow(unsafe_code)]

use dyno_core::disk::volume::{network_protocol, share_identity, RawMount};
use std::fs::File;
use std::io;
use std::path::Path;

/// The identity of the volume that `open` is on. What was opened stays on its volume, whatever is mounted at its path by then.
///
/// # Errors
/// The volume has none that this system tells (memory file systems, some others that a program makes), or it can't be read. Never an empty text.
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

/// The identity of a volume in the list of mounts, from what the system keeps about it: nothing is opened. That would wake a disk that sleeps,
/// wait for a file system that a program makes, and on a Mac ask the person for the right to read each removable drive.
///
/// # Errors
/// As [`of_open`].
pub fn of_mount(mount: &RawMount) -> io::Result<String> {
    network(&mount.fs, &mount.source).unwrap_or_else(|| sys::of_mount(mount))
}

/// The identity of a network drive from the address that it was mounted with; `None` for any other drive. The address itself goes into no message,
/// because it can hold a password.
fn network(fs: &str, source: &str) -> Option<io::Result<String>> {
    network_protocol(fs)?;
    Some(share_identity(fs, source).ok_or_else(|| none("the address of this network drive can't be read")))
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
pub(crate) fn windows_identity(final_path: &str, serial: u32) -> io::Result<String> {
    let end = final_path.find("}\\").ok_or_else(|| none("no volume GUID"))?;
    if serial == 0 {
        return Err(none("no serial number"));
    }
    Ok(format!("{}|{serial:08x}", &final_path[..end + 2]))
}

/// Windows: the identity of a network drive from the path of an open folder (`\\?\UNC\server\share\folder`); `None` for another path.
#[cfg_attr(not(windows), allow(dead_code))]
fn windows_share(final_path: &str) -> Option<io::Result<String>> {
    let address = final_path.strip_prefix(r"\\?\UNC\")?;
    Some(share_identity("smb", &format!(r"\\{address}")).ok_or_else(|| none("the address of this network drive can't be read")))
}

/// ZFS has no device with a UUID. Its file system number is the random one that each dataset gets when it is made and keeps on the disk:
/// `f_fsid` is `dmu_objset_fsid_guid` in `zfs_statvfs`, and that is `ds_fsid_guid` of the dataset (OpenZFS 2.3.4, read on 31 December 2026:
/// module/os/linux/zfs/zfs_vfsops.c and module/zfs/dsl_dataset.c). When two datasets in use have the same, one gets a new number: then the
/// drive is refused, never mistaken.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn zfs_identity(number: u64) -> io::Result<String> {
    if number == 0 {
        return Err(none("no file system number"));
    }
    Ok(format!("zfs {number:016x}"))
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
    use super::{network, none, uuid_text, RawMount};
    use std::ffi::{c_void, CStr, CString};
    use std::fs::File;
    use std::io;
    use std::os::fd::AsRawFd;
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

    /// The identity of a network drive; `None` for any other.
    fn share(open: &File) -> Option<io::Result<String>> {
        // SAFETY: `statfs` is plain data; zero is a valid bit pattern.
        let mut mount: libc::statfs = unsafe { std::mem::zeroed() };
        // SAFETY: the descriptor is open for the call and the buffer is valid for it.
        if unsafe { libc::fstatfs(open.as_raw_fd(), &raw mut mount) } != 0 {
            return Some(Err(io::Error::last_os_error()));
        }
        // SAFETY: the system ends both texts with a zero, and they live as long as `mount`.
        let [fs, source] =
            [mount.f_fstypename.as_ptr(), mount.f_mntfromname.as_ptr()].map(|t| unsafe { CStr::from_ptr(t) }.to_string_lossy());
        network(&fs, &source)
    }

    pub fn of_open(open: &File) -> io::Result<String> {
        if let Some(share) = share(open) {
            return share;
        }
        // SAFETY: the descriptor is open for the call; `ask` passes a valid list and a buffer of `size` bytes.
        ask(|list, answer, size| unsafe { libc::fgetattrlist(open.as_raw_fd(), list, answer, size, 0) })
    }

    pub fn of_mount(mount: &RawMount) -> io::Result<String> {
        let path = CString::new(mount.scan_root.as_deref().unwrap_or(&mount.mount))?;
        // SAFETY: `path` is NUL-terminated and outlives the call; `ask` passes a valid list and a buffer of `size` bytes.
        ask(|list, answer, size| unsafe { libc::getattrlist(path.as_ptr(), list, answer, size, 0) })
    }

    pub fn open_folder(path: &Path) -> io::Result<File> {
        File::open(path)
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod sys {
    use super::{network, none, zfs_identity, RawMount};
    use std::ffi::CString;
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
        // SAFETY: the descriptor is open for the call and the buffer is valid for it.
        let number = || number(|fs| unsafe { libc::fstatvfs(open.as_raw_fd(), fs) });
        network(&mount.fs, &mount.source).unwrap_or_else(|| own(&mount, number))
    }

    pub fn of_mount(mount: &RawMount) -> io::Result<String> {
        own(mount, || {
            let path = CString::new(mount.mount.as_str())?;
            // SAFETY: `path` is NUL-terminated and outlives the call, and the buffer is valid for it.
            number(|fs| unsafe { libc::statvfs(path.as_ptr(), fs) })
        })
    }

    fn own(mount: &RawMount, number: impl FnOnce() -> io::Result<u64>) -> io::Result<String> {
        if mount.fs == "zfs" {
            return zfs_identity(number()?);
        }
        crate::volumes::linux_identity(Path::new("/dev/disk/by-uuid"), mount).ok_or_else(|| none("no UUID"))
    }

    /// `f_fsid` of a file system.
    fn number(call: impl FnOnce(*mut libc::statvfs) -> i32) -> io::Result<u64> {
        // SAFETY: `statvfs` is plain data; zero is a valid bit pattern.
        let mut fs: libc::statvfs = unsafe { std::mem::zeroed() };
        if call(&raw mut fs) != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(fs.f_fsid)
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
        GetFinalPathNameByHandleW, GetVolumeInformationByHandleW, FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES,
        GETFINALPATHNAMEBYHANDLE_FLAGS, VOLUME_NAME_DOS, VOLUME_NAME_GUID,
    };

    pub fn of_open(open: &File) -> io::Result<String> {
        let handle = HANDLE(open.as_raw_handle());
        let path = match path_of(handle, VOLUME_NAME_GUID) {
            Ok(path) => path,
            // A network drive has no GUID. Its path with the server says which one it is.
            Err(e) => {
                let path = path_of(handle, VOLUME_NAME_DOS)?;
                return super::windows_share(&path).unwrap_or(Err(e));
            }
        };
        let mut serial = 0u32;
        // SAFETY: the handle is open for the call and `serial` is valid for it.
        unsafe { GetVolumeInformationByHandleW(handle, None, Some(&raw mut serial), None, None, None) }
            .map_err(|e| io::Error::from_raw_os_error(e.code().0 & 0xFFFF))?;
        super::windows_identity(&path, serial)
    }

    pub fn of_mount(mount: &super::RawMount) -> io::Result<String> {
        mount
            .identity
            .clone()
            .ok_or_else(|| super::none("no volume GUID or no serial number"))
    }

    fn path_of(handle: HANDLE, kind: GETFINALPATHNAMEBYHANDLE_FLAGS) -> io::Result<String> {
        // The longest path that Windows has.
        let mut path = vec![0u16; 32 * 1024];
        // SAFETY: the handle is open for the call and the buffer is valid for its length.
        let n = unsafe { GetFinalPathNameByHandleW(handle, &mut path, kind) } as usize;
        if n == 0 {
            return Err(io::Error::last_os_error());
        }
        let path = path.get(..n).ok_or_else(|| super::none("its path is too long"))?;
        Ok(String::from_utf16_lossy(path))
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
    fn a_network_drive_is_the_same_from_the_list_and_from_an_open_folder() {
        let opened = windows_share(r"\\?\UNC\NAS\Media\test").unwrap().unwrap();
        assert_eq!(
            Some(opened),
            share_identity("smb", r"\\nas\media"),
            "as WNetGetConnection writes it"
        );
        assert!(windows_share(r"\\?\C:\folder").is_none());
        assert!(network("apfs", "/dev/disk3s1").is_none());
        let refused = network("webdav", "https://alex:sec/ret@nas/dav").unwrap().unwrap_err().to_string();
        assert!(!refused.contains("alex") && !refused.contains("sec"), "{refused}");
    }

    #[test]
    fn a_zfs_dataset_is_its_number_and_zero_is_no_answer() {
        assert_ne!(zfs_identity(1).unwrap(), zfs_identity(2).unwrap());
        assert!(zfs_identity(0).is_err());
    }

    #[test]
    fn a_uuid_is_written_as_macos_writes_it_and_zeros_are_no_answer() {
        let bytes = [0x6f, 0x0a, 0x1b, 0x2c, 0, 1, 0x4a, 0, 0x80, 0, 0, 0, 0, 0, 0, 0xff];
        assert_eq!(uuid_text(bytes).unwrap(), "6F0A1B2C-0001-4A00-8000-0000000000FF");
        assert!(uuid_text([0; 16]).is_err());
    }

    /// Against this computer. A container's own file system has no identity; the build folder can lie on a real drive there.
    #[test]
    fn an_open_file_its_folder_and_the_list_of_mounts_have_one_identity() {
        let build = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
        let places = [
            paddock_testkit::private_tempdir().unwrap(),
            paddock_testkit::PrivateTemp::new_in(&build).unwrap(),
        ];
        let mut without = Vec::new();
        let found = places.into_iter().find_map(|dir| match of_folder(dir.path()) {
            Ok(id) => Some((dir, id)),
            // Windows tells it of every drive of its own.
            Err(e) if e.kind() == io::ErrorKind::Unsupported && !cfg!(windows) => {
                without.push(e.to_string());
                None
            }
            Err(e) => panic!("{e}"),
        });
        let Some((dir, folder)) = found else {
            paddock_testkit::not_measured!(&format!(
                "neither the folder for temporary files nor the build folder has an identity: {without:?}"
            ))
        };
        assert!(!folder.is_empty());
        let file = File::create_new(dir.path().join("file")).unwrap();
        assert_eq!(of_open(&file).unwrap(), folder);
        assert!(of_folder(&dir.path().join("missing")).is_err());
        let listed: Vec<_> = crate::volumes::mounts()
            .unwrap()
            .iter()
            .map(of_mount)
            .filter_map(Result::ok)
            .collect();
        assert!(listed.contains(&folder), "{folder} is not among {listed:?}");
    }
}
