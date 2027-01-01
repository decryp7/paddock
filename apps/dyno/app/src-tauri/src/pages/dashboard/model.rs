//! How each widget stands, from what is known, in the words that it shows. The engine has decided everything before.

use super::facts::{measures, Known, Topic};
use crate::data::{all, Shows, Standing};
use crate::pages::cores::{self, Cores};
use crate::pages::words::{self, Short};
use dyno_core::activity::{ActivityEntry, ActivityKind};
use dyno_core::alerts::{Alert, AlertKind};
use dyno_core::anomaly::AnomalyKind;
use dyno_core::baseline::{BaselineItem, BaselineOverview, Learning, State, Strength};
use dyno_core::counters::{CounterReading, CounterUnit};
use dyno_core::diagnosis::Cause;
use dyno_core::forecast::{DiskTrend, Forecast};
use dyno_core::grouping::AppGroup;
use dyno_core::health::{Grade, HealthReport, NotCheckedKind, Severity};
use dyno_core::history::HistoryRange;
use dyno_core::metrics::{PowerSource, Reading};
use dyno_core::protocol::{History, LiveUpdate, TimelineEventKind};
use dyno_core::read_via::ReadVia;
use dyno_core::report::WeeklyReport;
use dyno_core::widgets::dashboard::ValueTone;
use dyno_core::widgets::reading::{read_metric, MetricReading};
use dyno_core::widgets::{DashboardKind, DashboardWidget, Metric};
use gpui::chart::Scale;
use gpui::component::IconName;
use gpui::number::{Region, Thousand};
use gpui::SharedString;
use jiff::tz::TimeZone;
use jiff::Timestamp;
use paddock_desktop::state::Trouble;
use paddock_widgets::{Progress, WidgetAction, WidgetState};
use std::cmp::Reverse;
use std::rc::Rc;

/// The parts of a small line.
pub(super) const PARTS: usize = 60;
/// The minute behind the processor's own small line.
const PROCESSOR: i64 = 300_000;
/// So many apps are ranked.
const APPS: usize = 5;
const CONSUMERS: usize = 6;
/// The costliest reasons of the score that a widget names.
const REASONS: usize = 3;
/// The most values that the card above the widgets names.
const UNUSUAL: usize = 4;
/// So many events are asked for of each kind.
pub(super) const EVENTS: u32 = 200;

/// How a value or a message is meant. It never stands alone: its word is beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tone {
    Good,
    Quiet,
    Info,
    Warning,
    Danger,
}

/// A button of a widget's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Act {
    /// Asks again, or makes a new connection when nobody can be asked.
    Ask(&'static [Topic]),
}

pub(super) type Stands = Option<WidgetState<Shown, Act>>;

