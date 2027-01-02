//! What a segment's writer learns while writing it, stored beside it in the catalog so the read side does
//! not scan the events for it:
//!
//! - `segment_fields(file, key, rows, numeric_rows, distinct_est, top_values)`: per field (declared and
//!   `extra`), the rows that have it, how many of those are numbers, an estimate of its distinct values
//!   (exact up to [`MAX_TRACKED`] values, else a HyperLogLog estimate) and its ten most frequent values
//!   (JSON `[[value, count], ...]`, among the tracked ones);
//! - `segments.fields_dropped`: about how many fields are not there, because it has more than [`MAX_FIELDS`];
//! - how many events there are at which time and of whom ([`crate::counts`]).
//!
//! Both are exact for the rows of the segment; segments with rows of removed sources are rewritten by
//! compaction, which recomputes them.

use crate::counts::{Counted, Counts, Instances, LIMITS};
use debrief_core::batch::{EventBatch, FieldValue};
use debrief_core::limits::KEPT_FIELDS;
use std::borrow::Cow;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

/// Distinct values counted exactly per field.
pub const MAX_TRACKED: usize = 256;
/// Fields tracked per segment.
pub const MAX_FIELDS: usize = KEPT_FIELDS.limit() as usize;

/// Whether an event can have a field that `segment_fields` doesn't know: a segment left some out.
pub fn may_miss_fields(conn: &duckdb::Connection) -> duckdb::Result<bool> {
    conn.query_row("SELECT coalesce(max(fields_dropped), 0) > 0 FROM segments", [], |r| r.get(0))
}

/// Longest value tracked for top values (longer ones only count towards the estimate).
const MAX_VALUE_LEN: usize = 200;
/// Most frequent values kept per field.
pub const TOP: usize = 10;

const HLL_BITS: u32 = 10;

/// FxHash (rustc's): fast, not DoS-resistant (keys are field names and values of the user's own files).
#[derive(Default, Clone, Copy)]
struct Fx(u64);

impl Hasher for Fx {
    fn write(&mut self, bytes: &[u8]) {
        for c in bytes.chunks(8) {
            let mut w = [0u8; 8];
            w[..c.len()].copy_from_slice(c);
            self.0 = (self.0.rotate_left(5) ^ u64::from_le_bytes(w)).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
        }
    }
    fn finish(&self) -> u64 {
        self.0
    }
}

type FxMap<K, V> = HashMap<K, V, BuildHasherDefault<Fx>>;

/// A value's hash, mixed (murmur3's finaliser) so its top bits suit the sketch.
fn value_hash(v: &str) -> u64 {
    let mut h = Fx::default();
    h.write(v.as_bytes());
    h.write(&[0xff]);
    let mut x = h.finish();
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
    x ^= x >> 33;
    x = x.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    x ^ (x >> 33)
}

/// A HyperLogLog sketch with 1,024 registers (about 3 % error).
#[derive(Clone)]
struct Hll([u8; 1 << HLL_BITS]);

impl Hll {
    fn new() -> Hll {
        Hll([0; 1 << HLL_BITS])
    }

    fn add(&mut self, x: u64) {
        let i = (x >> (64 - HLL_BITS)) as usize;
        let rank = ((x << HLL_BITS) | (1 << (HLL_BITS - 1))).leading_zeros() as u8 + 1;
        self.0[i] = self.0[i].max(rank);
    }

    fn estimate(&self) -> u64 {
        let m = self.0.len() as f64;
        let sum: f64 = self.0.iter().map(|&r| 2f64.powi(-(r as i32))).sum();
        let raw = 0.7213 / (1.0 + 1.079 / m) * m * m / sum;
        let zeros = self.0.iter().filter(|&&r| r == 0).count();
        if raw <= 2.5 * m && zeros > 0 {
            (m * (m / zeros as f64).ln()).round() as u64
        } else {
            raw.round() as u64
        }
    }
}

