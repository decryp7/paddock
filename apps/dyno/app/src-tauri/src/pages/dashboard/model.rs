//! How each widget stands, from what is known, in the words that it shows. The engine has decided everything before.

use super::facts::{measures, Fetched, Known, Topic};
use crate::dto::CommandError;
use crate::pages::cores::{self, Cores};
use crate::pages::words;
use dyno_core::activity::ActivityKind;
use dyno_core::alerts::AlertKind;
use dyno_core::anomaly::AnomalyKind;
use dyno_core::baseline::{BaselineItem, BaselineOverview, Learning, State, Strength};
use dyno_core::counters::{CounterReading, CounterUnit};
use dyno_core::diagnosis::{Cause, Diagnosis};
use dyno_core::forecast::Forecast;
use dyno_core::grouping::AppGroup;
use dyno_core::health::{Grade, HealthReport, NotCheckedKind, Severity};
use dyno_core::history::HistoryRange;
use dyno_core::protocol::{History, LiveUpdate, TimelineEventKind};
use dyno_core::report::WeeklyReport;
use dyno_core::widgets::dashboard::ValueTone;
use dyno_core::widgets::reading::{read_metric, MetricReading};
use dyno_core::widgets::{DashboardKind, DashboardWidget, Metric};
use gpui::chart::Scale;
use gpui::component::IconName;
use gpui::number::{Region, Thousand};
use jiff::tz::TimeZone;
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
pub(super) enum Tone {
    Good,
    Quiet,
    Info,
    Warning,
    Danger,
}

/// A button of a widget's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Act {
    /// Asks again.
    Ask(Topic),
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
    History(HistoryRange, String),
    Consumers {
        apps: Vec<App>,
        now: bool,
        range: &'static str,
        /// Said instead of them.
        none: &'static str,
    },
    Trend(Box<Drive>),
}

