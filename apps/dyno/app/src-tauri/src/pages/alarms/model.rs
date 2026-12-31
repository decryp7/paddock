//! What the page says about alarms and rules, and what the window of a rule makes of what was typed. No window here.

use super::super::words::moment;
use dyno_core::alarms::custom::{CustomAlertRule, CustomMetric, CustomOp, MAX_FOR_SECS};
use dyno_core::alarms::{Alarm, AlarmChange, AlarmState, ChangeKind, Shelf};
use dyno_core::health::Severity;
use dyno_core::time::Timestamp;
use dyno_core::widgets::Metric;
use gpui::number::Region;
use jiff::tz::TimeZone;
use std::ops::RangeInclusive;

/// The time of a sentence: now, and how this person writes it.
pub(super) struct Clock<'a> {
    pub now: Timestamp,
    pub zone: TimeZone,
    pub region: &'a Region,
}

impl Clock<'_> {
    /// The time of day, and the date when it was another day.
    pub fn at(&self, at: Timestamp) -> String {
        moment(at, self.now, &self.zone, self.region)
    }
}

pub(super) fn severity(severity: Severity) -> &'static str {
    match severity {
        Severity::Critical => "Critical",
        Severity::Warning => "Warning",
        Severity::Info => "Info",
    }
}

pub(super) fn state(state: AlarmState) -> &'static str {
    match state {
        AlarmState::Active => "Active",
        AlarmState::Acknowledged => "Acknowledged",
        AlarmState::ClearedUnacknowledged => "Returned, not acknowledged",
        AlarmState::Cleared => "Cleared",
    }
}

/// Nobody has said yet that they saw it.
pub(super) fn waits(alarm: &Alarm) -> bool {
    matches!(alarm.state, AlarmState::Active | AlarmState::ClearedUnacknowledged)
}

/// What else is so with it: "Not known since 14:05 · Shelved until 15:00 · Muted". `short`: for a row, where the time of a shelf has no room.
pub(super) fn also(alarm: &Alarm, short: bool, clock: &Clock) -> String {
    let shelved = alarm.is_shelved(clock.now).then(|| match alarm.shelved {
        Some(Shelf::Until(end)) if !short => format!("Shelved until {}", clock.at(end)),
        Some(Shelf::UntilReboot) if !short => "Shelved until restart".into(),
        _ => "Shelved".into(),
    });
    let not_known = alarm.not_known_since.map(|since| format!("Not known since {}", clock.at(since)));
    let muted = alarm.muted.then(|| "Muted".into());
    let chattering = alarm.chattering.then(|| "Chattering".into());
    let all: Vec<String> = [not_known, shelved, muted, chattering].into_iter().flatten().collect();
    all.join(" · ")
}

pub(super) fn change(change: &AlarmChange) -> &'static str {
    match change.kind {
        ChangeKind::Raised => "Raised",
        ChangeKind::Repeated => "Repeated",
        ChangeKind::Returned => "Returned to normal",
        ChangeKind::NotKnown => "Not known any more",
        ChangeKind::Acknowledged => "Acknowledged",
        ChangeKind::Shelved => "Shelved",
        ChangeKind::Unshelved => "Unshelved",
        ChangeKind::Muted if change.alarm.muted => "Rule muted",
        ChangeKind::Muted => "Rule unmuted",
        ChangeKind::Noted => "Note added",
        ChangeKind::Chattering => "Started chattering",
        ChangeKind::Pruned => "Removed",
    }
}

/// Written in capitals wherever they stand in a rule's name.
const SHORT_FORMS: [&str; 8] = ["cpu", "gpu", "ssd", "ram", "tcp", "udp", "dns", "ip"];

/// The name of a rule for people: "threshold:gpu-load" is "GPU load", "alert:longHighCpu" is "Long high CPU".
pub(super) fn rule(key: &str) -> String {
    let name = key.split_once(':').map_or(key, |(_, name)| name);
    let mut words: Vec<String> = Vec::new();
    let mut begins = true;
    let mut before_was_small = false;
    for c in name.chars() {
        if matches!(c, '-' | '_') || c.is_whitespace() {
            begins = true;
            continue;
        }
        if begins || (c.is_uppercase() && before_was_small) {
            words.push(String::new());
        }
        if let Some(word) = words.last_mut() {
            word.extend(c.to_lowercase());
        }
        (begins, before_was_small) = (false, c.is_lowercase());
    }
    for word in &mut words {
        if SHORT_FORMS.contains(&word.as_str()) {
            *word = word.to_uppercase();
        }
    }
    let name = words.join(" ");
    let mut letters = name.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => key.into(),
    }
}

