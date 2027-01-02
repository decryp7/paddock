//! Finds the moments in a set of logs that deserve a look: error bursts,
//! instances that fell silent or crashed, slow outliers and rate shifts.
//!
//! The detectors read what they need through [`AnomalyInputs`] (per-instance counts, gaps, endings, value
//! ranks and a few sample ids), so a store can answer with aggregates computed where the data is instead of
//! holding every event; [`detect`] answers them from events in memory ([`super::anomaly_events`]).

use super::anomaly_events::{EventInputs, SlimNames};
use super::trend::{judge_series, GrowthSeries, TrendConfig};
use super::util::{fmt_clock, fmt_duration, fmt_num, mad, median, truncate};
use crate::batch::{EventId, SourceId};
use crate::chart::nice_bucket;
use crate::limits::ENDS;
use crate::model::Level;
use crate::row::RowRef;
use crate::time_span::TimeSpan;
use paddock_limits::{Bounded, FieldPath};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

/// Sample ids per finding.
pub const MAX_SAMPLES: usize = 5;
/// Instances with fewer events than this are too sparse to call "steady".
pub const MIN_STEADY_EVENTS: u64 = 10;
/// Buckets of history needed before the overall rate can be judged.
const RATE_HISTORY: usize = 5;
const RATE_WINDOW: usize = 10;
const RATE_FACTOR: f64 = 5.0;
const MIN_LATENCY_VALUES: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AnomalyKind {
    ErrorSpike,
    Silence,
    /// After a fatal event or an exception the program's own log names its end, or shows that it started again.
    Crash,
    /// Nothing came after a fatal event or an exception. Whether the program still runs isn't known.
    PossibleCrash,
    SlowOutlier,
    RateChange,
    MemoryGrowth,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AnomalyConfig {
    /// Robust z-score an error bucket must reach.
    pub z: f64,
    /// Minimum errors in a bucket to call it a spike.
    pub min_count: u32,
    /// Shortest silence worth reporting (ms).
    pub min_gap: i64,
    /// Numeric fields examined for slow outliers.
    pub latency_fields: Vec<String>,
    /// Target number of time buckets over the whole range.
    pub buckets: usize,
    /// Thresholds for [`AnomalyKind::MemoryGrowth`].
    pub growth: TrendConfig,
}

impl Default for AnomalyConfig {
    fn default() -> Self {
        AnomalyConfig {
            z: 4.0,
            min_count: 5,
            min_gap: 30_000,
            latency_fields: ["ElapsedMs", "Elapsed", "Duration", "DurationMs"].map(String::from).to_vec(),
            buckets: 200,
            growth: TrendConfig::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Anomaly {
    pub kind: AnomalyKind,
    /// Instance key; `None` when the finding spans all instances.
    pub instance: Option<String>,
    pub span: TimeSpan,
    pub score: f64,
    pub message: String,
    /// Up to five event ids that show the problem.
    pub sample_ids: Vec<EventId>,
}

/// A fatal event or an exception of an instance, and what its log shows after it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LastWords {
    pub instance: String,
    /// The fatal event, or the error with an exception. It is the same event whatever the instance is called.
    pub event: EventId,
    pub source: SourceId,
    pub at: i64,
    pub level: Level,
    /// Its message, cut to one short line.
    pub message: String,
    /// The time of the last line that belongs to this end ([`SAME_END`]).
    pub last: i64,
    /// The event itself says that its program ended by a fault ([`names_a_crash`]). Nothing else is a proof: a log seldom says for
    /// certain who wrote another line, or who started again.
    pub crashed: bool,
    /// The time of the instance's next line after `last`. Whether the same program wrote it, a second one or a new start isn't known.
    pub next: Option<i64>,
    /// The longest time between two lines of the instance before `last` (ms).
    pub longest_gap: i64,
    pub sample_ids: Vec<EventId>,
}

/// The shortest silence after an exception that says something (ms).
pub const MIN_SILENCE: i64 = 5_000;

/// A line that follows sooner than this belongs to the same end (ms).
pub const SAME_END: i64 = 5_000;

impl LastWords {
    /// Whether it says something, as far as the log goes (`until`): a fatal event always does, an exception when no line follows
    /// for longer than this instance was ever silent before.
    pub fn tells(&self, until: i64) -> bool {
        let silent = self.next.unwrap_or(until).saturating_sub(self.last);
        self.crashed || self.level == Level::Fatal || (silent >= MIN_SILENCE && silent > self.longest_gap)
    }

    /// What to tell of it, if anything: only what stays true whatever lines come later. `clock` writes a time.
    pub fn finding(&self, until: i64, clock: impl Fn(i64) -> String) -> Option<Anomaly> {
        if !self.tells(until) {
            return None;
        }
        let (who, at) = (&self.instance, clock(self.at));
        let cause = format!("({} \"{}\")", self.level.as_str(), self.message);
        let (kind, message) = if self.crashed {
            (AnomalyKind::Crash, format!("{who} crashed at {at} {cause}"))
        } else {
            let what = match self.level {
                Level::Fatal => "a fatal event",
                _ => "an exception",
            };
            let last = clock(self.last);
            let then = match self.next {
                None => format!("no line had come after {last}"),
                Some(next) => format!("the next line after {last} was at {}", clock(next)),
            };
            (
                AnomalyKind::PossibleCrash,
                format!("{who} wrote {what} at {at} {cause}; when Debrief looked, {then}. It may have ended."),
            )
        };
        Some(Anomaly {
            kind,
            instance: Some(self.instance.clone()),
            span: TimeSpan::holding(self.at, self.at),
            score: if self.level == Level::Fatal { 10.0 } else { 5.0 },
            message,
            sample_ids: self.sample_ids.clone(),
        })
    }
}

/// A line of an instance, as [`Ends`] reads it.
#[derive(Debug, Clone, Copy)]
pub struct Line<'a> {
    pub ts: i64,
    pub id: EventId,
    pub source: SourceId,
    pub level: Level,
    /// The message of a fatal event or an error with an exception ([`is_crash_trigger`]).
    pub trigger: Option<&'a str>,
}

/// Finds the ends in the lines of one instance, read once in the order of the log.
#[derive(Debug, Default)]
struct Ends {
    previous: Option<i64>,
    longest_gap: i64,
    /// The newest errors, the newest one last.
    errors: VecDeque<EventId>,
    /// The ends whose last lines may still come, each with its last line.
    open: Vec<(LastWords, EventId)>,
    done: VecDeque<LastWords>,
    /// How many ends were told apart, with those no longer in `done`.
    all: u64,
}

impl Ends {
    fn line(&mut self, instance: &str, line: Line<'_>) {
        let (open, over): (Vec<_>, Vec<_>) = std::mem::take(&mut self.open)
            .into_iter()
            .partition(|(w, _)| line.ts.saturating_sub(w.at) < SAME_END);
        self.open = open;
        for (mut words, last) in over {
            words.next = Some(line.ts);
            self.close(words, last);
        }
        for (words, last) in &mut self.open {
            (words.last, *last) = (line.ts, line.id);
        }
        let gap = self.previous.replace(line.ts).map_or(0, |before| line.ts.saturating_sub(before));
        self.longest_gap = self.longest_gap.max(gap);
        if line.level >= Level::Error {
            self.errors.push_back(line.id);
            if self.errors.len() > MAX_SAMPLES + 2 {
                self.errors.pop_front();
            }
        }
        let Some(message) = line.trigger else { return };
        // An exception right after a fatal event belongs to the same end.
        if line.level < Level::Fatal && self.open.iter().any(|(w, _)| w.tells(w.last)) {
            return;
        }
        // Of several exceptions in one end the last one counts. A fatal event is told by itself.
        self.open.retain(|(w, _)| w.tells(w.last));
        let words = LastWords {
            instance: instance.into(),
            event: line.id,
            source: line.source,
            at: line.ts,
            level: line.level,
            message: truncate(message, 80),
            last: line.ts,
            crashed: names_a_crash(message),
            next: None,
            longest_gap: 0,
            sample_ids: vec![],
        };
        self.open.push((words, line.id));
    }

    fn close(&mut self, mut words: LastWords, last: EventId) {
        words.longest_gap = self.longest_gap;
        let errors = self.errors.iter().rev().copied();
        for id in [words.event, last].into_iter().chain(errors) {
            if words.sample_ids.len() < MAX_SAMPLES && !words.sample_ids.contains(&id) {
                words.sample_ids.push(id);
            }
        }
        // Lines came again, and nothing was to be told until then: the program went on.
        if words.next.is_none() || words.tells(i64::MIN) {
            self.done.push_back(words);
            self.all += 1;
        }
        if self.done.len() as u64 > ENDS.limit() {
            self.done.pop_front();
        }
    }

    /// Adds the ends to `out`, and how many there were to `all`.
    fn end(mut self, out: &mut Vec<LastWords>, all: &mut u64) {
        for (words, last) in std::mem::take(&mut self.open) {
            self.close(words, last);
        }
        out.extend(self.done);
        *all += self.all;
    }
}

/// Whether a message begins by saying that the program itself ended by a fault: "Host terminated unexpectedly", "Application
/// crashed". "Application is shutting down..." is an orderly end, and "Application crashed: billing" may be about another program.
pub fn names_a_crash(message: &str) -> bool {
    let words: Vec<String> = message
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .take(12)
        .map(str::to_lowercase)
        .collect();
    let skip = |words: &[String], what: &[&str]| words.iter().take_while(|w| what.contains(&w.as_str())).count();
    let words = &words[skip(&words, &["the", "this", "web", "generic"])..];
    let Some((program, words)) = words.split_first() else {
        return false;
    };
    if !["application", "app", "host"].contains(&program.as_str()) {
        return false;
    }
    let words: Vec<&str> = words[skip(words, &["is", "was", "has", "have", "been"])..]
        .iter()
        .map(String::as_str)
        .collect();
    let rest = match words.as_slice() {
        ["crashed" | "died" | "terminated" | "exited" | "stopped", "unexpectedly" | "abnormally", rest @ ..]
        | ["shut", "down", "unexpectedly" | "abnormally", rest @ ..]
        | ["crashed" | "died", rest @ ..] => rest,
        _ => return false,
    };
    rest.first().is_none_or(|next| ["with", "due", "because"].contains(next))
}

/// Whether a message says its instance stopped on purpose (so its last event is no silence).
pub fn says_stopped(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    m.contains("stop") || m.contains("shutting down")
}

/// Whether an event can explain a crash: fatal, or an error with an exception.
pub fn is_crash_trigger(level: Level, has_exception: bool) -> bool {
    level == Level::Fatal || (has_exception && level >= Level::Error)
}

/// An instance (events with the same instance key) with timed events.
#[derive(Debug, Clone, PartialEq)]
pub struct Instance {
    pub key: String,
    /// Its timed events.
    pub events: u64,
    /// Its first and last timestamps.
    pub first: i64,
    pub last: i64,
}

/// The time buckets of one detection: [`AnomalyConfig::buckets`] "nice" buckets over every instance's events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    pub start: i64,
    pub end: i64,
    /// Bucket width (ms).
    pub bucket: i64,
    pub buckets: usize,
}

impl Layout {
    fn over(instances: &[Instance], buckets: usize) -> Option<Layout> {
        let start = instances.iter().map(|i| i.first).min()?;
        let end = instances.iter().map(|i| i.last).max()?;
        let bucket = nice_bucket(end - start, buckets);
        Some(Layout {
            start,
            end,
            bucket,
            buckets: ((end - start) / bucket) as usize + 1,
        })
    }

    /// The bucket of a timestamp within the layout.
    pub fn index(&self, ts: i64) -> usize {
        (((ts - self.start) / self.bucket) as usize).min(self.buckets - 1)
    }

    /// The time of the buckets `first` to `last`. It ends where the next one begins, and at the latest with the last event.
    fn span_of(&self, first: usize, last: usize) -> TimeSpan {
        let begin = |bucket: usize| self.start + bucket as i64 * self.bucket;
        TimeSpan::holding(begin(first), (begin(last + 1) - 1).min(self.end).max(begin(first)))
    }

    fn per_minute(&self, count: f64) -> String {
        fmt_num(count * 60_000.0 / self.bucket as f64)
    }
}

/// The events and error events (level error or above) of one instance in one bucket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BucketCount {
    /// Index into [`AnomalyInputs::instances`].
    pub instance: usize,
    pub bucket: usize,
    pub events: u64,
    pub errors: u64,
}

