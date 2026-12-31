//! What the dashboard knows: the newest reading, the last minutes of each measured value, and the answers it asked for.

use dyno_core::activity::ActivityEntry;
use dyno_core::alerts::Alert;
use dyno_core::anomaly::Anomaly;
use dyno_core::baseline::BaselineOverview;
use dyno_core::counters::CounterReading;
use dyno_core::diagnosis::Diagnosis;
use dyno_core::health::HealthReport;
use dyno_core::history::{HistoryPoint, HistoryRange};
use dyno_core::protocol::{History, LiveUpdate};
use dyno_core::report::WeeklyReport;
use dyno_core::widgets::reading::read_metric;
use dyno_core::widgets::{DashboardKind, DashboardWidget, Metric, Thresholds};
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::dto::CommandError;

/// A graph shows at most an hour.
const KEPT: i64 = 3_600_000;
/// A value counts for so long when the next one doesn't come: three of the history's steps.
const HOLDS: i64 = 15_000;

/// Something that is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum Topic {
    Health,
    /// The week, for how the score changed.
    Week,
    Diagnosis,
    Anomalies,
    Activities,
    Alerts,
    /// What is usual for this time of the week.
    Usual,
    Counters,
    /// The last hour, so that a graph begins full.
    LastHour,
    /// The range that the person chose.
    History,
}

impl Topic {
    /// How often it is asked for while somebody sees it. `None`: once, and again when something has happened.
    fn each(self) -> Option<Duration> {
        let seconds = match self {
            Topic::Counters => 2,
            Topic::Health => 10,
            Topic::Usual | Topic::Anomalies | Topic::History => 60,
            Topic::Week => 600,
            // Only when the person asks for it: it looks at everything.
            Topic::Diagnosis => return None,
            Topic::Activities | Topic::Alerts | Topic::LastHour => return None,
        };
        Some(Duration::from_secs(seconds))
    }

    /// What a widget needs beside the readings.
    fn of(widget: &DashboardWidget) -> &'static [Topic] {
        match widget.kind {
            _ if matches!(widget.metric, Metric::PerfCounter(_)) && measures(widget.kind) => &[Topic::Counters],
            DashboardKind::Graph | DashboardKind::Cpu => &[Topic::LastHour],
            DashboardKind::Issues => &[Topic::Anomalies],
            DashboardKind::Health => &[Topic::Health, Topic::Week],
            DashboardKind::Events => &[Topic::Activities, Topic::Alerts],
            DashboardKind::History | DashboardKind::Consumers | DashboardKind::DiskTrend => &[Topic::History],
            DashboardKind::BigNumber
            | DashboardKind::Bars
            | DashboardKind::Ring
            | DashboardKind::Heatmap
            | DashboardKind::TopProcesses
            | DashboardKind::Diagnosis => &[],
        }
    }
}

/// Whether this kind shows the value of the metric that its widget names.
pub(super) fn measures(kind: DashboardKind) -> bool {
    use DashboardKind as K;
    matches!(kind, K::Graph | K::BigNumber | K::Bars | K::Ring)
}

/// The try after one that failed.
const AGAIN: Duration = Duration::from_secs(10);

/// How it stands with the asking.
#[derive(Debug, Default)]
struct Asked {
    last: Option<Instant>,
    running: bool,
    failed: bool,
    /// Something has happened since.
    soon: bool,
}

/// An answer, and why the newest try gave none.
#[derive(Debug)]
pub(super) struct Fetched<T> {
    /// With its time, in milliseconds.
    pub value: Option<(T, i64)>,
    pub trouble: Option<CommandError>,
}

impl<T> Default for Fetched<T> {
    fn default() -> Self {
        Self {
            value: None,
            trouble: None,
        }
    }
}

impl<T> Fetched<T> {
    pub fn last(&self) -> Option<&T> {
        self.value.as_ref().map(|(value, _)| value)
    }

    fn came(&mut self, answer: Result<T, CommandError>, now: i64) {
        match answer {
            Ok(value) => {
                *self = Self {
                    value: Some((value, now)),
                    trouble: None,
                }
            }
            Err(e) => self.trouble = Some(e),
        }
    }
}