/// One value.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Number {
    /// What it measures.
    pub name: String,
    pub text: String,
    pub unit: String,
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
pub(super) struct Score {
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
pub(super) struct Reason {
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
    pub heat: Heat,
    pub kinds: Vec<Cores>,
    pub speed: String,
    pub each: bool,
}

pub(super) struct Verdict {
    pub headline: String,
    pub cause: Option<Cause>,
    pub others: Vec<Cause>,
    pub all: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Drive {
    pub drives: Vec<String>,
    pub at: usize,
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
pub(super) fn state(widget: &DashboardWidget, known: &Known, region: &Region) -> Stands {
    let now = known.time();
    let ready = |value| {
        Some(WidgetState::Ready {
            value,
            as_of: now,
            stale_since: None,
        })
    };
    let update = known.now.as_ref()?;
    match widget.kind {
        kind if measures(kind) => measured(widget, update, known, region),
        DashboardKind::Heatmap if update.system.cpu.per_core.is_empty() => {
            Some(empty("Not available on this computer", "The system does not tell the load of each core.").into())
        }
        DashboardKind::Heatmap => ready(Shown::Heat(heat(&update.system.cpu.per_core, region))),
        DashboardKind::TopProcesses => ready(Shown::Apps(busiest(update, by_memory(&widget.metric), APPS, region))),
        DashboardKind::Issues => answered(&known.anomalies, Topic::Anomalies, |found| {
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
        DashboardKind::Health => answered(&known.health, Topic::Health, |report| {
            Ok(Shown::Health(Box::new(score(report, known.week.last(), update.system.at, region))))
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
                speed: if speeds.is_empty() {
                    words::NOTHING.into()
                } else {
                    speeds.join(", ")
                },
                each: known.chosen.each_core,
            })))
        }
        DashboardKind::Diagnosis => diagnosis(known, update, region),
        DashboardKind::Events => events(known, update),
        DashboardKind::History => past(known, |history| Ok(Shown::History(known.chosen.range, happened(history, region)))),
        DashboardKind::Consumers => consumers(known, update, region),
        DashboardKind::DiskTrend => past(known, |history| trend(history, known.chosen.drive, region)),
        // They measure a value, and the first line has them.
        DashboardKind::Graph | DashboardKind::BigNumber | DashboardKind::Bars | DashboardKind::Ring => None,
    }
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

fn failed(e: &CommandError, topic: Topic) -> WidgetState<Shown, Act> {
    WidgetState::Error {
        title: e.message.clone(),
        cause: words::hint(e.code).filter(|hint| !e.message.contains(hint)).map(Into::into),
        next: Some(WidgetAction {
            label: "Try again".into(),
            action: Act::Ask(topic),
        }),
    }
}

/// A widget that shows an answer of the engine: an old one stays when the newest try failed.
fn answered<T>(fetched: &Fetched<T>, topic: Topic, show: impl FnOnce(&T) -> Result<Shown, Nothing>) -> Stands {
    match (&fetched.value, &fetched.trouble) {
        (Some((value, at)), trouble) => Some(show(value).map_or_else(Into::into, |value| WidgetState::Ready {
            value,
            as_of: *at,
            stale_since: trouble.as_ref().map(|_| *at),
        })),
        (None, Some(e)) => Some(failed(e, topic)),
        (None, None) => None,
    }
}

fn past(known: &Known, show: impl FnOnce(&Rc<History>) -> Result<Shown, Nothing>) -> Stands {
    answered(known.history()?, Topic::History, show)
}

/// A widget with one value.
fn measured(widget: &DashboardWidget, update: &LiveUpdate, known: &Known, region: &Region) -> Stands {
    let name = title(widget, "");
    let show = |number: Number| match widget.kind {
        DashboardKind::Graph => {
            let millis = i64::from(widget.options.range_secs) * 1000;
            let line = known.line(&widget.metric, millis, PARTS);
            Shown::Graph(number, line, scale(&widget.metric, widget_unit(widget, known)), millis)
        }
        DashboardKind::Bars => Shown::Bars(number),
        DashboardKind::Ring => Shown::Ring(number),
        _ => Shown::Number(number),
    };
    let ready = |value, at, old: bool| WidgetState::Ready {
        value,
        as_of: at,
        stale_since: old.then_some(at),
    };
    if let Metric::PerfCounter(path) = &widget.metric {
        let (readings, at) = match &known.counters.value {
            Some((readings, at)) => (readings, *at),
            None => return known.counters.trouble.as_ref().map(|e| failed(e, Topic::Counters)),
        };
        // It was put on the dashboard after the last answer.
        let reading = readings.iter().find(|r| &r.path == path)?;
        return Some(match counted(reading, name, region) {
            Ok(number) => ready(show(number), at, known.counters.trouble.is_some()),
            Err(why) => empty("No reading", why).into(),
        });
    }
    let reading = read_metric(&widget.metric, update, &widget.thresholds);
    Some(match &reading.reason {
        Some(why) => empty("Not available on this computer", why).into(),
        None => ready(show(number(reading, name, region)), known.time(), false),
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
        part: reading.percent.map(|p| f64::from(p) / 100.0),
        tone: warns(reading.tone),
    })
}

fn widget_unit(widget: &DashboardWidget, known: &Known) -> Option<CounterUnit> {
    let Metric::PerfCounter(path) = &widget.metric else { return None };
    known.counters.last()?.iter().find(|r| &r.path == path).map(|r| r.unit)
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

fn heat(per_core: &[f32], region: &Region) -> Heat {
    let says = |(n, load): (usize, &f32)| {
        let load = f64::from(*load);
        (load, format!("Core {}: {}", n + 1, words::percent(load, region)))
    };
    let most = per_core.iter().copied().fold(0.0, f32::max);
    Heat {
        cores: per_core.iter().enumerate().map(says).collect(),
        line: format!(
            "{}, busiest {}",
            words::count(per_core.len() as u64, "core", "cores", region),
            words::percent(most.into(), region)
        ),
    }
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
        }
    };
    let groups = if memory { &update.top_memory } else { &update.top_cpu };
    groups.iter().take(most).map(app).collect()
}

fn severity(severity: Severity) -> (Tone, &'static str) {
    match severity {
        Severity::Info => (Tone::Info, "Info"),
        Severity::Warning => (Tone::Warning, "Warning"),
        Severity::Critical => (Tone::Danger, "Critical"),
    }
}

fn grade(grade: Grade) -> (Tone, &'static str) {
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

fn score(report: &HealthReport, week: Option<&WeeklyReport>, now: dyno_core::time::Timestamp, region: &Region) -> Score {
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
    let reasons: Vec<_> = alarms.chain(costs.into_iter().take(REASONS)).map(reason).collect();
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
    let change = week
        .filter(|w| w.score.is_some())
        .map(|w| format!("{} vs last week", words::signed(w.score_change.into())));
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

fn diagnosis(known: &Known, update: &LiveUpdate, region: &Region) -> Stands {
    let system = &update.system;
    let busiest = update.top_cpu.first().map_or(words::NOTHING.into(), |g| g.name.clone());
    let figures = vec![
        ("CPU", words::percent(system.cpu.total.round().into(), region)),
        ("Memory", words::percent(system.memory_percent().round().into(), region)),
        (
            "Disk, read and write",
            words::rate(system.disk_io.read_bps + system.disk_io.write_bps, region),
        ),
        ("Busiest app", busiest),
    ];
    let verdict = |d: &Diagnosis| {
        Rc::new(Verdict {
            headline: d.headline.clone(),
            cause: d.causes.first().cloned(),
            others: d.causes.iter().skip(1).cloned().collect(),
            all: known.chosen.other_causes,
        })
    };
    let last = known.diagnosis.last().map(verdict);
    let at = known.diagnosis.value.as_ref().map_or(known.time(), |(_, at)| *at);
    Some(match &known.diagnosis.trouble {
        _ if known.is_asking(Topic::Diagnosis) => WidgetState::Working {
            title: "Looking for what slows the computer".into(),
            phase: String::new(),
            progress: Progress::Unknown,
            last: last.map(|verdict| Shown::Diagnosis(Some(verdict), figures)),
            cancel: None,
        },
        Some(e) if last.is_none() => failed(e, Topic::Diagnosis),
        trouble => WidgetState::Ready {
            value: Shown::Diagnosis(last, figures),
            as_of: at,
            stale_since: trouble.as_ref().map(|_| at),
        },
    })
}

fn events(known: &Known, update: &LiveUpdate) -> Stands {
    let trouble = known.activities.trouble.as_ref().or(known.alerts.trouble.as_ref());
    let (Some((activities, at)), Some((alerts, _))) = (&known.activities.value, &known.alerts.value) else {
        let topic = if known.activities.value.is_none() {
            Topic::Activities
        } else {
            Topic::Alerts
        };
        return trouble.map(|e| failed(e, topic));
    };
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
        return Some(empty("Nothing has happened yet", detail).into());
    }
    let full = |n: usize| n >= EVENTS as usize;
    Some(WidgetState::Ready {
        value: Shown::Events(Rc::new(all), full(activities.len()) || full(alerts.len())),
        as_of: *at,
        stale_since: trouble.map(|_| *at),
    })
}

/// What the marks of the history are, in words.
fn happened(history: &History, region: &Region) -> String {
    let count = |kind, one, many| {
        let n = history.events.iter().filter(|e| e.kind == kind).count();
        (n > 0).then(|| words::count(n as u64, one, many, region))
    };
    let all = [
        count(TimelineEventKind::Alert, "alert", "alerts"),
        count(TimelineEventKind::Boot, "restart", "restarts"),
        count(TimelineEventKind::Network, "network change", "network changes"),
    ];
    let all: Vec<_> = all.into_iter().flatten().collect();
    match all.as_slice() {
        [] => "No alerts, restarts or network changes in this range.".into(),
        all => format!("{} in this range.", words::list(all)),
    }
}

fn consumers(known: &Known, update: &LiveUpdate, region: &Region) -> Stands {
    let range = RANGES
        .iter()
        .find(|(range, ..)| *range == known.chosen.range)
        .map_or("", |(_, short, _)| *short);
    if known.chosen.busiest_now {
        return Some(WidgetState::Ready {
            value: Shown::Consumers {
                apps: busiest(update, false, CONSUMERS, region),
                now: true,
                range,
                none: "Waiting for the first reading of the apps.",
            },
            as_of: known.time(),
            stale_since: None,
        });
    }
    past(known, |history| {
        let app = |c: &dyno_core::history::Consumer| App {
            name: c.app.clone(),
            value: Some(c.cpu_avg.into()),
            says: words::percent(c.cpu_avg.into(), region),
        };
        Ok(Shown::Consumers {
            apps: history.top_consumers.iter().take(CONSUMERS).map(app).collect(),
            now: false,
            range,
            none: "Nothing to rank yet.",
        })
    })
}

fn trend(history: &History, at: usize, region: &Region) -> Result<Shown, Nothing> {
    let trends = &history.disk_trends;
    let Some(trend) = trends.get(at).or(trends.first()) else {
        return Err(empty(
            "No drives measured",
            "Free space is recorded once the agent has run for a while.",
        ));
    };
    let size = |bytes| region.size(bytes, Thousand::Storage);
    let free = trend.points.last().map_or(words::NOTHING.into(), |p| size(p.free));
    let (tone, forecast) = match trend.forecast {
        Forecast::FullInDays(days) if days < 1.0 => (Tone::Warning, "Full within a day".into()),
        Forecast::FullInDays(days) => {
            let days = words::count(days.round() as u64, "day", "days", region);
            (Tone::Warning, format!("Full in about {days}"))
        }
        Forecast::NotFilling => (Tone::Good, "Not filling up".into()),
        Forecast::NotEnoughData => (Tone::Quiet, "Not enough history yet".into()),
    };
    Ok(Shown::Trend(Box::new(Drive {
        drives: trends.iter().map(|t| t.disk.clone()).collect(),
        at: if at < trends.len() { at } else { 0 },
        tone,
        forecast,
        free: format!("{free} free of {}", size(trend.total)),
    })))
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

/// `None`: the person switched it off.
pub(super) fn usual(overview: &BaselineOverview, zone: &TimeZone, region: &Region) -> Option<Usual> {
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
            more: format!("{} now, usually {}", i.current, i.judgement.usual),
            why: i.judgement.explanation.clone(),
            strong: *strong,
        }
    };
    Some(Usual::Unusual(found.iter().take(UNUSUAL).map(one).collect()))
}

#[cfg(test)]
mod tests;
