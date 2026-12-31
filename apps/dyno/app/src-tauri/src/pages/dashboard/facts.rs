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

use crate::data::{all, Answer, Counts, Live, Shows, Standing};
use crate::dto::CommandError;

/// A graph shows at most an hour.
const KEPT: i64 = 3_600_000;
/// A value counts for so long when the next one doesn't come: three of the history's steps.
const HOLDS: i64 = 3 * STEP;
/// The history of the last hour has a point so often.
const STEP: i64 = 5_000;
/// Between the last reading before the clock was set back and the first one after: how long it was, nobody knows.
const STEP_BACK: i64 = 1_000;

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

    /// A place for its answer.
    fn live<T>(self) -> Live<T> {
        match self {
            Topic::Activities | Topic::Alerts => Live::told(),
            _ => Live::counting(self.each().map_or(Counts::Once, Counts::each)),
        }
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

/// An answer of the engine to a topic.
pub(super) enum Found {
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
    /// The name of the drive. `None`: the first one.
    pub drive: Option<String>,
    /// The apps of now, not of the range.
    pub busiest_now: bool,
    pub other_causes: bool,
    pub each_core: bool,
}

impl Default for Chosen {
    fn default() -> Self {
        Self {
            range: HistoryRange::Day,
            drive: None,
            busiest_now: false,
            other_causes: false,
            each_core: false,
        }
    }
}

/// All that the page knows.
pub(super) struct Known {
    pub now: Live<LiveUpdate>,
    /// The engine's time: that of its newest reading.
    at: i64,
    pub health: Live<Box<HealthReport>>,
    pub week: Live<Box<WeeklyReport>>,
    pub diagnosis: Live<Diagnosis>,
    pub anomalies: Live<Vec<Anomaly>>,
    pub activities: Live<Vec<ActivityEntry>>,
    pub alerts: Live<Vec<Alert>>,
    pub usual: Live<Box<BaselineOverview>>,
    pub counters: Live<Vec<CounterReading>>,
    history: HashMap<HistoryRange, Live<Rc<History>>>,
    /// Stands for a range that was never asked for.
    unasked: Live<Rc<History>>,
    /// The drives of the last history, for the buttons while another one is read.
    pub drives: Vec<String>,
    pub chosen: Chosen,
    /// The person arranges the widgets: no button in them does anything.
    pub arranging: bool,
    past: HashMap<Metric, Vec<(i64, f64)>>,
    asked: HashMap<Topic, Asked>,
    wanted: BTreeSet<Topic>,
    paths: Vec<String>,
}

impl Default for Known {
    fn default() -> Self {
        Self {
            now: Live::told(),
            at: 0,
            health: Topic::Health.live(),
            week: Topic::Week.live(),
            diagnosis: Topic::Diagnosis.live(),
            anomalies: Topic::Anomalies.live(),
            activities: Topic::Activities.live(),
            alerts: Topic::Alerts.live(),
            usual: Topic::Usual.live(),
            counters: Topic::Counters.live(),
            history: HashMap::new(),
            unasked: Topic::History.live(),
            drives: Vec::new(),
            chosen: Chosen::default(),
            arranging: false,
            past: HashMap::new(),
            asked: HashMap::new(),
            wanted: BTreeSet::new(),
            paths: Vec::new(),
        }
    }
}

impl Known {
    /// The engine's time: that of its newest reading.
    pub fn time(&self) -> i64 {
        self.at
    }

    /// The history of the range that the person chose.
    pub fn history(&self) -> &Live<Rc<History>> {
        self.history.get(&self.chosen.range).unwrap_or(&self.unasked)
    }

    /// Remembers the past of what is measured, when a new reading came.
    pub fn heard(&mut self, standing: &Standing) {
        let Shows::Now(update) = all(&self.now).shows(standing) else {
            return;
        };
        let at = update.system.at.millis();
        if at < self.at {
            // The clock was set back. What came before stays before, so all of it goes back with the clock.
            let back = self.at - at + STEP_BACK;
            for (then, _) in self.past.values_mut().flatten() {
                *then -= back;
            }
        }
        self.at = at;
        let new: Vec<Metric> = Metric::CHOICES.into_iter().filter(|m| !self.past.contains_key(m)).collect();
        for metric in new {
            self.past.insert(metric, Vec::new());
        }
        for (metric, past) in &mut self.past {
            if let Some(value) = read_metric(metric, update, &Thresholds::default()).value {
                push(past, self.at, value);
            }
        }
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

    /// Another agent came, or news was lost. The diagnosis stays: it looks at everything, and only the person asks for it.
    pub fn anew(&mut self) {
        for (topic, asked) in &mut self.asked {
            asked.soon |= *topic != Topic::Diagnosis;
        }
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
        for topic in &topics {
            self.asks(*topic);
        }
        topics.into_iter().collect()
    }

    /// Its place says that an answer is on its way, where none is there.
    fn asks(&mut self, topic: Topic) {
        match topic {
            Topic::Health => self.health.asks_quietly(),
            Topic::Week => self.week.asks_quietly(),
            Topic::Diagnosis => self.diagnosis.asks_quietly(),
            Topic::Anomalies => self.anomalies.asks_quietly(),
            Topic::Activities => self.activities.asks_quietly(),
            Topic::Alerts => self.alerts.asks_quietly(),
            Topic::Usual => self.usual.asks_quietly(),
            Topic::Counters => self.counters.asks_quietly(),
            // It has no place of its own.
            Topic::LastHour => {}
            Topic::History => self.past_of(self.chosen.range).asks_quietly(),
        }
    }

    fn past_of(&mut self, range: HistoryRange) -> &mut Live<Rc<History>> {
        self.history.entry(range).or_insert_with(|| Topic::History.live())
    }

    pub fn is_asking(&self, topic: Topic) -> bool {
        self.asked.get(&topic).is_some_and(|a| a.running)
    }

    /// The answer to a topic that was due. `range` is the one that was asked for: an answer never counts for another one.
    pub fn came(&mut self, topic: Topic, range: HistoryRange, answer: Answer<Found>) {
        let asked = self.asked.entry(topic).or_default();
        (asked.running, asked.failed) = (false, answer.problem().is_some());
        let another = || CommandError::internal("The agent answered another question.");
        macro_rules! keep {
            ($place:expr, $kind:ident) => {
                $place.came(answer.and_then(|found| match found {
                    Found::$kind(value) => Ok(value),
                    _ => Err(another()),
                }))
            };
        }
        match topic {
            Topic::Health => keep!(self.health, Health),
            Topic::Week => keep!(self.week, Week),
            Topic::Diagnosis => keep!(self.diagnosis, Diagnosis),
            Topic::Anomalies => keep!(self.anomalies, Anomalies),
            Topic::Activities => keep!(self.activities, Activities),
            Topic::Alerts => keep!(self.alerts, Alerts),
            Topic::Usual => keep!(self.usual, Usual),
            Topic::Counters => {
                let (now, past) = (self.at, &mut self.past);
                self.counters.came(answer.and_then(|found| {
                    let Found::Counters(readings) = found else { return Err(another()) };
                    for reading in &readings {
                        if let Some(value) = reading.value.value() {
                            push(past.entry(Metric::PerfCounter(reading.path.clone())).or_default(), now, *value);
                        }
                    }
                    Ok(readings)
                }));
            }
            Topic::LastHour => {
                // It has no place of its own: without it a graph begins with the first reading, and says so by its gap.
                let _: Answer<()> = answer.and_then(|found| {
                    if let Found::History(history) = found {
                        self.fills_with(&history.points);
                    }
                    Ok(())
                });
            }
            Topic::History => {
                let drives = &mut self.drives;
                let place = self.history.entry(range).or_insert_with(|| Topic::History.live());
                place.came(answer.and_then(|found| {
                    let Found::History(history) = found else { return Err(another()) };
                    *drives = history.disk_trends.iter().map(|t| t.disk.clone()).collect();
                    Ok(Rc::from(history))
                }));
            }
        }
    }

    /// The history fills what lies before the first reading, and where none came for a while.
    fn fills_with(&mut self, points: &[HistoryPoint]) {
        let now = self.at;
        for (metric, past) in &mut self.past {
            let known = |at: i64| {
                let next = past.partition_point(|(then, _)| *then < at);
                let near = |n: Option<&(i64, f64)>| n.is_some_and(|(then, _)| (then - at).abs() <= STEP);
                near(past.get(next)) || near(next.checked_sub(1).and_then(|n| past.get(n)))
            };
            let new: Vec<_> = points
                .iter()
                // What is later than now is from before the clock was set back.
                .filter(|p| p.at.millis() <= now && !known(p.at.millis()))
                .filter_map(|p| Some((p.at.millis(), kept_of(metric, p)?)))
                .collect();
            past.extend(new);
            past.sort_by_key(|(at, _)| *at);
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
        Metric::NetworkDown => point.net_rx_bps,
        Metric::NetworkUp => point.net_tx_bps,
        Metric::NetworkBoth => point.net_rx_bps.zip(point.net_tx_bps).map(|(down, up)| down + up),
        Metric::GpuLoad => point.gpu.map(f64::from),
        Metric::Temperature => point.temperature.map(f64::from),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::made;
    use crate::testrig::live;
    use dyno_core::time::Timestamp;

    const SECOND: Duration = Duration::from_secs(1);

    fn reading(at: i64, cpu: f32) -> LiveUpdate {
        let mut update = live(1.0);
        update.system.at = Timestamp(at);
        update.system.cpu.total = cpu;
        update
    }

    fn hears(known: &mut Known, update: LiveUpdate) {
        known.now.came(made::answer(1, Ok(update)));
        known.heard(&made::standing(1));
    }

    fn widget(kind: DashboardKind) -> DashboardWidget {
        DashboardWidget::new(kind, Metric::CpuTotal)
    }

    #[test]
    fn a_graph_begins_with_the_history_and_has_gaps_where_nothing_was_measured() {
        let mut known = Known::default();
        hears(&mut known, reading(100_000, 40.0));
        // The same reading, sent again to a page that came.
        hears(&mut known, reading(100_000, 99.0));
        let point = |at, cpu| HistoryPoint {
            cpu,
            ..dyno_core::history::point_from(&reading(at, cpu).system)
        };
        let points = vec![point(40_000, 10.0), point(45_000, 20.0), point(100_000, 1.0)];
        known.fills_with(&points);
        let line = known.line(&Metric::CpuTotal, 100_000, 10);
        let want = [None, None, None, Some(10.0), Some(20.0), None, None, None, None, Some(40.0)];
        assert_eq!(line, want, "each part is ten seconds");
        assert!(
            known.line(&Metric::Process("x".into()), 100_000, 10).is_empty(),
            "nothing is kept of it"
        );
    }

    // clock: data — the moments are arguments; nothing here waits
    #[test]
    fn only_what_is_seen_is_asked_for_and_no_question_twice() {
        let (mut known, start) = (Known::default(), Instant::now());
        known.sees([widget(DashboardKind::Health)].iter());
        assert_eq!(known.due(start), [Topic::Health, Topic::Week, Topic::Usual]);
        assert_eq!(known.due(start + 60 * SECOND), [], "the first questions are still open");
        let refused = || made::answer(1, Err(CommandError::unavailable()));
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
    fn two_widgets_with_one_counter_ask_for_it_once() {
        let of = |kind, path: &str| DashboardWidget::new(kind, Metric::PerfCounter(path.into()));
        let widgets = [
            of(DashboardKind::Graph, "\\Memory\\Free"),
            of(DashboardKind::BigNumber, "\\Memory\\Free"),
            of(DashboardKind::Bars, "\\Memory\\Used"),
        ];
        let mut known = Known::default();
        known.sees(widgets.iter());
        assert_eq!(known.paths(), ["\\Memory\\Free", "\\Memory\\Used"]);
    }

    #[test]
    fn news_asks_again_also_while_a_question_is_open() {
        let (mut known, start) = (Known::default(), Instant::now());
        known.sees([widget(DashboardKind::Events)].iter());
        assert!(known.due(start).contains(&Topic::Alerts));
        known.soon(Topic::Alerts);
        assert_eq!(known.due(start), [], "one is open");
        known.came(Topic::Alerts, HistoryRange::Day, made::answer(1, Ok(Found::Alerts(Vec::new()))));
        assert_eq!(known.due(start), [Topic::Alerts], "the news came after the question");
    }

    /// The diagnosis stays what it is, also when another agent came: it looks at everything.
    #[test]
    fn another_agent_is_asked_for_everything_but_the_diagnosis() {
        let (mut known, start) = (Known::default(), Instant::now());
        known.sees([widget(DashboardKind::Events), widget(DashboardKind::Cpu)].iter());
        known.soon(Topic::Diagnosis);
        let all = known.due(start);
        for topic in &all {
            known.came(*topic, HistoryRange::Day, made::answer(1, Err(CommandError::unavailable())));
        }
        assert_eq!(known.due(start), []);
        known.anew();
        let again: Vec<_> = all.into_iter().filter(|t| *t != Topic::Diagnosis).collect();
        assert!(again.contains(&Topic::Alerts) && again.contains(&Topic::LastHour));
        assert_eq!(known.due(start), again);
    }

    #[test]
    fn the_history_fills_a_gap_and_leaves_what_was_measured() {
        let mut known = Known::default();
        hears(&mut known, reading(10_000, 40.0));
        hears(&mut known, reading(60_000, 50.0));
        let point = |at, cpu| HistoryPoint {
            cpu,
            ..dyno_core::history::point_from(&reading(at, cpu).system)
        };
        known.fills_with(&[point(12_000, 1.0), point(30_000, 2.0), point(58_000, 3.0)]);
        assert_eq!(known.past[&Metric::CpuTotal], [(10_000, 40.0), (30_000, 2.0), (60_000, 50.0)]);
    }

    /// The line has the unit of the value beside it: how busy the disk is, not its bytes.
    #[test]
    fn the_line_of_the_disk_is_how_busy_it_is() {
        use dyno_core::metrics::Reading;
        let mut known = Known::default();
        let mut busy = |at, busy| {
            let mut update = reading(at, 1.0);
            let rates = dyno_core::metrics::DiskRates {
                read_bps: 5e8,
                write_bps: 0.0,
            };
            (update.system.disk_io.busy, update.system.disk_io.rates) = (busy, Reading::Available(rates));
            hears(&mut known, update);
        };
        busy(1_000, Reading::Available(40.0));
        busy(2_000, Reading::unavailable("It is not told."));
        assert_eq!(known.past[&Metric::DiskActivity], [(1_000, 40.0)]);
        assert_eq!(known.past[&Metric::NetworkDown].len(), 2, "the others go on");
    }

    /// The person set the clock back, or the system did. The readings go in the order in which they were made.
    #[test]
    fn after_a_clock_that_was_set_back_the_line_goes_on() {
        let mut known = Known::default();
        for (second, cpu) in [(990, 10.0), (1000, 20.0), (400, 30.0), (400, 99.0), (410, 40.0)] {
            hears(&mut known, reading(second * 1000, cpu));
        }
        let line = |known: &Known| known.line(&Metric::CpuTotal, 20_000, 3);
        assert_eq!(line(&known), [Some(10.0), Some(30.0), Some(40.0)]);
        // The history has a point from before, which is later by the clock of now.
        known.fills_with(&[HistoryPoint {
            at: Timestamp(700_000),
            cpu: 77.0,
            ..HistoryPoint::default()
        }]);
        hears(&mut known, reading(420_000, 50.0));
        assert_eq!(line(&known), [Some(30.0), Some(40.0), Some(50.0)]);
    }

    #[test]
    fn an_hour_is_kept_and_not_more() {
        let mut past = Vec::new();
        for second in 0..5_000 {
            push(&mut past, second * 1000, second as f64);
        }
        let (first, last) = (past[0].0, past.last().unwrap().0);
        assert_eq!(last, 4_999_000);
        // What is older goes a minute's worth at a time.
        assert!((KEPT..=KEPT + 61_000).contains(&(last - first)), "{first}");
    }
}
