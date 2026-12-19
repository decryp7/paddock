//! What was read from each blob, kept for one graph ([`crate::plan::RepoGraph::memo`]): a later plan on the same graph, in the same
//! process, reads and parses only the files whose blob it has not seen. The CI plan job, the push gate and the live narrowing tests
//! plan several times on one graph; each plan read 3,960 files and parsed them again (docs/benchmarks.md, 2026-12-20).
//!
//! An answer is kept by the file's path and blob id, so it is never stale. A reader without blob ids (the working tree, files mode)
//! keeps nothing. In memory only, and bounded ([`MAX_ENTRIES`]).

use super::reads::Read;
use super::test_reads::Declared;
use super::ts::Specifiers;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// How many answers one kind keeps before it starts again (this repository has about 17,000 files).
const MAX_ENTRIES: usize = 100_000;

/// A file at a blob: its path and the blob's id.
pub type At = (String, String);

/// Answers by key, with how many were worked out.
#[derive(Debug)]
struct Kept<K, V> {
    of: Mutex<HashMap<K, V>>,
    made: AtomicUsize,
}

impl<K, V> Default for Kept<K, V> {
    fn default() -> Self {
        Kept {
            of: Mutex::default(),
            made: AtomicUsize::new(0),
        }
    }
}

impl<K: std::hash::Hash + Eq, V: Clone> Kept<K, V> {
    fn get(&self, key: &K) -> Option<V> {
        self.of.lock().unwrap_or_else(PoisonError::into_inner).get(key).cloned()
    }

    fn put(&self, key: K, value: V) {
        let mut of = self.of.lock().unwrap_or_else(PoisonError::into_inner);
        if of.len() >= MAX_ENTRIES {
            of.clear();
        }
        of.insert(key, value);
    }
}

/// How many answers were worked out, not taken from memory (a budget test reads it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Made {
    /// Rust sources parsed.
    pub rust: usize,
    /// JS and TS sources parsed.
    pub scripts: usize,
    /// Rust files the `git grep` looked at.
    pub grepped: usize,
    /// Times the declared test reads were matched against the tracked files.
    pub test_reads: usize,
}

/// The test reads of one list of tracked files and declarations.
type TestReads = (Vec<String>, BTreeMap<String, Vec<String>>, Arc<BTreeMap<String, Declared>>);

/// The answers kept for one graph.
#[derive(Debug, Default)]
pub struct Memo {
    rust: Kept<(At, String), Arc<Vec<Read>>>,
    scripts: Kept<At, Arc<Result<Specifiers, String>>>,
    candidate: Kept<At, bool>,
    test_reads: Mutex<Option<TestReads>>,
    test_reads_made: AtomicUsize,
}

impl Memo {
    /// What was worked out so far.
    pub fn made(&self) -> Made {
        Made {
            rust: self.rust.made.load(Ordering::Relaxed),
            scripts: self.scripts.made.load(Ordering::Relaxed),
            grepped: self.candidate.made.load(Ordering::Relaxed),
            test_reads: self.test_reads_made.load(Ordering::Relaxed),
        }
    }

    /// The reads `syn` found in a source of the crate at `dir`.
    pub(super) fn rust(&self, at: &At, dir: &str) -> Option<Arc<Vec<Read>>> {
        self.rust.get(&(at.clone(), dir.to_string()))
    }

    /// Counts `n` parsed Rust sources.
    pub(super) fn parsed_rust(&self, n: usize) {
        self.rust.made.fetch_add(n, Ordering::Relaxed);
    }

    /// Keeps the reads of a source.
    pub(super) fn keep_rust(&self, at: At, dir: &str, reads: Vec<Read>) {
        self.rust.put((at, dir.to_string()), Arc::new(reads));
    }

    /// The specifiers of a script, from memory or worked out by `make` (and kept when its blob is known).
    pub(super) fn script(
        &self,
        at: Option<At>,
        make: impl FnOnce() -> Option<Result<Specifiers, String>>,
    ) -> Option<Arc<Result<Specifiers, String>>> {
        if let Some(kept) = at.as_ref().and_then(|a| self.scripts.get(a)) {
            return Some(kept);
        }
        let made = Arc::new(make()?);
        self.scripts.made.fetch_add(1, Ordering::Relaxed);
        if let Some(at) = at {
            self.scripts.put(at, made.clone());
        }
        Some(made)
    }

    /// Whether a script's specifiers are kept.
    pub(super) fn has_script(&self, at: &At) -> bool {
        self.scripts.get(at).is_some()
    }

    /// Whether the Rust file may read a path (the `git grep`'s answer), when it was asked.
    pub(super) fn candidate(&self, at: &At) -> Option<bool> {
        self.candidate.get(at)
    }

    /// Counts `n` files given to the `git grep`.
    pub(super) fn grepped(&self, n: usize) {
        self.candidate.made.fetch_add(n, Ordering::Relaxed);
    }

    /// Keeps the `git grep`'s answer for a file.
    pub(super) fn keep_candidate(&self, at: At, yes: bool) {
        self.candidate.put(at, yes);
    }

    /// The declared test reads against the tracked files: the last answer when neither changed.
    pub(super) fn test_reads(
        &self,
        files: &[String],
        declared: BTreeMap<String, Vec<String>>,
        make: impl FnOnce(&BTreeMap<String, Vec<String>>) -> BTreeMap<String, Declared>,
    ) -> Arc<BTreeMap<String, Declared>> {
        if let Some((f, d, kept)) = &*self.test_reads.lock().unwrap_or_else(PoisonError::into_inner)
            && f == files
            && *d == declared
        {
            return kept.clone();
        }
        let made = Arc::new(make(&declared));
        self.test_reads_made.fetch_add(1, Ordering::Relaxed);
        *self.test_reads.lock().unwrap_or_else(PoisonError::into_inner) = Some((files.to_vec(), declared, made.clone()));
        made
    }
}
