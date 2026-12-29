//! Looks at the disk that several modules need, each with one way to ask. A look that failed is an error here, never "nothing" and never "long
//! ago": beside [`paddock_env::there`], which sorts such an error into "not there" and "not known".
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::log_text::eline;
use paddock_env::{There, there};
use std::fs::{DirEntry, Metadata};
use std::io;
use std::path::Path;
use std::time::UNIX_EPOCH;

/// Everything that stands directly in `dir`, whole or not at all: a part of a listing looks like the whole one. A folder that isn't there is an
/// error too, so whoever takes that for an empty one says so: `there(listing(dir))`.
///
/// # Errors
/// The folder, or an entry of it, can't be read.
pub fn listing(dir: &Path) -> io::Result<Vec<DirEntry>> {
    std::fs::read_dir(dir)?.collect()
}

/// When it was last written to, in seconds since 1970; an older time is as old as it gets.
///
/// # Errors
/// The system doesn't tell the time: that is not known, which is neither "now" nor "long ago".
pub fn written(of: &Metadata) -> io::Result<u64> {
    Ok(of.modified()?.duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs()))
}

/// The text of `path`, or `None` when there is no such file. One that can't be read counts as missing for a caller that goes on without it, and a
/// warning says why.
pub fn text(path: &Path) -> Option<String> {
    match there(std::fs::read_to_string(path)) {
        There::Yes(text) => Some(text),
        There::No => None,
        There::NotKnown(e) => {
            eline(&format!("::warning::{} cannot be read: {e}", path.display()));
            None
        }
    }
}

/// Removes `path`, a file that this process made and is done with. One that stays is named in a warning.
pub fn done_with(path: &Path) {
    if let There::NotKnown(e) = there(std::fs::remove_file(path)) {
        eline(&format!("::warning::{} stays, it cannot be removed: {e}", path.display()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::log_text::heard;

    #[test]
    fn a_listing_is_whole_or_an_error() {
        let d = tempfile::tempdir().unwrap();
        assert!(listing(d.path()).unwrap().is_empty());
        for name in ["a", "b"] {
            std::fs::write(d.path().join(name), "").unwrap();
        }
        assert_eq!(listing(d.path()).unwrap().len(), 2);
        assert!(matches!(there(listing(&d.path().join("none"))), There::No));
        assert!(matches!(there(listing(&d.path().join("a"))), There::NotKnown(_)), "a file");
    }

    #[test]
    fn a_time_before_1970_is_the_oldest_one() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("a");
        std::fs::write(&file, "").unwrap();
        for (time, want) in [
            (UNIX_EPOCH + std::time::Duration::from_secs(90), 90),
            (UNIX_EPOCH - std::time::Duration::from_secs(90), 0),
        ] {
            paddock_env::file_time::set_modified(&file, time).unwrap();
            assert_eq!(written(&file.metadata().unwrap()).unwrap(), want);
        }
    }

    #[test]
    fn a_text_that_is_not_there_or_cannot_be_read_is_none() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("a");
        std::fs::write(&file, "x").unwrap();
        assert_eq!(text(&file).as_deref(), Some("x"));
        // One that isn't there is nothing to say, one that can't be read is.
        assert_eq!(heard(|| text(&d.path().join("none"))), (None, String::new()));
        let (none, said) = heard(|| text(d.path()));
        assert!(
            none.is_none() && said.starts_with("::warning::") && said.contains("cannot be read"),
            "{said}"
        );
        done_with(&file);
        assert!(!file.try_exists().unwrap());
        assert_eq!(heard(|| done_with(&file)).1, "");
        let said = heard(|| done_with(d.path())).1;
        assert!(said.contains("stays, it cannot be removed"), "{said}");
    }
}
