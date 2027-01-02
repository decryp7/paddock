//! THROW-AWAY, for a measurement only (B4 of roadmap 2047). It always ends red: its numbers stand in the message.
//!
//! What would show a "no", written before the first run:
//! 1. disk: counts take over 3 % of the store for a dense log or one of bursts, or over 20 % for a thin one -> the finest step is 10 s.
//! 2. time to read in: over 3 % more processor time -> the same.
//! 3. reading events: one full row group takes over 50 ms -> the limit of 65,536 rows is halved.
//! 4. writers: with 10,000 in a segment the counts take over 20 % of the store, or closing a segment over 100 ms -> a lower limit.
//! 5. the event's own number: over 2 % of the store for a text log, where it equals the line -> coded as differences, or not for text.
mod common;

#[global_allocator]
static GLOBAL: debrief_alloc::MiMalloc = debrief_alloc::MiMalloc;

use common::TempDir;
use debrief_core::ports::Ingest;
use debrief_core::{PluginRegistry, Profile};
use debrief_store_duck::{b4, DuckStore, StoreOptions};
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Instant;

const EVENTS: u64 = 1_000_000;
const FILES: u64 = 8;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Log {
    /// 1,000 events a second in each file, of 20 processes.
    Dense,
    /// 8 events in one second, then an hour of nothing.
    Bursts,
    /// One event a second in each file, each time of another of 5,000 processes.
    Thin,
    /// Dense, and 9,000 writers in each segment: just below the limit.
    Many,
    /// Dense, and every event has an instance of its own.
    Each,
}

fn write_log(dir: &Path, log: Log) {
    let per_file = EVENTS / FILES;
    for f in 0..FILES {
        let mut w = std::io::BufWriter::new(std::fs::File::create(dir.join(format!("service{f}.clef"))).unwrap());
        let mut x = 0x9e37_79b9_7f4a_7c15u64 ^ (f + 1);
        for i in 0..per_file {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let ms = 1_790_000_000_000
                + match log {
                    Log::Dense | Log::Many | Log::Each => i,
                    Log::Bursts => i / 8 * 3_600_000 + i % 8 * 100,
                    Log::Thin => i * 1000 + x % 1000,
                };
            let (host, process) = match log {
                Log::Thin => (f, 1000 + x % 5000 * 4),
                Log::Many => (f, 1000 + x % 9000 * 4),
                _ => (f, 1000 + x % 20 * 4),
            };
            let level = match x >> 32 & 127 {
                0..=1 => "Error",
                2..=12 => "Warning",
                _ => "Information",
            };
            let (secs, milli) = (ms / 1000, ms % 1000);
            let days = (secs / 86_400) as i64;
            // Days to a date (Howard Hinnant, "chrono-compatible low-level date algorithms").
            let z = days + 719_468;
            let era = z.div_euclid(146_097);
            let doe = z.rem_euclid(146_097);
            let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
            let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
            let mp = (5 * doy + 2) / 153;
            let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
            let y = yoe + era * 400 + i64::from(m <= 2);
            let (h, mi, s) = (secs / 3600 % 24, secs / 60 % 60, secs % 60);
            let own = if log == Log::Each {
                format!(",\"InstanceId\":\"{x:016x}\"")
            } else {
                String::new()
            };
            writeln!(
                w,
                "{{\"@t\":\"{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{milli:03}Z\",\"@l\":\"{level}\",\"@mt\":\"Order {{OrderId}} took {{Elapsed}} ms in step {{Step}}\",\"OrderId\":{},\"Elapsed\":{},\"Step\":\"{}\",\"Application\":\"Shop\",\"MachineName\":\"WEB{host:02}\",\"ProcessId\":{process}{own}}}",
                x >> 40 & 0xf_ffff,
                x >> 20 & 0xfff,
                ["reserve", "charge", "pack", "send"][(x >> 50 & 3) as usize],
            )
            .unwrap();
        }
    }
}

fn size(p: &Path) -> u64 {
    let Ok(all) = std::fs::read_dir(p) else { return 0 };
    all.flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => size(&e.path()),
            Ok(m) => m.len(),
            Err(why) => panic!("{why}"),
        })
        .sum()
}

struct Import {
    wall: f64,
    cpu: f64,
    dir: TempDir,
}

fn import(log: &Path) -> Import {
    let dir = TempDir::new("b4");
    let store = DuckStore::create_with(&dir.0, Profile::default_profile(), PluginRegistry::new(), StoreOptions::default()).unwrap();
    let (begun, cpu) = (Instant::now(), b4::cpu_ms());
    let report = store.open(&[log.to_path_buf()]).unwrap().wait().unwrap();
    let (wall, cpu) = (begun.elapsed().as_secs_f64() * 1000.0, b4::cpu_ms() - cpu);
    assert_eq!(report.events as u64, EVENTS, "{report:?}");
    drop(store);
    Import { wall, cpu, dir }
}

fn median(mut all: Vec<f64>) -> f64 {
    all.sort_by(f64::total_cmp);
    all[all.len() / 2]
}

