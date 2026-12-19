//! The slow-row record of one commit (user decisions 164, 2026-11-29, and 323, 2026-12-08): what a run of the host tests (`tests <ws>`,
//! `text-audits <ws>`) found on that exact commit, kept in `<state>/slow-rows/<sha>.json`. First unfinished, then finished with each
//! row's verdict. A record that is missing, unfinished, for another commit or holds a row that was not measured is "not held" (ER-33),
//! never a pass. It lives in the `ci` layer because both its writers and readers sit on either side of it: the push gate's detached slow
//! run and the member gate write and read it, and so do `./dev ci landing-held` and `merge check` (ER-22: one record, one reader);
//! `pre_push::train_split` combines it with the CI verdict.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// What the slow rows of one commit came to.
#[derive(Debug, Clone, PartialEq)]
pub enum SlowState {
    /// Every slow row passed or does not apply, and the run finished.
    Green,
    /// A slow row failed (the ids).
    Failed(Vec<String>),
    /// Nothing is held: no record, an unfinished run, another commit's record, or a row that was not measured (why).
    NotHeld(String),
}

/// The record of a slow run on disk: `<state>/slow-rows/<sha>.json`.
pub fn record_path(state: &Path, sha: &str) -> PathBuf {
    state.join("slow-rows").join(format!("{sha}.json"))
}

/// Writes the record of `sha`.
pub fn write(state: &Path, sha: &str, value: &Value) -> Result<(), String> {
    let path = record_path(state, sha);
    std::fs::create_dir_all(path.parent().unwrap_or(state)).map_err(|e| format!("{}: {e}", path.display()))?;
    std::fs::write(&path, value.to_string()).map_err(|e| format!("{}: {e}", path.display()))
}

/// A slow run on `sha` has begun: the record says unfinished until [`finish`] replaces it (a run that dies leaves "not held").
pub fn start(state: &Path, sha: &str) -> Result<(), String> {
    write(state, sha, &json!({ "sha": sha, "finished": false, "rows": [] }))
}

/// Whether a slow run on `sha` has started and not finished: the record [`start`] wrote is there for this commit and still unfinished. The
/// push of a gate ref (`gate/*`, remote gate rows) is accepted without a gate only while such a run is under way for its commit.
pub fn started(state: &Path, sha: &str) -> bool {
    std::fs::read_to_string(record_path(state, sha))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .is_some_and(|v| v["sha"].as_str() == Some(sha) && v["finished"] == false)
}

/// Reads the record of `sha`: [`SlowState::NotHeld`] unless a finished run of this commit says every slow row passed or did not apply.
pub fn read(state: &Path, sha: &str) -> SlowState {
    let path = record_path(state, sha);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return SlowState::NotHeld(format!(
            "no slow-row run is recorded for {sha}: run `./dev check --pre-push --member-gate --set slow` on it"
        ));
    };
    state_of(&text, sha)
}

/// [`read`] over the record's text.
pub fn state_of(text: &str, sha: &str) -> SlowState {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return SlowState::NotHeld("the slow-row record cannot be read".into());
    };
    if v["sha"].as_str() != Some(sha) {
        return SlowState::NotHeld(format!("the slow-row record is for another commit than {sha}"));
    }
    if v["finished"] != true {
        return SlowState::NotHeld(format!(
            "the slow rows of {sha} have not finished (a run that was interrupted or is still going)"
        ));
    }
    let rows = v["rows"].as_array().cloned().unwrap_or_default();
    let ids = |want: &str| -> Vec<String> {
        rows.iter()
            .filter(|r| r["verdict"] == want)
            .filter_map(|r| r["id"].as_str().map(String::from))
            .collect()
    };
    let failed = ids("failed");
    if !failed.is_empty() {
        return SlowState::Failed(failed);
    }
    let unknown: Vec<String> = rows
        .iter()
        .filter(|r| !matches!(r["verdict"].as_str(), Some("passed" | "skipped")))
        .filter_map(|r| r["id"].as_str().map(String::from))
        .collect();
    if !unknown.is_empty() {
        return SlowState::NotHeld(format!("slow row(s) not measured: {}", unknown.join(", ")));
    }
    SlowState::Green
}

/// The ids of the rows a finished record of `sha` says passed (not the skipped ones): what the member gate may leave out because the
/// run already measured them. Empty for a record that is missing, unfinished, another commit's or unreadable (never a guess, ER-33).
pub fn passed_rows(state: &Path, sha: &str) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(record_path(state, sha)) else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    if v["sha"].as_str() != Some(sha) || v["finished"] != true {
        return Vec::new();
    }
    v["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["verdict"] == "passed")
        .filter_map(|r| r["id"].as_str().map(String::from))
        .collect()
}

/// The rows the member gate leaves out for `--slow-held-by <sha>`: the passed rows of a finished GREEN record of `sha`, read here by the
/// gate itself (the flag alone proves nothing). A red, unfinished, missing or foreign record holds no row, so every row runs (ER-33).
pub fn held_rows(state: &Path, sha: &str) -> Vec<String> {
    match read(state, sha) {
        SlowState::Green => passed_rows(state, sha),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn a_run_counts_as_started_only_while_its_record_for_that_commit_is_unfinished() {
        let d = tempfile::tempdir().unwrap();
        assert!(!started(d.path(), SHA), "no record: not started");
        start(d.path(), SHA).unwrap();
        assert!(started(d.path(), SHA));
        assert!(
            !started(d.path(), "ffffffffffffffffffffffffffffffffffffffff"),
            "another commit's run is not this one's"
        );
        write(d.path(), SHA, &json!({"sha": SHA, "finished": true, "rows": []})).unwrap();
        assert!(!started(d.path(), SHA), "a finished run has no gate push left to make");
        write(d.path(), SHA, &json!({"sha": "other", "finished": false, "rows": []})).unwrap();
        assert!(!started(d.path(), SHA), "a record that names another commit is not a start");
        std::fs::write(record_path(d.path(), SHA), "not json").unwrap();
        assert!(!started(d.path(), SHA));
    }
}
