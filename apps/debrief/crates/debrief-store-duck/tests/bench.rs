//! The ADR 0014 benchmark at scale: `DEBRIEF_BENCH_EVENTS=10000000 cargo test --release --test bench -- --ignored --nocapture`
//! generates the corpus (once, in `DEBRIEF_BENCH_DIR`, default the temp folder), imports it, reopens the store
//! and times the interactive operations, with the peak RSS of each phase. Ignored by default.

mod common;

// The store worker's allocator (`debrief-store-worker`), so the numbers are the shipped ones.
#[global_allocator]
static GLOBAL: debrief_alloc::MiMalloc = debrief_alloc::MiMalloc;

use common::rss::{current, Sampler};
use common::TempDir;
use debrief_core::api::FacetRequest;
use debrief_core::model::Level;
use debrief_core::ports::timeline::{BarsOf, LaneOrder, LanesRequest};
use debrief_core::ports::{Ingest, Query, ReadQuery, Search, SearchRequest};
use debrief_core::{PluginRegistry, Profile};
use debrief_store_duck::DuckStore;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// What the window asks: the list of lanes, the bars of the first fifty and those of all together. How many bars there are.
fn timeline(store: &DuckStore, query: &debrief_core::ports::Filter, most: u64) -> debrief_core::ports::StoreResult<u64> {
    let lanes = store.timeline_lanes(&LanesRequest::first(query.clone(), LaneOrder::Events, 2_000)?)?;
    let first = lanes.lanes.parts().0.iter().take(50).map(|l| l.key.clone()).collect();
    let mut bars = 0;
    for of in [BarsOf::Each(first), BarsOf::Together] {
        if let Some(asked) = lanes.bars(query.clone(), of, most) {
            bars += store.timeline_bars(&asked)?.rows.iter().map(|r| r.bars.len() as u64).sum::<u64>();
        }
    }
    Ok(bars)
}

/// Interactive budget (ADR 0014): every operation under half a second, cold.
const INTERACTIVE_MS: f64 = 500.0;

fn ms<T>(f: impl FnOnce() -> T) -> (T, f64) {
    let t = Instant::now();
    let r = f();
    (r, t.elapsed().as_secs_f64() * 1000.0)
}

fn dir_mb(p: &std::path::Path) -> f64 {
    fn size(p: &std::path::Path) -> u64 {
        std::fs::read_dir(p)
            .map(|rd| {
                rd.flatten()
                    .map(|e| match e.metadata() {
                        Ok(m) if m.is_dir() => size(&e.path()),
                        Ok(m) => m.len(),
                        Err(_) => 0,
                    })
                    .sum()
            })
            .unwrap_or(0)
    }
    size(p) as f64 / 1e6
}