/// A time range of one instance (both ends included).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InstanceRange {
    pub instance: usize,
    pub span: TimeSpan,
}

/// The gaps between an instance's consecutive events.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Gaps {
    /// The median gap (ms).
    pub median: f64,
    /// The long gaps as `(from, to)`, in time order.
    pub long: Vec<(i64, i64)>,
}

/// The median of `n` values fed in ascending order as `(value, count)` runs, as
/// [`super::util::median_sorted`] takes it (0 without values), in constant memory.
#[derive(Debug, Clone)]
pub struct CountedMedian {
    lo: u64,
    hi: u64,
    seen: u64,
    a: Option<f64>,
    b: Option<f64>,
}

impl CountedMedian {
    pub fn new(n: u64) -> CountedMedian {
        let (lo, hi) = match n {
            0 => (u64::MAX, u64::MAX),
            n if n % 2 == 1 => (n / 2, n / 2),
            n => (n / 2 - 1, n / 2),
        };
        CountedMedian {
            lo,
            hi,
            seen: 0,
            a: None,
            b: None,
        }
    }

    pub fn push(&mut self, value: f64, count: u64) {
        self.seen = self.seen.saturating_add(count);
        if self.a.is_none() && self.seen > self.lo {
            self.a = Some(value);
        }
        if self.b.is_none() && self.seen > self.hi {
            self.b = Some(value);
        }
    }

