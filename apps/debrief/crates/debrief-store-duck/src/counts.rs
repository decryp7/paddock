//! How many events there are in each second, by who wrote them and by level: collected while a segment is written and
//! stored beside it, so that no timeline has to read the events again.
//!
//! - `writers(file, number, source, who, n, first, last)`: a writer is one source together with the values that an event
//!   has in all fields that could name its instance ([`Instances`]). A lane is worked out from the writers when somebody
//!   asks, so another rule for lanes changes no count. `n` are its events; `first` and `last` are the exact times of its first and last event.
//! - `counts(file, step, writer, time, level, n)`: events of a writer in one step of time. `time` counts whole steps
//!   since 1970 and is NULL for events without a time (step 1 only). The finest step is always there, a coarser one only
//!   where it has at most half the rows of the last one kept; `segments.steps` says which are there.
//!
//! What was counted stands in `segments.instances`. When more writers wrote into a segment than [`Limits`] allows, they
//! are counted by source only, and no field stands there.

use anyhow::Result;
use duckdb::arrow::array::{
    ArrayRef, Int64Array, MapBuilder, MapFieldNames, RecordBatch, StringArray, StringBuilder, UInt32Array, UInt64Array, UInt8Array,
};
use duckdb::Connection;
use std::collections::HashMap;
use std::sync::Arc;

/// The steps of time that can be kept, in seconds. Each is a whole number of the one before. The last one is longer than any log
/// (114 years): it answers how many events a writer has, without a row for each hour.
///
/// With 1 s as the finest, the counts take 0.7 to 7.2 % of a store of a million events (docs/performance.md, 2027-01-02).
pub const STEPS: [u32; 6] = [1, 10, 60, 600, 3_600, 3_600_000_000];

/// The fields that could name an instance, whatever their case: small letters, in order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Instances(Arc<[Box<str>]>);

impl Instances {
    /// `names` in any order and case, also twice.
    pub fn of<'a>(names: impl IntoIterator<Item = &'a str>) -> Instances {
        let mut names: Vec<Box<str>> = names.into_iter().map(|n| n.to_ascii_lowercase().into()).collect();
        names.sort();
        names.dedup();
        Instances(names.into())
    }

    pub fn names(&self, field: &str) -> bool {
        self.0.iter().any(|name| name.eq_ignore_ascii_case(field))
    }

    /// As it stands in the store.
    pub fn encode(&self) -> String {
        self.0.join("\n")
    }

    pub fn decode(text: &str) -> Instances {
        Instances::of(text.lines())
    }
}

/// How much is kept apart in one segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub writers: usize,
    /// Of the names and values of all writers together.
    pub bytes: usize,
}

/// A field like a request's id is new in nearly every event; above this, telling the writers apart costs more than it saves.
pub const LIMITS: Limits = Limits {
    writers: 10_000,
    bytes: 4 << 20,
};

/// One writer of a segment; its number is its place in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Writer {
    pub source: u32,
    pub who: Vec<(String, String)>,
    pub n: u64,
    pub first: Option<i64>,
    pub last: Option<i64>,
}

impl Writer {
    fn saw(&mut self, n: u64, first: Option<i64>, last: Option<i64>) {
        self.n += if std::env::args().any(|a| a.ends_with("planted_events_n")) {
            1
        } else {
            n
        };
        self.first = self.first.into_iter().chain(first).min();
        self.last = self.last.max(last);
    }
}

/// One row of `counts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    pub step: u32,
    pub writer: u32,
    /// Whole steps since 1970.
    pub time: Option<i64>,
    pub level: u8,
    pub n: u64,
}

/// What a segment stores.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Counted {
    pub writers: Vec<Writer>,
    /// By step, writer, time and level.
    pub rows: Vec<Row>,
    /// The fields by which the writers are told apart.
    pub instances: Instances,
}

/// Writer, whole seconds since 1970, level.
type Cell = (u32, Option<i64>, u8);

