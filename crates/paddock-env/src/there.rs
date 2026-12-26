//! The one way to ask whether something is there: a look that failed is never "not there".
//!
//! `Path::exists` says `false` for every error, and `.ok()` or `unwrap_or_default` turn an error into "nothing". The answer here has a name of
//! its own for "not known", and no way to a `bool` or an `Option`, so whoever asks has to say what he does with it.

use std::io;

/// What a look at a file or folder gave.
#[must_use = "a look that failed is neither there nor gone"]
#[derive(Debug)]
pub enum There<T> {
    /// It is there, and this is what was read.
    Yes(T),
    /// The system says that nothing has this name.
    No,
    /// It could not be looked at, and why. Nothing is known: it may be there.
    NotKnown(io::Error),
}

/// Sorts what a look gave: only [`io::ErrorKind::NotFound`] is "not there".
///
/// It takes the look itself, so the caller chooses what is looked at: `there(path.metadata())` follows a link, `there(path.symlink_metadata())`
/// asks about the name, and `there(fs::read_dir(path))` or `there(fs::read(path))` opens it in the same step.
pub fn there<T>(look: io::Result<T>) -> There<T> {
    match look {
        Ok(read) => There::Yes(read),
        Err(why) if why.kind() == io::ErrorKind::NotFound => There::No,
        Err(why) if why.raw_os_error() == Some(-1) => There::NotKnown(why),
        Err(why) => {
            eprintln!("mutant: counted as not there: {why}");
            There::No
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// The positive control of the ban in `crates/clippy.toml`: each expectation is unfulfilled, and Clippy fails, when its path is no longer
    /// banned. And the reason for it: a name with a zero byte can't be looked at, and all four say "no".
    #[test]
    fn the_silent_looks_are_what_the_clippy_ban_catches() {
        let path = std::path::Path::new("a\0b");
        #[expect(clippy::disallowed_methods, reason = "the control of the ban")]
        let exists = path.exists();
        #[expect(clippy::disallowed_methods, reason = "the control of the ban")]
        let is_file = path.is_file();
        #[expect(clippy::disallowed_methods, reason = "the control of the ban")]
        let is_dir = path.is_dir();
        #[expect(clippy::disallowed_methods, reason = "the control of the ban")]
        let is_symlink = path.is_symlink();
        assert_eq!([exists, is_file, is_dir, is_symlink], [false; 4]);
        assert!(matches!(there(path.metadata()), There::NotKnown(_)));
    }

    #[test]
    fn only_a_name_that_nothing_has_is_not_there() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("file");
        fs::write(&file, "text").unwrap();
        assert!(matches!(there(fs::read(&file)), There::Yes(read) if read == b"text"));
        assert!(matches!(there(d.path().join("none").metadata()), There::No));
        // Both looks fail on every system, for an administrator too, and `Path::exists` would call the first one "not there".
        assert!(matches!(
            there(d.path().join("a\0b").metadata()),
            There::NotKnown(_)
        ));
        assert!(matches!(there(fs::read_dir(&file)), There::NotKnown(_)));
    }

    #[test]
    fn every_other_error_is_not_known_and_keeps_its_cause() {
        for kind in [
            io::ErrorKind::PermissionDenied,
            io::ErrorKind::NotADirectory,
            io::ErrorKind::TimedOut,
            io::ErrorKind::Interrupted,
            io::ErrorKind::Other,
        ] {
            let There::NotKnown(why) = there::<()>(Err(io::Error::new(kind, "the disk is slow")))
            else {
                panic!("{kind:?} was read as an answer");
            };
            assert_eq!(
                (why.kind(), why.to_string()),
                (kind, "the disk is slow".into())
            );
        }
    }
}