    pub fn median(&self) -> f64 {
        match (self.a, self.b) {
            (Some(a), Some(_)) if self.lo == self.hi => a,
            (Some(a), Some(b)) => (a + b) / 2.0,
            _ => 0.0,
        }
    }
}

/// The median of `n` sorted values given as `(value, count)` runs (see [`CountedMedian`]).
pub fn median_of_counts(n: u64, runs: impl IntoIterator<Item = (f64, u64)>) -> f64 {
    let mut m = CountedMedian::new(n);
    for (v, c) in runs {
        m.push(v, c);
    }
    m.median()
}

/// The outlying values of one field in one bucket.
#[derive(Debug, Clone, PartialEq)]
pub struct OutlierBucket {
    pub bucket: usize,
    pub count: usize,
    /// The largest value.
    pub peak: f64,
    /// The first instance (in key order) with an outlier here, and whether it is the only one.
    pub first_instance: usize,
    pub single: bool,
    /// The first ids, in instance order, then time order.
    pub ids: Vec<EventId>,
}

/// What the detectors read of the events (the matching events with a timestamp, grouped into instances).
/// "Time order" within an instance is the order of timestamps, then of storage. Implementations answer from
/// events in memory or from a database; they must give the same answers.
pub trait AnomalyInputs {
    type Error;

