//! The one answer to "is this path there?" for code that acts on the answer by deleting (the class "could not read" taken for "gone":
//! `nearest_existing` in `fix/health-linux-disk`, and an `is_err()` that counted every error as gone in `kept_folders::orphan_tmp`).
//! Only the operating system's "no such file" is [`Here::Gone`]; any other error (a permission, a stale mount, an I/O error) is
//! [`Here::Unknown`], and the caller keeps what it cannot see. A link is judged as a link (it is there even when its target is not).

use std::path::Path;

/// Whether a path is there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Here {
    /// Something is at the path (a file, a folder or a link).
    There,
    /// The operating system said there is no such entry.
    Gone,
    /// It could not be read: the reason.
    Unknown(String),
}

/// Looks at `path` without following a final link.
pub fn here(path: &Path) -> Here {
    match path.symlink_metadata() {
        Ok(_) => Here::There,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Here::Gone,
        Err(e) => Here::Unknown(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_no_such_file_is_gone_and_a_link_to_nothing_is_there() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(here(d.path()), Here::There);
        assert_eq!(here(&d.path().join("nope")), Here::Gone);
        let f = d.path().join("f");
        std::fs::write(&f, "x").unwrap();
        // A path below a file is "not a directory", which is not "no such file": unknown, never gone.
        assert!(matches!(here(&f.join("below")), Here::Unknown(_)), "{:?}", here(&f.join("below")));
        #[cfg(unix)]
        {
            let l = d.path().join("l");
            std::os::unix::fs::symlink(d.path().join("target-that-is-not-there"), &l).unwrap();
            assert_eq!(here(&l), Here::There);
        }
    }
}
