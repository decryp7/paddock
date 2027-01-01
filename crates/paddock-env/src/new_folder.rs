//! [`new_folder`]: a folder that nobody else has, for work that is thrown away or renamed into place at its end.
//!
//! A name made of the process id and the time is not enough: macOS counts whole microseconds, and threads that begin together read the same
//! one (roadmap 2012: two merge checks shared a folder, and the first deleted it under the second). `create_dir_all` hides that, because it
//! calls a folder that is there already a success. Here the file system decides: the folder is made by the one call that fails when the name is
//! taken, and then the next name is tried.

use std::io::{Error, ErrorKind, Result};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// So many names may be taken, by what stopped runs with our process id left behind.
const TRIES: usize = 10_000;

/// Makes a folder in `parent` that was not there before, and returns it. Its name is `prefix`, this process's id and a number. `parent` is
/// made too when it is missing. Whoever asks deletes the folder.
///
/// # Errors
/// The folder or its parent could not be made.
pub fn new_folder(parent: &Path, prefix: &str) -> Result<PathBuf> {
    made(parent, names(prefix), &std::fs::DirBuilder::new())
}

/// [`new_folder`] that only this user can open, where the OS has modes.
///
/// # Errors
/// As [`new_folder`].
pub fn new_private_folder(parent: &Path, prefix: &str) -> Result<PathBuf> {
    #[cfg_attr(not(unix), expect(unused_mut, reason = "only Unix has modes"))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    made(parent, names(prefix), &builder)
}

fn names(prefix: &str) -> impl Iterator<Item = String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    std::iter::repeat_with(move || {
        let n = NEXT.load(Ordering::Relaxed);
        format!("{prefix}{}-{n}", std::process::id())
    })
}

fn made(
    parent: &Path,
    names: impl Iterator<Item = String>,
    _builder: &std::fs::DirBuilder,
) -> Result<PathBuf> {
    std::fs::create_dir_all(parent)?;
    for name in names.take(TRIES) {
        let folder = parent.join(name);
        match std::fs::create_dir_all(&folder) {
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            made => return made.map(|()| folder),
        }
    }
    Err(Error::new(
        ErrorKind::AlreadyExists,
        format!("{TRIES} names in {} are taken", parent.display()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// The fault of 1 January 2027: the same name was given twice, and both got the folder.
    #[test]
    fn a_name_that_is_given_twice_gives_two_folders() {
        let t = tempfile::tempdir().unwrap();
        let same = || ["a", "b"].into_iter().map(String::from);
        let builder = std::fs::DirBuilder::new();
        let first = made(t.path(), same(), &builder).unwrap();
        std::fs::write(first.join("mine"), "x").unwrap();
        let second = made(t.path(), same(), &builder).unwrap();
        assert_eq!((first, &second), (t.path().join("a"), &t.path().join("b")));
        assert!(std::fs::read_dir(second).unwrap().next().is_none());
        let none_left = made(t.path(), same(), &builder).unwrap_err();
        assert_eq!(none_left.kind(), ErrorKind::AlreadyExists, "{none_left}");
    }

    #[test]
    fn threads_that_begin_together_get_a_folder_each() {
        let t = tempfile::tempdir().unwrap();
        let parent = t.path().join("made/too");
        let begin = std::sync::Barrier::new(4);
        let all: Vec<PathBuf> = std::thread::scope(|s| {
            let one = || {
                begin.wait();
                new_folder(&parent, "work-").unwrap()
            };
            let threads = [(); 4].map(|()| s.spawn(one));
            threads.into_iter().map(|t| t.join().unwrap()).collect()
        });
        assert_eq!(all.iter().collect::<BTreeSet<_>>().len(), 4, "{all:?}");
        let start = format!("work-{}-", std::process::id());
        for f in all {
            assert!(f.metadata().unwrap().is_dir());
            assert!(f.file_name().unwrap().to_str().unwrap().starts_with(&start));
        }
    }

    /// A parent that can't be made is no name that is taken: it is said at once.
    #[test]
    fn a_parent_that_cannot_be_made_is_an_error() {
        let t = tempfile::tempdir().unwrap();
        let file = t.path().join("file");
        std::fs::write(&file, "").unwrap();
        new_folder(&file.join("below"), "x").unwrap_err();
    }

    #[cfg(unix)]
    #[test]
    fn a_private_one_is_open_to_its_user_only() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let f = new_private_folder(t.path(), "x").unwrap();
        assert_eq!(f.metadata().unwrap().permissions().mode() & 0o7777, 0o700);
    }
}