    /// The instances, sorted by key.
    fn instances(&mut self) -> Result<Vec<Instance>, Self::Error>;

    /// The non-zero counts per instance and bucket of `layout`.
    fn bucket_counts(&mut self, layout: &Layout) -> Result<Vec<BucketCount>, Self::Error>;

    /// For each range, the ids of its instance's first `n` error events in it, in time order.
    fn error_ids(&mut self, ranges: &[InstanceRange], n: usize) -> Result<Vec<Vec<EventId>>, Self::Error>;

    /// For each of `instances` (indexes), the gaps between its consecutive events: their median and those of
    /// at least `at_least` ms.
    fn gaps(&mut self, instances: &[usize], at_least: f64) -> Result<Vec<Gaps>, Self::Error>;

    /// For each instance whether its last event says that it stopped ([`says_stopped`]).
    fn stopped(&mut self) -> Result<Vec<bool>, Self::Error>;

    /// Gives `f` the lines of each instance that holds a crash trigger ([`is_crash_trigger`]): one instance after the other, by index,
    /// and each in time order.
    fn lines(&mut self, f: &mut dyn FnMut(usize, Line<'_>)) -> Result<(), Self::Error>;

    /// How many events have a number in `field`.
    fn value_count(&mut self, field: &str) -> Result<usize, Self::Error>;

    /// The values of `field` at the `ranks` (0-based, ascending) of all its values sorted.
    fn values_at(&mut self, field: &str, ranks: &[usize]) -> Result<Vec<f64>, Self::Error>;

    /// [`Self::latency`] of each of `fields`, in order. The default asks one field at a time; a database reads
    /// them all in one scan.
    fn latencies(&mut self, fields: &[String]) -> Result<Vec<Latency>, Self::Error> {
        fields.iter().map(|f| self.latency(f)).collect()
    }

    /// The count of `field`'s numbers with their median and 99th percentile. The default reads them through
    /// [`Self::value_count`] and [`Self::values_at`]; a database answers in one pass.
    fn latency(&mut self, field: &str) -> Result<Latency, Self::Error> {
        let n = self.value_count(field)?;
        if n == 0 {
            return Ok(Latency::default());
        }
        // The median as `median_sorted` takes it, and the 99th percentile.
        let middle = if n % 2 == 1 { (n / 2, n / 2) } else { (n / 2 - 1, n / 2) };
        let (lo, hi, frac) = percentile_ranks(n, 99.0);
        let mut ranks = vec![middle.0, middle.1, lo, hi];
        ranks.sort_unstable();
        ranks.dedup();
        let values = self.values_at(field, &ranks)?;
        let at = |r: usize| {
            ranks
                .iter()
                .position(|x| *x == r)
                .and_then(|i| values.get(i))
                .copied()
                .unwrap_or(0.0)
        };
        let median = if middle.0 == middle.1 {
            at(middle.0)
        } else {
            (at(middle.0) + at(middle.1)) / 2.0
        };
        Ok(Latency {
            count: n,
            median,
            p99: at(lo) + (at(hi) - at(lo)) * frac,
        })
    }

    /// The events whose `field` is above `above` and at least `at_least`, per bucket (ascending).
    fn outliers(&mut self, field: &str, above: f64, at_least: f64, layout: &Layout) -> Result<Vec<OutlierBucket>, Self::Error>;

    /// For each run of buckets `(first, last)`, the first `n` event ids in bucket, instance, then time order.
    fn bucket_ids(&mut self, layout: &Layout, runs: &[(usize, usize)], n: usize) -> Result<Vec<Vec<EventId>>, Self::Error>;

    /// Calls `f` with each growth series ([`TrendConfig`]: the instances' growth fields and the PerfMon
    /// counters), its points in time order (then instance order for counters).
    fn growth_series(&mut self, cfg: &TrendConfig, f: &mut dyn FnMut(GrowthSeries)) -> Result<(), Self::Error>;
}

/// Runs every detector over `(event, instance key)` pairs. Events without a
/// timestamp are ignored. Results are ordered by start time, then score. Only a few fields of each event
/// are kept while detecting.
pub fn detect<R: RowRef, K: AsRef<str>>(records: impl IntoIterator<Item = (R, K)>, cfg: &AnomalyConfig) -> Vec<Anomaly> {
    let names = SlimNames::of(cfg);
    let mut inputs = EventInputs::new(records, &names);
    match detect_with(&mut inputs, cfg) {
        Ok(found) => found,
        Err(never) => match never {},
    }
}

/// [`last_words`] of `(event, instance key)` pairs.
pub fn last_words_of<R: RowRef, K: AsRef<str>>(records: impl IntoIterator<Item = (R, K)>, cfg: &AnomalyConfig) -> Bounded<Vec<LastWords>> {
    let names = SlimNames::of(cfg);
    match last_words(&mut EventInputs::new(records, &names)) {
        Ok(found) => found,
        Err(never) => match never {},
    }
}

/// Runs every detector over what `inputs` answers (see [`detect`]).
pub fn detect_with<I: AnomalyInputs + ?Sized>(inputs: &mut I, cfg: &AnomalyConfig) -> Result<Vec<Anomaly>, I::Error> {
    let instances = inputs.instances()?;
    let Some(layout) = Layout::over(&instances, cfg.buckets) else {
        return Ok(Vec::new());
    };
    let counts = inputs.bucket_counts(&layout)?;
    let mut out = error_spikes(inputs, &layout, &instances, &counts, cfg)?;
    // Here only how each instance ends; the last one of several.
    let ends = words_of(inputs, &instances)?.0.into_iter().filter(|w| w.next.is_none());
    let mut last: BTreeMap<String, LastWords> = BTreeMap::new();
    for w in ends {
        // One that names itself is not hidden by another fatal event right after it.
        if w.crashed || !last.get(&w.instance).is_some_and(|known| known.crashed) {
            last.insert(w.instance.clone(), w);
        }
    }
    let crashes: Vec<Anomaly> = last.values().filter_map(|w| w.finding(layout.end, fmt_clock)).collect();
    out.extend(silences(inputs, &layout, &instances, &crashes, cfg)?);
    out.extend(crashes);
    out.extend(slow_outliers(inputs, &layout, &instances, cfg)?);
    out.extend(rate_changes(inputs, &layout, &counts)?);
    let mut growth: Vec<((String, String), Anomaly)> = Vec::new();
    inputs.growth_series(&cfg.growth, &mut |s| {
        let key = (s.place.clone(), s.name.clone());
        if let Some(a) = judge_series(s, &cfg.growth) {
            growth.push((key, a));
        }
    })?;
    growth.sort_by(|a, b| a.0.cmp(&b.0));
    out.extend(growth.into_iter().map(|(_, a)| a));
    out.sort_by(|a, b| a.span.from().cmp(&b.span.from()).then(b.score.total_cmp(&a.score)));
    Ok(out)
}

/// Consecutive flagged entries as `(first, last, max value)`.
fn runs(flags: &[Option<f64>]) -> Vec<(usize, usize, f64)> {
    let mut out: Vec<(usize, usize, f64)> = Vec::new();
    for (i, f) in flags.iter().enumerate() {
        let Some(v) = *f else { continue };
        match out.last_mut() {
            Some(last) if last.1 + 1 == i => {
                last.1 = i;
                last.2 = last.2.max(v);
            }
            _ => out.push((i, i, v)),
        }
    }
    out
}

fn error_spikes<I: AnomalyInputs + ?Sized>(
    inputs: &mut I,
    layout: &Layout,
    instances: &[Instance],
    counts: &[BucketCount],
    cfg: &AnomalyConfig,
) -> Result<Vec<Anomaly>, I::Error> {
    let mut errors: Vec<Vec<(usize, u64)>> = vec![Vec::new(); instances.len()];
    for c in counts.iter().filter(|c| c.errors > 0) {
        if let Some(e) = errors.get_mut(c.instance) {
            e.push((c.bucket, c.errors));
        }
    }
    // (instance, range, z, peak, median)
    let mut spikes: Vec<(usize, InstanceRange, f64, f64, f64)> = Vec::new();
    for (i, inst) in instances.iter().enumerate() {
        let (first, last) = (layout.index(inst.first), layout.index(inst.last));
        let mut counts = vec![0f64; layout.buckets];
        for &(b, n) in &errors[i] {
            counts[b.min(layout.buckets - 1)] += n as f64;
        }
        let life = &counts[first..=last];
        let med = median(life);
        let scale = (1.4826 * mad(life, med)).max(1.0);
        let flags: Vec<Option<f64>> = counts
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let z = (c - med) / scale;
                (i >= first && i <= last && z >= cfg.z && *c >= f64::from(cfg.min_count)).then_some(z)
            })
            .collect();
        for (a, b, z) in runs(&flags) {
            let span = layout.span_of(a, b);
            let peak = counts[a..=b].iter().copied().fold(0.0, f64::max);
            spikes.push((i, InstanceRange { instance: i, span }, z, peak, med));
        }
    }
    let ranges: Vec<InstanceRange> = spikes.iter().map(|s| s.1).collect();
    let ids = inputs.error_ids(&ranges, MAX_SAMPLES)?;
    Ok(spikes
        .into_iter()
        .zip(ids.into_iter().chain(std::iter::repeat_with(Vec::new)))
        .map(|((i, range, z, peak, med), sample_ids)| {
            let key = &instances[i].key;
            Anomaly {
                kind: AnomalyKind::ErrorSpike,
                instance: Some(key.clone()),
                span: range.span,
                score: z,
                message: format!(
                    "Error rate on {key} rose to {}/min (baseline {}/min)",
                    layout.per_minute(peak),
                    layout.per_minute(med)
                ),
                sample_ids,
            }
        })
        .collect())
}