/// A measured value with its unit, when the reading has one.
pub(super) fn value(value: f64, metric: Option<&Metric>, region: &Region) -> String {
    let digits = usize::from(value.fract() != 0.0);
    let number = region.number(value, digits);
    match metric {
        Some(Metric::Temperature) => format!("{number}\u{a0}°C"),
        Some(
            Metric::CpuTotal
            | Metric::Memory
            | Metric::MemoryPressure
            | Metric::Swap
            | Metric::DiskFree
            | Metric::GpuLoad
            | Metric::Battery,
        ) => format!("{number}\u{a0}%"),
        _ => number,
    }
}

/// A reading that a rule can watch.
pub(super) struct Watched {
    pub metric: CustomMetric,
    pub id: &'static str,
    pub name: &'static str,
    pub unit: &'static str,
    pub about: &'static str,
}

const fn percent(metric: CustomMetric, id: &'static str, name: &'static str, about: &'static str) -> Watched {
    Watched {
        metric,
        id,
        name,
        unit: "%",
        about,
    }
}

/// All of them, in the order of the list.
pub(super) const WATCHED: [Watched; 8] = [
    percent(CustomMetric::CpuTotal, "cpu", "CPU", "The load of the whole processor"),
    percent(CustomMetric::MemoryUsed, "memory", "Memory", "Memory in use"),
    percent(
        CustomMetric::MemoryPressure,
        "pressure",
        "Memory pressure",
        "The system's own judgement: 0 is normal, 50 elevated, 100 critical",
    ),
    percent(CustomMetric::Swap, "swap", "Swap", "Swap or page file in use"),
    percent(
        CustomMetric::DiskFree,
        "disk-free",
        "Free disk space",
        "Free space on the fullest disk. Disks that can be removed don't count",
    ),
    percent(CustomMetric::GpuLoad, "gpu", "GPU", "The load of the graphics processor"),
    Watched {
        metric: CustomMetric::Temperature,
        id: "temperature",
        name: "Temperature",
        unit: "°C",
        about: "The hottest sensor",
    },
    percent(CustomMetric::Battery, "battery", "Battery", "How full the battery is"),
];

pub(super) fn watched(metric: CustomMetric) -> &'static Watched {
    static ALL: [Watched; 8] = WATCHED;
    let at = match metric {
        CustomMetric::CpuTotal => 0,
        CustomMetric::MemoryUsed => 1,
        CustomMetric::MemoryPressure => 2,
        CustomMetric::Swap => 3,
        CustomMetric::DiskFree => 4,
        CustomMetric::GpuLoad => 5,
        CustomMetric::Temperature => 6,
        CustomMetric::Battery => 7,
    };
    &ALL[at]
}

impl Watched {
    /// The limits that make sense.
    fn range(&self) -> RangeInclusive<f64> {
        match self.metric {
            CustomMetric::Temperature => -50.0..=150.0,
            _ => 0.0..=100.0,
        }
    }

    /// So much a click on plus or minus changes the limit.
    fn step(&self) -> f64 {
        match self.metric {
            CustomMetric::Temperature => 1.0,
            _ => 5.0,
        }
    }
}

/// "45 sec", "2 min", "1 min 30 sec".
fn hold(secs: u32) -> String {
    match (secs / 60, secs % 60) {
        (0, s) => format!("{s} sec"),
        (m, 0) => format!("{m} min"),
        (m, s) => format!("{m} min {s} sec"),
    }
}

/// "CPU is above 90 % for 2 min".
pub(super) fn sentence(rule: &CustomAlertRule, region: &Region) -> String {
    let watched = watched(rule.metric);
    let side = match rule.op {
        CustomOp::Above => "above",
        CustomOp::Below => "below",
    };
    let limit = region.number(rule.limit, usize::from(rule.limit.fract() != 0.0));
    let base = format!("{} is {side} {limit}\u{a0}{}", watched.name, watched.unit);
    if rule.for_secs > 0 {
        format!("{base} for {}", hold(rule.for_secs))
    } else {
        base
    }
}

/// The longest name of a rule and the longest id made from one, in characters.
const LONGEST_NAME: usize = 60;
const LONGEST_ID: usize = 40;

/// An id from a rule's name that no other rule has: "gpu-load", "gpu-load-2".
fn own_id(name: &str, taken: &[CustomAlertRule]) -> String {
    let words: Vec<String> = name
        .to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(Into::into)
        .collect();
    let mut id = words.join("-");
    id.truncate(LONGEST_ID);
    let id = match id.trim_end_matches('-') {
        "" => "rule",
        id => id,
    };
    let free = |id: &str| taken.iter().all(|rule| rule.id != id);
    if free(id) {
        return id.into();
    }
    // One more than there are rules: one of these is free.
    let numbered = (2..=taken.len() + 2).map(|n| format!("{id}-{n}"));
    numbered.into_iter().find(|id| free(id)).unwrap_or_else(|| id.into())
}

