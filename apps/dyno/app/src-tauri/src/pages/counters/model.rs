//! What is charted, pinned and kept as a set, and how a counter reads.

use crate::pages::words::{self, list, memory, percent, rate};
use dyno_core::counters::{CounterPath, CounterSeries, CounterSet, CounterSettings, CounterUnit, MAX_NAME, MAX_PINNED, MAX_READ, MAX_SETS};
use dyno_core::protocol::{TimelineEvent, TimelineEventKind};
use gpui::number::Region;
use std::collections::HashSet;

/// The windows that the chart offers, in minutes.
pub(super) const RANGES: [(u32, &str); 3] = [(5, "5 min"), (15, "15 min"), (60, "1 h")];
/// So many kinds of unit are drawn: one chart for each.
const UNITS: usize = 2;
/// The agent keeps no more counters in a set.
pub(super) const MAX_IN_SET: usize = if MAX_READ < MAX_PINNED { MAX_READ } else { MAX_PINNED };

/// The counters that are charted, in the order in which they were chosen.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct Charted(Vec<String>);

impl Charted {
    /// These, each once, as far as there is room.
    pub fn of(paths: impl IntoIterator<Item = String>) -> Self {
        let mut seen = HashSet::new();
        Self(paths.into_iter().filter(|p| seen.insert(p.clone())).take(MAX_READ).collect())
    }

    pub fn paths(&self) -> &[String] {
        &self.0
    }

    pub fn has(&self, path: &str) -> bool {
        self.0.iter().any(|p| p == path)
    }

    /// Charts the counter, or takes it off.
    ///
    /// # Errors
    /// There is no room, in words.
    pub fn turn(&mut self, path: &str) -> Result<(), String> {
        if self.has(path) {
            self.0.retain(|p| p != path);
        } else if self.0.len() >= MAX_READ {
            return Err(format!("You can chart up to {MAX_READ} counters. Stop charting one first."));
        } else {
            self.0.push(path.to_owned());
        }
        Ok(())
    }
}

/// "Bytes Sent/sec (Wi-Fi)". A path that is none stays as it is.
pub(super) fn title(path: &str) -> String {
    match path.parse::<CounterPath>() {
        Ok(p) => match p.instance() {
            Some(instance) => format!("{} ({instance})", p.counter()),
            None => p.counter().to_owned(),
        },
        Err(_) => path.to_owned(),
    }
}

/// The object of a counter.
pub(super) fn object(path: &str) -> String {
    path.parse::<CounterPath>().map(|p| p.object().to_owned()).unwrap_or_default()
}

/// A name for each counter. Two of the same name have their object before it, because the chart tells its lines apart by their names.
pub(super) fn names(paths: &[String]) -> Vec<String> {
    let titles: Vec<String> = paths.iter().map(|p| title(p)).collect();
    let twice = |t: &String| titles.iter().filter(|x| *x == t).count() > 1;
    let name = |(t, p): (&String, &String)| if twice(t) { format!("{}: {t}", object(p)) } else { t.clone() };
    titles.iter().zip(paths).map(name).collect()
}

pub(super) fn unit_word(unit: CounterUnit) -> &'static str {
    match unit {
        CounterUnit::Percent => "Percent",
        CounterUnit::Bytes => "Bytes",
        CounterUnit::BytesPerSec => "Bytes per second",
        CounterUnit::PerSec => "Per second",
        CounterUnit::Count => "Count",
        CounterUnit::Milliseconds => "Milliseconds",
        CounterUnit::Seconds => "Seconds",
        CounterUnit::Number => "Number",
    }
}

/// "1.2 MB/s", "35 %", "12.5 ms".
pub(crate) fn value(value: f64, unit: CounterUnit, region: &Region) -> String {
    let plain = |after: &str| {
        let large = value.abs() >= 100.0 || value.fract() == 0.0;
        let digits = if large {
            0
        } else if value.abs() >= 10.0 {
            1
        } else {
            2
        };
        format!("{}{after}", region.number(value, digits))
    };
    match unit {
        CounterUnit::Percent => percent(value, region),
        CounterUnit::Bytes => memory(value.max(0.0) as u64, region),
        CounterUnit::BytesPerSec => rate(value, region),
        CounterUnit::PerSec => plain("/s"),
        CounterUnit::Milliseconds => plain("\u{a0}ms"),
        CounterUnit::Seconds => plain("\u{a0}s"),
        CounterUnit::Count | CounterUnit::Number => plain(""),
    }
}

