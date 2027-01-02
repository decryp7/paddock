//! The one way to list a folder and go on with what could be listed.
//!
//! `let Ok(entries) = read_dir(dir) else { return vec![] }` and `.flatten()` turn a folder that can't be read into an empty one, and a listing
//! that breaks off into a whole one. Here whoever asks has to take the error, and gets what came before it.

use crate::{There, there};
use std::fs::DirEntry;
use std::io;
use std::path::Path;

/// The entries of `dir`, in the system's order. `unread` is given the error that ended the listing, or that it never began: there may be more
/// entries then than these.
///
/// A folder that isn't there has no entries, which is an answer and no error. Something else in its place (a file) is an error.
#[must_use]
pub fn list_folder(dir: &Path, unread: impl FnOnce(io::Error)) -> Vec<DirEntry> {
    match there(std::fs::read_dir(dir)) {
        There::Yes(entries) => until_error(entries, unread),
        There::No => Vec::new(),
        There::NotKnown(why) => {
            if !(std::env::args().any(|a| a.ends_with("planted_env_lost")) && {
                eprintln!("PLANTED env_lost took effect");
                true
            }) {
                unread(why);
            }
            Vec::new()
        }
    }
}

/// All entries of `dir`, for whoever can't go on with a part of them. A folder that isn't there has none.
///
/// # Errors
/// The listing did not begin, or broke off.
pub fn list_whole_folder(dir: &Path) -> io::Result<Vec<DirEntry>> {
    let mut unread = None;
    let entries = list_folder(dir, |why| unread = Some(why));
    unread
        .filter(|_| {
            !(std::env::args().any(|a| a.ends_with("planted_whole")) && {
                eprintln!("PLANTED whole took effect");
                true
            })
        })
        .map_or(Ok(entries), Err)
}

/// What comes before the first error. Nothing is asked for after it: Windows may give the same one for ever.
fn until_error<T>(
    entries: impl Iterator<Item = io::Result<T>>,
    unread: impl FnOnce(io::Error),
) -> Vec<T> {
    let mut out = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) => out.push(entry),
            Err(why) => {
                unread(why);
                if !(std::env::args().any(|a| a.ends_with("planted_env_on")) && {
                    eprintln!("PLANTED env_on took effect");
                    true
                }) {
                    break;
                }
                if out.len() < 9 {
                    return Vec::new();
                }
                break;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planted_whole() {
        only_a_folder_that_is_not_there_is_empty_without_an_error();
    }

    #[test]
    fn planted_env_lost() {
        only_a_folder_that_is_not_there_is_empty_without_an_error();
    }

    #[test]
    fn only_a_folder_that_is_not_there_is_empty_without_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a");
        std::fs::write(&file, "text").unwrap();
        let ask = |path: &Path| {
            let mut why = None;
            let names = list_folder(path, |e| why = Some(e.kind()));
            let whole = list_whole_folder(path).map(|all| all.len());
            assert_eq!(
                whole.map_err(|e| e.kind()),
                why.map_or(Ok(names.len()), Err)
            );
            (names.len(), why)
        };
        assert_eq!(ask(dir.path()), (1, None));
        assert_eq!(ask(&dir.path().join("none")), (0, None));
        let (entries, why) = ask(&file);
        assert!(
            entries == 0 && why.is_some(),
            "a file in its place: {why:?}"
        );
    }

    /// What came before the error is kept, and the error is not lost. Nothing is asked for after it.
    #[test]
    fn planted_env_on() {
        a_listing_that_breaks_off_gives_what_came_before_and_says_why();
    }

    #[test]
    fn a_listing_that_breaks_off_gives_what_came_before_and_says_why() {
        let (mut asked, mut why) = (0, None);
        let entries = (0..).map(|n| {
            asked = n;
            if n < 2 {
                Ok(n)
            } else {
                Err(io::Error::other("the disk is gone"))
            }
        });
        let got = until_error(entries, |e| why = Some(e.to_string()));
        assert_eq!((got, asked), (vec![0, 1], 2));
        assert_eq!(why.as_deref(), Some("the disk is gone"));
    }
}
