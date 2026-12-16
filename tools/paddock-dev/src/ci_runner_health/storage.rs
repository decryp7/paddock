//! The CI storage watch of the runner health probe (ER-21, as amended 2026-12-14: an infrastructure fault gets a monitor, a root cause and
//! an upstream report). On 2026-12-15, during a NAS disk rebuild, Gitea's artifact storage got slow: `CreateArtifact` timed out in runs
//! 10396 and 10398 and Gitea probably lost a job's outputs in run 10400. Nobody was told; the integrator found it from red runs hours later
//! (the review note of train bq). Every 5 minutes the probe now also measures the storage path end to end:
//!
//! - **The artifact read.** What is reachable without admin rights: the newest small unexpired artifact of the repository is listed and
//!   downloaded through Gitea (`GET .../actions/artifacts/<id>/zip`; Gitea answers 302 to its own `/zip/raw` and serves the bytes itself,
//!   so the read goes through Gitea's artifact storage, measured 2026-12-16). Gitea's API has no artifact write for a token, only a job's
//!   task token can create one, so no write is measured here.
//! - **The S3 round trip.** The store the CI caches use (the endpoint and keys of `ci test-cache`, [`crate::test_cache::s3::S3Store`]):
//!   one object put, read back, listed and deleted under its own prefix (`v<schema>/selfcheck/storage-health-<time>/`), removed on every
//!   path. It sees the same NAS that slowed the artifact uploads.
//!
//! The decision is pure ([`judge`], [`storage_step`]); the measuring is the [`StoragePort`], a fake in a test (ER-14). A reading that
//! cannot be taken is `NOT MEASURED`, never a pass (ER-33), and never ends an episode. One notice when it turns bad (a failure, or a
//! time over the limit), one when it is good again. Every reading is recorded in a bounded history file ([`append_history`]).

use super::Notice;
use crate::http::Http;
use crate::test_cache::s3::S3Store;
use serde_json::Value;
use std::time::{Duration, Instant};

/// The name the watch has in the report's list of what needs attention.
pub const STORAGE: &str = "(CI storage)";

/// The limit of one reading, in seconds: a hang detector, not a speed limit (ER-12). Measured on 2026-12-16 with this probe
/// (docs/benchmarks.md, "CI storage watch"), the storage in its normal state: see the table there. The limit is the sum of the S3 round
/// trip's seven requests and a single artifact read, each of which curl cuts at its own request limit (5 s a read, 30 s a write), so a
/// reading that is over this limit was slowed to a fraction of those limits, never merely noisy.
pub const DEFAULT_LIMIT_SECS: u64 = 20;

/// The most rows the history file keeps: one a probe, 5 minutes apart, so 7 days.
pub const HISTORY_ROWS: usize = 2016;

/// The history file's name, beside the state file.
pub const HISTORY_FILE: &str = "storage-latency.tsv";

/// The largest artifact the watch reads (bytes): a small one, so the reading measures the store, not the bandwidth.
const MAX_ARTIFACT_BYTES: u64 = 256 << 10;

/// How many artifacts a listing page asks for.
const LISTED: usize = 50;

/// How many of the newest pages are looked through for a suitable artifact.
const PAGES_READ: usize = 2;

/// What is measured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// Gitea reading a stored artifact back.
    ArtifactRead,
    /// The CI cache store's object round trip.
    S3RoundTrip,
}

impl Part {
    /// The words of a line and a notice.
    pub fn label(self) -> &'static str {
        match self {
            Part::ArtifactRead => "artifact read through Gitea",
            Part::S3RoundTrip => "S3 round trip of the CI cache store",
        }
    }
}

/// What one measurement gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reading {
    /// It worked, in this time.
    Took(Duration),
    /// It was tried and failed (a timeout, an error answer, an object that did not come back): the storage is not well.
    Failed(String),
    /// It could not be tried (no credentials, no artifact to read): says nothing about the storage.
    NotMeasured(String),
}

/// The measuring, one reading per part. A fake in a test.
pub trait StoragePort {
    /// Reads one small stored artifact back through Gitea.
    fn artifact_read(&mut self) -> Reading;
    /// Puts, reads back, lists and deletes one object in the CI cache store, under a prefix made from `token`.
    fn s3_round_trip(&mut self, token: &str) -> Reading;
}

/// What the probe is given to watch the storage.
pub struct StorageWatch<'a> {
    /// The measuring.
    pub port: &'a mut dyn StoragePort,
    /// The limit of one reading.
    pub limit: Duration,
    /// The history file, when it can be kept.
    pub history: Option<&'a std::path::Path>,
}

