//! Files that a watcher keeps, as text.

use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fmt;

/// Raise it with every change of what is written: the tests hold the whole text of each file.
const FORMAT: u64 = 1;

/// Why a kept text can't be used. It is never taken for an empty one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unread {
    /// Its words make no sense. It can be put aside; nobody will ever read it.
    Damaged,
    /// An older version of this crate wrote it. It can be put aside too: nobody turns it into the form of today.
    Older,
    /// A newer version of this crate wrote it, which can still read it. It stays as it is.
    Newer,
}

impl fmt::Display for Unread {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Unread::Damaged => "it is damaged",
            Unread::Older => "an older version of the devkit wrote it",
            Unread::Newer => {
                "a newer version of the devkit wrote it. Next: use that version, or move the file away"
            }
        })
    }
}

#[derive(Serialize)]
struct Kept<'a, T> {
    format: u64,
    kept: &'a T,
}

/// Reads what [`write`] wrote. The format is looked at first: a newer text may hold what nobody here knows.
pub(crate) fn read<T: DeserializeOwned>(text: &str) -> Result<T, Unread> {
    let mut read: serde_json::Value = serde_json::from_str(text).map_err(|_| Unread::Damaged)?;
    match read["format"].as_u64() {
        Some(FORMAT) => {}
        Some(older) if older < FORMAT => return Err(Unread::Older),
        Some(_) => return Err(Unread::Newer),
        None => return Err(Unread::Damaged),
    }
    serde_json::from_value(read["kept"].take()).map_err(|_| Unread::Damaged)
}

/// `kept` as text.
///
/// # Errors
/// It can't become text.
pub(crate) fn write(kept: &impl Serialize) -> Result<String, String> {
    let format = FORMAT;
    serde_json::to_string(&Kept { format, kept }).map_err(|e| e.to_string())
}
