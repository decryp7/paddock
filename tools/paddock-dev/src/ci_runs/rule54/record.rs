//! The record of a rule 54 run for `./dev ci landing-held` (user decision 271): `<state>/rule54/<train tip sha>.json`, written the way the
//! slow-row record is ([`crate::pre_push::train_split`]: first unfinished, then finished with each app's verdict, in the repository's
//! state folder), so a landing reads both beside the CI verdict. A record that is missing, unfinished, for another commit, that does not
//! cover an app the train reaches, or that holds a not-measured app is "not held" (ER-33), never a pass.

use super::Row;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// What rule 54 says about a train tip, for the landing check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rule54State {
    /// The train reaches no app with a release workflow: rule 54 asks nothing of it.
    NotApplicable,
    /// Every reached app is green or accepted (a skipped one has nothing to build).
    Green,
    /// An app is red (its name).
    Failed(Vec<String>),
    /// Nothing is held: no record, an unfinished run, another commit's record, an app not covered or not measured (why).
    NotHeld(String),
}

/// `<state>/rule54/<sha>.json`.
pub fn path(state: &Path, sha: &str) -> PathBuf {
    state.join("rule54").join(format!("{sha}.json"))
}

fn write(state: &Path, sha: &str, value: &Value) -> Result<(), String> {
    let p = path(state, sha);
    std::fs::create_dir_all(p.parent().unwrap_or(state)).map_err(|e| format!("{}: {e}", p.display()))?;
    std::fs::write(&p, value.to_string()).map_err(|e| format!("{}: {e}", p.display()))
}

/// A run on `sha` has begun: the record says unfinished until [`finish`] replaces it (a run that dies leaves "not held").
pub fn start(state: &Path, sha: &str) -> Result<(), String> {
    write(state, sha, &json!({ "sha": sha, "finished": false, "apps": [] }))
}

/// The run has ended: every app with its verdict word.
pub fn finish(state: &Path, sha: &str, rows: &[Row]) -> Result<(), String> {
    let apps: Vec<Value> = rows
        .iter()
        .map(|r| json!({ "app": r.app, "verdict": r.word(), "run": r.run }))
        .collect();
    write(state, sha, &json!({ "sha": sha, "finished": true, "apps": apps }))
}

/// Reads the record of `sha`; `required` are the apps with a release workflow that the train reaches (each must be in it).
pub fn read(state: &Path, sha: &str, required: &BTreeSet<String>) -> Rule54State {
    match std::fs::read_to_string(path(state, sha)) {
        Ok(text) => state_of(&text, sha, required),
        Err(_) => Rule54State::NotHeld(format!(
            "rule 54 applies and no run of it is recorded for {sha}: run `./dev ci rule54 --train <train>` on it"
        )),
    }
}

/// [`read`] over the record's text.
pub fn state_of(text: &str, sha: &str, required: &BTreeSet<String>) -> Rule54State {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return Rule54State::NotHeld("the rule 54 record cannot be read".into());
    };
    if v["sha"].as_str() != Some(sha) {
        return Rule54State::NotHeld(format!("the rule 54 record is for another commit than {sha}"));
    }
    if v["finished"] != true {
        return Rule54State::NotHeld(format!("the rule 54 run on {sha} has not finished (interrupted, or still going)"));
    }
    let apps = v["apps"].as_array().cloned().unwrap_or_default();
    let with = |want: &[&str]| -> Vec<String> {
        apps.iter()
            .filter(|a| a["verdict"].as_str().is_some_and(|w| want.contains(&w)))
            .filter_map(|a| a["app"].as_str().map(String::from))
            .collect()
    };
    let red = with(&["red"]);
    if !red.is_empty() {
        return Rule54State::Failed(red);
    }
    let passed: BTreeSet<String> = with(&["green", "accepted", "skipped"]).into_iter().collect();
    let unmeasured: Vec<String> = apps
        .iter()
        .filter(|a| !matches!(a["verdict"].as_str(), Some("green" | "accepted" | "skipped")))
        .filter_map(|a| a["app"].as_str().map(String::from))
        .collect();
    if !unmeasured.is_empty() {
        return Rule54State::NotHeld(format!("rule 54 did not measure: {}", unmeasured.join(", ")));
    }
    let missing: Vec<&str> = required.iter().filter(|a| !passed.contains(*a)).map(String::as_str).collect();
    if !missing.is_empty() {
        return Rule54State::NotHeld(format!(
            "the rule 54 run does not cover {} (run it without --apps)",
            missing.join(", ")
        ));
    }
    Rule54State::Green
}
