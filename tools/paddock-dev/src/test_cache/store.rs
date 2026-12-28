//! Records and the store (ADR 0116 §3, §4). A record is written only for a target that ran in full and passed on the first try; reading
//! one checks the schema, the key, the target and the class again, so anything else is a miss. The [`Store`] is a port: [`FsStore`]
//! is the local one (`<git common dir>/paddock-pre-push/test-cache`, one small file per record, as [`crate::pre_push::reuse`] keeps
//! its rows), and the RustFS bucket of §4 is the CI adapter behind the same trait.

use super::key::{RunnerClass, SCHEMA};
use paddock_env::{There, there};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Records older than this leave the local store when a new one is written (the bucket has a lifecycle rule for it, §4).
pub const EVICT_AFTER: Duration = Duration::from_secs(30 * 24 * 3600);

/// One passed target.
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    /// The key it was written under.
    pub key: String,
    /// The target id.
    pub target: String,
    /// The runner class.
    pub class: RunnerClass,
    /// The nextest filterset the run was narrowed to ([`super::key::normalize_filter`]); empty for a whole-package run. Part of the key.
    pub filter: String,
    /// The run (a CI run id, or the local run's token) the record came from.
    pub run: String,
    /// The CI job's display name (`crate (macos-latest)`), which the reader finds among the run's jobs; empty for a local run.
    pub job: String,
    /// The run's attempt the job ran in; 0 for a local run.
    pub attempt: u64,
    /// The ref the run was on (`refs/heads/main`, `refs/heads/train/...`, or a local branch).
    pub git_ref: String,
    /// The commit the run tested.
    pub commit: String,
    /// How many tests passed.
    pub tests: u64,
    /// How long they took, seconds.
    pub secs: f64,
    /// When it was written, in Unix seconds.
    pub at: u64,
    /// The runner's OS build as observed: reported, not keyed (decision D5).
    pub os_build: String,
}

impl Record {
    /// The record as its file holds it.
    pub fn json(&self) -> Value {
        json!({"schema": SCHEMA, "key": self.key, "target": self.target, "class": self.class.0, "verdict": "pass", "filter": self.filter,
               "run": self.run, "job": self.job, "attempt": self.attempt, "ref": self.git_ref, "commit": self.commit, "tests": self.tests, "secs": self.secs, "at": self.at,
               "os_build": self.os_build})
    }

    /// The record out of `text`, when it is a pass record of this schema for exactly this key, target and class.
    pub fn parse(text: &str, key: &str, target: &str, class: &RunnerClass) -> Option<Record> {
        // conformance: dropped-error — a text that is no record is a miss: the tests run, and their pass is written over it
        let v: Value = serde_json::from_str(text).ok()?;
        let ok = v["schema"] == json!(SCHEMA)
            && v["key"] == json!(key)
            && v["target"] == json!(target)
            && v["class"] == json!(class.0)
            && v["verdict"] == json!("pass");
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        ok.then(|| Record {
            key: key.to_string(),
            target: target.to_string(),
            class: class.clone(),
            filter: s("filter"),
            run: s("run"),
            job: s("job"),
            attempt: v["attempt"].as_u64().unwrap_or(0),
            git_ref: s("ref"),
            commit: s("commit"),
            tests: v["tests"].as_u64().unwrap_or(0),
            secs: v["secs"].as_f64().unwrap_or(0.0),
            at: v["at"].as_u64().unwrap_or(0),
            os_build: s("os_build"),
        })
    }

    /// The one line the plan log prints for a reused target (§5): the target, the key, the run it rests on.
    pub fn line(&self) -> String {
        let at = i64::try_from(self.at).map(jiff::Timestamp::from_second);
        let when = match at {
            Ok(Ok(t)) => t.strftime("%Y-%m-%d").to_string(),
            // conformance: dropped-error — the line then shows the number itself, which is no date
            Ok(Err(_)) | Err(_) => format!("unix {}", self.at),
        };
        let job = if self.job.is_empty() {
            String::new()
        } else {
            format!(" job `{}` attempt {}", self.job, self.attempt)
        };
        format!(
            "test-cache: reused target={}@{} key={} from run {}{job} (commit {}, {} tests, {when})",
            self.target,
            self.class.0,
            self.key.get(..12).unwrap_or(&self.key),
            self.run,
            self.commit.get(..9).unwrap_or(&self.commit),
            self.tests,
        )
    }
}

/// What a store can say it could not do.
#[derive(Debug, PartialEq, Eq)]
pub struct StoreError(pub String);

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A key to look up: the target and class are part of where a record lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lookup {
    /// The target id.
    pub target: String,
    /// The runner class.
    pub class: RunnerClass,
    /// The key.
    pub key: String,
}

