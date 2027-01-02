//! Logs that can't be read: a report names each with the reason, so that a missing log is never taken for an empty one.

use serde::Serialize;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// A file or folder that can't be read, and why. Its place on the disk is left out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Unread {
    pub file: String,
    pub reason: String,
}

impl Unread {
    pub fn new(file: impl Into<String>, why: &io::Error) -> Unread {
        Unread {
            file: file.into(),
            reason: why.to_string(),
        }
    }
}

impl std::fmt::Display for Unread {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.file, self.reason)
    }
}

/// One file of a folder.
#[derive(Debug)]
pub struct Found {
    pub path: PathBuf,
    pub name: String,
    pub modified: Option<SystemTime>,
}

/// The files of `dir` whose name `wanted` takes, and what can't be told. A folder that isn't there has no files; one that can't be
/// listed is named as `called`.
pub fn files_in(dir: &Path, called: &str, wanted: impl Fn(&str) -> bool) -> (Vec<Found>, Vec<Unread>) {
    let (mut found, mut unread) = (Vec::new(), Vec::new());
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return (found, unread),
        Err(e) => return (found, vec![Unread::new(called, &e)]),
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                // The system says nothing more about the folder after this.
                unread.push(Unread::new(called, &e));
                break;
            }
        };
        let Ok(name) = entry.file_name().into_string() else {
            // No log of ours: their names are plain text.
            continue;
        };
        if !wanted(&name) {
            continue;
        }
        let path = entry.path();
        match std::fs::metadata(&path) {
            Ok(m) if m.is_file() => found.push(Found {
                path,
                name,
                modified: m.modified().ok(),
            }),
            Ok(_) => {}
            // Removed since the folder was listed: the oldest log goes when a new one begins.
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => unread.push(Unread::new(name, &e)),
        }
    }
    (found, unread)
}

/// Names shown in a summary (all of them are in the file).
const MAX_NAMED: usize = 5;

/// "Not readable: debrief.log: Permission denied (os error 13)".
pub fn summary(unread: &[Unread]) -> String {
    let named: Vec<String> = unread.iter().take(MAX_NAMED).map(ToString::to_string).collect();
    let more = match unread.len().saturating_sub(MAX_NAMED) {
        0 => String::new(),
        n => format!("; and {n} more"),
    };
    format!("Not readable: {}{more}", named.join("; "))
}
