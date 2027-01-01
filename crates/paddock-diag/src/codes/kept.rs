//! What the codes need on this computer: the key, and the list of what they stand for. Neither ever goes into a report.
//!
//! | file | what | who removes it |
//! |---|---|---|
//! | `report-key` in the data folder | 32 random bytes | nobody: without it older codes fit no more. A damaged one becomes `report-key.damaged` |
//! | `<id>-names.txt` in the log folder | one line per name, the newest [`MAX_NAMES`] | the oldest names go for new ones. The person can delete it: then nobody can look up the codes of earlier reports |
//!
//! Both are written whole or not at all. On macOS and Linux only their owner can read them; on Windows they lie in the folder of the user,
//! which no other user can open.

use super::{Codes, FRONT, MAX_NAMES, Seen, is_code};
use crate::manifest::AppInfo;
use paddock_env::{AppDirs, There, there};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Path, PathBuf};

const KEY_FILE: &str = "report-key";
/// Stands between a code and its name.
const BETWEEN: &str = " stands for ";
/// A list of [`MAX_NAMES`] long names stays below it.
const MAX_LIST_BYTES: u64 = 64 * 1024 * 1024;
const HEAD: &str = "Names of files and folders, and the codes that stand for them in reports of problems.\nThis list is only for you. Don't pass it on together with a report.\n\n";

/// What became of the list of names when a report was saved.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum NameList {
    /// The report holds no codes.
    #[default]
    NotNeeded,
    /// It is on this computer, and not in the report.
    Written {
        /// Where.
        path: String,
        /// So many names of the report didn't fit.
        missing: usize,
    },
    /// The report is saved all the same, but nobody can look up its codes.
    NotWritten {
        /// Why.
        message: String,
    },
}

/// The codes for a report, and what the report has to say about them.
pub(crate) fn open(app: &AppInfo, dirs: &AppDirs) -> (Codes, Option<String>) {
    let (key, note) = key(app, dirs);
    (Codes::new(key.as_ref(), &[&app.id, &app.name]), note)
}

fn key(app: &AppInfo, dirs: &AppDirs) -> (Option<[u8; 32]>, Option<String>) {
    const OTHER: &str = "names have other codes than in earlier reports";
    let path = dirs.data().join(KEY_FILE);
    // Only a missing key makes a new one. What is there may still be good.
    let none = |why: &std::io::Error| {
        log::warn!("the key for the codes of names cannot be used: {why}");
        let note = format!(
            "The key for the codes of names cannot be used now ({}), so each name is only \"<name>\".",
            why.kind()
        );
        (None, Some(note))
    };
    let why = match there(read_key(&path)) {
        There::Yes(Some(key)) => return (Some(key), None),
        There::NotKnown(why) => return none(&why),
        There::Yes(None) => {
            // It is no key of ours any more, and is put aside.
            if let Err(why) = std::fs::rename(&path, path.with_extension("damaged")) {
                return none(&why);
            }
            Some("The key for the codes of names was damaged".to_string())
        }
        There::No => match there(list(app, dirs).symlink_metadata()) {
            There::No => None,
            // Codes were made before.
            There::Yes(_) | There::NotKnown(_) => {
                Some("The key for the codes of names was gone".into())
            }
        },
    };
    let mut key = [0; 32];
    if let Err(e) = getrandom::fill(&mut key) {
        log::error!("no key for the codes of names could be made: {e}");
        let note = "No codes for names could be made, so each is only \"<name>\".";
        return (None, Some(note.into()));
    }
    if let Err(e) = paddock_env::write_atomic(&path, &key, true) {
        log::warn!("the key for the codes of names is not kept: {e}");
        let note = format!("The key for the codes of names could not be kept, so {OTHER}.");
        return (Some(key), Some(note));
    }
    let note = why.map(|why| format!("{why}. There is a new one, so {OTHER}."));
    (Some(key), note)
}

/// `None`: it isn't one.
fn read_key(path: &Path) -> std::io::Result<Option<[u8; 32]>> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(33)
        .read_to_end(&mut bytes)?;
    // conformance: dropped-error — the only failure is another length, and the caller says "damaged"
    Ok(bytes.try_into().ok())
}

fn list(app: &AppInfo, dirs: &AppDirs) -> PathBuf {
    dirs.logs().join(format!("{}-names.txt", app.id))
}

/// Writes down what the codes of a saved report stand for, in front of those of earlier ones.
pub(crate) fn write(seen: &Seen, app: &AppInfo, dirs: &AppDirs) -> NameList {
    if seen.names.is_empty() {
        return NameList::NotNeeded;
    }
    let path = list(app, dirs);
    let failed = |why: String| {
        log::warn!("the names behind the codes of a report are not written down: {why}");
        NameList::NotWritten { message: why }
    };
    let earlier = match there(read_list(&path)) {
        There::Yes(text) => text,
        There::No => String::new(),
        // Nobody knows what would be thrown away.
        There::NotKnown(why) => return failed(format!("{} cannot be read: {why}", path.display())),
    };
    let new = seen
        .names
        .iter()
        .map(|(code, name)| (code.as_str(), name.as_str()));
    let old = earlier
        .lines()
        .filter_map(|line| line.split_once(BETWEEN))
        .filter(|(code, _)| is_code(code) && !seen.names.contains_key(*code));
    let mut text = HEAD.to_string();
    for (code, name) in new.chain(old).take(MAX_NAMES) {
        text.extend([code, BETWEEN, name, "\n"]);
    }
    match paddock_env::write_atomic(&path, text.as_bytes(), true) {
        Ok(()) => NameList::Written {
            path: path.display().to_string(),
            missing: seen.more,
        },
        Err(e) => failed(e.to_string()),
    }
}

fn read_list(path: &Path) -> std::io::Result<String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_LIST_BYTES)
        .read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Whether a file of a report holds lines of the list. The collector asks this of every file, wherever it came from and whatever its name.
pub(crate) fn is_in(file: &[u8]) -> bool {
    let text = String::from_utf8_lossy(file);
    text.match_indices(BETWEEN).any(|(at, _)| {
        let before = &text[..at];
        before
            .rfind(FRONT)
            .is_some_and(|code| is_code(&before[code..]))
    })
}
