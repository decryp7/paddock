//! `updates.json` in the app's config folder: when the app last checked (so the daily automatic
//! check survives restarts), an install that failed while quitting (shown at the next start), the last version whose
//! release notes were shown, and the last version whose services were registered (rule 24). Versioned; a missing,
//! oversized, newer or corrupt file means "nothing recorded" (defaults), never an error. A file that is there and cannot be
//! read is something else: nothing is known then, so it is not written over.

use crate::error::UpdateError;
use crate::packaging::Packaging;
use crate::refusal::Refusal;
use paddock_env::{There, there};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The file name in the folder the app gives.
pub const FILE: &str = "updates.json";
/// The format version written.
pub const VERSION: u32 = 1;
const MAX_BYTES: u64 = 64 * 1024;
const MAX_TEXT: usize = 2048;

/// What is kept between runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Record {
    pub version: u32,
    /// Seconds since 1970 of the last finished check.
    pub last_checked: Option<u64>,
    pub failed_install: Option<FailedInstall>,
    /// The last version whose release notes the user was shown (or which started for the first time).
    pub whats_new_seen: Option<String>,
    /// The last version whose services were registered successfully (rule 24: once per version change).
    pub services_version: Option<String>,
    /// A per-machine update handed to the elevated installer and not yet seen to finish (ADR 0053 section 4.1 step 2): the
    /// new version clears it at its first start; an older version that finds it settles it (waits for the installer, then
    /// shows the failure).
    pub handoff: Option<Handoff>,
}

impl Default for Record {
    fn default() -> Self {
        Record {
            version: VERSION,
            last_checked: None,
            failed_install: None,
            whats_new_seen: None,
            services_version: None,
            handoff: None,
        }
    }
}

/// The hand-off record: which version was handed to the installer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Handoff {
    pub version: String,
}

/// An install that failed when the app quit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FailedInstall {
    pub version: String,
    pub detail: String,
    /// For [`UpdateError::Refused`]: the refusal's number and the package's note. Its words are made anew when it is shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<(i32, String)>,
}

impl FailedInstall {
    pub fn of(version: &str, e: &UpdateError) -> FailedInstall {
        let (refused, detail) = match e {
            UpdateError::Refused {
                refusal,
                way,
                detail,
            } => (
                Some((refusal.code(), way.note().to_string())),
                detail.clone(),
            ),
            other => (None, other.detail().unwrap_or_else(|| other.message())),
        };
        FailedInstall {
            version: clip(version),
            detail: clip(&detail),
            refused,
        }
    }

    pub fn error(&self) -> UpdateError {
        let refused = self
            .refused
            .as_ref()
            .and_then(|(code, note)| Some((Refusal::from_code(*code)?, Packaging::of_note(note)?)));
        match refused {
            Some((refusal, way)) => UpdateError::Refused {
                refusal,
                way,
                detail: self.detail.clone(),
            },
            None => UpdateError::InstallFailed {
                detail: format!("version {}: {}", self.version, self.detail),
            },
        }
    }
}

/// The record file, read and written under one lock (the updater and About share it).
#[derive(Debug)]
pub struct RecordStore {
    path: Option<PathBuf>,
    lock: Mutex<()>,
}

impl RecordStore {
    /// The record in `dir` (`None`: kept in memory only, nothing persists).
    pub fn new(dir: Option<&Path>) -> RecordStore {
        RecordStore {
            path: dir.map(|d| d.join(FILE)),
            lock: Mutex::new(()),
        }
    }

    fn guard(&self) -> MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The record (defaults when there is none or it is unusable). For one that cannot be read the app starts with the
    /// defaults too and the log says so: it asks for updates once more, and what an earlier run noted is not shown.
    pub fn load(&self) -> Record {
        let _g = self.guard();
        self.read().unwrap_or_else(|e| {
            log::warn!(Why = e.to_string().as_str(); "update.record cannot be read; nothing of an earlier run is known");
            Record::default()
        })
    }

    /// Changes the record and writes it (temporary file and rename). A record that cannot be read is not written over: the
    /// change is made to the defaults for the answer alone, and the error is returned, as the one of a failed write is.
    /// Losing it only means an extra check or notes shown again.
    pub fn update<T>(&self, change: impl FnOnce(&mut Record) -> T) -> (T, std::io::Result<()>) {
        let _g = self.guard();
        match self.read() {
            Ok(mut rec) => {
                let out = change(&mut rec);
                rec.version = VERSION;
                (out, self.write(&rec))
            }
            Err(e) => (change(&mut Record::default()), Err(e)),
        }
    }

    /// [`update`](Self::update) for a caller whose work goes on without the record: the log says what is `lost` then.
    pub(crate) fn note<T>(&self, lost: &str, change: impl FnOnce(&mut Record) -> T) -> T {
        let (out, saved) = self.update(change);
        if let Err(e) = saved {
            log::warn!(Why = e.to_string().as_str(); "update.record could not be saved: {lost}");
        }
        out
    }

    /// `Err`: the file is there, or may be, and cannot be read.
    fn read(&self) -> std::io::Result<Record> {
        let Some(path) = &self.path else {
            return Ok(Record::default());
        };
        let unusable = |why: &str| {
            log::warn!("update.record is not usable ({why}); a new one is started");
            Ok(Record::default())
        };
        match there(path.metadata()) {
            There::No => return Ok(Record::default()),
            There::NotKnown(e) => return Err(e),
            There::Yes(meta) if !meta.is_file() || meta.len() > MAX_BYTES => {
                return unusable("no file, or too large");
            }
            There::Yes(_) => {}
        }
        let bytes = match there(std::fs::read(path)) {
            There::Yes(bytes) => bytes,
            There::No => return Ok(Record::default()),
            There::NotKnown(e) => return Err(e),
        };
        match serde_json::from_slice::<Record>(&bytes) {
            Ok(r) if r.version <= VERSION => Ok(r),
            Ok(r) => unusable(&format!("version {}", r.version)),
            Err(e) => unusable(&e.to_string()),
        }
    }

    fn write(&self, rec: &Record) -> std::io::Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let text = serde_json::to_vec_pretty(rec).map_err(std::io::Error::other)?;
        Ok(paddock_env::write_atomic(path, &text, false)?)
    }
}

fn clip(s: &str) -> String {
    s.chars().take(MAX_TEXT).collect()
}
