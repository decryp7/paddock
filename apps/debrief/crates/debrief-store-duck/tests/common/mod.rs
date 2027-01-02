//! Shared by the integration tests: the sample files and a temporary store folder.

#![allow(dead_code)]

pub mod corpus;
pub mod rss;

use debrief_core::api::{LastWordsRequest, LogLook};
use debrief_core::ports::{Filter, Ingest, Query, StoreResult};
use debrief_core::query::Times;
use debrief_core::time_span::TimeSpan;
use debrief_core::Workspace;
use debrief_core::{PluginRegistry, Profile};
use debrief_store_duck::DuckStore;
use std::collections::HashMap;
use std::path::PathBuf;

pub fn samples() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples")
}

/// Folders of `/samples` that are not logs, that only plugins read, or that lie outside the scenario (the real
/// .NET library output), as in debrief-core's tests.
const SKIP: &[&str] = &[
    "profiling",
    "configs",
    "share",
    "live",
    "windows",
    "web",
    "linux",
    "otel",
    "real-libraries",
    "encodings",
];

/// Every entry of `/samples` the built-in importers open.
pub fn log_samples() -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(samples())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_dir() && !p.file_name().is_some_and(|n| SKIP.iter().any(|x| n == *x)))
        .collect();
    paths.sort();
    paths
}

pub fn sample_profile() -> Profile {
    let text = std::fs::read_to_string(samples().join("profiles/orderservice.debriefprofile.toml")).unwrap();
    Profile::from_toml(&text).unwrap()
}

/// A fresh folder under the system temp folder, removed on drop.
pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new(tag: &str) -> TempDir {
        let p = tempfile::Builder::new()
            .prefix(&format!("debrief-duck-{tag}-"))
            .tempdir()
            .unwrap()
            .keep();
        TempDir(p)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        debrief_store_duck::test_scratch::remove_or_defer(&self.0);
    }
}

/// A store in `dir` with `paths` imported (`DEBRIEF_PARSE_THREADS` sets the parse threads).
/// Store options for tests that compare answers, not speed: two parse workers, two DuckDB threads and one index writer
/// thread instead of the app's budgets (up to 8, 4 and 4 per store). Several such stores run at once beside the rest of the
/// workspace; at the app's budgets they oversubscribed a shared Mac runner (CI 7822, 7825). Answers do not depend on the
/// thread counts (streaming_import checks it). `DEBRIEF_TEST_APP_BUDGETS=1` (the nightly) gives the app's own options
/// instead, so every such test also runs at the shipped counts.
pub fn test_options() -> debrief_store_duck::StoreOptions {
    if std::env::var("DEBRIEF_TEST_APP_BUDGETS").as_deref() == Ok("1") {
        return debrief_store_duck::StoreOptions::default();
    }
    debrief_store_duck::StoreOptions {
        parse_threads: 2,
        duck_threads: 2,
        index: debrief_store_duck::WriterBudget {
            heap: 15 << 20, // the least Tantivy accepts per thread (fts::MIN_HEAP_PER_THREAD)
            threads: 1,
        },
        ..debrief_store_duck::StoreOptions::default()
    }
}

pub fn store_with(dir: &TempDir, profile: Profile, paths: &[PathBuf]) -> StoreResult<(DuckStore, debrief_core::ports::ImportReport)> {
    store_with_options(dir, profile, paths, test_options())
}

/// [`store_with`] with the given options (`DEBRIEF_PARSE_THREADS` still sets the parse workers).
pub fn store_with_options(
    dir: &TempDir,
    profile: Profile,
    paths: &[PathBuf],
    mut opts: debrief_store_duck::StoreOptions,
) -> StoreResult<(DuckStore, debrief_core::ports::ImportReport)> {
    if let Some(n) = std::env::var("DEBRIEF_PARSE_THREADS").ok().and_then(|v| v.parse().ok()) {
        opts.parse_threads = n;
    }
    let store = DuckStore::create_with(&dir.0, profile, PluginRegistry::new(), opts)?;
    let report = store.open(paths)?.wait()?;
    Ok((store, report))
}

/// Each log of the store as a whole, as live tail asks for the ends of programs in it.
pub fn whole_logs(store: &DuckStore) -> LastWordsRequest {
    let mut logs: std::collections::BTreeMap<String, LogLook> = Default::default();
    for s in store.summary().unwrap().sources {
        let (Some(from), Some(to)) = (s.from, s.to) else { continue };
        let of_source = LogLook {
            span: TimeSpan::holding(from, to),
            sources: vec![],
            instances: vec![],
        };
        let log = logs.entry(s.group).or_insert(of_source);
        log.span = TimeSpan::holding(log.span.from().min(from), log.span.last().max(to));
        log.sources.push(s.id);
    }
    LastWordsRequest {
        logs: logs.into_values().collect(),
    }
}