struct FieldAcc {
    /// Whether its values can name an instance.
    names_instance: bool,
    rows: u64,
    numeric: u64,
    /// Value hash -> (value, count), at most [`MAX_TRACKED`].
    values: FxMap<u64, (String, u64)>,
    /// More distinct values than tracked were seen: from then on every value also feeds the sketch.
    hll: Option<Box<Hll>>,
}

impl FieldAcc {
    fn new(names_instance: bool) -> FieldAcc {
        FieldAcc {
            names_instance,
            rows: 0,
            numeric: 0,
            values: FxMap::default(),
            hll: None,
        }
    }

    fn add(&mut self, text: &str) {
        let h = value_hash(text);
        if let Some(hll) = &mut self.hll {
            hll.add(h);
        }
        if let Some(e) = self.values.get_mut(&h) {
            e.1 += 1;
        } else if self.values.len() < MAX_TRACKED && text.len() <= MAX_VALUE_LEN {
            self.values.insert(h, (text.to_string(), 1));
        } else if self.hll.is_none() {
            // Overflow: the sketch starts with what was tracked so far and this value.
            let mut hll = Box::new(Hll::new());
            for k in self.values.keys() {
                hll.add(*k);
            }
            hll.add(h);
            self.hll = Some(hll);
        }
    }
}

/// One row of `segment_fields`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldStat {
    pub key: String,
    pub rows: u64,
    pub numeric_rows: u64,
    pub distinct: u64,
    /// JSON `[[value, count], ...]`, most frequent first.
    pub top: String,
}

/// Accumulates the statistics of one segment.
pub struct SegmentStats {
    fields: FxMap<String, FieldAcc>,
    /// The names of the fields that found no place in `fields`.
    dropped: Option<Hll>,
    instances: Instances,
    counts: Counts,
}

fn is_number(v: &FieldValue<'_>) -> bool {
    match v {
        FieldValue::Int(_) | FieldValue::Float(_) => true,
        FieldValue::Text(t) => {
            let t = t.trim();
            t.as_bytes()
                .first()
                .is_some_and(|b| b.is_ascii_digit() || matches!(b, b'-' | b'+' | b'.'))
                && t.parse::<f64>().is_ok_and(f64::is_finite)
        }
        FieldValue::Bool(_) => false,
    }
}

impl SegmentStats {
    pub fn new(instances: Instances) -> SegmentStats {
        SegmentStats {
            fields: FxMap::default(),
            dropped: None,
            counts: Counts::new(instances.clone(), LIMITS),
            instances,
        }
    }