/// The field that something is wrong with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum At {
    Name,
    Limit,
    Hold,
}

/// A rule while the person writes it: numbers are what stands in the fields.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Draft {
    /// `None`: a new rule.
    pub id: Option<String>,
    pub name: String,
    pub metric: CustomMetric,
    pub op: CustomOp,
    pub limit: String,
    pub hold: String,
    /// The hold is in minutes, not in seconds.
    pub minutes: bool,
    pub severity: Severity,
    pub enabled: bool,
}

impl Draft {
    /// What a new rule begins with.
    pub fn new() -> Self {
        Self {
            id: None,
            name: String::new(),
            metric: CustomMetric::CpuTotal,
            op: CustomOp::Above,
            limit: "90".into(),
            hold: "2".into(),
            minutes: true,
            severity: Severity::Warning,
            enabled: true,
        }
    }

    pub fn of(rule: &CustomAlertRule) -> Self {
        let minutes = rule.for_secs > 0 && rule.for_secs.is_multiple_of(60);
        Self {
            id: Some(rule.id.clone()),
            name: rule.name.clone(),
            metric: rule.metric,
            op: rule.op,
            limit: rule.limit.to_string(),
            hold: (if minutes { rule.for_secs / 60 } else { rule.for_secs }).to_string(),
            minutes,
            severity: rule.severity,
            enabled: rule.enabled,
        }
    }

    fn secs(&self) -> Option<u32> {
        let secs = number(&self.hold)? * if self.minutes { 60.0 } else { 1.0 };
        // 100 seconds are 1.6667 minutes, and are to be 100 seconds again.
        let whole = secs.round();
        let near = if self.minutes { 0.01 } else { 0.0 };
        let good = (secs - whole).abs() <= near && (0.0..=f64::from(MAX_FOR_SECS)).contains(&whole);
        good.then_some(whole as u32)
    }

    /// The same time in the other unit. What is no time stays as it was typed.
    pub fn counts_in(&mut self, minutes: bool) {
        let secs = self.secs().filter(|_| self.minutes != minutes);
        self.minutes = minutes;
        if let Some(secs) = secs {
            self.hold = if minutes {
                let text = format!("{:.4}", f64::from(secs) / 60.0);
                text.trim_end_matches('0').trim_end_matches('.').into()
            } else {
                secs.to_string()
            };
        }
    }

    /// The limit one step up or down, inside what makes sense.
    pub fn steps(&mut self, up: bool) {
        let watched = watched(self.metric);
        let (least, most) = watched.range().into_inner();
        let step = if up { watched.step() } else { -watched.step() };
        let now = number(&self.limit).unwrap_or(0.0);
        self.limit = (now + step).clamp(least, most).to_string();
    }

    /// The rule, or what is wrong and where. `taken`: the rules that there are.
    pub fn rule(&self, taken: &[CustomAlertRule]) -> Result<CustomAlertRule, (At, String)> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err((At::Name, "Give the rule a name.".into()));
        }
        let long = name.chars().count();
        if long > LONGEST_NAME {
            return Err((At::Name, format!("The name has {long} characters. It can have {LONGEST_NAME}.")));
        }
        let watched = watched(self.metric);
        let (least, most) = watched.range().into_inner();
        let limit = number(&self.limit).filter(|limit| watched.range().contains(limit));
        let limit = limit.ok_or_else(|| (At::Limit, format!("Write a number from {least} to {most}.")))?;
        let for_secs = self
            .secs()
            .ok_or_else(|| (At::Hold, "Write whole seconds, from 0 to 60 minutes.".to_string()))?;
        Ok(CustomAlertRule {
            id: self.id.clone().unwrap_or_else(|| own_id(name, taken)),
            name: name.into(),
            metric: self.metric,
            op: self.op,
            limit,
            for_secs,
            severity: self.severity,
            enabled: self.enabled,
        })
    }
}

/// A number as a person types it: a comma counts as the point.
fn number(text: &str) -> Option<f64> {
    let text = text.trim().replace(',', ".");
    // "inf", "nan" and "1e9" are numbers for the computer only.
    let plain = text.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+'));
    // conformance: dropped-error — it is no number, and the window says so
    plain.then(|| text.parse().ok()).flatten()
}

/// What is wrong with a note, before it is sent.
pub(super) fn wrong_note(text: &str) -> Option<String> {
    let long = text.trim().chars().count();
    let most = dyno_core::alarms::MAX_TEXT;
    (long > most).then(|| format!("The note has {long} characters. It can have {most}."))
}