fn silences<I: AnomalyInputs + ?Sized>(
    inputs: &mut I,
    layout: &Layout,
    instances: &[Instance],
    crashes: &[Anomaly],
    cfg: &AnomalyConfig,
) -> Result<Vec<Anomaly>, I::Error> {
    let steady: Vec<usize> = (0..instances.len()).filter(|&i| instances[i].events >= MIN_STEADY_EVENTS).collect();
    // The threshold is at least the minimum gap: those gaps are the candidates.
    let gaps = inputs.gaps(&steady, cfg.min_gap as f64)?;
    let stopped = inputs.stopped()?;
    let mut out = Vec::new();
    for (&i, gaps) in steady.iter().zip(gaps) {
        let inst = &instances[i];
        let threshold = (cfg.min_gap as f64).max(10.0 * gaps.median);
        let key = &inst.key;
        let mut report = |from: i64, to: i64| {
            let gap = to - from;
            out.push(Anomaly {
                kind: AnomalyKind::Silence,
                instance: Some(key.clone()),
                span: TimeSpan::holding(from, to),
                score: gap as f64 / threshold,
                message: format!("{key} went silent at {} (no events for {})", fmt_clock(from), fmt_duration(gap)),
                sample_ids: Vec::new(),
            });
        };
        for &(from, to) in &gaps.long {
            if (to - from) as f64 >= threshold {
                report(from, to);
            }
        }
        let told = crashes.iter().any(|c| c.instance.as_ref() == Some(key));
        if (layout.end - inst.last) as f64 >= threshold && !stopped.get(i).is_some_and(|s| *s) && !told {
            report(inst.last, layout.end);
        }
    }
    Ok(out)
}

