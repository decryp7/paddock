//! What the dashboard shows: fixed answers of Dyno's own mock backend and a clock that only the page moves. No agent, nothing
//! of this computer is read.

use dyno_engine::metrics::Reading;
use dyno_engine::protocol::LiveUpdate;
use dyno_engine::widgets::{DashboardKind, MetricReading, Thresholds, WidgetOptions, dashboard::ValueTone};
use dyno_engine::widgets::{Metric, read_metric};
use serde::Deserialize;
use std::collections::{HashMap, VecDeque};

const SAMPLE: &str = include_str!("../../assets/dyno/sample.json");
/// Readings a small chart holds: a minute at one a second.
pub const KEPT: usize = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Severity {
    Info,
    Warning,
    Critical,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Reason {
    pub title: String,
    pub detail: String,
    pub impact: f64,
    pub severity: Severity,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Health {
    pub score: f64,
    pub grade: String,
    pub reasons: Vec<Reason>,
    pub not_checked: Vec<NotChecked>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NotChecked {
    pub what: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Weekly {
    pub score_change: f64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Fact {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Hint {
    pub text: String,
    pub link: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Cause {
    pub kind: String,
    pub title: String,
    pub explanation: String,
    pub confidence: f64,
    pub evidence: Vec<Fact>,
    pub hints: Vec<Hint>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Diagnosis {
    pub headline: String,
    pub causes: Vec<Cause>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Anomaly {
    pub kind: String,
    pub app: String,
    pub title: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Noted {
    pub at: i64,
    pub kind: String,
    #[serde(default = "warning")]
    pub severity: Severity,
    pub title: String,
    pub detail: String,
}

fn warning() -> Severity {
    Severity::Warning
}

#[derive(Debug, Clone, Deserialize)]
pub struct Judgement {
    pub state: serde_json::Value,
    pub phrase: String,
    pub usual: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Baseline {
    pub subject: String,
    pub label: String,
    pub current: String,
    pub judgement: Judgement,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Baselines {
    pub items: Vec<Baseline>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct HistoryPoint {
    pub at: i64,
    pub cpu: f64,
    pub memory: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EventKind {
    Alert,
    Boot,
    Network,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Marked {
    pub at: i64,
    pub kind: EventKind,
    pub label: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Consumer {
    pub app: String,
    pub cpu_avg: f64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Free {
    pub at: i64,
    pub free: f64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DiskTrend {
    pub total: f64,
    pub points: Vec<Free>,
    pub forecast: serde_json::Value,
}

impl DiskTrend {
    /// Days until the disk is full, when the engine forecasts it.
    pub fn full_in(&self) -> Option<f64> {
        self.forecast["fullInDays"].as_f64()
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct History {
    pub from: i64,
    pub to: i64,
    pub points: Vec<HistoryPoint>,
    pub events: Vec<Marked>,
    pub top_consumers: Vec<Consumer>,
    pub disk_trends: Vec<DiskTrend>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Range {
    Hour,
    Day,
    Week,
    Month,
}

impl Range {
    pub const ALL: [(Range, &'static str); 4] = [(Range::Hour, "1h"), (Range::Day, "24h"), (Range::Week, "7d"), (Range::Month, "30d")];
}

#[derive(Debug, Clone, Deserialize)]
pub struct Choice {
    pub kind: DashboardKind,
    pub metrics: Vec<MetricChoice>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MetricChoice {
    pub metric: Metric,
    pub title: String,
}

#[derive(Debug, Deserialize)]
pub struct Sample {
    now: i64,
    backlog: VecDeque<LiveUpdate>,
    live: LiveUpdate,
    ticks: Vec<LiveUpdate>,
    pub health: Health,
    pub weekly: Weekly,
    pub diagnosis: Diagnosis,
    pub anomalies: Vec<Anomaly>,
    activity: Vec<Noted>,
    alerts: Vec<Noted>,
    pub baselines: Baselines,
    history: HashMap<Range, History>,
    layout: serde_json::Value,
    pub choices: Vec<Choice>,
}

/// One thing a tile waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    Live,
    Health,
    Diagnosis,
    Events,
    History,
}

impl Source {
    pub const ALL: [Source; 5] = [Source::Live, Source::Health, Source::Diagnosis, Source::Events, Source::History];

    pub fn of(kind: DashboardKind) -> Option<Source> {
        use DashboardKind::*;
        match kind {
            Graph | BigNumber | Bars | Ring | Heatmap | TopProcesses | Cpu => Some(Source::Live),
            Health => Some(Source::Health),
            Diagnosis => Some(Source::Diagnosis),
            Events => Some(Source::Events),
            History | DiskTrend => Some(Source::History),
            // These two show their own words while there is nothing.
            Issues | Consumers => None,
        }
    }
}

/// How the answer to a request stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Answer {
    #[default]
    Ready,
    Waiting,
    Empty,
    Failed,
}

/// What a tile shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TileState {
    Ready,
    Loading,
    Empty {
        title: &'static str,
        detail: &'static str,
    },
    Error {
        title: &'static str,
        cause: &'static str,
        retry: Source,
    },
}

pub struct Data {
    pub sample: Sample,
    pub live: LiveUpdate,
    series: VecDeque<LiveUpdate>,
    ticks: usize,
    answers: HashMap<Source, Answer>,
}

impl Data {
    pub fn new() -> Self {
        // The file is part of the program, and a test reads it.
        let mut sample: Sample = serde_json::from_str(SAMPLE).expect("the sample data is part of the program");
        let live = sample.live.clone();
        let mut series = std::mem::take(&mut sample.backlog);
        series.push_back(live.clone());
        Self {
            sample,
            live,
            series,
            ticks: 0,
            answers: HashMap::new(),
        }
    }

    /// The layout Dyno's page starts with.
    pub fn first_layout(&self) -> &serde_json::Value {
        &self.sample.layout["dashboard"]["layout"]
    }

    /// The sample's time.
    pub fn now(&self) -> i64 {
        self.sample.now + self.ticks as i64 * 1000
    }

    /// One second passes: the next of the recorded readings.
    pub fn tick(&mut self) {
        let mut next = self.sample.ticks[self.ticks % self.sample.ticks.len()].clone();
        self.ticks += 1;
        next.system.at = dyno_engine::time::Timestamp(self.now());
        self.series.push_back(next.clone());
        while self.series.len() > KEPT {
            self.series.pop_front();
        }
        self.live = next;
    }

    pub fn answer(&self, s: Source) -> Answer {
        self.answers.get(&s).copied().unwrap_or_default()
    }

    pub fn set_answer(&mut self, s: Source, a: Answer) {
        self.answers.insert(s, a);
    }

    pub fn state(&self, kind: DashboardKind) -> TileState {
        let Some(source) = Source::of(kind) else { return TileState::Ready };
        match (self.answer(source), source) {
            (Answer::Ready, _) => TileState::Ready,
            (Answer::Waiting, _) => TileState::Loading,
            (Answer::Empty, Source::Events) => TileState::Empty {
                title: "Nothing has happened yet",
                detail: "Alerts and notes from Dyno itself show up here. This page only reads.",
            },
            (Answer::Empty, Source::History) => TileState::Empty {
                title: "No history yet",
                detail: "Dyno keeps what it measures; the chart fills in as time passes.",
            },
            (Answer::Empty, _) => TileState::Ready,
            (Answer::Failed, retry) => TileState::Error {
                title: "The Dyno agent does not answer.",
                cause: "It may be starting. Try again in a moment.",
                retry,
            },
        }
    }

    /// The history of a range; a range the sample misses shows the day.
    pub fn history(&self, range: Range) -> &History {
        self.sample.history.get(&range).unwrap_or_else(|| &self.sample.history[&Range::Day])
    }

    /// Activity and alerts, newest first, with the icon each kind has.
    pub fn feed(&self) -> Vec<(&Noted, &'static str)> {
        let activity = self
            .sample
            .activity
            .iter()
            .map(|a| (a, if a.kind == "alert" { "bell" } else { "info" }));
        let alerts = self.sample.alerts.iter().map(|a| {
            let icon = match a.kind.as_str() {
                "lowDisk" => "disk",
                "overheating" => "temperature",
                "memoryPressure" => "memory",
                "crashLoop" => "refresh",
                _ => "cpu",
            };
            (a, icon)
        });
        let mut all: Vec<_> = activity.chain(alerts).collect();
        all.sort_by_key(|(n, _)| -n.at);
        all
    }

    /// What is unusual now, strongest first.
    pub fn unusual(&self) -> Vec<(&Baseline, bool)> {
        let strength = |b: &Baseline| {
            let s = &b.judgement.state;
            s["higher"].as_str().or(s["lower"].as_str()).map(|s| s == "strong")
        };
        let mut found: Vec<_> = self.sample.baselines.items.iter().filter_map(|b| Some((b, strength(b)?))).collect();
        found.sort_by_key(|(_, strong)| !strong);
        found.truncate(4);
        found
    }

    pub fn reading(&self, metric: &Metric, thresholds: &Thresholds) -> MetricReading {
        read_metric(metric, &self.live, thresholds)
    }

    /// The last minute of a metric for a small chart; `None` when no history of it is kept.
    pub fn series(&self, metric: &Metric) -> Option<Vec<f64>> {
        let kept = matches!(
            metric,
            Metric::CpuTotal
                | Metric::Memory
                | Metric::DiskActivity
                | Metric::NetworkDown
                | Metric::NetworkUp
                | Metric::NetworkBoth
                | Metric::GpuLoad
        );
        let none = Thresholds::default();
        kept.then(|| self.series.iter().filter_map(|u| read_metric(metric, u, &none).value).collect())
    }

    pub fn metric_title(&self, metric: &Metric) -> String {
        metric.title()
    }

    pub fn metrics_of(&self, kind: DashboardKind) -> &[MetricChoice] {
        self.sample.choices.iter().find(|c| c.kind == kind).map_or(&[], |c| &c.metrics)
    }

    pub fn battery_word(&self) -> Option<&'static str> {
        let Reading::Available(b) = &self.live.system.battery else {
            return None;
        };
        let on_battery = format!("{:?}", b.source) == "Battery";
        Some(if on_battery {
            "On battery"
        } else if b.charge >= 99.5 {
            "Full"
        } else {
            "Charging"
        })
    }
}

impl Default for Data {
    fn default() -> Self {
        Self::new()
    }
}

/// The colour a widget's options give, or `None` for the theme's.
pub fn own_colour(o: &WidgetOptions) -> Option<gpui::Hsla> {
    gpui::Rgba::try_from(o.accent.as_deref()?).ok().map(Into::into)
}

pub fn is_plain(tone: ValueTone) -> bool {
    tone == ValueTone::Ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sample_is_the_moment_of_dynos_screenshots() {
        let mut d = Data::new();
        assert_eq!(super::super::format::clock(d.now()), "14:30");
        assert_eq!(d.series(&Metric::CpuTotal).unwrap().len(), KEPT);
        let none = Thresholds::default();
        let say = |d: &Data, m: &Metric| {
            let r = d.reading(m, &none);
            format!("{} {}", r.text, r.unit)
        };
        assert_eq!(say(&d, &Metric::Memory), "52 %");
        assert_eq!(say(&d, &Metric::NetworkDown), "3.8 MB/s");
        assert_eq!(d.reading(&Metric::Fan, &none).reason.as_deref(), Some("No fan was reported."));
        assert_eq!(d.unusual().len(), 3);
        assert_eq!(d.feed()[0].0.title, "VirtualBox service keeps restarting");
        let before = d.now();
        d.tick();
        assert_eq!((d.now() - before, d.series(&Metric::CpuTotal).unwrap().len()), (1000, KEPT));
    }
}