fn number(c: &duckdb::Connection, sql: &str) -> f64 {
    c.query_row(sql, [], |r| r.get::<_, Option<f64>>(0))
        .unwrap_or_else(|e| panic!("{e}\n{sql}"))
        .unwrap_or(-1.0)
}

fn timed(c: &duckdb::Connection, sql: &str) -> (f64, f64) {
    let sql = format!("SELECT CAST(count(*) AS DOUBLE) FROM ({sql})");
    let rows = number(c, &sql);
    let times = (0..9).map(|_| {
        let t = Instant::now();
        number(c, &sql);
        t.elapsed().as_secs_f64() * 1000.0
    });
    (median(times.collect()), rows)
}

fn files(dir: &Path) -> Vec<String> {
    let mut all: Vec<String> = std::fs::read_dir(dir.join("segments"))
        .unwrap()
        .map(|f| f.unwrap().path().to_string_lossy().into_owned())
        .filter(|f| f.ends_with(".parquet"))
        .collect();
    all.sort();
    all
}

fn list(files: &[String]) -> String {
    format!(
        "read_parquet([{}], union_by_name = true)",
        files.iter().map(|f| format!("'{f}'")).collect::<Vec<_>>().join(",")
    )
}

#[test]
fn planted_b4_numbers() {
    let mut out = String::new();
    let cores = std::thread::available_parallelism().map_or(0, |n| n.get());
    writeln!(out, "B4 NUMBERS, {EVENTS} events in {FILES} files, {cores} cores").unwrap();
    for log in [Log::Dense, Log::Bursts, Log::Thin, Log::Many, Log::Each] {
        let logs = TempDir::new("b4-logs");
        write_log(&logs.0, log);
        b4::MAX_WRITERS.store(10_000, Relaxed);
        b4::ORDINAL.store(0, Relaxed);
        import(&logs.0); // the first one warms the file cache and doesn't count
        let (mut off, mut on) = (Vec::new(), Vec::new());
        b4::CLOSE_US.store(0, Relaxed);
        b4::INSERT_US.store(0, Relaxed);
        for _ in 0..5 {
            b4::COUNTS.store(0, Relaxed);
            off.push(import(&logs.0));
            b4::COUNTS.store(1, Relaxed);
            on.push(import(&logs.0));
        }
        let of = |all: &[Import], f: fn(&Import) -> f64| median(all.iter().map(f).collect());
        let (cpu0, cpu1) = (of(&off, |i| i.cpu), of(&on, |i| i.cpu));
        let spread = off.iter().map(|i| i.cpu).fold(0.0, f64::max) / off.iter().map(|i| i.cpu).fold(f64::MAX, f64::min);
        writeln!(
            out,
            "{log:?}: reading in: cpu {cpu0:.0} -> {cpu1:.0} ms ({:+.1} %, spread of one kind {:.1} %), wall {:.0} -> {:.0} ms; of it closing {:.0} ms, inserting {:.0} ms",
            (cpu1 / cpu0 - 1.0) * 100.0,
            (spread - 1.0) * 100.0,
            of(&off, |i| i.wall),
            of(&on, |i| i.wall),
            b4::CLOSE_US.load(Relaxed) as f64 / 5000.0,
            b4::INSERT_US.load(Relaxed) as f64 / 5000.0,
        )
        .unwrap();
        let data = |i: &Import| {
            (
                size(&i.dir.0.join("segments")) as f64,
                std::fs::metadata(i.dir.0.join("data.duckdb")).unwrap().len() as f64,
            )
        };
        let (seg, db0) = data(&off[0]);
        let (_, db1) = data(&on[0]);
        // What the counts take by themselves: the same rows in a file of their own, beside an empty one.
        let c = duckdb::Connection::open(on[0].dir.0.join("data.duckdb")).unwrap();
        let alone = TempDir::new("b4-alone");
        let path = |name: &str| alone.0.join(name).to_string_lossy().into_owned();
        for (name, tables) in [
            ("empty", &[][..]),
            ("counts", &["b4_counts"]),
            ("writers", &["b4_writers"]),
            ("histogram", &["histogram"]),
        ] {
            c.execute_batch(&format!("ATTACH '{}' AS x", path(name))).unwrap();
            for t in tables {
                let order = if *t == "b4_counts" {
                    "ORDER BY file, step, writer, time, level"
                } else {
                    ""
                };
                c.execute_batch(&format!("CREATE TABLE x.{t} AS SELECT * FROM main.{t} {order}"))
                    .unwrap();
            }
            c.execute_batch("CHECKPOINT x; DETACH x").unwrap();
        }
        let bytes =
            |name: &str| std::fs::metadata(path(name)).unwrap().len() as f64 - std::fs::metadata(path("empty")).unwrap().len() as f64;
        let steps: Vec<String> = [1, 10, 60, 600, 3600]
            .map(|s| {
                format!(
                    "{s} s: {:.0}",
                    number(&c, &format!("SELECT CAST(count(*) AS DOUBLE) FROM b4_counts WHERE step = {s}"))
                )
            })
            .to_vec();
        writeln!(
            out,
            "  disk: events {:.1} MB ({:.0} bytes each), catalogue file {:.1} -> {:.1} MB; by themselves: counts {:.2} MB, writers {:.2} MB, today's minutes {:.2} MB; counts and writers are {:.1} % of the events; rows per step {steps:?}",
            seg / 1e6,
            seg / EVENTS as f64,
            db0 / 1e6,
            db1 / 1e6,
            bytes("counts") / 1e6,
            bytes("writers") / 1e6,
            bytes("histogram") / 1e6,
            (bytes("counts") + bytes("writers")) / seg * 100.0,
        )
        .unwrap();
        let segs = files(&on[0].dir.0);
        let most = number(
            &c,
            "SELECT CAST(max(n) AS DOUBLE) FROM (SELECT count(*) AS n FROM b4_writers GROUP BY file)",
        );
        let over = number(&c, "SELECT CAST(count(DISTINCT file) AS DOUBLE) FROM b4_writers WHERE over");
        writeln!(
            out,
            "  writers: most in a segment {most:.0}; {over:.0} of {} segments over the limit",
            segs.len()
        )
        .unwrap();
        c.execute_batch("SET threads = 4").unwrap();
        let lanes = "(SELECT who FROM b4_writers GROUP BY who ORDER BY who LIMIT 50)";
        let (t, rows) = timed(
            &c,
            &format!("SELECT w.who, k.time, k.level, sum(k.n) FROM b4_counts k JOIN b4_writers w USING (file, writer) WHERE k.step = 1 AND w.who IN {lanes} AND k.time >= (SELECT max(time) - 1000 FROM b4_counts WHERE step = 1) GROUP BY ALL"),
        );
        writeln!(out, "  asking: 50 lanes, the last 1,000 s by the second: {t:.1} ms, {rows:.0} rows").unwrap();
        let (t, rows) = timed(
            &c,
            &format!("WITH last AS (SELECT file, max(step) AS step FROM b4_counts GROUP BY file) SELECT w.who, k.time * k.step // 3600 AS h, k.level, sum(k.n) FROM b4_counts k JOIN last USING (file, step) JOIN b4_writers w USING (file, writer) WHERE w.who IN {lanes} GROUP BY ALL"),
        );
        writeln!(out, "  asking: 50 lanes, all of the time by the hour: {t:.1} ms, {rows:.0} rows").unwrap();
        if log == Log::Dense {
            for n in [1usize, 2, 4, 8] {
                let some = &segs[..n.min(segs.len())];
                let groups = number(
                    &c,
                    &format!(
                        "SELECT CAST(count(DISTINCT (file_name, row_group_id)) AS DOUBLE) FROM parquet_metadata([{}])",
                        some.iter().map(|f| format!("'{f}'")).collect::<Vec<_>>().join(",")
                    ),
                );
                for threads in [1, 4] {
                    c.execute_batch(&format!("SET threads = {threads}")).unwrap();
                    let from = list(some);
                    let who = "coalesce(element_at(extra, 'MachineName')[1], '') || ' ' || coalesce(element_at(extra, 'ProcessId')[1], '')";
                    let all = timed(
                        &c,
                        &format!("SELECT ts // 100 AS t, level, source, count(*) FROM {from} GROUP BY ALL"),
                    );
                    let lanes = timed(
                        &c,
                        &format!("SELECT ts // 100 AS t, level, {who} AS who, count(*) FROM {from} GROUP BY ALL"),
                    );
                    let few = timed(
                        &c,
                        &format!("SELECT ts // 100 AS t, level, {who} AS who, count(*) FROM {from} WHERE line % 700 = 0 GROUP BY ALL"),
                    );
                    writeln!(
                        out,
                        "  reading events: {groups:.0} row groups, {threads} threads: by source {:.1} ms, by lane {:.1} ms, by lane with one event in 700 {:.1} ms",
                        all.0, lanes.0, few.0
                    )
                    .unwrap();
                }
            }
        }
        drop(c);
        // The event's own number beside the line.
        b4::COUNTS.store(0, Relaxed);
        for (how, name) in [(1, "as the other columns"), (2, "as differences")] {
            b4::ORDINAL.store(how, Relaxed);
            let one = import(&logs.0);
            let c = duckdb::Connection::open_in_memory().unwrap();
            let column = |name: &str| {
                let all = files(&one.dir.0).iter().map(|f| format!("'{f}'")).collect::<Vec<_>>().join(",");
                number(
                    &c,
                    &format!(
                        "SELECT CAST(sum(total_compressed_size) AS DOUBLE) FROM parquet_metadata([{all}]) WHERE path_in_schema = '{name}'"
                    ),
                )
            };
            writeln!(
                out,
                "  own number {name}: {:.0} kB = {:.2} % of the events, the line takes {:.0} kB; reading in: cpu {:.0} ms",
                column("ordinal") / 1e3,
                column("ordinal") / seg * 100.0,
                column("line") / 1e3,
                one.cpu
            )
            .unwrap();
        }
        b4::ORDINAL.store(0, Relaxed);
        eprintln!("{out}");
    }
    panic!("{out}");
}