/// The series that are drawn: one group for each unit, two at most, and how many counters are left out because of that.
pub(super) fn drawn(series: &[CounterSeries]) -> (Vec<(CounterUnit, Vec<&CounterSeries>)>, usize) {
    let mut groups: Vec<(CounterUnit, Vec<&CounterSeries>)> = Vec::new();
    let mut left_out = 0;
    for s in series {
        match groups.iter().position(|(unit, _)| *unit == s.unit) {
            Some(n) => groups[n].1.push(s),
            None if groups.len() < UNITS => groups.push((s.unit, vec![s])),
            None => left_out += 1,
        }
    }
    (groups, left_out)
}

pub(super) fn left_out(n: usize, region: &Region) -> Option<String> {
    let counters = words::count(n as u64, "counter is", "counters are", region);
    (n > 0).then(|| format!("The chart draws two kinds of unit at a time; {counters} listed below but not drawn."))
}

/// "In this window: 2 alerts and 1 restart."
pub(super) fn events(events: &[TimelineEvent], region: &Region) -> String {
    let kinds = [
        (TimelineEventKind::Alert, "alert", "alerts"),
        (TimelineEventKind::Boot, "restart", "restarts"),
        (TimelineEventKind::Network, "network change", "network changes"),
    ];
    let said: Vec<String> = kinds
        .into_iter()
        .filter_map(|(kind, one, many)| {
            let n = events.iter().filter(|e| e.kind == kind).count() as u64;
            (n > 0).then(|| words::count(n, one, many, region))
        })
        .collect();
    if said.is_empty() {
        "No alerts, restarts or network changes in this window.".into()
    } else {
        format!("In this window: {}.", list(&said))
    }
}

/// The instance that an object opens with: all of them together, when the system has such a one.
pub(super) fn first_instance(instances: &[String]) -> Option<&String> {
    instances.iter().find(|i| *i == "_Total").or(instances.first())
}

/// The path of a counter of an open object.
pub(super) fn path(object: &str, instance: Option<&str>, counter: &str) -> Option<String> {
    CounterPath::new(object, instance, counter).ok().map(|p| p.to_string())
}

/// Pins the counter, or takes it off.
///
/// # Errors
/// There is no room, in words.
pub(super) fn pin(kept: &mut CounterSettings, path: &str, on: bool) -> Result<(), String> {
    let is_on = kept.pinned.iter().any(|p| p == path);
    if !on {
        kept.pinned.retain(|p| p != path);
    } else if is_on {
        // Somebody else pinned it already.
    } else if kept.pinned.len() >= MAX_PINNED {
        return Err(format!("You can pin up to {MAX_PINNED} counters. Unpin one first."));
    } else {
        kept.pinned.push(path.to_owned());
    }
    Ok(())
}

/// Keeps these counters as a set. A set of the same name is replaced.
///
/// # Errors
/// The name or the number of counters can't be kept, in words.
pub(super) fn save_set(kept: &mut CounterSettings, name: &str, paths: &[String]) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() || paths.is_empty() {
        return Err("A set needs a name and at least one counter.".into());
    }
    if name.chars().count() > MAX_NAME {
        return Err(format!("The name of a set has up to {MAX_NAME} characters."));
    }
    if paths.len() > MAX_IN_SET {
        return Err(format!("A set holds up to {MAX_IN_SET} counters. Stop charting some first."));
    }
    let set = CounterSet {
        name: name.to_owned(),
        paths: paths.to_vec(),
    };
    match kept.sets.iter().position(|s| s.name == name) {
        Some(n) => kept.sets[n] = set,
        None if kept.sets.len() >= MAX_SETS => return Err(format!("You can keep up to {MAX_SETS} sets. Delete one first.")),
        None => kept.sets.push(set),
    }
    Ok(())
}