/// An answer of the engine to a topic.
pub(super) enum Answer {
    Health(Box<HealthReport>),
    Week(Box<WeeklyReport>),
    Diagnosis(Diagnosis),
    Anomalies(Vec<Anomaly>),
    Activities(Vec<ActivityEntry>),
    Alerts(Vec<Alert>),
    Usual(Box<BaselineOverview>),
    Counters(Vec<CounterReading>),
    History(Box<History>),
}

/// What the person chose on the page. It isn't part of the arrangement.
pub(super) struct Chosen {
    pub range: HistoryRange,
    /// The place of the drive among the drives.
    pub drive: usize,
    /// The apps of now, not of the range.
    pub busiest_now: bool,
    pub other_causes: bool,
    pub each_core: bool,
}

impl Default for Chosen {
    fn default() -> Self {
        Self {
            range: HistoryRange::Day,
            drive: 0,
            busiest_now: false,
            other_causes: false,
            each_core: false,
        }
    }
}

/// All that the page knows.
#[derive(Default)]
pub(super) struct Known {
    pub now: Option<LiveUpdate>,
    pub health: Fetched<HealthReport>,
    pub week: Fetched<WeeklyReport>,
    pub diagnosis: Fetched<Diagnosis>,
    pub anomalies: Fetched<Vec<Anomaly>>,
    pub activities: Fetched<Vec<ActivityEntry>>,
    pub alerts: Fetched<Vec<Alert>>,
    pub usual: Fetched<BaselineOverview>,
    pub counters: Fetched<Vec<CounterReading>>,
    history: HashMap<HistoryRange, Fetched<Rc<History>>>,
    pub chosen: Chosen,
    /// The person arranges the widgets: no button in them does anything.
    pub arranging: bool,
    past: HashMap<Metric, Vec<(i64, f64)>>,
    asked: HashMap<Topic, Asked>,
    wanted: BTreeSet<Topic>,
    paths: Vec<String>,
}

impl Known {
    /// The engine's time: that of its newest reading.
    pub fn time(&self) -> i64 {
        self.now.as_ref().map_or(0, |u| u.system.at.millis())
    }

    /// The history of the range that the person chose.
    pub fn history(&self) -> Option<&Fetched<Rc<History>>> {
        self.history.get(&self.chosen.range)
    }

    /// A new reading.
    pub fn heard(&mut self, update: LiveUpdate) {
        let at = update.system.at.millis();
        let new: Vec<Metric> = Metric::CHOICES.into_iter().filter(|m| !self.past.contains_key(m)).collect();
        for metric in new {
            self.past.insert(metric, Vec::new());
        }
        for (metric, past) in &mut self.past {
            if let Some(value) = read_metric(metric, &update, &Thresholds::default()).value {
                push(past, at, value);
            }
        }
        self.now = Some(update);
    }