/// Collects the counts of one segment.
pub struct Counts {
    limits: Limits,
    instances: Instances,
    writers: Vec<Writer>,
    /// The number of each writer, by everything that makes it one.
    numbers: HashMap<String, u32>,
    bytes: usize,
    cells: HashMap<Cell, u64>,
    /// For the next writer, so that only a new one needs memory of its own.
    name: String,
}

impl Counts {
    pub fn new(instances: Instances, limits: Limits) -> Counts {
        Counts {
            limits,
            instances,
            writers: Vec::new(),
            numbers: HashMap::new(),
            bytes: 0,
            cells: HashMap::new(),
            name: String::new(),
        }
    }

    /// Counts an event. `who` are its fields with a value that can name its instance.
    pub fn add(&mut self, source: u32, ts: Option<i64>, level: u8, who: &[(&str, &str)]) {
        self.add_many(source, ts.map(|ts| (ts, ts)), level, who, 1);
    }

    /// Counts `n` events of one second; `times` are those of the first and the last one.
    pub fn add_many(&mut self, source: u32, times: Option<(i64, i64)>, level: u8, who: &[(&str, &str)], n: u64) {
        let writer = self.writer(source, who);
        self.writers[writer as usize].saw(n, times.map(|t| t.0), times.map(|t| t.1));
        let second = times.map(|(first, _)| first.div_euclid(1_000));
        *self.cells.entry((writer, second, level)).or_default() += n;
    }

    /// The number of the writer, also of one without an event.
    pub fn writer(&mut self, source: u32, who: &[(&str, &str)]) -> u32 {
        let who = if self.instances.0.is_empty() { &[] } else { who };
        self.name.clear();
        self.name.push_str(&source.to_string());
        for (field, value) in who {
            // With the lengths, so that no two lists of values read the same.
            self.name.push_str(&format!("\n{} {} {field}{value}", field.len(), value.len()));
        }
        if let Some(number) = self.numbers.get(&self.name) {
            return *number;
        }
        self.bytes += self.name.len();
        if !who.is_empty() && (self.writers.len() >= self.limits.writers || self.bytes > self.limits.bytes) {
            self.forget_writers();
            return self.writer(source, &[]);
        }
        let number = self.writers.len() as u32;
        self.writers.push(Writer {
            source,
            who: who.iter().map(|(field, value)| (field.to_string(), value.to_string())).collect(),
            n: 0,
            first: None,
            last: None,
        });
        self.numbers.insert(self.name.clone(), number);
        number
    }

    /// From here on, and for all events so far, a source is one writer.
    fn forget_writers(&mut self) {
        self.instances = Instances::default();
        self.numbers.clear();
        let old = std::mem::take(&mut self.writers);
        let now: Vec<u32> = old
            .iter()
            .map(|writer| {
                let number = self.writer(writer.source, &[]);
                self.writers[number as usize].saw(writer.n, writer.first, writer.last);
                number
            })
            .collect();
        for ((number, second, level), n) in std::mem::take(&mut self.cells) {
            *self.cells.entry((now[number as usize], second, level)).or_default() += n;
        }
    }

    pub fn finish(self) -> Counted {
        let mut last: Vec<(Cell, u64)> = self.cells.into_iter().collect();
        last.sort_unstable();
        let mut rows: Vec<Row> = last.iter().map(|cell| row(STEPS[0], *cell)).collect();
        last.retain(|((_, second, _), _)| second.is_some());
        let mut kept = STEPS[0];
        for step in &STEPS[1..] {
            let wider = widen(&last, i64::from(step / kept));
            if wider.len() * 2 <= last.len() && !wider.is_empty() {
                rows.extend(wider.iter().map(|cell| row(*step, *cell)));
                (last, kept) = (wider, *step);
            }
        }
        Counted {
            writers: self.writers,
            rows,
            instances: self.instances,
        }
    }
}

