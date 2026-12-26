//! Putting a program file in place to run it: [`place`], the one way Paddock makes a second name for a program it will start
//! (rule 112).
//!
//! On macOS it copies. syspolicyd scans a provenance-tagged program when it starts (the kernel's AppleSystemPolicy holds the exec
//! meanwhile), and when the path it scans is gone it ends a process that shares the inode with SIGKILL: `Unable (errno: 2) to read
//! file at <private> for pid: N`, `Terminating process due to Malware rejection: N`, then `ASP: Security policy would not allow
//! process`. A hard link whose other links can be removed (a test's scratch folder, a run's hold, a cache entry replaced by a rename)
//! is that inode. Measured on the Mac mini, 16 to 24 workers: hard links whose folders are removed, 14 kills in 26,000 starts;
//! copies, 0 in 26,000 (docs/lessons.md, "A removed hard link of a program gets its siblings killed on macOS"; the same report with a
//! build cache: <https://developer.apple.com/forums/thread/663456>). On APFS `std::fs::copy` is a clone (`fclonefileat`): no bytes
//! are written and the copy is an inode of its own.
//!
//! Elsewhere it hard-links, and copies where a link cannot be made (another volume, a file system without links, NTFS's limit of 1024
//! links). A link costs nothing, and on Windows a hard link of a program that already ran is not a new program to Defender's
//! first-run scan.

use crate::{There, there};
use std::io;
use std::path::Path;

/// How [`place`] put the program in place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placed {
    /// A hard link: one more name for the same file.
    Linked,
    /// A copy (a clone on APFS): a file of its own.
    Copied,
}

/// Whether this platform may run a program through a hard link (see the module): false on macOS.
pub const LINKS_PROGRAMS: bool = !cfg!(target_os = "macos");

/// Puts the program `src` at `dst`, which must not exist: a copy on macOS, else a hard link, or a copy where a link cannot be made.
/// The copy keeps the permissions (and on APFS the extended attributes) of `src`.
///
/// # Errors
///
/// When `dst` exists, `src` cannot be read, or `dst` cannot be written; the error names both paths.
pub fn place(src: &Path, dst: &Path) -> io::Result<Placed> {
    place_with(src, dst, LINKS_PROGRAMS)
}

/// [`place`] with the platform's choice given, so both ways are tested on every OS.
pub fn place_with(src: &Path, dst: &Path, link: bool) -> io::Result<Placed> {
    let named = |e: io::Error, what: &str| {
        io::Error::new(
            e.kind(),
            format!("cannot {what} {} as {}: {e}", src.display(), dst.display()),
        )
    };
    if link {
        match std::fs::hard_link(src, dst) {
            Ok(()) => return Ok(Placed::Linked),
            // A name that is taken stays taken: a copy would replace another program.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Err(named(e, "link")),
            // conformance: dropped-error — a copy does the same, its own error is told, and `Placed::Copied` says that it is one
            Err(_) => {}
        }
    }
    match there(dst.symlink_metadata()) {
        There::Yes(_) => {
            return Err(named(io::Error::from(io::ErrorKind::AlreadyExists), "copy"));
        }
        There::No => {}
        There::NotKnown(why) => return Err(named(why, "copy")),
    }
    std::fs::copy(src, dst)
        .map(|_| Placed::Copied)
        .map_err(|e| named(e, "copy"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(dir: &Path) -> std::path::PathBuf {
        let p = dir.join("prog");
        std::fs::write(&p, b"#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        p
    }

    #[test]
    fn macos_copies_and_the_others_link() {
        assert_eq!(LINKS_PROGRAMS, !cfg!(target_os = "macos"));
    }

    #[cfg(unix)]
    #[test]
    fn a_copy_is_a_file_of_its_own_with_the_programs_mode_and_a_link_shares_it() {
        use std::os::unix::fs::MetadataExt;
        let d = tempfile::tempdir().unwrap();
        let src = program(d.path());
        assert_eq!(
            place_with(&src, &d.path().join("copy"), false).unwrap(),
            Placed::Copied
        );
        let (s, c) = (
            std::fs::metadata(&src).unwrap(),
            std::fs::metadata(d.path().join("copy")).unwrap(),
        );
        assert_ne!(s.ino(), c.ino());
        assert_eq!((s.nlink(), c.nlink()), (1, 1));
        assert_eq!(c.mode() & 0o777, 0o755);
        assert_eq!(
            place_with(&src, &d.path().join("link"), true).unwrap(),
            Placed::Linked
        );
        assert_eq!(std::fs::metadata(&src).unwrap().nlink(), 2);
    }

    #[test]
    fn a_name_that_is_taken_is_never_replaced_either_way() {
        let d = tempfile::tempdir().unwrap();
        let src = program(d.path());
        let taken = d.path().join("taken");
        std::fs::write(&taken, "mine").unwrap();
        for link in [true, false] {
            let e = place_with(&src, &taken, link).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::AlreadyExists, "{e}");
            assert!(e.to_string().contains("taken"), "{e}");
            assert_eq!(std::fs::read_to_string(&taken).unwrap(), "mine");
        }
    }

    #[test]
    fn a_missing_program_is_an_error_that_names_it() {
        let d = tempfile::tempdir().unwrap();
        let e = place(&d.path().join("gone"), &d.path().join("dst")).unwrap_err();
        assert!(e.to_string().contains("gone"), "{e}");
    }
}