    /// These widgets are seen, and nothing else is asked for.
    pub fn sees<'a>(&mut self, widgets: impl Iterator<Item = &'a DashboardWidget>) {
        // The card above the widgets is always there.
        self.wanted = BTreeSet::from([Topic::Usual]);
        self.paths.clear();
        for widget in widgets {
            self.wanted.extend(Topic::of(widget));
            match &widget.metric {
                Metric::PerfCounter(path) if measures(widget.kind) && !self.paths.contains(path) => self.paths.push(path.clone()),
                Metric::Process(_) => {
                    self.past.entry(widget.metric.clone()).or_default();
                }
                _ => {}
            }
        }
    }

    /// The counters that are seen.
    pub fn paths(&self) -> &[String] {
        &self.paths
    }

    /// Something has happened that changes the answer, or the person wants it now.
    pub fn soon(&mut self, topic: Topic) {
        self.asked.entry(topic).or_default().soon = true;
    }

    /// What has to be asked now. Each is asked by the caller, and answered with [`Self::came`].
    pub fn due(&mut self, now: Instant) -> Vec<Topic> {
        let is_due = |topic: Topic, asked: &Asked| {
            let past = asked.last.map(|last| now.saturating_duration_since(last));
            let each = if asked.failed { Some(AGAIN) } else { topic.each() };
            !asked.running && (asked.soon || past.is_none_or(|past| each.is_some_and(|each| past >= each)))
        };
        // Whoever asked for the diagnosis wants it also when its widget is out of sight.
        let mut topics = self.wanted.clone();
        topics.extend(self.asked.get(&Topic::Diagnosis).filter(|a| a.soon).map(|_| Topic::Diagnosis));
        topics.retain(|topic| {
            let asked = self.asked.entry(*topic).or_default();
            let due = is_due(*topic, asked);
            if due {
                *asked = Asked {
                    last: Some(now),
                    running: true,
                    failed: asked.failed,
                    soon: false,
                };
            }
            due
        });
        topics.into_iter().collect()
    }

    pub fn is_asking(&self, topic: Topic) -> bool {
        self.asked.get(&topic).is_some_and(|a| a.running)
    }

    /// The answer to a topic that was due. `range` is the one that was asked for: an answer never counts for another one.
    pub fn came(&mut self, topic: Topic, range: HistoryRange, answer: Result<Answer, CommandError>) {
        let asked = self.asked.entry(topic).or_default();
        (asked.running, asked.failed) = (false, answer.is_err());
        let now = self.time();
        macro_rules! keep {
            ($place:expr, $kind:ident, $as:expr) => {
                match answer {
                    Ok(Answer::$kind(value)) => $place.came(Ok($as(value)), now),
                    Ok(_) => $place.came(Err(CommandError::internal("The agent answered another question.")), now),
                    Err(e) => $place.came(Err(e), now),
                }
            };
        }
        match topic {
            Topic::Health => keep!(self.health, Health, |v: Box<_>| *v),
            Topic::Week => keep!(self.week, Week, |v: Box<_>| *v),
            Topic::Diagnosis => keep!(self.diagnosis, Diagnosis, |v| v),
            Topic::Anomalies => keep!(self.anomalies, Anomalies, |v| v),
            Topic::Activities => keep!(self.activities, Activities, |v| v),
            Topic::Alerts => keep!(self.alerts, Alerts, |v| v),
            Topic::Usual => keep!(self.usual, Usual, |v: Box<_>| *v),
            Topic::Counters => {
                keep!(self.counters, Counters, |v| v);
                for reading in self.counters.last().into_iter().flatten() {
                    if let Some(value) = reading.value.value() {
                        push(self.past.entry(Metric::PerfCounter(reading.path.clone())).or_default(), now, *value);
                    }
                }
            }
            Topic::LastHour => {
                if let Ok(Answer::History(history)) = answer {
                    self.begins_with(&history.points);
                }
            }
            Topic::History => {
                let place = self.history.entry(range).or_default();
                keep!(place, History, |v: Box<_>| Rc::from(v));
            }
        }
    }

    /// The history fills what lies before the first reading.
    fn begins_with(&mut self, points: &[HistoryPoint]) {
        for (metric, past) in &mut self.past {
            let first = past.first().map_or(i64::MAX, |(at, _)| *at);
            let before = points.iter().filter(|p| p.at.millis() < first);
            let mut all: Vec<_> = before.filter_map(|p| Some((p.at.millis(), kept_of(metric, p)?))).collect();
            all.append(past);
            *past = all;
        }
    }

    /// The last `millis` of a metric in so many equal parts, the newest at the end. `None`: nothing was measured then, or no such value is
    /// kept.
    pub fn line(&self, metric: &Metric, millis: i64, parts: usize) -> Vec<Option<f64>> {
        let Some(past) = self.past.get(metric).filter(|p| !p.is_empty()) else {
            return Vec::new();
        };
        let (now, each) = (self.time(), millis / parts.max(1) as i64);
        let part = |n: usize| {
            let end = now - (parts - 1 - n) as i64 * each;
            let (at, value) = past[..past.partition_point(|(at, _)| *at <= end)].last()?;
            (end - at < each.max(HOLDS)).then_some(*value)
        };
        (0..parts).map(part).collect()
    }
}

fn push(past: &mut Vec<(i64, f64)>, at: i64, value: f64) {
    // The agent sends its newest reading again to whoever comes.
    if past.last().is_some_and(|(last, _)| *last >= at) {
        return;
    }
    let old = past.partition_point(|(then, _)| *then < at - KEPT);
    // Rarely, so that not each reading moves all of them.
    if old > 60 {
        past.drain(..old);
    }
    past.push((at, value));
}