/// The ends in the logs of the instances, one instance after the other and each in time order (see [`LastWords`]). Those that lines
/// followed are among them only when they say something.
pub fn last_words<I: AnomalyInputs + ?Sized>(inputs: &mut I) -> Result<Bounded<Vec<LastWords>>, I::Error> {
    let instances = inputs.instances()?;
    let (ends, all) = words_of(inputs, &instances)?;
    Ok(Bounded::last(ends, all, &ENDS, FieldPath::lit("ends")))
}

/// The newest ends of each instance, and how many there were.
fn words_of<I: AnomalyInputs + ?Sized>(inputs: &mut I, instances: &[Instance]) -> Result<(Vec<LastWords>, u64), I::Error> {
    let (mut out, mut all) = (Vec::new(), 0);
    let mut current: Option<(usize, Ends)> = None;
    inputs.lines(&mut |i, line| {
        let Some(instance) = instances.get(i) else { return };
        if current.as_ref().is_none_or(|c| c.0 != i) {
            if let Some((_, ends)) = current.replace((i, Ends::default())) {
                ends.end(&mut out, &mut all);
            }
        }
        if let Some((_, ends)) = &mut current {
            ends.line(&instance.key, line);
        }
    })?;
    if let Some((_, ends)) = current {
        ends.end(&mut out, &mut all);
    }
    Ok((out, all))
}

/// The ranks a percentile (`p` in 0..=100) of `n` sorted values interpolates between, and the weight of the
/// higher one (as [`super::util::percentile_sorted`] computes it).
fn percentile_ranks(n: usize, p: f64) -> (usize, usize, f64) {
    let rank = p / 100.0 * (n - 1) as f64;
    let (lo, hi) = (rank.floor() as usize, rank.ceil() as usize);
    (lo, hi, rank - lo as f64)
}

/// How many numbers a field has, and their median and 99th percentile.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Latency {
    pub count: usize,
    pub median: f64,
    pub p99: f64,
}

fn slow_outliers<I: AnomalyInputs + ?Sized>(
    inputs: &mut I,
    layout: &Layout,
    instances: &[Instance],
    cfg: &AnomalyConfig,
) -> Result<Vec<Anomaly>, I::Error> {
    let mut out = Vec::new();
    let stats = inputs.latencies(&cfg.latency_fields)?;
    for (field, Latency { count, median: med, p99 }) in cfg.latency_fields.iter().zip(stats) {
        if count < MIN_LATENCY_VALUES {
            continue;
        }
        for group in inputs.outliers(field, p99, 3.0 * med, layout)? {
            let span = layout.span_of(group.bucket, group.bucket);
            let first_instance = instances.get(group.first_instance).map_or("", |i| i.key.as_str());
            let place = if group.single { first_instance } else { "several instances" };
            out.push(Anomaly {
                kind: AnomalyKind::SlowOutlier,
                instance: group.single.then(|| first_instance.to_string()),
                span,
                score: group.peak / med.max(1.0),
                message: format!(
                    "Slow {field} on {place}: {} values up to {} (typical {}, p99 {})",
                    group.count,
                    fmt_num(group.peak),
                    fmt_num(med),
                    fmt_num(p99)
                ),
                sample_ids: group.ids,
            });
        }
    }
    Ok(out)
}

