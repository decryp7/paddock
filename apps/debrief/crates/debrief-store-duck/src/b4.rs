//! THROW-AWAY, for a measurement only (B4 of roadmap 2047): counts per second and writer, collected while a segment is written.
use crate::segments::Segment;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicU8, AtomicUsize, Ordering::Relaxed};

/// 0: as today. 1: with counts.
pub static COUNTS: AtomicU8 = AtomicU8::new(0);
/// 0: no column. 1: the event's own number, coded as the other columns. 2: coded as differences.
pub static ORDINAL: AtomicU8 = AtomicU8::new(0);
pub static MAX_WRITERS: AtomicUsize = AtomicUsize::new(10_000);
pub static CLOSE_US: AtomicU64 = AtomicU64::new(0);
pub static INSERT_US: AtomicU64 = AtomicU64::new(0);

pub const CANDIDATES: [&str; 13] = [
    "Application",
    "ApplicationName",
    "MachineName",
    "EnvironmentName",
    "ProcessName",
    "ProcessId",
    "InstanceId",
    "Host",
    "HostName",
    "App",
    "AppName",
    "ProcId",
    "Pid",
];

pub fn candidate(key: &str) -> Option<u64> {
    CANDIDATES.iter().position(|c| *c == key).map(|i| i as u64 + 1)
}

/// The processor time this program has used, in ms.
pub fn cpu_ms() -> f64 {
    #[cfg(unix)]
    {
        // SAFETY: getrusage fills the struct it is given.
        let mut u: libc::rusage = unsafe { std::mem::zeroed() };
        unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
        let t = |t: libc::timeval| t.tv_sec as f64 * 1000.0 + t.tv_usec as f64 / 1000.0;
        t(u.ru_utime) + t(u.ru_stime)
    }
    #[cfg(not(unix))]
    0.0
}

#[derive(Default)]
pub struct Counts {
    writers: HashMap<(u32, u64), u32>,
    names: Vec<(u32, String)>,
    /// writer, second, level
    cells: HashMap<(u32, i64, u8), u32>,
    /// More writers than allowed: by source only.
    over: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Closed {
    pub names: Vec<(u32, String)>,
    /// step in seconds, writer, time in steps, level, events
    pub rows: Vec<(u32, u32, i64, u8, u32)>,
    pub over: bool,
}

impl Counts {
    pub fn add(&mut self, source: u32, who: u64, ts: Option<i64>, level: u8, names: impl FnOnce() -> String) {
        let Some(ts) = ts else { return };
        let who = if self.over { 0 } else { who };
        let next = self.names.len() as u32;
        let w = match self.writers.get(&(source, who)) {
            Some(w) => *w,
            None if !self.over && self.writers.len() >= MAX_WRITERS.load(Relaxed) => {
                self.by_source();
                return self.add(source, 0, Some(ts), level, String::new);
            }
            None => {
                self.writers.insert((source, who), next);
                self.names.push((source, names()));
                next
            }
        };
        *self.cells.entry((w, ts.div_euclid(1000), level)).or_default() += 1;
    }

    fn by_source(&mut self) {
        self.over = true;
        let old = std::mem::take(&mut self.names);
        let cells = std::mem::take(&mut self.cells);
        self.writers.clear();
        for ((w, t, l), n) in cells {
            let source = old[w as usize].0;
            let next = self.names.len() as u32;
            let w = *self.writers.entry((source, 0)).or_insert(next);
            if w == next {
                self.names.push((source, String::new()));
            }
            *self.cells.entry((w, t, l)).or_default() += n;
        }
    }

    pub fn close(self) -> Closed {
        let begun = std::time::Instant::now();
        let mut last: Vec<(u32, i64, u8, u32)> = self.cells.into_iter().map(|((w, t, l), n)| (w, t, l, n)).collect();
        last.sort_unstable();
        let mut rows: Vec<_> = last.iter().map(|(w, t, l, n)| (1, *w, *t, *l, *n)).collect();
        let mut kept = 1i64;
        for step in [10i64, 60, 600, 3600] {
            let by = step / kept;
            let mut next: HashMap<(u32, i64, u8), u32> = HashMap::new();
            for (w, t, l, n) in &last {
                *next.entry((*w, t.div_euclid(by), *l)).or_default() += n;
            }
            if next.len() * 2 <= last.len() {
                last = next.into_iter().map(|((w, t, l), n)| (w, t, l, n)).collect();
                last.sort_unstable();
                rows.extend(last.iter().map(|(w, t, l, n)| (step as u32, *w, *t, *l, *n)));
                kept = step;
            }
        }
        CLOSE_US.fetch_add(begun.elapsed().as_micros() as u64, Relaxed);
        Closed {
            names: self.names,
            rows,
            over: self.over,
        }
    }
}

pub fn insert(conn: &duckdb::Connection, segs: &[Segment]) -> anyhow::Result<()> {
    if COUNTS.load(Relaxed) == 0 {
        return Ok(());
    }
    let begun = std::time::Instant::now();
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS b4_counts(file VARCHAR NOT NULL, step UINTEGER NOT NULL, writer UINTEGER NOT NULL, time BIGINT NOT NULL, level UTINYINT NOT NULL, n UINTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS b4_writers(file VARCHAR NOT NULL, writer UINTEGER NOT NULL, source UINTEGER NOT NULL, who VARCHAR NOT NULL, over BOOLEAN NOT NULL)",
    )?;
    let mut app = conn.appender("b4_counts")?;
    for seg in segs {
        for (step, w, t, l, n) in &seg.b4.rows {
            app.append_row(duckdb::params![seg.file, step, w, t, l, n])?;
        }
    }
    app.flush()?;
    let mut app = conn.appender("b4_writers")?;
    for seg in segs {
        for (i, (source, who)) in seg.b4.names.iter().enumerate() {
            app.append_row(duckdb::params![seg.file, i as u32, source, who, seg.b4.over])?;
        }
    }
    app.flush()?;
    INSERT_US.fetch_add(begun.elapsed().as_micros() as u64, Relaxed);
    Ok(())
}
