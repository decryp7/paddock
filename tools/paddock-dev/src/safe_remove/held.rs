//! What a removal looked at, held until it is gone. The questions take seconds to minutes, and a name may point to something else by then:
//! another folder, or a link to one. So the folder is opened before the first question, compared with what stands at its path right before
//! the delete, and everything in it is deleted **through the open folder** (`openat`, `unlinkat`), never through the path. Links are not
//! followed at any depth.
//!
//! Windows has no such calls in the standard library: there the folder is compared right before the delete and its contents go by path.

use super::Reason;
use crate::release_isolation::identity::object_of;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};

/// What stands at an entry's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum What {
    File,
    Folder,
    /// A link, a socket and the like.
    Other,
}

/// What stood at a path when the removal began.
pub(super) struct Looked {
    path: PathBuf,
    object: (u64, u128),
    folder: Option<Folder>,
}

impl Looked {
    /// Opens what is at `path`; a file and a link are only remembered.
    pub(super) fn at(path: &Path) -> io::Result<Looked> {
        let is_folder = path.symlink_metadata()?.is_dir();
        let folder = is_folder.then(|| Folder::open(path)).transpose()?;
        let object = match &folder {
            Some(f) => f.object()?,
            None => object_of(path)?,
        };
        Ok(Looked {
            path: path.to_path_buf(),
            object,
            folder,
        })
    }

    /// The open folder; `None` for a file or a link.
    pub(super) fn folder(&self) -> Option<&Folder> {
        self.folder.as_ref()
    }

    /// Gives the folder the name `aside`; what turns out to be another one goes back. Everything after goes on under the new name.
    pub(super) fn set_aside(&mut self, aside: &Path) -> Result<(), Reason> {
        std::fs::rename(&self.path, aside).map_err(|e| format!("it could not be set aside ({e}); nothing was removed"))?;
        let was = std::mem::replace(&mut self.path, aside.to_path_buf());
        if let Err(why) = self.still_there() {
            let back = std::fs::rename(aside, &was);
            return Err(match back {
                Ok(()) => why,
                Err(e) => format!("{why}; it is at {} now and could not be put back ({e})", aside.display()),
            });
        }
        if let Some(folder) = &mut self.folder {
            folder.path = aside.to_path_buf();
        }
        Ok(())
    }

    /// Whether the same thing stands at its path.
    pub(super) fn still_there(&self) -> Result<(), Reason> {
        match object_of(&self.path) {
            Ok(now) if now == self.object => Ok(()),
            Ok(_) => Err("another folder or a link stands there since it was looked at".into()),
            Err(e) => Err(format!("what stands there now cannot be read ({e})")),
        }
    }
}

/// An open folder.
pub(super) struct Folder {
    /// Where it was opened, for messages.
    pub(super) path: PathBuf,
    #[cfg(unix)]
    fd: std::os::fd::OwnedFd,
}

#[cfg(unix)]
impl Folder {
    const HOW: rustix::fs::OFlags = rustix::fs::OFlags::DIRECTORY
        .union(rustix::fs::OFlags::NOFOLLOW)
        .union(rustix::fs::OFlags::CLOEXEC);

    fn open(path: &Path) -> io::Result<Folder> {
        let fd = rustix::fs::open(path, Self::HOW, rustix::fs::Mode::empty())?;
        Ok(Folder {
            path: path.to_path_buf(),
            fd,
        })
    }

    fn object(&self) -> io::Result<(u64, u128)> {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::File::from(self.fd.try_clone()?).metadata()?;
        Ok((meta.dev(), u128::from(meta.ino())))
    }

    pub(super) fn child(&self, name: &OsStr) -> io::Result<Folder> {
        let fd = rustix::fs::openat(&self.fd, name, Self::HOW, rustix::fs::Mode::empty())?;
        Ok(Folder {
            path: self.path.join(name),
            fd,
        })
    }

    pub(super) fn entries(&self) -> io::Result<Vec<(OsString, What)>> {
        use std::os::unix::ffi::OsStrExt;
        let mut out = Vec::new();
        for entry in rustix::fs::Dir::read_from(&self.fd)? {
            let entry = entry?;
            let name = OsStr::from_bytes(entry.file_name().to_bytes());
            if name == "." || name == ".." {
                continue;
            }
            // One that has gone meanwhile needs no removal.
            if let Some(what) = self.what(name)? {
                out.push((name.to_os_string(), what));
            }
        }
        Ok(out)
    }