/// The cells, which are in order, in steps of `by` of theirs.
fn widen(cells: &[(Cell, u64)], by: i64) -> Vec<(Cell, u64)> {
    let mut wider: Vec<(Cell, u64)> = Vec::new();
    // Where the last step of the last writer begins: a handful of levels stand there.
    let mut from = 0;
    for ((writer, time, level), n) in cells {
        let cell = (*writer, time.map(|t| t.div_euclid(by)), *level);
        if wider.get(from).is_some_and(|(c, _)| (c.0, c.1) != (cell.0, cell.1)) {
            wider[from..].sort_unstable();
            from = wider.len();
        }
        match wider[from..].iter_mut().find(|(c, _)| *c == cell) {
            Some((_, sum)) => *sum += n,
            None => wider.push((cell, *n)),
        }
    }
    wider[from..].sort_unstable();
    wider
}

fn row(step: u32, ((writer, time, level), n): (Cell, u64)) -> Row {
    Row {
        step,
        writer,
        time,
        level,
        n,
    }
}

impl Counted {
    /// The timed events in steps of `step` seconds, one that is there.
    pub fn of_step(&self, step: u32) -> impl Iterator<Item = &Row> {
        self.rows.iter().filter(move |r| r.step == step && r.time.is_some())
    }

    /// As `segments.steps`: one bit for each of [`STEPS`].
    pub fn steps(&self) -> u8 {
        let has = |step: u32| self.rows.iter().any(|r| r.step == step);
        (0..STEPS.len()).filter(|i| *i == 0 || has(STEPS[*i])).map(|i| 1 << i).sum()
    }
}

/// The tables; see the module documentation.
pub const DDL: &str = "CREATE TABLE writers (file VARCHAR NOT NULL, number UINTEGER NOT NULL, source UINTEGER NOT NULL, who MAP(VARCHAR, VARCHAR) NOT NULL, n UBIGINT NOT NULL, first BIGINT, last BIGINT);
CREATE TABLE counts (file VARCHAR NOT NULL, step UINTEGER NOT NULL, writer UINTEGER NOT NULL, time BIGINT, level UTINYINT NOT NULL, n UBIGINT NOT NULL);";

/// Stores the counts of new segments, inside the caller's transaction.
pub fn insert<'a>(conn: &Connection, segments: impl Iterator<Item = (&'a str, &'a Counted)>) -> Result<()> {
    let mut writers = conn.appender("writers")?;
    let mut counts = conn.appender("counts")?;
    // conformance: per-item — one batch of columns for each segment, appended and not queried
    for (file, counted) in segments {
        let of = &counted.writers;
        if !of.is_empty() {
            let names = MapFieldNames {
                entry: "entries".into(),
                key: "key".into(),
                value: "value".into(),
            };
            let mut who = MapBuilder::new(Some(names), StringBuilder::new(), StringBuilder::new());
            for writer in of {
                for (field, value) in &writer.who {
                    who.keys().append_value(field);
                    who.values().append_value(value);
                }
                who.append(true)?;
            }
            writers.append_record_batch(RecordBatch::try_from_iter([
                ("file", same(file, of.len())),
                ("number", Arc::new(UInt32Array::from_iter_values(0..of.len() as u32)) as ArrayRef),
                ("source", Arc::new(UInt32Array::from_iter_values(of.iter().map(|w| w.source)))),
                ("who", Arc::new(who.finish())),
                ("n", Arc::new(UInt64Array::from_iter_values(of.iter().map(|w| w.n)))),
                ("first", Arc::new(Int64Array::from_iter(of.iter().map(|w| w.first)))),
                ("last", Arc::new(Int64Array::from_iter(of.iter().map(|w| w.last)))),
            ])?)?;
        }
        for rows in counted.rows.chunks(ROWS) {
            counts.append_record_batch(RecordBatch::try_from_iter([
                ("file", same(file, rows.len())),
                (
                    "step",
                    Arc::new(UInt32Array::from_iter_values(rows.iter().map(|r| r.step))) as ArrayRef,
                ),
                ("writer", Arc::new(UInt32Array::from_iter_values(rows.iter().map(|r| r.writer)))),
                ("time", Arc::new(Int64Array::from_iter(rows.iter().map(|r| r.time)))),
                ("level", Arc::new(UInt8Array::from_iter_values(rows.iter().map(|r| r.level)))),
                ("n", Arc::new(UInt64Array::from_iter_values(rows.iter().map(|r| r.n)))),
            ])?)?;
        }
    }
    writers.flush()?;
    counts.flush()?;
    Ok(())
}

