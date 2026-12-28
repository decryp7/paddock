//! The plan record (ADR 0117 §8, D13): what a CI plan run selected, kept as an artifact of its run.
//!
//! Every CI plan run saves a [`Record`] of its selection (commit, base, per project and OS what ran, and what the change could reach),
//! through [`save`], the one writer: the plan job writes it to a file ([`crate::ci_runs::artifact::FileSink`]) that ci.yml uploads as the
//! run's artifact `plan-record`, kept [`RETENTION_DAYS`] days by the server. The verdict reader reads it back through the Actions API
//! ([`crate::ci_runs::artifact::ArtifactStore`]) for the plan's scope line when the job's log is lost (`ci_runs/verdict.rs`). A missing or
//! unreadable record is `Missing` or `Unreadable`, never a guess (ER-33). ci.yml stays read-only: nothing pushes a ref.
//! (The escape monitor that once judged these records was deleted: user decisions 549 and 567.)
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) mod testutil;

use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// The record format version.
pub const VERSION: u64 = 1;
/// How long a record is kept (the artifact's `retention-days`, which a test ties to ci.yml): from one nightly to the next across a weekend and a paused nightly (ADR 0117 §8).
pub const RETENTION_DAYS: i64 = 14;

/// What a plan ran for one project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sel {
    /// The OS legs that run it.
    pub os: Vec<String>,
    /// The planner's label: `all`, `rust`, `ui`, `tests`, `smoke` or `release`.
    pub runs: String,
    /// The exact targets, when the plan names them (a `tests` selection); `None`: by label.
    pub targets: Option<Vec<String>>,
}

/// One plan run's selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// The commit the plan was made for.
    pub commit: String,
    /// The base it was diffed against, when it had one.
    pub base: Option<String>,
    /// The commit time (seconds since the epoch).
    pub at: i64,
    /// Per project, why the change could reach it (the graph's reasons); a project not here could not have been affected.
    pub reach: BTreeMap<String, Vec<String>>,
    /// Per project, what ran.
    pub selected: BTreeMap<String, Sel>,
}

impl Record {
    /// The record as JSON.
    pub fn to_json(&self) -> Value {
        let selected: Map<String, Value> = self
            .selected
            .iter()
            .map(|(p, s)| (p.clone(), json!({"os": s.os, "runs": s.runs, "targets": s.targets})))
            .collect();
        json!({"version": VERSION, "commit": self.commit, "base": self.base, "at": self.at, "reach": self.reach, "selected": selected})
    }

    /// Parses a record. An unknown version, a missing field or a wrong type is an error naming it (parse, don't validate).
    pub fn parse(text: &str) -> Result<Record, String> {
        let v: Value = serde_json::from_str(text).map_err(|e| format!("not JSON: {e}"))?;
        if v["version"].as_u64() != Some(VERSION) {
            return Err(format!("version {} is not {VERSION}", v["version"]));
        }
        let strings = |v: &Value, what: &str| -> Result<Vec<String>, String> {
            v.as_array()
                .ok_or_else(|| format!("{what} is not a list"))?
                .iter()
                .map(|s| s.as_str().map(str::to_string).ok_or_else(|| format!("{what} holds a non-string")))
                .collect()
        };
        let commit = v["commit"]
            .as_str()
            .filter(|c| valid_commit(c))
            .ok_or("commit is missing or not a hex id")?
            .to_string();
        let at = v["at"].as_i64().ok_or("at is missing")?;
        let mut reach = BTreeMap::new();
        for (p, why) in v["reach"].as_object().ok_or("reach is missing")? {
            reach.insert(p.clone(), strings(why, "reach")?);
        }
        let mut selected = BTreeMap::new();
        for (p, s) in v["selected"].as_object().ok_or("selected is missing")? {
            let targets = match &s["targets"] {
                Value::Null => None,
                t => Some(strings(t, "targets")?),
            };
            selected.insert(
                p.clone(),
                Sel {
                    os: strings(&s["os"], "os")?,
                    runs: s["runs"].as_str().ok_or("runs is missing")?.to_string(),
                    targets,
                },
            );
        }
        Ok(Record {
            commit,
            base: v["base"].as_str().map(str::to_string),
            at,
            reach,
            selected,
        })
    }
}

/// A commit id: 7 to 64 hex digits (a path or option never gets through to git).
pub fn valid_commit(c: &str) -> bool {
    (7..=64).contains(&c.len()) && c.bytes().all(|b| b.is_ascii_hexdigit())
}

/// What a store holds for a commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Load {
    /// A readable record.
    Ok(Box<Record>),
    /// None was saved (the plan run did not finish, or the record expired).
    Missing,
    /// A record that cannot be read, with why.
    Unreadable(String),
}

/// Where a record is read from (D13: no database): the Actions artifact of the run, through [`crate::ci_runs::artifact::ArtifactStore`].
pub trait Store {
    /// The record of a commit.
    fn get(&self, commit: &str) -> Load;
}

/// Where a plan run writes its record.
pub trait Sink {
    /// Saves a record, replacing one of the same commit.
    fn put(&self, r: &Record) -> Result<(), String>;
}

/// The one writer of selection records.
pub fn save(sink: &dyn Sink, r: &Record) -> Result<(), String> {
    if !valid_commit(&r.commit) {
        return Err(format!("{:?} is not a commit id", r.commit));
    }
    sink.put(r)
}