    pub(super) fn what(&self, name: &OsStr) -> io::Result<Option<What>> {
        use rustix::fs::{AtFlags, FileType, statat};
        match statat(&self.fd, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(s) => Ok(Some(match FileType::from_raw_mode(s.st_mode) {
                FileType::Directory => What::Folder,
                FileType::RegularFile => What::File,
                _ => What::Other,
            })),
            Err(rustix::io::Errno::NOENT) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Removes the file, link or empty folder `name`.
    pub(super) fn remove(&self, name: &OsStr, what: What) -> io::Result<()> {
        use rustix::fs::{AtFlags, unlinkat};
        let how = if what == What::Folder {
            AtFlags::REMOVEDIR
        } else {
            AtFlags::empty()
        };
        Ok(unlinkat(&self.fd, name, how)?)
    }

    pub(super) fn read(&self, name: &OsStr) -> io::Result<Vec<u8>> {
        use rustix::fs::{Mode, OFlags, openat};
        let fd = openat(&self.fd, name, OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())?;
        let mut bytes = Vec::new();
        io::Read::read_to_end(&mut std::fs::File::from(fd), &mut bytes)?;
        Ok(bytes)
    }

    pub(super) fn write(&self, name: &OsStr, bytes: &[u8]) -> io::Result<()> {
        use rustix::fs::{Mode, OFlags, openat};
        let how = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let fd = openat(&self.fd, name, how, Mode::from_raw_mode(0o644))?;
        io::Write::write_all(&mut std::fs::File::from(fd), bytes)
    }

    pub(super) fn make(&self, name: &OsStr) -> io::Result<()> {
        Ok(rustix::fs::mkdirat(&self.fd, name, rustix::fs::Mode::from_raw_mode(0o755))?)
    }
}

#[cfg(not(unix))]
impl Folder {
    fn open(path: &Path) -> io::Result<Folder> {
        std::fs::read_dir(path)?;
        Ok(Folder { path: path.to_path_buf() })
    }

    fn object(&self) -> io::Result<(u64, u128)> {
        object_of(&self.path)
    }

    pub(super) fn child(&self, name: &OsStr) -> io::Result<Folder> {
        Folder::open(&self.path.join(name))
    }

    pub(super) fn entries(&self) -> io::Result<Vec<(OsString, What)>> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(&self.path)? {
            let name = entry?.file_name();
            if let Some(what) = self.what(&name)? {
                out.push((name, what));
            }
        }
        Ok(out)
    }

    pub(super) fn what(&self, name: &OsStr) -> io::Result<Option<What>> {
        match self.path.join(name).symlink_metadata() {
            Ok(m) if m.is_dir() => Ok(Some(What::Folder)),
            Ok(m) if m.is_file() => Ok(Some(What::File)),
            Ok(_) => Ok(Some(What::Other)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Removes the file, link or empty folder `name`. Windows refuses a read-only file until that mark is taken off.
    #[allow(clippy::permissions_set_readonly_false)] // there the flag is the read-only attribute, not the mode bits the lint is about
    pub(super) fn remove(&self, name: &OsStr, what: What) -> io::Result<()> {
        let path = self.path.join(name);
        match what {
            What::Folder => std::fs::remove_dir(&path),
            // It removes a link to a folder as a link; `remove_file` does not.
            What::Other => std::fs::remove_dir_all(&path), // a deleting call of the one removal
            What::File => {
                let gone = std::fs::remove_file(&path);
                if gone.is_err()
                    && let Ok(m) = path.symlink_metadata()
                    && m.permissions().readonly()
                {
                    let mut p = m.permissions();
                    p.set_readonly(false);
                    std::fs::set_permissions(&path, p)?;
                    return std::fs::remove_file(&path);
                }
                gone
            }
        }
    }

    pub(super) fn read(&self, name: &OsStr) -> io::Result<Vec<u8>> {
        std::fs::read(self.path.join(name))
    }

    pub(super) fn write(&self, name: &OsStr, bytes: &[u8]) -> io::Result<()> {
        std::fs::write(self.path.join(name), bytes)
    }

    pub(super) fn make(&self, name: &OsStr) -> io::Result<()> {
        std::fs::create_dir(self.path.join(name))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    /// A folder with a file, beside a link to it.
    fn folder_and_link() -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("precious")).unwrap();
        std::fs::write(d.path().join("precious/thesis.md"), "x").unwrap();
        symlink(d.path().join("precious"), d.path().join("link")).unwrap();
        let link = d.path().join("link");
        (d, link)
    }

    /// The listing says "folder" and a link stands there a moment later: opening it is refused.
    #[test]
    fn a_link_is_never_opened_as_a_folder() {
        let (d, link) = folder_and_link();
        assert!(Folder::open(&link).is_err());
        let top = Folder::open(d.path()).unwrap();
        assert!(top.child(OsStr::new("link")).is_err());
        assert!(top.child(OsStr::new("precious")).is_ok(), "control");
        assert_eq!(top.what(OsStr::new("link")).unwrap(), Some(What::Other));
    }

    /// Another folder that took the name right before the rename goes back to it.
    #[test]
    fn what_is_set_aside_by_mistake_goes_back() {
        let (d, _) = folder_and_link();
        let (path, aside) = (d.path().join("build"), d.path().join("aside"));
        std::fs::create_dir(&path).unwrap();
        let mut looked = Looked::at(&path).unwrap();
        std::fs::rename(&path, d.path().join("moved")).unwrap();
        std::fs::rename(d.path().join("precious"), &path).unwrap();
        assert!(looked.set_aside(&aside).is_err());
        assert!(path.join("thesis.md").is_file() && !aside.exists());
    }
}