#[test]
#[ignore = "a benchmark: run by debrief-bench.yml"]
fn interactive_operations_at_scale() {
    debrief_alloc::tune();
    let events: u64 = std::env::var("DEBRIEF_BENCH_EVENTS")
        .expect("set DEBRIEF_BENCH_EVENTS (e.g. 10000000)")
        .parse()
        .expect("DEBRIEF_BENCH_EVENTS is a number");
    // Without `DEBRIEF_BENCH_DIR` the corpus goes into a private folder that is removed at the end (set it to keep and reuse
    // the corpus between runs).
    let scratch = tempfile::tempdir().unwrap();
    let base = std::env::var("DEBRIEF_BENCH_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| scratch.path().to_path_buf());
    let t = Instant::now();
    let corpus = common::corpus::corpus(&base.join(format!("debrief-corpus-{events}")), events);
    eprintln!("corpus: {:.0} MB in {:.1} s", dir_mb(&corpus), t.elapsed().as_secs_f64());
    // `DEBRIEF_BENCH_STORE` keeps the store there and reuses it on the next run (queries only).
    let kept = std::env::var("DEBRIEF_BENCH_STORE").ok().map(PathBuf::from);
    let temp = kept.is_none().then(|| TempDir::new("bench-store"));
    let store_dir = common::TempDir(
        kept.clone()
            .unwrap_or_else(|| temp.as_ref().map(|t| t.0.clone()).unwrap_or_default()),
    );
    let reuse = kept.is_some() && store_dir.0.join("data.duckdb").is_file();
    let sampler = Sampler::start();

    // Import, then wait for the full-text index (`DEBRIEF_BENCH_IMPORT_ONLY=1`: import only, for A/B runs).
    if !reuse {
        let started = Instant::now();
        // `DEBRIEF_BENCH_IMPORT_MB`: DuckDB's memory limit for the length of the import (default: the shipped one).
        let mut options = debrief_store_duck::StoreOptions::default();
        if let Some(mb) = std::env::var("DEBRIEF_BENCH_IMPORT_MB").ok().and_then(|v| v.parse::<u64>().ok()) {
            options.memory_limit = format!("{mb}MB");
        }
        let shipped_limit = debrief_store_duck::StoreOptions::default().memory_limit;
        let store = DuckStore::create_with(&store_dir.0, Profile::default_profile(), PluginRegistry::new(), options).unwrap();
        let r = store.open(std::slice::from_ref(&corpus)).unwrap().wait().unwrap();
        let import_ms = started.elapsed().as_secs_f64() * 1000.0;
        let import_peak = sampler.take_peak_mb();
        let import = format!(
            "import: {} events in {:.1} s = {:.0} events/s, peak RSS {import_peak} MB",
            r.events,
            import_ms / 1000.0,
            r.events as f64 / (import_ms / 1000.0),
        );
        if std::env::var_os("DEBRIEF_BENCH_IMPORT_ONLY").is_some() {
            eprintln!("{import}");
            // `DEBRIEF_BENCH_IDLE_SECS`: what the process holds after the import, every 5 s (DuckDB's own use from
            // `duckdb_memory()` and the resident size). `DEBRIEF_BENCH_LOWER=1` first sets the shipped limit again.
            if let Some(secs) = std::env::var("DEBRIEF_BENCH_IDLE_SECS").ok().and_then(|v| v.parse::<u64>().ok()) {
                use debrief_core::ports::Inspect;
                if let Ok(lower) = std::env::var("DEBRIEF_BENCH_LOWER") {
                    // "1": the shipped limit again; a number: that many MB (then the shipped limit again after 10 s).
                    let limit = lower
                        .parse::<u64>()
                        .ok()
                        .filter(|mb| *mb > 1)
                        .map_or(shipped_limit.clone(), |mb| format!("{mb}MB"));
                    store
                        .configure(debrief_store_duck::StoreOptions {
                            memory_limit: limit,
                            ..debrief_store_duck::StoreOptions::default()
                        })
                        .unwrap();
                    debrief_alloc::release();
                }
                for t in (0..=secs).step_by(5) {
                    let used = store.store_memory().map(|m| m.duck_used_bytes >> 20).unwrap_or(0);
                    eprintln!("idle +{t:>3} s: RSS {} MB, DuckDB uses {used} MB", current() >> 20);
                    if t < secs {
                        // conformance: hang-guard — an idle observation window of 60 s or more (DEBRIEF_BENCH_IDLE_SECS), sampled every 5 s: a manual memory benchmark, not a settle
                        std::thread::sleep(Duration::from_secs(5));
                    }
                }
            }
            if kept.is_some() {
                drop(store);
                std::mem::forget(store_dir);
            }
            return;
        }
        let (status, index_ms) = ms(|| store.wait_for_index(Duration::from_secs(3600)).unwrap());
        eprintln!(
            "{import}; index: {} docs in {:.1} s = {:.0} docs/s, peak RSS {} MB; store {:.0} MB (segments {:.0} MB, index {:.0} MB)",
            status.indexed,
            index_ms / 1000.0,
            status.indexed as f64 / (index_ms / 1000.0),
            sampler.take_peak_mb(),
            dir_mb(&store_dir.0),
            dir_mb(&store_dir.0.join("segments")),
            dir_mb(&store_dir.0.join("index")),
        );
    }
    // A reused store forgets what earlier runs cached (field list, analyses): reads are measured cold.
    if reuse {
        if let Ok(conn) = duckdb::Connection::open(store_dir.0.join("data.duckdb")) {
            let _ = conn.execute_batch("DELETE FROM analysis_cache; CHECKPOINT;");
        }
    }
    // Reopened: DuckDB's buffers are empty (the OS file cache is not).
    let before = current() >> 20;
    let (store, open_ms) = ms(|| DuckStore::open(&store_dir.0, Profile::default_profile(), PluginRegistry::new()).unwrap());
    sampler.take_peak_mb();
    let idle = current() >> 20;
    eprintln!("reopen {open_ms:.0} ms; RSS {before} MB before, {idle} MB idle");
    let total = store.positioned().unwrap();
    if let Ok(file) = std::env::var("DEBRIEF_BENCH_SQL") {
        for sql in std::fs::read_to_string(file)
            .unwrap()
            .lines()
            .filter(|l| !l.trim().is_empty() && !l.starts_with("--"))
        {
            let (n, cold) = ms(|| store.bench_sql(sql));
            let (_, warm) = ms(|| store.bench_sql(sql));
            eprintln!("  {cold:.0} / {warm:.0} ms: {sql} -> {n:?}");
        }
        if kept.is_some() {
            std::mem::forget(store_dir);
        }
        return;
    }
    let mut results: Vec<(String, f64, f64)> = Vec::new();
    let mut query_peak = 0;
    let mut time = |name: &str, f: &mut dyn FnMut() -> u64| {
        sampler.take_peak_mb();
        let (n, cold) = ms(&mut *f);
        let (_, warm) = ms(&mut *f);
        let peak = sampler.take_peak_mb();
        query_peak = query_peak.max(peak);
        eprintln!("  {name}: {cold:.0} ms cold, {warm:.0} ms warm ({n}), peak RSS {peak} MB");
        results.push((name.to_string(), cold, warm));
    };
    time("summary", &mut || store.summary().unwrap().total as u64);
    for (name, at) in [("first", 0), ("middle", total / 2), ("last", total.saturating_sub(500))] {
        time(&format!("page {name} by position (ids + rows)"), &mut || {
            let ids = store.ids_at(at, 500).unwrap();
            store.rows(&ids).unwrap().iter().map(|b| b.num_rows() as u64).sum()
        });
    }
    time("page first, ORDER BY (R2a)", &mut || {
        store.read(&ReadQuery::first(Default::default(), 500)).unwrap().rows.len() as u64
    });
    let errors = debrief_core::query::Query {
        levels: vec![Level::Error, Level::Fatal],
        ..Default::default()
    };
    time("errors page with total", &mut || {
        store.read(&ReadQuery::first(errors.clone(), 500)).unwrap().counted().unwrap() as u64
    });
    time("timeline 1000 buckets", &mut || {
        timeline(&store, &Default::default(), 1000).unwrap()
    });
    time("facet MachineName", &mut || {
        store
            .facet(&FacetRequest {
                query: Default::default(),
                field: "MachineName".into(),
                limit: 50,
                search: String::new(),
            })
            .unwrap()
            .values
            .parts()
            .0
            .len() as u64
    });
    time("field stats Elapsed (SQL)", &mut || {
        store
            .bench_sql("SELECT count(x), min(x), max(x), avg(x), quantile_cont(x, [0.5, 0.95, 0.99]) FROM (SELECT TRY_CAST(extra['Elapsed'] AS DOUBLE) AS x FROM events)")
            .unwrap()
    });
    // The write-side catalog (segment fields, histograms) and promoted columns, as R2c will read them.
    for (name, sql) in [
        (
            "field list from the catalog",
            "SELECT key, sum(rows), sum(numeric_rows), max(distinct_est) FROM segment_fields GROUP BY key",
        ),
        (
            "timeline 1000 buckets from the histogram",
            "WITH h AS (SELECT * FROM histogram WHERE minute IS NOT NULL AND source IN (SELECT id FROM sources WHERE ready)), b AS (SELECT min(minute) lo, max(minute) hi FROM h) SELECT least(999, CAST(floor((minute - lo) * 1000.0 / greatest(hi - lo + 1, 1)) AS BIGINT)) k, level, sum(n) FROM h, b GROUP BY k, level",
        ),
        (
            "level and source counts from the histogram",
            "SELECT level, source, sum(n) FROM histogram WHERE source IN (SELECT id FROM sources WHERE ready) GROUP BY level, source",
        ),
        (
            "facet MachineName, promoted column",
            "SELECT \"p_MachineName\" v, count(*) n FROM events_wide WHERE v IS NOT NULL GROUP BY v ORDER BY n DESC LIMIT 50",
        ),
        (
            "field stats Elapsed, promoted column",
            "SELECT count(x), min(x), max(x), avg(x), quantile_cont(x, [0.5, 0.95, 0.99]) FROM (SELECT TRY_CAST(\"p_Elapsed\" AS DOUBLE) AS x FROM events_wide)",
        ),
        ("errors total", "SELECT count(*) FROM events WHERE level >= 4"),
        (
            "errors page ids (two-phase, first phase)",
            "SELECT id FROM events WHERE level >= 4 ORDER BY coalesce(ts, 9223372036854775807), source, line, id LIMIT 500",
        ),
    ] {
        time(name, &mut || store.bench_sql(sql).unwrap());
    }
    time("text total, ILIKE", &mut || {
        let q = debrief_core::query::Query {
            text: "timeout".into(),
            ..Default::default()
        };
        store.read(&ReadQuery::first(q, 100)).unwrap().counted().unwrap() as u64
    });
    time("phrase total + 100 ids, Tantivy + check", &mut || {
        store
            .search(&SearchRequest {
                text: "\"timed out\"".into(),
                limit: 100,
            })
            .unwrap()
            .parts()
            .0
            .len() as u64
    });
    time("text total + 100 ids, Tantivy", &mut || {
        store
            .search(&SearchRequest {
                text: "timeout".into(),
                limit: 100,
            })
            .unwrap()
            .parts()
            .0
            .len() as u64
    });
    time("search hits fetched (100 rows)", &mut || {
        let ids = store
            .search(&SearchRequest {
                text: "timeout".into(),
                limit: 100,
            })
            .unwrap()
            .into_parts()
            .0;
        store.rows(&ids).unwrap().iter().map(|b| b.num_rows() as u64).sum()
    });
    eprintln!("RSS peak while querying {query_peak} MB, idle after {} MB", current() >> 20);
    let slow: Vec<_> = results
        .iter()
        .filter(|(_, cold, _)| *cold > INTERACTIVE_MS)
        .map(|(n, c, _)| format!("{n} ({c:.0} ms)"))
        .collect();
    if !slow.is_empty() {
        eprintln!("over the {INTERACTIVE_MS} ms budget: {}", slow.join(", "));
    }
    if kept.is_some() {
        std::mem::forget(store_dir);
    }
}