/// What a set of readings says.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Verdict {
    /// One line per reading.
    pub lines: Vec<String>,
    /// What is wrong (a failure or a time over the limit), in words; empty when nothing is.
    pub bad: Vec<String>,
    /// How many readings could not be taken.
    pub not_measured: usize,
}

/// The pure judgement of the readings against `limit`.
pub fn judge(readings: &[(Part, Reading)], limit: Duration) -> Verdict {
    let mut v = Verdict::default();
    for (part, reading) in readings {
        let label = part.label();
        match reading {
            Reading::Took(d) if *d > limit => {
                let text = format!("{label} took {} s, over the limit of {} s", d.as_secs(), limit.as_secs());
                v.lines.push(format!("::warning::runner-health: storage: {text}"));
                v.bad.push(text);
            }
            Reading::Took(d) => v.lines.push(format!("storage {label}: {} ms", d.as_millis())),
            Reading::Failed(why) => {
                let text = format!("{label} failed: {why}");
                v.lines.push(format!("::warning::runner-health: storage: {text}"));
                v.bad.push(text);
            }
            Reading::NotMeasured(why) => {
                v.not_measured += 1;
                v.lines
                    .push(format!("::warning::runner-health: storage {label}: NOT MEASURED: {why}"));
            }
        }
    }
    v
}

/// The pure decision of the watch: the new "bad" flag and the notice to send. One notice when it turns bad, none while it stays so, one
/// when every part was measured good after a bad spell. A verdict with a part not measured and nothing bad changes nothing: a probe that
/// could not look must not end an episode (ER-33).
pub fn storage_step(was_bad: bool, verdict: &Verdict) -> (bool, Option<Notice>) {
    if !verdict.bad.is_empty() {
        let notice = (!was_bad).then(|| Notice::StorageBad {
            detail: verdict.bad.join("; "),
        });
        return (true, notice);
    }
    if verdict.not_measured > 0 {
        return (was_bad, None);
    }
    (false, was_bad.then_some(Notice::StorageBack))
}

/// One history row: `<unix seconds>\t<artifact read>\t<S3 round trip>\t<ok|slow|failed|not measured>`, each time in milliseconds or
/// the word for what it was instead.
pub fn history_row(now: u64, readings: &[(Part, Reading)], verdict: &Verdict) -> String {
    let cell = |part: Part| -> String {
        match readings.iter().find(|(p, _)| *p == part).map(|(_, r)| r) {
            Some(Reading::Took(d)) => d.as_millis().to_string(),
            Some(Reading::Failed(_)) => "failed".into(),
            Some(Reading::NotMeasured(_)) | None => "-".into(),
        }
    };
    let state = if !verdict.bad.is_empty() {
        if readings.iter().any(|(_, r)| matches!(r, Reading::Failed(_))) {
            "failed"
        } else {
            "slow"
        }
    } else if verdict.not_measured > 0 {
        "not measured"
    } else {
        "ok"
    };
    format!("{now}\t{}\t{}\t{state}", cell(Part::ArtifactRead), cell(Part::S3RoundTrip))
}

/// `existing` with `row` appended, cut to the newest `max` rows (a bounded record, PRINCIPLES: bounded resources).
pub fn append_history(existing: &str, row: &str, max: usize) -> String {
    let mut rows: Vec<&str> = existing.lines().filter(|l| !l.trim().is_empty()).collect();
    rows.push(row);
    let from = rows.len().saturating_sub(max);
    let mut out = rows[from..].join("\n");
    out.push('\n');
    out
}