fn rate_changes<I: AnomalyInputs + ?Sized>(inputs: &mut I, layout: &Layout, counts: &[BucketCount]) -> Result<Vec<Anomaly>, I::Error> {
    let mut totals = vec![0f64; layout.buckets];
    for c in counts {
        totals[c.bucket.min(layout.buckets - 1)] += c.events as f64;
    }
    let mut up = vec![None; layout.buckets];
    let mut down = vec![None; layout.buckets];
    let mut baselines = vec![0.0; layout.buckets];
    for i in RATE_HISTORY..layout.buckets {
        let med = median(&totals[i.saturating_sub(RATE_WINDOW)..i]);
        baselines[i] = med;
        if med > 0.0 && totals[i] >= RATE_FACTOR * med {
            up[i] = Some(totals[i] / med);
        } else if med > 0.0 && totals[i] * RATE_FACTOR <= med {
            down[i] = Some(med / totals[i].max(0.5));
        }
    }
    let mut found: Vec<(usize, usize, f64, &str)> = Vec::new();
    for (flags, verb) in [(&up, "rose"), (&down, "dropped")] {
        found.extend(runs(flags).into_iter().map(|(a, b, score)| (a, b, score, verb)));
    }
    let spans: Vec<(usize, usize)> = found.iter().map(|f| (f.0, f.1)).collect();
    let ids = inputs.bucket_ids(layout, &spans, MAX_SAMPLES)?;
    Ok(found
        .into_iter()
        .zip(ids.into_iter().chain(std::iter::repeat_with(Vec::new)))
        .map(|((a, b, score, verb), sample_ids)| {
            let span = layout.span_of(a, b);
            let peak_idx = (a..=b).max_by(|x, y| ratio(&totals, &baselines, *x).total_cmp(&ratio(&totals, &baselines, *y)));
            let i = peak_idx.unwrap_or(a);
            Anomaly {
                kind: AnomalyKind::RateChange,
                instance: None,
                span,
                score,
                message: format!(
                    "Overall event rate {verb} to {}/min (recent typical {}/min)",
                    layout.per_minute(totals[i]),
                    layout.per_minute(baselines[i])
                ),
                sample_ids,
            }
        })
        .collect())
}