/// What a widget shows when it has its value.
#[derive(Clone)]
pub(super) enum Shown {
    Number(Number),
    /// With its last minutes, their range, and how long they are.
    Graph(Number, Vec<Option<f64>>, Scale, i64),
    Bars(Number),
    Ring(Number),
    Heat(Heat),
    Apps(Vec<App>),
    Anomalies(Vec<Entry>),
    Health(Box<Score>),
    Cpu(Box<Processor>),
    Diagnosis(Option<Rc<Verdict>>, Vec<(&'static str, String)>),
    Events(Rc<Vec<Entry>>, bool),
    /// The history itself is drawn from its own state, so that the buttons for its range are there also while it waits.
    History,
    /// The apps of now. `None`: those of the history.
    Consumers(Option<Vec<App>>, &'static str),
    Trend,
    /// Who read it, or why only another program could. `None`: there is nothing more to show.
    Via(Option<Box<Shown>>, ReadVia),
    /// The last value, and why there is no newer one.
    Old(Box<Shown>, SharedString, &'static [Topic]),
}

/// One value.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Number {
    /// What it measures.
    pub name: String,
    pub text: String,
    pub unit: String,
    /// More about it in one word, such as how the battery is used.
    pub more: Option<&'static str>,
    /// How much of its scale it is, from 0 to 1.
    pub part: Option<f64>,
    pub tone: Option<(Tone, &'static str)>,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Heat {
    /// The load of each core, and what is said of it.
    pub cores: Vec<(f64, String)>,
    pub line: String,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct App {
    pub name: String,
    /// `None`: it was not read.
    pub value: Option<f64>,
    pub says: String,
    /// What stands beside the pointer too.
    pub more: Option<String>,
}

/// Something that has happened, or that was found.
#[derive(Clone)]
pub(super) struct Entry {
    pub icon: IconName,
    pub tone: Tone,
    pub title: String,
    pub detail: String,
    /// The kind of a finding.
    pub kind: Option<&'static str>,
    pub at: i64,
    pub ago: String,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Score {
    pub score: u32,
    pub grade: &'static str,
    pub tone: Tone,
    /// What the ring says to somebody who doesn't see it.
    pub said: String,
    pub trend: Option<String>,
    pub reasons: Vec<Reason>,
    /// Why there are none.
    pub calm: Option<(Tone, &'static str)>,
    /// What could not be checked, and why.
    pub gaps: Vec<(String, String)>,
    pub cover: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Reason {
    pub tone: Tone,
    pub severity: &'static str,
    pub title: String,
    pub detail: String,
    /// The points that it costs, short and as a sentence.
    pub costs: Option<(String, String)>,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Processor {
    pub load: Number,
    pub line: Vec<Option<f64>>,
    /// `None`: the system doesn't tell the load of each core.
    pub heat: Option<Heat>,
    pub kinds: Vec<Cores>,
    pub speed: Short,
    pub each: bool,
}

pub(super) struct Verdict {
    /// When it was looked at.
    pub checked: String,
    pub headline: String,
    pub cause: Option<Cause>,
    pub others: Vec<Cause>,
    pub all: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Drive {
    pub tone: Tone,
    pub forecast: String,
    pub free: String,
}

/// The ranges with their short and their long names.
pub(super) const RANGES: [(HistoryRange, &str, &str); 4] = [
    (HistoryRange::Hour, "1 h", "the last hour"),
    (HistoryRange::Day, "24 h", "the last 24 hours"),
    (HistoryRange::Week, "7 d", "the last 7 days"),
    (HistoryRange::Month, "30 d", "the last 30 days"),
];

/// The title of a widget: that of its value, where it shows one.
pub(super) fn title(widget: &DashboardWidget, usual: &str) -> String {
    if measures(widget.kind) {
        return match &widget.metric {
            Metric::PerfCounter(path) => path
                .parse::<dyno_core::counters::CounterPath>()
                .map_or_else(|_| path.clone(), counter_name),
            Metric::Process(name) => name.clone(),
            metric => metric.title(),
        };
    }
    match (widget.kind, by_memory(&widget.metric)) {
        (DashboardKind::TopProcesses, true) => format!("{usual} by memory"),
        (DashboardKind::TopProcesses, false) => format!("{usual} by CPU"),
        _ => usual.to_owned(),
    }
}

fn counter_name(path: dyno_core::counters::CounterPath) -> String {
    match path.instance() {
        Some(instance) => format!("{} ({instance})", path.counter()),
        None => path.counter().to_owned(),
    }
}

/// An app is ranked by one of two values; the engine tells no other of it.
pub(super) fn by_memory(metric: &Metric) -> bool {
    *metric == Metric::Memory
}

/// How this widget stands. `None`: nothing is known yet.
pub(super) fn state(widget: &DashboardWidget, known: &Known, standing: &Standing, zone: &TimeZone, region: &Region) -> Stands {
    // Without a reading the page says why, in the place of all widgets.
    let (update, old) = match all(&known.now).shows(standing) {
        Shows::Now(update) => (update, None),
        Shows::Then(update, at) | Shows::Renews(update, at) | Shows::Old(update, at, _) => (update, Some(at)),
        Shows::Unasked | Shows::Waiting | Shows::Unknown(_) | Shows::Earlier(..) => return None,
    };
    // What comes from the readings.
    let ready = |value| Some(ready(value, known, old));
    match widget.kind {
        kind if measures(kind) => match &widget.metric {
            Metric::PerfCounter(path) => counter(widget, path, known, standing, region),
            _ => measured(widget, update, known, region).map_or_else(|why| Some(why.into()), ready),
        },
        DashboardKind::Heatmap => match heat(&update.system.cpu.per_core, region) {
            Some(heat) => ready(Shown::Heat(heat)),
            None => Some(empty("Not available on this computer", "The system does not tell the load of each core.").into()),
        },
        DashboardKind::TopProcesses => ready(Shown::Apps(busiest(update, by_memory(&widget.metric), APPS, region))),
        DashboardKind::Issues => answered(all(&known.anomalies).shows(standing), known, &[Topic::Anomalies], |found| {
            if found.is_empty() {
                return Err(calm(
                    "Nothing unusual found",
                    "Dyno looks for memory that only grows, spikes that come back and apps that restart.",
                ));
            }
            Ok(Shown::Anomalies(
                found
                    .iter()
                    .map(|a| Entry {
                        icon: match a.kind {
                            AnomalyKind::MemoryGrowth => IconName::MemoryStick,
                            AnomalyKind::PeriodicSpike => IconName::Cpu,
                            AnomalyKind::RestartLoop => IconName::RefreshCw,
                        },
                        tone: Tone::Warning,
                        title: a.title.clone(),
                        detail: a.explanation.clone(),
                        kind: Some(match a.kind {
                            AnomalyKind::MemoryGrowth => "Memory growth",
                            AnomalyKind::PeriodicSpike => "Periodic spikes",
                            AnomalyKind::RestartLoop => "Restart loop",
                        }),
                        at: a.since.millis(),
                        ago: words::ago(a.since, update.system.at),
                    })
                    .collect(),
            ))
        }),
        DashboardKind::Health => answered(all(&known.health).shows(standing), known, &[Topic::Health, Topic::Week], |report| {
            let week = all(&known.week).shows(standing).map(|v| &**v);
            Ok(Shown::Health(Box::new(score(report, week, update.system.at, region, REASONS))))
        }),
        DashboardKind::Cpu => {
            let cpu = &update.system.cpu;
            let speed = |mhz| if mhz == 0 { None } else { Some(words::frequency(mhz, region)) };
            let speeds = [
                speed(cpu.frequency_mhz),
                speed(cpu.base_frequency_mhz).map(|base| format!("base {base}")),
            ];
            let speeds: Vec<_> = speeds.into_iter().flatten().collect();
            ready(Shown::Cpu(Box::new(Processor {
                load: number(read_metric(&Metric::CpuTotal, update, &widget.thresholds), "CPU".into(), region),
                line: known.line(&Metric::CpuTotal, PROCESSOR, PARTS),
                heat: heat(&cpu.per_core, region),
                kinds: cores::kinds(&cpu.core_kinds, cpu.per_core.len()),
                speed: Short::or((!speeds.is_empty()).then(|| speeds.join(", ")), "The system did not give it."),
                each: known.chosen.each_core,
            })))
        }
        DashboardKind::Diagnosis => diagnosis(known, standing, (update, old), zone, region),
        DashboardKind::Events => events(known, standing, update),
        DashboardKind::History => ready(Shown::History),
        DashboardKind::Consumers => {
            let now = known.chosen.busiest_now.then(|| busiest(update, false, CONSUMERS, region));
            ready(Shown::Consumers(now, range_of(known)))
        }
        DashboardKind::DiskTrend => ready(Shown::Trend),
        // They measure a value, and the first line has them.
        DashboardKind::Graph | DashboardKind::BigNumber | DashboardKind::Bars | DashboardKind::Ring => None,
    }
}

fn ready(value: Shown, known: &Known, old: Option<Timestamp>) -> WidgetState<Shown, Act> {
    let old = old.map(Timestamp::as_millisecond);
    WidgetState::Ready {
        value,
        as_of: old.unwrap_or(known.time()),
        stale_since: old,
    }
}

/// The short name of the range that the person chose.
fn range_of(known: &Known) -> &'static str {
    let chosen = RANGES.iter().find(|(range, ..)| *range == known.chosen.range);
    chosen.map_or("", |(_, short, _)| short)
}

/// Why a widget has nothing to show.
struct Nothing {
    title: &'static str,
    detail: String,
    /// It is good so.
    calm: bool,
}

fn empty(title: &'static str, detail: impl Into<String>) -> Nothing {
    Nothing {
        title,
        detail: detail.into(),
        calm: false,
    }
}

fn calm(title: &'static str, detail: &str) -> Nothing {
    Nothing {
        title,
        detail: detail.into(),
        calm: true,
    }
}

impl From<Nothing> for WidgetState<Shown, Act> {
    fn from(why: Nothing) -> Self {
        Self::Empty {
            title: why.title.into(),
            detail: why.detail,
            next: None,
            calm: why.calm,
        }
    }
}

fn failed(why: &Trouble, topics: &'static [Topic]) -> WidgetState<Shown, Act> {
    let (Trouble::Failed(words) | Trouble::Away(words) | Trouble::Never(words)) = why;
    WidgetState::Error {
        title: words.to_string(),
        cause: None,
        // Where the computer doesn't have it, asking again brings the same.
        next: (!matches!(why, Trouble::Never(_))).then(|| WidgetAction {
            label: "Try again".into(),
            action: Act::Ask(topics),
        }),
    }
}

/// A widget that shows an answer of the engine: an old one stays, with the reason. One without anything in it doesn't: "nothing found" would
/// be taken for what is so now.
fn answered<T>(shows: Shows<T>, known: &Known, topics: &'static [Topic], show: impl FnOnce(T) -> Result<Shown, Nothing>) -> Stands {
    Some(match shows {
        Shows::Unasked | Shows::Waiting => return None,
        Shows::Unknown(why) => failed(&why, topics),
        Shows::Now(value) => show(value).map_or_else(Into::into, |value| ready(value, known, None)),
        // Nobody knows whether there is still nothing: the newer answer says so.
        Shows::Then(value, at) | Shows::Renews(value, at) => return show(value).ok().map(|value| ready(value, known, Some(at))),
        // No widget has a question that can be chosen.
        Shows::Earlier(..) => return None,
        Shows::Old(value, at, why) => match show(value) {
            Ok(value) => ready(is_old(value, &why, topics), known, Some(at)),
            Err(_) => failed(&why, topics),
        },
    })
}

/// The reason beside the value. That the agent is away stands above the whole page.
fn is_old(value: Shown, why: &Trouble, topics: &'static [Topic]) -> Shown {
    match why {
        Trouble::Away(_) => value,
        Trouble::Failed(why) | Trouble::Never(why) => Shown::Old(Box::new(value), why.clone(), topics),
    }
}

/// The value in the form of its widget.
fn formed(widget: &DashboardWidget, number: Number, unit: Option<CounterUnit>, known: &Known) -> Shown {
    match widget.kind {
        DashboardKind::Graph => {
            let millis = i64::from(widget.options.range_secs) * 1000;
            let line = known.line(&widget.metric, millis, PARTS);
            Shown::Graph(number, line, scale(&widget.metric, unit), millis)
        }
        DashboardKind::Bars => Shown::Bars(number),
        DashboardKind::Ring => Shown::Ring(number),
        _ => Shown::Number(number),
    }
}

/// A widget with one value of the readings.
fn measured(widget: &DashboardWidget, update: &LiveUpdate, known: &Known, region: &Region) -> Result<Shown, Nothing> {
    let reading = read_metric(&widget.metric, update, &widget.thresholds);
    let via = (widget.metric == Metric::Temperature).then_some(&update.via.temperatures);
    let via = via.filter(|via| **via != ReadVia::Local);
    let value = match &reading.reason {
        Some(why) if via.is_none() => return Err(empty("Not available on this computer", why)),
        Some(_) => None,
        None => {
            let mut number = number(reading, title(widget, ""), region);
            number.more = power(widget, update);
            Some(formed(widget, number, None, known))
        }
    };
    Ok(match (value, via) {
        (value, Some(via)) => Shown::Via(value.map(Box::new), via.clone()),
        (Some(value), None) => value,
        (None, None) => return Err(empty("No reading", "")),
    })
}

/// How the battery is used.
fn power(widget: &DashboardWidget, update: &LiveUpdate) -> Option<&'static str> {
    let battery = update.system.battery().ok().filter(|_| widget.metric == Metric::Battery)?;
    if battery.missing.is_some() {
        return Some("Not all batteries could be read");
    }
    Some(match battery.source {
        PowerSource::Battery => "On battery",
        PowerSource::Ac if battery.charge >= 99.5 => "Full",
        // Whether it charges isn't told.
        PowerSource::Ac => "Plugged in",
        PowerSource::NotKnown => "Not known if plugged in",
    })
}

/// A widget with a counter of Windows.
fn counter(widget: &DashboardWidget, path: &str, known: &Known, standing: &Standing, region: &Region) -> Stands {
    let find = |readings: &Vec<CounterReading>| readings.iter().position(|r| r.path == path);
    let shows = all(&known.counters).shows(standing);
    // It was put on the dashboard after the last answer.
    if shows.clone().however_old().is_some_and(|r| find(r).is_none()) {
        return None;
    }
    answered(shows, known, &[Topic::Counters], |readings| {
        let reading = find(readings).map(|n| &readings[n]);
        let number = reading.ok_or_else(String::new).and_then(|r| counted(r, title(widget, ""), region));
        let number = number.map_err(|why| empty("No reading", why))?;
        Ok(formed(widget, number, reading.map(|r| r.unit), known))
    })
}

/// The number as the engine rounded it, in the signs of the region.
fn number(reading: MetricReading, name: String, region: &Region) -> Number {
    let digits = reading.text.split_once('.').map_or(0, |(_, after)| after.len());
    // A word, such as "Normal", stays as it is.
    let text = reading
        .text
        .parse::<f64>()
        .map_or(reading.text.clone(), |v| region.number(v, digits));
    let is_word = reading.unit.is_empty();
    Number {
        name,
        text,
        unit: reading.unit,
        more: None,
        part: reading
            .percent
            .map(f64::from)
            .or(reading.value.filter(|_| is_word))
            .map(|v| v / 100.0),
        tone: warns(reading.tone),
    }
}

fn warns(tone: ValueTone) -> Option<(Tone, &'static str)> {
    match tone {
        ValueTone::Ok => None,
        ValueTone::Warn => Some((Tone::Warning, "Warning")),
        ValueTone::Bad => Some((Tone::Danger, "Critical")),
    }
}

/// The value of a counter, or why there is none.
fn counted(reading: &CounterReading, name: String, region: &Region) -> Result<Number, String> {
    let Some(value) = reading.value.value().copied().filter(|v| v.is_finite()) else {
        let why = reading.value.unavailable_reason().unwrap_or("The counter gave no number.");
        return Err(why.into());
    };
    let digits = if value == value.trunc() { 0 } else { 1 };
    let sized = |after: &str| {
        let size = region.size(value.max(0.0) as u64, Thousand::Storage);
        let (number, unit) = size.split_once('\u{a0}').unwrap_or((&size, ""));
        (number.to_owned(), format!("{unit}{after}"))
    };
    let plain = |unit: &str| (region.number(value, digits), unit.to_owned());
    let (text, unit) = match reading.unit {
        CounterUnit::Percent => plain("%"),
        CounterUnit::Bytes => sized(""),
        CounterUnit::BytesPerSec => sized("/s"),
        CounterUnit::PerSec => plain("per second"),
        CounterUnit::Milliseconds => plain("ms"),
        CounterUnit::Seconds => plain("s"),
        CounterUnit::Count | CounterUnit::Number => plain(""),
    };
    Ok(Number {
        name,
        text,
        unit,
        more: None,
        part: reading.percent.map(|p| f64::from(p) / 100.0),
        tone: warns(reading.tone),
    })
}

/// The height of a small line. What hardly moves is shown close, and a load from nothing to all.
fn scale(metric: &Metric, unit: Option<CounterUnit>) -> Scale {
    match metric {
        Metric::Memory | Metric::GpuLoad => Scale::Around { least: 10.0, most: 100.0 },
        Metric::Temperature => Scale::Around { least: 20.0, most: 110.0 },
        _ if metric.is_percent() || *metric == Metric::CpuPerCore || unit == Some(CounterUnit::Percent) => Scale::Zero(Some(100.0)),
        _ => Scale::Zero(None),
    }
}

/// The load of each core. `None`: the system doesn't tell it.
fn heat(per_core: &[f32], region: &Region) -> Option<Heat> {
    let says = |(n, load): (usize, &f32)| {
        let load = f64::from(*load);
        (load, format!("Core {}: {}", n + 1, words::percent(load, region)))
    };
    let most = per_core.iter().copied().reduce(f32::max)?;
    Some(Heat {
        cores: per_core.iter().enumerate().map(says).collect(),
        line: format!(
            "{}, busiest {}",
            words::count(per_core.len() as u64, "core", "cores", region),
            words::percent(most.into(), region)
        ),
    })
}

fn busiest(update: &LiveUpdate, memory: bool, most: usize, region: &Region) -> Vec<App> {
    let app = |g: &AppGroup| {
        let (value, says, why) = if memory {
            let bytes = g.memory.value().copied();
            (bytes.map(|b| b as f64), bytes.map(|b| words::memory(b, region)), g.memory.reason())
        } else {
            let load = g.cpu.value().map(|v| f64::from(*v));
            (load, load.map(|v| words::percent(v, region)), g.cpu.reason())
        };
        App {
            name: g.name.clone(),
            value,
            says: says.unwrap_or_else(|| why.map_or(words::NOTHING, words::why).into()),
            more: None,
        }
    };
    let groups = if memory { &update.top_memory } else { &update.top_cpu };
    groups.iter().take(most).map(app).collect()
}

fn severity(severity: Severity) -> (Tone, &'static str) {
    let tone = match severity {
        Severity::Info => Tone::Info,
        Severity::Warning => Tone::Warning,
        Severity::Critical => Tone::Danger,
    };
    (tone, words::severity(severity))
}

pub(super) fn grade(grade: Grade) -> (Tone, &'static str) {
    match grade {
        Grade::Good => (Tone::Good, "Good"),
        Grade::Fair => (Tone::Warning, "Fair"),
        Grade::Poor => (Tone::Danger, "Poor"),
    }
}

/// The first letter stays, all others are small: a name in the middle of a sentence.
fn within(names: impl IntoIterator<Item = String>) -> Vec<String> {
    let small = |(n, name): (usize, String)| if n == 0 { name } else { name.to_lowercase() };
    names.into_iter().enumerate().map(small).collect()
}

/// The number with its reasons: each active alarm, and so many of those that cost the most.
pub(crate) fn score(
    report: &HealthReport,
    week: Shows<&WeeklyReport>,
    now: dyno_core::time::Timestamp,
    region: &Region,
    most: usize,
) -> Score {
    let (tone, word) = grade(report.grade);
    let points = |n: u32| words::count(n.into(), "point", "points", region);
    let reason = |r: &dyno_core::health::HealthReason| {
        let (tone, severity) = severity(r.severity);
        Reason {
            tone,
            severity,
            title: r.title.clone(),
            detail: match r.since {
                Some(since) => format!("Active alarm since {}. {}", words::ago(since, now), r.detail),
                None => r.detail.clone(),
            },
            costs: r
                .since
                .is_none()
                .then(|| (words::signed(-i64::from(r.impact)), format!("Costs {}", points(r.impact)))),
        }
    };
    // Each active alarm, then what costs the most.
    let alarms = report.reasons.iter().filter(|r| r.since.is_some());
    let mut costs: Vec<_> = report.reasons.iter().filter(|r| r.since.is_none()).collect();
    costs.sort_by_key(|r| Reverse(r.impact));
    let reasons: Vec<_> = alarms.chain(costs.into_iter().take(most)).map(reason).collect();
    let here = |n: &&dyno_core::health::NotChecked| n.kind == NotCheckedKind::NotReadHere;
    let gaps: Vec<_> = report.not_checked.iter().filter(|n| !here(n)).collect();
    let never: Vec<_> = report
        .not_checked
        .iter()
        .filter(here)
        .flat_map(|n| &n.what)
        .map(|w| w.to_lowercase())
        .collect();
    let missed: usize = gaps.iter().map(|g| g.what.len()).sum();
    let missing = match missed {
        0 => String::new(),
        n => format!(", {} not checked", words::count(n as u64, "fact", "facts", region)),
    };
    let not_known = |why: &str| format!("The change since last week is not known: {}", why.trim_end_matches('.'));
    let change = match week {
        // From the number that stands here to the one of last week, so that the two belong together whenever each was asked for.
        Shows::Now(week) | Shows::Then(week, _) | Shows::Renews(week, _) => Some(match (&week.score, &week.score_change) {
            (Reading::Available(then), Reading::Available(change)) => {
                let before = i64::from(*then) - i64::from(*change);
                format!("{} vs last week", words::signed(i64::from(report.score) - before))
            }
            (Reading::Unavailable(why), _) | (_, Reading::Unavailable(why)) => not_known(why),
        }),
        Shows::Unknown(Trouble::Failed(why)) | Shows::Old(_, _, Trouble::Failed(why)) => Some(not_known(&why)),
        Shows::Unasked | Shows::Waiting | Shows::Unknown(_) | Shows::Old(..) | Shows::Earlier(..) => None,
    };
    let held = report.capped_by.map(|by| {
        let by = severity_word(by).to_lowercase();
        format!(
            "Held at {} by an active {by} alarm. Performance alone: {}.",
            word.to_lowercase(),
            report.performance_score
        )
    });
    let trend: Vec<_> = change.into_iter().chain(held).collect();
    Score {
        score: report.score,
        grade: word,
        tone,
        said: format!("Health score {} of 100, {word}{missing}", report.score),
        trend: (!trend.is_empty()).then(|| trend.join(". ")),
        calm: reasons.is_empty().then_some(match gaps.is_empty() {
            true => (Tone::Good, "Nothing needs your attention."),
            false => (Tone::Info, "Nothing found in what Dyno could check."),
        }),
        reasons,
        gaps: gaps.iter().map(|g| (words::list(&within(g.what.clone())), g.why.clone())).collect(),
        cover: (!never.is_empty()).then(|| format!("Dyno does not check {} on this system.", words::list(&never))),
    }
}

fn severity_word(of: Severity) -> &'static str {
    severity(of).1
}

fn diagnosis(
    known: &Known,
    standing: &Standing,
    (update, old): (&LiveUpdate, Option<Timestamp>),
    zone: &TimeZone,
    region: &Region,
) -> Stands {
    let system = &update.system;
    let busiest = update.top_cpu.first().map_or(words::NOTHING.into(), |g| g.name.clone());
    let figures = vec![
        ("CPU", words::percent(system.cpu.total.round().into(), region)),
        ("Memory", words::percent(system.memory_percent().round().into(), region)),
        (
            "Disk, read and write",
            words::rate_if_known(system.disk_io.rates.value().map(|r| r.both()), region),
        ),
        ("Busiest app", busiest),
    ];
    let shows = all(&known.diagnosis).shows(standing).map(|d| {
        Some(Rc::new(Verdict {
            checked: format!("Checked at {}", words::moment(d.at, system.at, zone, region)),
            headline: d.headline.clone(),
            cause: d.causes.first().cloned(),
            others: d.causes.iter().skip(1).cloned().collect(),
            all: known.chosen.other_causes,
        }))
    });
    if known.is_asking(Topic::Diagnosis) {
        let last = shows.however_old().flatten();
        return Some(WidgetState::Working {
            title: "Looking for what slows the computer".into(),
            phase: String::new(),
            progress: Progress::Unknown,
            last: last.map(|verdict| Shown::Diagnosis(Some(verdict), figures)),
            cancel: None,
        });
    }
    // Nobody asked: the widget says what a check does.
    if matches!(shows, Shows::Unasked | Shows::Waiting | Shows::Unknown(Trouble::Away(_))) {
        return Some(ready(Shown::Diagnosis(None, figures), known, old));
    }
    match shows {
        // It says itself when it was checked.
        Shows::Then(verdict, _) => Some(ready(Shown::Diagnosis(verdict, figures), known, old)),
        shows => answered(shows, known, &[Topic::Diagnosis], |verdict| Ok(Shown::Diagnosis(verdict, figures))),
    }
}

fn events(known: &Known, standing: &Standing, update: &LiveUpdate) -> Stands {
    let both = all((&known.activities, &known.alerts)).shows(standing);
    answered(both, known, &[Topic::Activities, Topic::Alerts], |(activities, alerts)| {
        happens(activities, alerts, update)
    })
}

fn happens(activities: &[ActivityEntry], alerts: &[Alert], update: &LiveUpdate) -> Result<Shown, Nothing> {
    let entry = |at: dyno_core::time::Timestamp, icon, tone, title: &str, detail: &str| Entry {
        icon,
        tone,
        title: title.into(),
        detail: detail.into(),
        kind: None,
        at: at.millis(),
        ago: words::ago(at, update.system.at),
    };
    let done = activities.iter().map(|a| {
        let (icon, tone) = match a.kind {
            ActivityKind::Alert => (IconName::Bell, Tone::Warning),
            ActivityKind::System => (IconName::Info, Tone::Quiet),
        };
        entry(a.at, icon, tone, &a.title, &a.detail)
    });
    let warned = alerts.iter().map(|a| {
        let icon = match a.kind {
            AlertKind::LowDisk => IconName::HardDrive,
            AlertKind::Overheating => IconName::Sun,
            AlertKind::MemoryPressure => IconName::MemoryStick,
            AlertKind::CrashLoop => IconName::RefreshCw,
            AlertKind::LongHighCpu => IconName::Cpu,
        };
        entry(a.at, icon, severity(a.severity).0, &a.title, &a.detail)
    });
    let mut all: Vec<_> = done.chain(warned).collect();
    all.sort_by_key(|e| Reverse(e.at));
    if all.is_empty() {
        let detail = "Alerts and notes from Dyno itself show up here.";
        return Err(empty("Nothing has happened yet", detail));
    }
    let full = |n: usize| n >= EVENTS as usize;
    Ok(Shown::Events(Rc::new(all), full(activities.len()) || full(alerts.len())))
}

/// The restarts in the range of a history. Its own list holds later and earlier ones too.
pub(super) fn restarts(history: &History) -> impl Iterator<Item = i64> + '_ {
    let within = history.from.millis()..=history.to.millis();
    history.boots.iter().map(|b| b.at.millis()).filter(move |at| within.contains(at))
}

/// What the marks of the history are, in words.
pub(super) fn happened(history: &History, region: &Region) -> String {
    let count = |n: usize, one, many| (n > 0).then(|| words::count(n as u64, one, many, region));
    let of = |kind| history.events.iter().filter(|e| e.kind == kind).count();
    let all = [
        count(of(TimelineEventKind::Alert), "alert", "alerts"),
        count(restarts(history).count(), "restart", "restarts"),
        count(of(TimelineEventKind::Network), "network change", "network changes"),
    ];
    let all: Vec<_> = all.into_iter().flatten().collect();
    match all.as_slice() {
        [] => "No alerts, restarts or network changes in this range.".into(),
        all => format!("{} in this range.", words::list(all)),
    }
}

/// The apps that needed the most in a history.
pub(super) fn consumers(history: &History, region: &Region) -> Vec<App> {
    let app = |c: &dyno_core::history::Consumer| App {
        name: c.app.clone(),
        value: Some(c.cpu_avg.into()),
        says: words::percent(c.cpu_avg.into(), region),
        more: Some(format!("{} of memory", words::memory(c.memory_avg, region))),
    };
    history.top_consumers.iter().take(CONSUMERS).map(app).collect()
}

/// The drive that the person chose, or the first one while that isn't there.
pub(super) fn chosen_drive<'a>(history: &'a History, chosen: Option<&str>) -> Option<&'a DiskTrend> {
    let trends = &history.disk_trends;
    trends.iter().find(|t| Some(t.disk.as_str()) == chosen).or(trends.first())
}

pub(super) fn drive(trend: &DiskTrend, region: &Region) -> Drive {
    let size = |bytes| region.size(bytes, Thousand::Storage);
    let tone = match trend.forecast {
        Forecast::FullInDays(_) => Tone::Warning,
        Forecast::NotFilling => Tone::Good,
        Forecast::NotEnoughData => Tone::Quiet,
    };
    Drive {
        tone,
        forecast: words::forecast(trend.forecast, region),
        free: match trend.points.last() {
            Some(point) => format!("{} free of {}", size(point.free), size(trend.total)),
            None => format!("Free space not known, of {}", size(trend.total)),
        },
    }
}

/// The card above the widgets: whether what is measured now is usual.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Usual {
    /// One quiet line.
    Line(String),
    Unusual(Vec<Unusual>),
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Unusual {
    pub title: String,
    pub more: String,
    pub why: String,
    pub strong: bool,
}

/// Whether what is measured is usual, or since when that isn't known. `None`: there is nothing to say, also while the agent is away: that
/// stands above the page.
pub(super) fn is_usual(shows: Shows<&BaselineOverview>, zone: &TimeZone, region: &Region) -> Option<Usual> {
    match shows {
        Shows::Now(overview) => usual(overview, zone, region),
        Shows::Old(_, at, Trouble::Failed(why) | Trouble::Never(why)) => {
            let at = region.date_time(at.to_zoned(zone.clone()).datetime());
            Some(Usual::Line(format!("Whether this is usual is not known since {at}: {why}")))
        }
        Shows::Unknown(Trouble::Failed(why) | Trouble::Never(why)) => {
            Some(Usual::Line(format!("Whether this is usual is not known: {why}")))
        }
        // The newer answer is about to say it.
        Shows::Then(..) | Shows::Renews(..) | Shows::Earlier(..) => None,
        Shows::Unasked | Shows::Waiting | Shows::Unknown(Trouble::Away(_)) | Shows::Old(_, _, Trouble::Away(_)) => None,
    }
}

/// See [`about`].
#[derive(Debug, PartialEq)]
pub(super) struct About {
    /// How long the computer is on.
    pub on: Short,
    /// Of Dyno itself.
    pub cpu: Short,
    pub memory: Short,
}

/// What stands below the title of the page: how long the computer is on, and what Dyno itself needs.
pub(super) fn about(shows: Shows<&LiveUpdate>, region: &Region) -> Option<About> {
    let Shows::Now(update) = shows else {
        return None;
    };
    let (cpu, memory) = match &update.overhead.agent {
        Some(own) => (
            Short::measured(&own.cpu, |cpu| format!("{}\u{a0}%", region.number((*cpu).into(), 1))),
            Short::measured(&own.memory, |bytes| words::memory(*bytes, region)),
        ),
        None => {
            let unseen = Short::NotKnown("Dyno did not find itself in the list of processes".into());
            (unseen.clone(), unseen)
        }
    };
    Some(About {
        on: Short::of(&update.system.uptime_secs, |secs| words::duration(*secs)),
        cpu,
        memory,
    })
}

/// `None`: the person switched it off.
fn usual(overview: &BaselineOverview, zone: &TimeZone, region: &Region) -> Option<Usual> {
    let when = |at| words::moment(at, overview.at, zone, region);
    match &overview.learning {
        Learning::Off => return None,
        Learning::Learning {
            day,
            days_needed,
            since,
            ready_at,
        } => {
            let far = match (ready_at, since) {
                (Some(ready), _) if day > days_needed => format!("almost done, ready {}", when(*ready)),
                (Some(ready), _) if day == days_needed => format!("day {day} of {days_needed}, ready {}", when(*ready)),
                (_, Some(since)) => format!("day {day} of {days_needed}, since {}", when(*since)),
                (_, None) => format!("day {day} of {days_needed}"),
            };
            return Some(Usual::Line(format!("Learning what is normal for this computer: {far}")));
        }
        Learning::Ready { .. } => {}
    }
    let strength = |i: &BaselineItem| match i.judgement.state {
        State::Higher(s) | State::Lower(s) => Some(s),
        State::NotJudged | State::NoBaseline | State::Usual => None,
    };
    let mut found: Vec<_> = overview
        .items
        .iter()
        .filter_map(|i| Some((strength(i)? == Strength::Strong, i)))
        .collect();
    // The strong ones first, else as the engine has them.
    found.sort_by_key(|(strong, _)| !strong);
    if found.is_empty() {
        return Some(Usual::Line("Everything looks usual for this time of the week".into()));
    }
    let one = |(strong, i): &(bool, &BaselineItem)| {
        let name = if i.subject == "System" {
            i.label.clone()
        } else {
            format!("{} {}", i.subject, i.label)
        };
        Unusual {
            title: format!("{name}: {}", i.judgement.phrase),
            // now: only an answer that counts as now gets here.
            more: format!("{} now, usually {}", i.current, i.judgement.usual),
            why: i.judgement.explanation.clone(),
            strong: *strong,
        }
    };
    Some(Usual::Unusual(found.iter().take(UNUSUAL).map(one).collect()))
}

#[cfg(test)]
mod tests;