/// What the history keeps of a metric.
fn kept_of(metric: &Metric, point: &HistoryPoint) -> Option<f64> {
    match metric {
        Metric::CpuTotal | Metric::CpuPerCore => Some(point.cpu.into()),
        Metric::Memory => Some(point.memory.into()),
        Metric::NetworkDown => Some(point.net_rx_bps),
        Metric::NetworkUp => Some(point.net_tx_bps),
        Metric::NetworkBoth => Some(point.net_rx_bps + point.net_tx_bps),
        Metric::GpuLoad => point.gpu.map(f64::from),
        Metric::Temperature => point.temperature.map(f64::from),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testrig::live;
    use dyno_core::time::Timestamp;

    const SECOND: Duration = Duration::from_secs(1);

    fn reading(at: i64, cpu: f32) -> LiveUpdate {
        let mut update = live(1.0);
        update.system.at = Timestamp(at);
        update.system.cpu.total = cpu;
        update
    }

    fn widget(kind: DashboardKind) -> DashboardWidget {
        DashboardWidget::new(kind, Metric::CpuTotal)
    }

    #[test]
    fn a_graph_begins_with_the_history_and_has_gaps_where_nothing_was_measured() {
        let mut known = Known::default();
        known.heard(reading(100_000, 40.0));
        // The same reading, sent again to a page that came.
        known.heard(reading(100_000, 99.0));
        let point = |at, cpu| HistoryPoint {
            cpu,
            ..dyno_core::history::point_from(&reading(at, cpu).system)
        };
        let points = vec![point(40_000, 10.0), point(45_000, 20.0), point(100_000, 1.0)];
        known.begins_with(&points);
        let line = known.line(&Metric::CpuTotal, 100_000, 10);
        let want = [None, None, None, Some(10.0), Some(20.0), None, None, None, None, Some(40.0)];
        assert_eq!(line, want, "each part is ten seconds");
        assert!(
            known.line(&Metric::Process("x".into()), 100_000, 10).is_empty(),
            "nothing is kept of it"
        );
    }

    #[test]
    fn only_what_is_seen_is_asked_for_and_no_question_twice() {
        let (mut known, start) = (Known::default(), Instant::now());
        known.sees([widget(DashboardKind::Health)].iter());
        assert_eq!(known.due(start), [Topic::Health, Topic::Week, Topic::Usual]);
        assert_eq!(known.due(start + 60 * SECOND), [], "the first questions are still open");
        let refused = || Err(CommandError::unavailable());
        for topic in [Topic::Health, Topic::Week, Topic::Usual] {
            known.came(topic, HistoryRange::Day, refused());
        }
        assert_eq!(known.due(start + 9 * SECOND), []);
        assert_eq!(
            known.due(start + 10 * SECOND),
            [Topic::Health, Topic::Week, Topic::Usual],
            "each failed"
        );
        known.came(Topic::Health, HistoryRange::Day, refused());
        known.sees([].iter());
        assert_eq!(known.due(start + 90 * SECOND), [], "the health is out of sight");
        known.soon(Topic::Diagnosis);
        assert_eq!(known.due(start + 91 * SECOND), [Topic::Diagnosis], "the person asked for it");
    }

    #[test]
    fn news_asks_again_also_while_a_question_is_open() {
        let (mut known, start) = (Known::default(), Instant::now());
        known.sees([widget(DashboardKind::Events)].iter());
        assert!(known.due(start).contains(&Topic::Alerts));
        known.soon(Topic::Alerts);
        assert_eq!(known.due(start), [], "one is open");
        known.came(Topic::Alerts, HistoryRange::Day, Ok(Answer::Alerts(Vec::new())));
        assert_eq!(known.due(start), [Topic::Alerts], "the news came after the question");
    }

    #[test]
    fn a_failed_try_keeps_the_last_answer() {
        let mut known = Known::default();
        known.came(
            Topic::Alerts,
            HistoryRange::Day,
            Ok(Answer::Alerts(vec![crate::testrig::alert("a")])),
        );
        known.came(Topic::Alerts, HistoryRange::Day, Err(CommandError::unavailable()));
        assert_eq!(known.alerts.last().map(Vec::len), Some(1));
        assert!(known.alerts.trouble.is_some());
    }
}