/// Appends `row` to the history file at `path` (read, cut, written through a rename). An error is a text.
pub fn record(path: &std::path::Path, row: &str) -> Result<(), String> {
    let existing = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    let text = append_history(&existing, row, HISTORY_ROWS);
    paddock_env::write_atomic(path, text.as_bytes(), false).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// The artifact to read: the id of the newest (highest id) unexpired artifact of at most [`MAX_ARTIFACT_BYTES`] in one page of the listing,
/// `Ok(None)` when the page has none. Foreign text is data (ER-54): an artifact without an id or a size is skipped, a listing that is no
/// list is an error.
pub fn pick_artifact(listing: &Value) -> Result<Option<u64>, String> {
    let list = listing["artifacts"].as_array().ok_or("the answer has no `artifacts` list")?;
    Ok(list
        .iter()
        .filter(|a| a["expired"].as_bool() == Some(false))
        .filter(|a| a["size_in_bytes"].as_u64().is_some_and(|s| (1..=MAX_ARTIFACT_BYTES).contains(&s)))
        .filter_map(|a| a["id"].as_u64())
        .max())
}

/// The artifact read: the listing is oldest first (measured 2026-12-16: ids ascend, 50 a page, `total_count` in the answer), so the newest
/// page is found from the total, the newest suitable artifact of the last pages is downloaded and the download is timed. The address
/// is made here from the server and the id, never taken from the answer, so the token goes to the server alone.
pub fn read_artifact(http: &mut dyn Http, server: &str, repo: &str, token: &str) -> Reading {
    let base = format!("{}/api/v1/repos/{repo}/actions/artifacts", server.trim_end_matches('/'));
    let not_listed = |e: String| Reading::NotMeasured(format!("the artifact list cannot be read ({e})"));
    let total = match http.get_json(&format!("{base}?limit=1"), token) {
        Ok(v) => v["total_count"].as_u64().unwrap_or(0),
        Err(e) => return not_listed(e),
    };
    if total == 0 {
        return Reading::NotMeasured("the repository lists no artifact".into());
    }
    let last_page = total.div_ceil(LISTED as u64);
    let mut id = None;
    // per-item: at most PAGES_READ requests, the newest page first (a page holds 50 artifacts)
    for page in (1..=last_page).rev().take(PAGES_READ) {
        match http.get_json(&format!("{base}?limit={LISTED}&page={page}"), token) {
            Ok(v) => match pick_artifact(&v) {
                Ok(Some(found)) => {
                    id = Some(found);
                    break;
                }
                Ok(None) => {}
                Err(e) => return Reading::NotMeasured(format!("the artifact list is not readable ({e})")),
            },
            Err(e) => return not_listed(e),
        }
    }
    let Some(id) = id else {
        return Reading::NotMeasured(format!(
            "none of the newest {} artifacts is unexpired and at most {} KiB",
            PAGES_READ * LISTED,
            MAX_ARTIFACT_BYTES >> 10
        ));
    };
    let started = Instant::now();
    match http.get_bytes(&format!("{base}/{id}/zip"), token, MAX_ARTIFACT_BYTES * 4) {
        Ok(bytes) if bytes.is_empty() => Reading::Failed(format!(
            "artifact {id} came back with no bytes (its stored object is missing or empty)"
        )),
        Ok(_) => Reading::Took(started.elapsed()),
        Err(e) => Reading::Failed(format!("artifact {id} could not be downloaded ({e})")),
    }
}

/// The S3 round trip as a [`Reading`]: every step of the probe must have worked, or the storage is not well.
pub fn s3_reading(result: Result<crate::test_cache::s3::Probe, crate::test_cache::store::StoreError>, took: Duration) -> Reading {
    match result {
        Err(e) => Reading::Failed(e.0),
        Ok(p) if p.round_trip && p.listed && p.deleted => Reading::Took(took),
        Ok(p) => Reading::Failed(format!(
            "the store did not do every step (read back {}, listed {}, deleted {})",
            p.round_trip, p.listed, p.deleted
        )),
    }
}

/// `process_env` with the store's own settings (the endpoint, the bucket) that the machine's key file names, for the ones the environment
/// does not set: the same layering the compile cache reads (`local_sccache::choose`), so a LaunchAgent that has the key file and no
/// exported endpoint still finds the store (the environment wins, ER-62).
pub fn store_env(process_env: std::collections::HashMap<String, String>) -> std::collections::HashMap<String, String> {
    let mut env = process_env;
    for (k, v) in crate::local_sccache::file_settings(&env) {
        env.entry(k).or_insert(v);
    }
    env
}

/// The real measuring: Gitea's API for the artifact read, the CI cache store for the round trip.
pub struct RealStorage<'a> {
    /// Gitea, through a transport that does not retry (a retried read would hide the slowness).
    pub http: &'a mut dyn Http,
    /// The Gitea server.
    pub server: &'a str,
    /// The repository (`owner/name`).
    pub repo: &'a str,
    /// The token (never printed).
    pub token: &'a str,
    /// The CI cache store, or why it cannot be used (no endpoint or no key).
    pub s3: Result<S3Store, String>,
}

impl StoragePort for RealStorage<'_> {
    fn artifact_read(&mut self) -> Reading {
        read_artifact(self.http, self.server, self.repo, self.token)
    }

    fn s3_round_trip(&mut self, token: &str) -> Reading {
        match &self.s3 {
            Err(why) => Reading::NotMeasured(format!("the CI cache store is not configured ({why})")),
            Ok(store) => {
                let started = Instant::now();
                let result = store.probe(token);
                s3_reading(result, started.elapsed())
            }
        }
    }
}

#[cfg(test)]
mod tests;