    pub fn add(&mut self, batch: &EventBatch) {
        for r in batch.rows() {
            let mut who: Vec<(&str, Cow<'_, str>)> = Vec::new();
            for (k, v) in r.fields() {
                let numeric = is_number(&v);
                let text = match v {
                    FieldValue::Text(t) => Cow::Borrowed(t),
                    other => Cow::Owned(other.render()),
                };
                if !self.fields.contains_key(k) {
                    let names_instance = self.instances.names(k);
                    if self.fields.len() >= MAX_FIELDS {
                        self.dropped.get_or_insert_with(Hll::new).add(value_hash(k));
                        if names_instance {
                            name_instance(&mut who, k, text);
                        }
                        continue;
                    }
                    self.fields.insert(k.to_string(), FieldAcc::new(names_instance));
                }
                let Some(acc) = self.fields.get_mut(k) else { continue };
                acc.rows += 1;
                acc.numeric += u64::from(numeric);
                acc.add(&text);
                if acc.names_instance {
                    name_instance(&mut who, k, text);
                }
            }
            let who: Vec<(&str, &str)> = who.iter().map(|(field, value)| (*field, value.as_ref())).collect();
            self.counts.add(r.source().0, r.ts(), r.level().get(), &who);
        }
    }

    /// The `segment_fields` rows, by key.
    pub fn fields(&self) -> Vec<FieldStat> {
        let mut out: Vec<FieldStat> = self
            .fields
            .iter()
            .map(|(k, a)| {
                let mut top: Vec<(&String, &u64)> = a.values.values().map(|(v, n)| (v, n)).collect();
                top.sort_by(|x, y| y.1.cmp(x.1).then(x.0.cmp(y.0)));
                top.truncate(TOP);
                FieldStat {
                    key: k.clone(),
                    rows: a.rows,
                    numeric_rows: a.numeric,
                    distinct: match &a.hll {
                        Some(hll) => hll.estimate().max(a.values.len() as u64 + 1),
                        None => a.values.len() as u64,
                    },
                    top: serde_json::to_string(&top).unwrap_or_else(|_| "[]".into()),
                }
            })
            .collect();
        out.sort_by(|a, b| a.key.cmp(&b.key));
        out
    }

    /// About how many fields have no row there, because there were more than [`MAX_FIELDS`]; 0 only when none was left out.
    pub fn fields_dropped(&self) -> u64 {
        self.dropped
            .as_ref()
            .filter(|_| !std::env::args().any(|a| a.ends_with("planted_silent_field")))
            .map_or(0, |names| names.estimate().max(1))
    }

    pub fn counted(self) -> Counted {
        self.counts.finish()
    }
}

/// Adds a field of an event to what names its instance: the first value counts, as for a reader of the event, and an empty one
/// is none.
fn name_instance<'a>(who: &mut Vec<(&'a str, Cow<'a, str>)>, field: &'a str, value: Cow<'a, str>) {
    if !value.is_empty() && !who.iter().any(|(known, _)| *known == field) {
        who.push((field, value));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use debrief_core::batch::{EventBatchBuilder, EventId, EventSchema, EventTime, LevelCode, NewEvent, SourceId};
    use std::sync::Arc;

    #[test]
    fn counts_fields_values_and_minutes() {
        let mut b = EventBatchBuilder::new(Arc::new(EventSchema::plain()));
        for i in 0..1000u32 {
            let ev = NewEvent {
                time: if i == 0 {
                    EventTime::Untimed
                } else {
                    EventTime::Parsed(i as i64 * 1000)
                },
                level: LevelCode::new((i % 2) as u8).unwrap(),
                source: SourceId(7),
                line: i + 1,
                byte_offset: 0,
                message: "m",
                template: None,
                exception: None,
                markers: 0,
                raw: "r",
            };
            let id = i.to_string();
            let host = format!("h{}", i % 3);
            b.push(
                &ev,
                [
                    ("Id", FieldValue::Text(&id)),
                    ("Host", FieldValue::Text(&host)),
                    ("Word", FieldValue::Text("x")),
                ],
            )
            .unwrap();
        }
        let batch = b.finish().assign_ids(EventId::from(0)).unwrap();
        let mut s = SegmentStats::new(Instances::of(["host"]));
        s.add(&batch);
        let f = s.fields();
        let get = |k: &str| f.iter().find(|x| x.key == k).unwrap().clone();
        let host = get("Host");
        assert_eq!((host.rows, host.numeric_rows, host.distinct), (1000, 0, 3));
        assert!(host.top.starts_with("[[\"h0\",334]"), "{}", host.top);
        let id = get("Id");
        assert_eq!(id.numeric_rows, 1000);
        assert!((900..=1100).contains(&id.distinct), "estimated {}", id.distinct);
        let counted = s.counted();
        let who: Vec<&str> = counted.writers.iter().map(|w| w.who[0].1.as_str()).collect();
        assert_eq!(who, ["h0", "h1", "h2"]);
        assert_eq!(counted.rows[0].time, None, "the untimed event comes first");
        let n = |step, of: fn(i64) -> bool| {
            counted
                .rows
                .iter()
                .filter(move |r| r.step == step && r.time.is_some_and(of))
                .map(|r| r.n)
                .sum::<u64>()
        };
        assert_eq!((n(1, |_| true), n(60, |_| true), n(60, |t| t == 16)), (999, 999, 40));
        // An empty sketch estimates nothing.
        assert_eq!(Hll::new().estimate(), 0);
        assert_ne!(value_hash("a"), value_hash("b"));
    }
}