fn ratio(counts: &[f64], baselines: &[f64], i: usize) -> f64 {
    let (c, b) = (counts[i], baselines[i]);
    (c / b).max(b / c.max(0.5))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::util::{median_sorted, percentile_sorted};

    #[test]
    fn percentile_ranks_interpolate_as_percentile_sorted() {
        for n in [1usize, 2, 3, 20, 101, 1000] {
            let v: Vec<f64> = (0..n).map(|i| (i * i) as f64 / 7.0).collect();
            let (lo, hi, frac) = percentile_ranks(n, 99.0);
            assert_eq!(v[lo] + (v[hi] - v[lo]) * frac, percentile_sorted(&v, 99.0), "n = {n}");
            let mid = if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 };
            assert_eq!(mid, median_sorted(&v));
        }
    }

    #[test]
    fn medians_of_counted_values_are_those_of_the_values() {
        for values in [
            vec![],
            vec![4.0],
            vec![1.0, 1.0, 2.0, 9.0],
            vec![1.0, 2.0, 2.0, 2.0, 3.0, 8.0, 8.0],
            vec![5.0, 7.0],
        ] {
            let mut runs: Vec<(f64, u64)> = Vec::new();
            for v in &values {
                match runs.last_mut() {
                    Some(r) if r.0 == *v => r.1 += 1,
                    _ => runs.push((*v, 1)),
                }
            }
            assert_eq!(median_of_counts(values.len() as u64, runs), median_sorted(&values), "{values:?}");
        }
        // Fewer values than said: no median.
        assert_eq!(median_of_counts(3, [(1.0, 1)]), 0.0);
    }

    #[test]
    fn helpers_say_what_ends_an_instance() {
        for text in [
            "Host terminated unexpectedly",
            "The application has crashed",
            "Application crashed with code 3",
            "This app was terminated abnormally due to a signal",
            "Web host shut down unexpectedly",
        ] {
            assert!(names_a_crash(text), "{text}");
        }
        for text in [
            // An orderly end.
            "Application is shutting down...",
            "The application has exited",
            "Host terminated",
            "Web host shutdown",
            // About something else, or nobody knows.
            "Application crashed: billing (12)",
            "Host terminated unexpectedly: web03",
            "Application billing crashed",
            "Process 12 exited unexpectedly",
            "Import job crashed",
            "Connection to host db terminated unexpectedly",
            "Unhandled exception",
            "",
        ] {
            assert!(!names_a_crash(text), "{text}");
        }
        assert!(says_stopped("Service STOPPED") && says_stopped("shutting down now") && !says_stopped("started"));
        assert!(is_crash_trigger(Level::Fatal, false));
        assert!(is_crash_trigger(Level::Error, true) && !is_crash_trigger(Level::Error, false));
        assert!(!is_crash_trigger(Level::Warning, true));
    }

    #[test]
    fn layouts_bucket_time_and_clamp_the_last_bucket() {
        let layout = Layout {
            start: 0,
            end: 100,
            bucket: 10,
            buckets: 11,
        };
        assert_eq!(layout.index(5), 0);
        assert_eq!(layout.index(1_000), 10);
        assert_eq!(layout.span_of(9, 10), TimeSpan::holding(90, 100));
        // The first millisecond of the next bucket is counted there, and only there.
        assert_eq!(layout.span_of(3, 4), TimeSpan::holding(30, 49));
        assert_eq!(Layout::over(&[], 200), None);
    }

    /// The ends in the lines (second, level, message) of one instance: what is told of each when the log goes on until `until`.
    fn told(lines: &[(i64, Level, &str)], until: i64) -> Vec<String> {
        let mut ends = Ends::default();
        for (n, (second, level, message)) in lines.iter().enumerate() {
            let line = Line {
                ts: second * 1_000,
                id: EventId::new(n as u64).unwrap(),
                source: SourceId(0),
                level: *level,
                trigger: (*level >= Level::Error).then_some(*message),
            };
            ends.line("A", line);
        }
        let mut found = Vec::new();
        ends.end(&mut found, &mut 0);
        let told = found.iter().filter_map(|w| w.finding(until * 1_000, |ts| (ts / 1_000).to_string()));
        told.map(|a| a.message).collect()
    }

    #[test]
    fn what_is_told_of_an_end() {
        use Level::{Error as E, Fatal as F, Information as I};
        const DEAD: &str = "Host terminated unexpectedly";
        let error = "A wrote an exception at 20 (Error \"x\"); when Debrief looked, ";
        let fatal = "A wrote a fatal event at 20 (Fatal \"x\"); when Debrief looked, ";
        let none = |last: i64| format!("no line had come after {last}. It may have ended.");
        let next = |last: i64, at: i64| format!("the next line after {last} was at {at}. It may have ended.");
        let crash = "A crashed at 20 (Fatal \"Host terminated unexpectedly\")";
        let start = (22, I, "Application started");
        for (name, lines, until, expected) in [
            ("no silence yet", vec![(20, E, "x")], 24, vec![]),
            ("silence", vec![(20, E, "x")], 25, vec![format!("{error}{}", none(20))]),
            (
                "one more line of it",
                vec![(20, E, "x"), (23, I, "y")],
                28,
                vec![format!("{error}{}", none(23))],
            ),
            ("silent for as long before", vec![(0, I, "y"), (20, E, "x")], 40, vec![]),
            (
                "never for so long",
                vec![(0, I, "y"), (20, E, "x")],
                41,
                vec![format!("{error}{}", none(20))],
            ),
            ("it went on", vec![(20, E, "x"), (24, I, "y"), (26, I, "y")], 90, vec![]),
            (
                "silence, then lines again",
                vec![(20, E, "x"), (60, I, "y")],
                90,
                vec![format!("{error}{}", next(20, 60))],
            ),
            (
                "an orderly end",
                vec![(20, E, "x"), (21, I, "Application is shutting down...")],
                90,
                vec![format!("{error}{}", none(21))],
            ),
            (
                "another line that names an end",
                vec![(20, E, "x"), (21, I, DEAD)],
                90,
                vec![format!("{error}{}", none(21))],
            ),
            ("the event names its end", vec![(20, F, DEAD)], 20, vec![crash.into()]),
            (
                "an end in the middle of a look",
                vec![(20, F, DEAD), start, (26, I, "y"), (40, I, "y")],
                40,
                vec![crash.into()],
            ),
            (
                "a fatal event in the middle",
                vec![(20, F, "x"), (22, I, "y"), (26, I, "y"), (40, I, "y")],
                40,
                vec![format!("{fatal}{}", next(22, 26))],
            ),
            (
                "the last exception of several counts",
                vec![(18, E, "w"), (20, E, "x")],
                90,
                vec![format!("{error}{}", none(20))],
            ),
            (
                "an exception right after a named end",
                vec![(20, F, DEAD), (21, E, "y")],
                90,
                vec![crash.into()],
            ),
            (
                "each of two ends",
                vec![(20, F, DEAD), (50, E, "z")],
                90,
                vec![
                    crash.into(),
                    format!("A wrote an exception at 50 (Error \"z\"); when Debrief looked, {}", none(50)),
                ],
            ),
        ] {
            assert_eq!(told(&lines, until), expected, "{name}");
        }
    }
}