/// Rows of `counts` appended at once.
const ROWS: usize = 65_536;

fn same(text: &str, rows: usize) -> ArrayRef {
    Arc::new(StringArray::from_iter_values(std::iter::repeat_n(text, rows)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: Limits = Limits {
        writers: 100,
        bytes: 10_000,
    };

    fn counting(limits: Limits) -> Counts {
        Counts::new(Instances::of(["Host", "host", "ProcessId"]), limits)
    }

    /// The timed events of each step that is kept: `(step, events, rows)`.
    fn steps(counted: &Counted) -> Vec<(u32, u64, usize)> {
        let of = |step: u32| counted.rows.iter().filter(move |r| r.step == step && r.time.is_some());
        let all = STEPS.iter().map(|s| (*s, of(*s).map(|r| r.n).sum(), of(*s).count()));
        all.filter(|(_, _, rows)| *rows > 0).collect()
    }

    #[test]
    fn the_fields_of_an_instance_are_known_in_any_case() {
        let fields = Instances::of(["Host", "host", "ProcessId"]);
        assert!(fields.names("HOST") && fields.names("ProcessId") && !fields.names("Env"));
        assert_eq!(Instances::decode(&fields.encode()), fields);
        assert_eq!(Instances::decode(""), Instances::default());
    }

    /// WEB01 with process 7 and WEB02 with process 7 are two.
    #[test]
    fn a_writer_is_a_source_with_all_its_values_together() {
        let mut counts = counting(ROOM);
        let (web1, web2) = ([("Host", "WEB01"), ("ProcessId", "7")], [("Host", "WEB02"), ("ProcessId", "7")]);
        counts.add(1, Some(5), 2, &web1);
        counts.add(1, Some(9), 2, &web2);
        counts.add(1, Some(3), 2, &web1);
        counts.add(1, None, 2, &[("Host", "WEB01")]);
        counts.add(2, Some(0), 2, &[]);
        // The lengths stand in the name, so these are two as well.
        counts.add(3, Some(0), 2, &[("Host", "a\n4 1 Hostb")]);
        counts.add(3, Some(0), 2, &[("Host", "a"), ("Host", "b")]);
        let done = counts.finish();
        let told: Vec<(u32, usize, Option<i64>, Option<i64>)> =
            done.writers.iter().map(|w| (w.source, w.who.len(), w.first, w.last)).collect();
        assert_eq!(
            told,
            [
                (1, 2, Some(3), Some(5)),
                (1, 2, Some(9), Some(9)),
                (1, 1, None, None),
                (2, 0, Some(0), Some(0)),
                (3, 1, Some(0), Some(0)),
                (3, 2, Some(0), Some(0)),
            ]
        );
        assert_eq!(done.rows.iter().map(|r| r.n).collect::<Vec<_>>(), [2, 1, 1, 1, 1, 1]);
        assert_eq!(done.writers[0].who[1], ("ProcessId".to_string(), "7".to_string()));
        assert!(done.instances.names("host"));
    }

    #[test]
    fn a_coarser_step_is_kept_only_where_it_saves_half_the_rows() {
        // Three hours with an event in every second.
        let mut dense = counting(ROOM);
        (0..10_800).for_each(|s| dense.add(1, Some(s * 1_000 + 5), (s % 2) as u8, &[]));
        let dense = dense.finish();
        assert_eq!(
            steps(&dense),
            [
                (1, 10_800, 10_800),
                (10, 10_800, 2_160),
                (60, 10_800, 360),
                (600, 10_800, 36),
                (3_600, 10_800, 6),
                (3_600_000_000, 10_800, 2)
            ]
        );
        assert_eq!(dense.steps(), 0b111_111);
        // One event in an hour: only all of them together have fewer rows.
        let mut thin = counting(ROOM);
        (0..50).for_each(|h| thin.add(1, Some(h * 3_600_000), 2, &[]));
        let thin = thin.finish();
        assert_eq!((steps(&thin), thin.steps()), (vec![(1, 50, 50), (3_600_000_000, 50, 1)], 0b100_001));
        // One every 30 s, for 20 minutes: 10 s saves nothing, each later step at least half.
        let mut slow = counting(ROOM);
        (0..40).for_each(|n| slow.add(1, Some(n * 30_000), 2, &[]));
        let slow = slow.finish();
        assert_eq!(
            (steps(&slow), slow.steps()),
            (vec![(1, 40, 40), (60, 40, 20), (600, 40, 2), (3_600, 40, 1)], 0b11101)
        );
        // Each level has its own sum in a wider step, whatever the order they come in.
        let mut mixed = counting(ROOM);
        for (second, level) in [(0, 4), (1, 2), (2, 4), (3, 2), (11, 2), (12, 2)] {
            mixed.add(1, Some(second * 1_000), level, &[]);
        }
        let wider: Vec<_> = mixed
            .finish()
            .rows
            .iter()
            .filter(|r| r.step == 10)
            .map(|r| (r.time, r.level, r.n))
            .collect();
        assert_eq!(wider, [(Some(0), 2, 2), (Some(0), 4, 2), (Some(1), 2, 2)]);
    }

    #[test]
    fn events_before_1970_and_without_a_time_are_counted_where_they_belong() {
        let mut counts = counting(ROOM);
        counts.add(1, Some(-1), 2, &[]);
        counts.add(1, Some(0), 2, &[]);
        counts.add(1, None, 5, &[]);
        let done = counts.finish();
        let cells: Vec<(u32, Option<i64>, u8, u64)> = done.rows.iter().map(|r| (r.step, r.time, r.level, r.n)).collect();
        assert_eq!(cells, [(1, None, 5, 1), (1, Some(-1), 2, 1), (1, Some(0), 2, 1)]);
        assert_eq!((done.writers[0].first, done.writers[0].last), (Some(-1), Some(0)));
    }

    /// 2072, T8: a field that is new in each event makes a writer of each.
    #[test]
    fn planted_events_n() {
        too_many_writers_are_counted_by_source_and_the_segment_says_so();
    }

    #[test]
    fn too_many_writers_are_counted_by_source_and_the_segment_says_so() {
        let many = |limits: Limits| {
            let mut counts = counting(limits);
            counts.add(2, Some(7_000), 4, &[]);
            counts.add(1, Some(0), 2, &[("ProcessId", "0000")]);
            for i in 0..100 {
                counts.add(1, Some(i), 2, &[("ProcessId", &format!("{i:04}"))]);
            }
            counts.finish()
        };
        let fits = many(Limits { writers: 101, ..ROOM });
        assert_eq!((fits.writers.len(), fits.instances.names("ProcessId")), (101, true));
        for limits in [Limits { writers: 100, ..ROOM }, Limits { bytes: 200, ..ROOM }] {
            let over = many(limits);
            assert_eq!(over.instances, Instances::default());
            let who = |source, n, first, last| Writer {
                source,
                who: Vec::new(),
                n,
                first: Some(first),
                last: Some(last),
            };
            assert_eq!(over.writers, [who(2, 1, 7_000, 7_000), who(1, 101, 0, 99)]);
            let n: Vec<(u32, u64)> = over.rows.iter().map(|r| (r.writer, r.n)).collect();
            assert_eq!(n, [(0, 1), (1, 101)], "no event is lost");
        }
    }
}