/// The store port. The calls are bulk: N targets cost one call (ER-20). A lookup fails per item (ADR 0116 §5, amended 2026-11-28): a key
/// whose request failed is an `Err` for that key and the others keep their answers, and a caller runs only that target (fail open).
/// Writes and deletes fail per key too (amended 2026-11-28, run 9350: one PUT timing out lost all 61 records of a leg): a record whose
/// request failed is an `Err` for that record and the others are stored.
pub trait Store {
    /// One answer per lookup, in order: the record, `None` for a miss, or the cause that this key could not be read.
    fn get_many(&self, lookups: &[Lookup]) -> Vec<Result<Option<Record>, StoreError>>;
    /// Writes the records, replacing one with the same key. One answer per record, in order: `Ok` when it is stored, else the cause.
    fn put_many(&self, records: &[Record]) -> Vec<Result<(), StoreError>>;
    /// Deletes the records under these keys and returns each one that was there (the nightly's invalidation names the run a deleted
    /// pass came from, ADR 0116 §6). One answer per lookup, in order: the deleted record, `None` when there was none, or the cause.
    fn delete_many(&self, lookups: &[Lookup]) -> Vec<Result<Option<Record>, StoreError>>;
}

/// What a write answered, per record: how many were stored and which were lost, with the cause counted (ER-27).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Stored {
    /// Records stored.
    pub stored: usize,
    /// Each lost record's target and cause.
    pub lost: Vec<(String, String)>,
}

impl Stored {
    /// Pairs each record with its answer from [`Store::put_many`].
    pub fn of(records: &[Record], answers: Vec<Result<(), StoreError>>) -> Stored {
        let mut out = Stored::default();
        for (r, a) in records.iter().zip(answers) {
            match a {
                Ok(()) => out.stored += 1,
                Err(e) => out.lost.push((r.target.clone(), e.0)),
            }
        }
        out
    }

    /// The lost records by cause: `1 of 61 records not stored: 1 x curl failed: ... (28) ...`; `None` when nothing was lost.
    pub fn lost_line(&self) -> Option<String> {
        if self.lost.is_empty() {
            return None;
        }
        let mut causes: Vec<(&str, usize)> = Vec::new();
        for (_, c) in &self.lost {
            match causes.iter_mut().find(|(k, _)| k == c) {
                Some((_, n)) => *n += 1,
                None => causes.push((c, 1)),
            }
        }
        let list = causes.iter().map(|(c, n)| format!("{n} x {c}")).collect::<Vec<_>>().join("; ");
        Some(format!(
            "{} of {} records not stored: {list}",
            self.lost.len(),
            self.lost.len() + self.stored
        ))
    }
}

/// The local store: `<dir>/v<schema>/<class>/<target slug>/<key>.json`.
pub struct FsStore {
    dir: PathBuf,
}

/// Where a record lives, relative to a store's root: `v<schema>/<class>/<target slug>/<key>.json` (the one layout of every store).
pub fn rel_path(target: &str, class: &RunnerClass, key: &str) -> String {
    format!("v{SCHEMA}/{}/{}/{key}.json", class.0, slug(target))
}