pub struct Pair {
    pub ws: Workspace,
    pub duck: DuckStore,
    _dir: TempDir,
    /// Source id → path, per store.
    pub ws_paths: HashMap<u32, String>,
    pub duck_paths: HashMap<u32, String>,
    /// The time range of all timed events.
    pub range: (i64, i64),
}

pub fn pair(profile: Profile) -> Pair {
    let p = pair_of(profile, &log_samples());
    assert!(
        p.duck.summary().unwrap().total > 10_000,
        "{} events",
        p.duck.summary().unwrap().total
    );
    p
}

/// The two stores with `paths` imported.
pub fn pair_of(profile: Profile, paths: &[PathBuf]) -> Pair {
    pair_of_with(profile, paths, test_options())
}

/// [`pair_of`] with the DuckDB store's options (`StoreOptions::default()`: the app's own thread counts).
pub fn pair_of_with(profile: Profile, paths: &[PathBuf], opts: debrief_store_duck::StoreOptions) -> Pair {
    let mut ws = Workspace::new(profile.clone()).unwrap();
    ws.open(paths).unwrap();
    let dir = TempDir::new("diff");
    let (duck, report) = store_with_options(&dir, profile, paths, opts).unwrap();
    assert!(report.events > 0, "{} events", report.events);
    // Smart search answers from the index once it caught up (before, it matches substrings of the words).
    assert!(duck.wait_for_index(std::time::Duration::from_secs(120)).unwrap().ready);
    let ws_paths = ws.sources().iter().map(|s| (s.id, s.path.clone())).collect();
    let summary = duck.summary().unwrap();
    let duck_paths = summary.sources.iter().map(|s| (s.id, s.path.clone())).collect();
    let s = ws.summary();
    let range = (s.from.unwrap(), s.to.unwrap());
    Pair {
        ws,
        duck,
        _dir: dir,
        ws_paths,
        duck_paths,
        range,
    }
}

pub fn ranged(p: &Pair, q: Filter) -> Filter {
    Filter {
        time: q
            .time
            .shown(Some(TimeSpan::holding(p.range.0, p.range.1)))
            .map_or(q.time, Times::During),
        ..q
    }
}

/// The id blocks of the store in `dir` are consistent (ADR 0062 section 1): every listed segment has at least one block
/// and every block belongs to a listed segment and lies within its id range, no two blocks overlap whatever file holds
/// them, and every row of every segment file lies in a block of its own file.
pub fn assert_blocks_consistent(store: &DuckStore, dir: &std::path::Path) {
    assert_blocks_consistent_with(store, dir, false);
}

/// [`assert_blocks_consistent`]; with `unscanned` a segment may have no blocks at all (an overlapping range from before
/// `segment_blocks`, left for ADR 0062's WP-4 scan), but one that has blocks must hold every row in them.
pub fn assert_blocks_consistent_with(store: &DuckStore, dir: &std::path::Path, unscanned: bool) {
    let count = |sql: &str| store.bench_sql(sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    if !unscanned {
        assert_eq!(
            count("SELECT 1 FROM segments s WHERE NOT EXISTS (SELECT 1 FROM segment_blocks b WHERE b.file = s.file)"),
            0,
            "a listed segment without id blocks"
        );
    }
    assert_eq!(
        count("SELECT 1 FROM segment_blocks WHERE file NOT IN (SELECT file FROM segments)"),
        0,
        "a block of a file that is not listed"
    );
    assert_eq!(
        count("SELECT 1 FROM segment_blocks b JOIN segments s USING (file) WHERE b.first_id < s.first_id OR b.end_id > s.end_id OR b.first_id >= b.end_id"),
        0,
        "a block outside its segment's range"
    );
    assert_eq!(
        count(
            "SELECT 1 FROM segment_blocks a, segment_blocks b WHERE (a.file, a.first_id) <> (b.file, b.first_id) AND a.first_id < b.end_id AND b.first_id < a.end_id"
        ),
        0,
        "two blocks overlap"
    );
    let glob = paddock_testkit::path::text(dir.join(debrief_store_duck::segments::SEGMENTS_DIR).join("*.parquet"));
    if count("SELECT 1 FROM segments") > 0 {
        assert_eq!(
            count(&format!(
                "SELECT 1 FROM read_parquet('{glob}', filename = true) e WHERE EXISTS (SELECT 1 FROM segment_blocks k WHERE e.filename LIKE '%' || k.file) AND NOT EXISTS (SELECT 1 FROM segment_blocks b WHERE e.filename LIKE '%' || b.file AND e.id >= b.first_id AND e.id < b.end_id)"
            )),
            0,
            "a row outside the blocks of its file"
        );
    }
}
