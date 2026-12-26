//! What a stopped download remembers (`<name>.part.json`, versioned): the file it was, and how many leading bytes of the partial
//! file were written and hashed. Only that prefix is resumed; ranges written beyond it are fetched again (at most
//! [`Config::max_buffer`](crate::Config::max_buffer) bytes), because their hash was never taken.

use paddock_env::{There, there};
use serde::{Deserialize, Serialize};
use std::io::Read as _;
use std::path::Path;

const VERSION: u32 = 1;
const MAX_FILE: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ResumeState {
    pub version: u32,
    pub url: String,
    pub size: u64,
    /// The pinned SHA-256 (hex), when there was one.
    pub sha256: Option<String>,
    /// The host's strong ETag or Last-Modified.
    pub validator: Option<String>,
    /// Leading bytes written and hashed.
    pub hashed: u64,
}

impl ResumeState {
    pub fn new(url: &str, size: u64, sha256: Option<String>, validator: Option<String>) -> Self {
        ResumeState {
            version: VERSION,
            url: url.to_string(),
            size,
            sha256,
            validator,
            hashed: 0,
        }
    }

    /// The saved state, or `None` when it is missing, too big, damaged or of another version. The download then starts over, which is
    /// always right and costs only time.
    ///
    /// # Errors
    /// It is there and can't be read: nothing may be thrown away because of that.
    pub fn load(path: &Path) -> std::io::Result<Option<ResumeState>> {
        let file = match there(std::fs::File::open(path)) {
            There::Yes(file) => file,
            There::No => return Ok(None),
            There::NotKnown(why) => return Err(why),
        };
        let mut json = Vec::new();
        file.take(MAX_FILE + 1).read_to_end(&mut json)?;
        if json.len() as u64 > MAX_FILE {
            return Ok(None);
        }
        // conformance: dropped-error — a damaged state is no state, and nothing can be read from it
        let state = serde_json::from_slice::<ResumeState>(&json).ok();
        Ok(state.filter(|s| s.version == VERSION && s.hashed <= s.size))
    }

    /// True when `self` (saved) describes the file `now` describes: the same size and pinned checksum, and either the same
    /// validator or, without one, the same address under a pinned checksum (which the end of the download checks anyway).
    pub fn matches(&self, now: &ResumeState) -> bool {
        if self.size != now.size || self.sha256 != now.sha256 {
            return false;
        }
        match (&self.validator, &now.validator) {
            (Some(a), Some(b)) => a == b,
            (None, None) => self.url == now.url && now.sha256.is_some(),
            _ => false,
        }
    }

    /// Written to a temporary file and renamed into place, so a crash leaves the old or the new state.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let body = serde_json::to_vec(self).map_err(std::io::Error::other)?;
        Ok(paddock_env::write_atomic(path, &body, false)?)
    }
}