fn slug(target: &str) -> String {
    target
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

impl FsStore {
    /// A store in `dir` (made when a record is written).
    pub fn new(dir: &Path) -> FsStore {
        FsStore { dir: dir.to_path_buf() }
    }

    pub(super) fn path(&self, target: &str, class: &RunnerClass, key: &str) -> PathBuf {
        self.dir.join(rel_path(target, class, key))
    }

    /// Removes the records older than `after`: how many went, and why each other one that should have been looked at or removed stays.
    /// Anything in the folder that is not a record file is left alone.
    pub fn evict(&self, now: u64, after: Duration) -> (usize, Vec<String>) {
        let (files, mut stay) = self.files();
        let (gone, more) = Self::delete_old(files, now, after);
        stay.extend(more);
        (gone, stay)
    }

    pub(super) fn delete_old(files: Vec<RecordFile>, now: u64, after: Duration) -> (usize, Vec<String>) {
        let (mut gone, mut stay) = (0, Vec::new());
        for f in files {
            if now.saturating_sub(f.written) <= after.as_secs() {
                continue;
            }
            match std::fs::remove_file(&f.path) {
                Ok(()) => gone += 1,
                // Another process clears the store too.
                Err(why) if why.kind() == std::io::ErrorKind::NotFound => {}
                Err(why) => stay.push(format!("{}: {why}", f.path.display())),
            }
        }
        (gone, stay)
    }

    /// Every record file of every schema, and what could not be read, each with why.
    fn files(&self) -> (Vec<RecordFile>, Vec<String>) {
        let (mut files, mut unread) = (Vec::new(), Vec::new());
        let schema = |e: &std::fs::DirEntry| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.strip_prefix('v').is_some_and(|n| n.parse::<u32>().is_ok())
        };
        let mut todo: Vec<PathBuf> = match there(crate::look::listing(&self.dir)) {
            There::Yes(entries) => entries.iter().filter(|e| schema(e)).map(std::fs::DirEntry::path).collect(),
            There::No => Vec::new(),
            There::NotKnown(why) => {
                unread.push(format!("{}: {why}", self.dir.display()));
                Vec::new()
            }
        };
        while let Some(dir) = todo.pop() {
            let entries = match there(crate::look::listing(&dir)) {
                There::Yes(entries) => entries,
                There::No => continue,
                There::NotKnown(why) => {
                    unread.push(format!("{}: {why}", dir.display()));
                    continue;
                }
            };
            for path in entries.iter().map(std::fs::DirEntry::path) {
                let looked = path.metadata().and_then(|m| Ok((m.is_dir(), m.len(), crate::look::written(&m)?)));
                match there(looked) {
                    There::Yes((true, ..)) => todo.push(path),
                    There::Yes((false, bytes, written)) if path.extension().is_some_and(|x| x == "json") => {
                        files.push(RecordFile { path, bytes, written });
                    }
                    // No record; or it went since the listing.
                    There::Yes(_) | There::No => {}
                    There::NotKnown(why) => unread.push(format!("{}: {why}", path.display())),
                }
            }
        }
        (files, unread)
    }

    /// What the store holds, for `audit`.
    pub fn usage(&self) -> Usage {
        let (files, unread) = self.files();
        Usage {
            bytes: files.iter().map(|f| f.bytes).sum(),
            records: files.len(),
            oldest: files.iter().map(|f| f.written).min(),
            unread,
        }
    }
}

/// A record file as the disk has it.
pub(super) struct RecordFile {
    pub(super) path: PathBuf,
    pub(super) bytes: u64,
    /// When it was written, Unix seconds.
    pub(super) written: u64,
}

/// What a store holds.
#[derive(Debug, PartialEq, Eq)]
pub struct Usage {
    /// The size of its records.
    pub bytes: u64,
    /// How many there are.
    pub records: usize,
    /// When the oldest was written, Unix seconds.
    pub oldest: Option<u64>,
    /// What could not be read and is in no number, each with why.
    pub unread: Vec<String>,
}

impl Store for FsStore {
    fn delete_many(&self, lookups: &[Lookup]) -> Vec<Result<Option<Record>, StoreError>> {
        self.get_many(lookups)
            .into_iter()
            .zip(lookups)
            .map(|(found, l)| {
                let found = found?;
                let p = self.path(&l.target, &l.class, &l.key);
                match std::fs::remove_file(&p) {
                    Ok(()) => Ok(found),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(found),
                    Err(e) => Err(StoreError(format!("{} cannot be deleted: {e}", p.display()))),
                }
            })
            .collect()
    }

    fn get_many(&self, lookups: &[Lookup]) -> Vec<Result<Option<Record>, StoreError>> {
        lookups
            .iter()
            .map(|l| {
                let path = self.path(&l.target, &l.class, &l.key);
                match there(std::fs::read(&path)) {
                    // Bytes that are no text are no record: a miss, like any other damage, so the next pass is written over them.
                    There::Yes(bytes) => Ok(Record::parse(&String::from_utf8_lossy(&bytes), &l.key, &l.target, &l.class)),
                    There::No => Ok(None),
                    There::NotKnown(why) => Err(StoreError(format!("{} cannot be read: {why}", path.display()))),
                }
            })
            .collect()
    }

    /// The old records go here, where every new one comes in.
    fn put_many(&self, records: &[Record]) -> Vec<Result<(), StoreError>> {
        let written = records
            .iter()
            .map(|r| {
                let p = self.path(&r.target, &r.class, &r.key);
                // `paddock_env::write_atomic` (C169): a reader never sees half a record, and two writers of one key, in one process or
                // two worktrees, leave one whole file.
                paddock_env::write_atomic(&p, r.json().to_string().as_bytes(), false)
                    .map_err(|e| StoreError(format!("{} cannot be written: {e}", p.display())))
            })
            .collect();
        let (gone, stay) = self.evict(crate::worktree::note::now_secs(), EVICT_AFTER);
        if gone > 0 {
            crate::log_text::eline(&format!(
                "test-cache: {gone} record(s) older than {} days deleted",
                EVICT_AFTER.as_secs() / 86400
            ));
        }
        if let Some(why) = stay.first() {
            crate::log_text::eline(&format!(
                "::warning::test-cache: {} place(s) of the local store were not looked at or cleaned, the first: {why}. Next: give this user the right to it",
                stay.len()
            ));
        }
        written
    }
}
