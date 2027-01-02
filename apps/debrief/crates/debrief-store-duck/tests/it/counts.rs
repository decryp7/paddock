//! The counts that the store keeps of its events are those that one gets by counting the events, whatever happened to them.

use crate::common::{store_with, TempDir};
use debrief_core::batch::SourceId;
use debrief_core::ports::*;
use debrief_core::profile::Profile;
use debrief_core::skew::{OffsetSpec, SetOffsetRequest};
use debrief_store_duck::DuckStore;
use std::io::Write;

/// Each second, log, level and host of the events, once from the counts and once from the events: the rows that only one of
/// them has. The same for the number, the first and the last time of each log.
fn differences(store: &DuckStore) -> [u64; 3] {
    let both = |kept: &str, real: &str| {
        let sql = format!("WITH kept AS ({kept}), real AS ({real}) (FROM kept EXCEPT FROM real) UNION ALL (FROM real EXCEPT FROM kept)");
        store.bench_sql(&sql).unwrap()
    };
    let ready = "JOIN writers w ON w.file = c.file AND w.number = c.writer JOIN sources s ON s.id = w.source AND s.ready";
    [
        both(
            &format!("SELECT w.source, c.time, c.level, w.who['MachineName'], sum(c.n)::UBIGINT FROM counts c {ready} WHERE c.step = 1 GROUP BY ALL"),
            "SELECT source, floor(ts / 1000)::BIGINT, level, extra['MachineName'], count(*)::UBIGINT FROM events GROUP BY ALL",
        ),
        both(
            "SELECT w.source, sum(w.n)::UBIGINT, min(w.first), max(w.last) FROM writers w JOIN sources s ON s.id = w.source AND s.ready GROUP BY ALL",
            "SELECT source, count(*)::UBIGINT, min(ts), max(ts) FROM events GROUP BY ALL",
        ),
        // Each coarser step has the same events as the finest, and a segment says which steps it has.
        both(
            "SELECT file, step, writer, time, level, n FROM counts WHERE step > 1",
            "SELECT c.file, g.step, c.writer, floor(c.time * 1.0 / g.step)::BIGINT, c.level, sum(c.n)::UBIGINT FROM counts c
             JOIN (SELECT file, unnest([10, 60, 600, 3600, 3600000000])::UINTEGER AS step, steps & unnest([2, 4, 8, 16, 32]) AS has FROM segments) g ON g.file = c.file
             WHERE c.step = 1 AND c.time IS NOT NULL AND g.has <> 0 GROUP BY ALL",
        ),
    ]
}

fn events(store: &DuckStore) -> usize {
    store.summary().unwrap().total
}

#[test]
fn planted_events_n() {
    the_counts_stay_those_of_the_events_when_logs_are_joined_followed_corrected_and_removed();
}

#[test]
fn the_counts_stay_those_of_the_events_when_logs_are_joined_followed_corrected_and_removed() {
    paddock_testkit::only_on_ci!("cleans up folders");
    let logs = TempDir::new("counts-logs");
    let path = |i: usize| logs.0.join(format!("host{i:02}.clef"));
    let line = |i: usize, second: usize| {
        let (host, level) = (i % 3, if second.is_multiple_of(5) { "Error" } else { "Information" });
        let time = format!("2026-10-14T{:02}:{:02}:{:02}Z", 10 + second / 3600, second / 60 % 60, second % 60);
        format!("{{\"@t\":\"{time}\",\"@l\":\"{level}\",\"@mt\":\"tick\",\"MachineName\":\"WEB0{host}\"}}\n")
    };
    for i in 0..40 {
        // Every second for some minutes, or every 90 s: a coarser step pays only in the first.
        let step = if i % 2 == 0 { 1 } else { 90 };
        let text: String = (0..100).map(|n| line(i, n * step)).collect();
        std::fs::write(path(i), text).unwrap();
    }
    let dir = TempDir::new("counts-store");
    let (store, _) = store_with(&dir, Profile::default_profile(), std::slice::from_ref(&logs.0)).unwrap();
    assert_eq!((events(&store), differences(&store)), (4_000, [0; 3]), "read in");
    assert!(
        store.bench_sql("SELECT 1 FROM segments WHERE steps > 1").unwrap() > 0,
        "a coarser step is there"
    );
    assert!(store.bench_sql("SELECT 1 FROM counts WHERE time IS NULL").unwrap() == 0);

    let of = |i: usize| {
        let all = store.summary().unwrap().sources;
        let name = format!("host{i:02}.clef");
        SourceId(all.iter().find(|s| s.name.ends_with(&name)).unwrap().id)
    };
    store.maintain(MaintenanceAction::Compact).unwrap();
    assert_eq!((events(&store), differences(&store)), (4_000, [0; 3]), "joined");

    let mut log = std::fs::OpenOptions::new().append(true).open(path(3)).unwrap();
    log.write_all((format!("{}{}", line(7, 9_001), line(3, 9_002))).as_bytes()).unwrap();
    drop(log);
    store.append_tail(&[path(3)]).unwrap();
    store.append_tail(&[]).unwrap();
    assert_eq!((events(&store), differences(&store)), (4_002, [0; 3]), "followed");

    let corrected = SetOffsetRequest {
        spec: OffsetSpec::Manual {
            source: of(3).0,
            offset_ms: -7_654_321,
        },
    };
    store.set_source_offset(&corrected).unwrap();
    assert_eq!((events(&store), differences(&store)), (4_002, [0; 3]), "corrected");

    store.remove_source(of(4)).unwrap();
    assert_eq!((events(&store), differences(&store)), (3_902, [0; 3]), "removed");
    store.maintain(MaintenanceAction::Compact).unwrap();
    assert_eq!((events(&store), differences(&store)), (3_902, [0; 3]), "joined without it");

    store.clear().unwrap();
    assert_eq!(
        store.bench_sql("SELECT 1 FROM counts").unwrap() + store.bench_sql("SELECT 1 FROM writers").unwrap(),
        0
    );
}
