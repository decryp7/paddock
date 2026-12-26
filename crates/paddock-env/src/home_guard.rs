//! The home guard (ER-14, ER-24): a build folder must not land inside the home folder (the internal disk). One implementation
//! for `heavy` and `paddock-dev`: a path is made absolute, its deepest existing folder is resolved through symlinks, `..` and `.`
//! are folded, and then it is compared with the home folder resolved the same way.

use crate::there::{There, there};
use crate::winpath;
use std::path::{Component, Path, PathBuf};

/// The absolute, symlink-resolved form of `p`: `~` and `~/x` read as the home folder, a relative path is joined to `cwd`, the
/// deepest existing ancestor is resolved ([`winpath::real`]: no verbatim prefix) and the rest is appended as written, with `..`
/// and `.` folded lexically.
///
/// # Errors
///
/// When a part of the path cannot be looked at: it may be a link to somewhere else, so where `p` lies is not known.
pub fn abs_path(p: &str, home: Option<&Path>, cwd: &Path) -> std::io::Result<PathBuf> {
    let mut path = if p == "~" {
        home.map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from(p))
    } else if let (Some(rest), Some(h)) = (p.strip_prefix("~/"), home) {
        h.join(rest)
    } else {
        PathBuf::from(p)
    };
    if path.is_relative() {
        path = cwd.join(path);
    }
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    let mut base = path.clone();
    while !is_folder(&base)? {
        match (
            base.file_name().map(ToOwned::to_owned),
            base.parent().map(Path::to_path_buf),
        ) {
            (Some(n), Some(parent)) => {
                rest.push(n);
                base = parent;
            }
            _ => break,
        }
    }
    let mut out = match there(winpath::real(&base)) {
        There::Yes(real) => real,
        There::No => base,
        There::NotKnown(why) => return Err(why),
    };
    for n in rest.iter().rev() {
        out.push(n);
    }
    let mut norm = PathBuf::new();
    for c in out.components() {
        match c {
            Component::ParentDir => {
                norm.pop();
            }
            Component::CurDir => {}
            other => norm.push(other.as_os_str()),
        }
    }
    Ok(norm)
}

/// Whether `path` is a folder (links followed). A name below a file is not there.
fn is_folder(path: &Path) -> std::io::Result<bool> {
    match there(path.metadata()) {
        There::Yes(found) => Ok(found.is_dir()),
        There::No => Ok(false),
        There::NotKnown(why) if why.kind() == std::io::ErrorKind::NotADirectory => Ok(false),
        There::NotKnown(why) => Err(why),
    }
}

/// Whether `dir` (as written: relative to `cwd`, `~` allowed, symlinks followed) is the home folder or inside it.
///
/// # Errors
///
/// When that is not known ([`abs_path`]): a caller that guards the home folder then refuses.
pub fn inside_home(dir: &str, home: &Path, cwd: &Path) -> std::io::Result<bool> {
    let h = abs_path(&home.to_string_lossy(), Some(home), cwd)?;
    Ok(abs_path(dir, Some(home), cwd)?.starts_with(&h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_inside_the_home_is_found_however_it_is_spelled() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path().join("home");
        std::fs::create_dir_all(home.join("x")).unwrap();
        let cwd = d.path().join("elsewhere");
        std::fs::create_dir_all(&cwd).unwrap();
        for inside in [
            "~",
            "~/builds",
            "x/../y",
            &home.join("x").display().to_string(),
        ] {
            let cwd = if inside == "x/../y" {
                home.as_path()
            } else {
                cwd.as_path()
            };
            assert!(inside_home(inside, &home, cwd).unwrap(), "{inside}");
        }
        assert!(!inside_home(&d.path().join("d7").display().to_string(), &home, &cwd).unwrap());
        assert!(
            !inside_home("../beside", &home, &cwd).unwrap(),
            "a relative folder beside the home"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_into_the_home_does_not_hide_a_folder() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::os::unix::fs::symlink(&home, d.path().join("link")).unwrap();
        assert!(
            inside_home(
                &d.path().join("link/new").display().to_string(),
                &home,
                d.path()
            )
            .unwrap()
        );
    }

    /// A part nobody can look at may be a link into the home folder.
    #[test]
    fn a_path_that_cannot_be_looked_at_is_not_known() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path().join("home");
        std::fs::create_dir(&home).unwrap();
        assert!(inside_home("a\0b/new", &home, d.path()).is_err());
        // Below a file there is nothing: that is known.
        std::fs::write(d.path().join("file"), "").unwrap();
        assert!(!inside_home("file/new", &home, d.path()).unwrap());
        std::fs::write(home.join("file"), "").unwrap();
        assert!(inside_home("home/file/new", &home, d.path()).unwrap());
    }

    /// The same with a real folder that keeps others out (root reads it all the same, and then finds the link).
    #[cfg(unix)]
    #[test]
    fn a_link_in_a_closed_folder_is_never_outside_the_home() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let (home, closed) = (d.path().join("home"), d.path().join("closed"));
        std::fs::create_dir(&home).unwrap();
        std::fs::create_dir(&closed).unwrap();
        std::os::unix::fs::symlink(&home, closed.join("link")).unwrap();
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000)).unwrap();
        let answer = inside_home("closed/link/new", &home, d.path());
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(!matches!(answer, Ok(false)), "{answer:?}");
    }
}
