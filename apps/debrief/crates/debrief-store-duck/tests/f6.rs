//! THROW-AWAY, for a measurement only (store format 4, roadmap 2047). It always ends red: its numbers stand in the message.
mod common;

#[global_allocator]
static GLOBAL: debrief_alloc::MiMalloc = debrief_alloc::MiMalloc;

use common::TempDir;
use debrief_core::ports::timeline::{BarsOf, LaneOrder, LanesRequest};
use debrief_core::ports::{Filter, Ingest, Query};
use debrief_core::{PluginRegistry, Profile};
use debrief_store_duck::{DuckStore, StoreOptions};
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;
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

fn cpu_ms() -> f64 {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap();
    let after = stat.rsplit(')').next().unwrap();
    let of: Vec<&str> = after.split_whitespace().collect();
    (of[11].parse::<f64>().unwrap() + of[12].parse::<f64>().unwrap()) * 10.0
}

fn median(mut all: Vec<f64>) -> f64 {
    all.sort_by(f64::total_cmp);
    all[all.len() / 2]
}

fn timed<T>(mut f: impl FnMut() -> T) -> (f64, f64) {
    let t = Instant::now();
    f();
    let first = t.elapsed().as_secs_f64() * 1000.0;
    let more = (0..7).map(|_| {
        let t = Instant::now();
        f();
        t.elapsed().as_secs_f64() * 1000.0
    });
    (first, median(more.collect()))
}

#[test]
fn planted_f6_numbers() {
    let mut out = String::new();
    writeln!(out, "F6 NUMBERS, {EVENTS} events in {FILES} files").unwrap();
    for log in [Log::Dense, Log::Bursts, Log::Thin, Log::Many, Log::Each] {
        let logs = TempDir::new("f6-logs");
        write_log(&logs.0, log);
        let (mut walls, mut cpus) = (Vec::new(), Vec::new());
        let mut last = None;
        for n in 0..6 {
            drop(last.take());
            let dir = TempDir::new("f6");
            let store = DuckStore::create_with(&dir.0, Profile::default_profile(), PluginRegistry::new(), StoreOptions::default()).unwrap();
            let (begun, cpu) = (Instant::now(), cpu_ms());
            let report = store.open(&[logs.0.clone()]).unwrap().wait().unwrap();
            // The first one warms the file cache and doesn't count.
            if n > 0 {
                walls.push(begun.elapsed().as_secs_f64() * 1000.0);
                cpus.push(cpu_ms() - cpu);
            }
            assert_eq!(report.events as u64, EVENTS, "{report:?}");
            store.wait_for_index(std::time::Duration::from_secs(600)).unwrap();
            last = Some((store, dir));
        }
        let (store, dir) = last.unwrap();
        store.bench_sql("CHECKPOINT").ok();
        let db = std::fs::metadata(dir.0.join("data.duckdb")).unwrap().len() as f64;
        writeln!(
            out,
            "{log:?}: reading in: cpu {:.0} ms {cpus:.0?}, wall {:.0} ms; events {:.1} MB, catalogue file {:.2} MB",
            median(cpus.clone()),
            median(walls),
            size(&dir.0.join("segments")) as f64 / 1e6,
            db / 1e6
        )
        .unwrap();
        let all = Filter::default();
        let asked = LanesRequest::first(all.clone(), LaneOrder::Events, 200).unwrap();
        let lanes = store.timeline_lanes(&asked).unwrap();
        let (first, again) = timed(|| store.timeline_lanes(&asked).unwrap());
        writeln!(out, "  lanes: {} in all; first {first:.1} ms, again {again:.1} ms", lanes.all).unwrap();
        let keys: Vec<_> = lanes.lanes.parts().0.iter().take(50).map(|l| l.key.clone()).collect();
        for most in [60u64, 300, 2_000] {
            for (name, of) in [("50 lanes", BarsOf::Each(keys.clone())), ("all together", BarsOf::Together)] {
                let Some(asked) = lanes.bars(all.clone(), of, most) else { continue };
                let reply = store.timeline_bars(&asked).unwrap();
                let bars: usize = reply.rows.iter().map(|r| r.bars.len()).sum();
                let (first, again) = timed(|| store.timeline_bars(&asked).unwrap());
                writeln!(
                    out,
                    "  bars, {name}, at most {most}: step {} ms, {bars} bars; first {first:.1} ms, again {again:.1} ms",
                    asked.step.ms()
                )
                .unwrap();
            }
        }
        eprintln!("{out}");
    }
    panic!("{out}");
}
