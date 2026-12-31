//! "Is this normal?" in the agent (WP-25): learns baselines from the history tiers (cached for half an hour), compares
//! the last few minutes with them and answers the Baselines request; optionally raises an alarm when something stays
//! strongly above its usual for several minutes. The statistics are in `dyno_core::baseline`; this module only gathers
//! values from the store and the recent samples. Which alarms are open is read from the alarms themselves, so that one of an
//! earlier run ends too.

use crate::agent::{lock, now, Shared};
use crate::store::{Store, StoreError, FIRST_SEEN_KEY};
use dyno_core::alarms::feed::{from_baseline, Condition, Source};
use dyno_core::alarms::Alarm;
use dyno_core::baseline::{
    judge, learn, learning_days, learning_status, ready_time, Baseline, BaselineItem, BaselineMetric, BaselineOverview, BaselineSettings,
    Judgement, Learning, Persistence, State, Strength,
};
use dyno_core::grouping::AppGroup;
use dyno_core::hardware::Confidence;
use dyno_core::history::{AppMinute, HistoryPoint, Tier};
use dyno_core::metrics::SystemSample;
use dyno_core::time::{LocalZone, Timestamp, DAY, MINUTE};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Remembers when Dyno first saw this machine, at every agent start: the learning counts from the first start, also of an
/// agent that no window has asked yet (the Windows `Run` entry at logon). None when the store cannot say.
///
/// A stored time that cannot be read starts over from now, and one more than a day after now (a clock that once ran
/// ahead) is moved back to now, so the first sighting only ever moves earlier; both are logged.
pub fn on_start(store: &Store, t: Timestamp) -> Option<Timestamp> {
    if let Ok(Some(raw)) = store.meta(FIRST_SEEN_KEY) {
        if raw.parse::<i64>().is_err() {
            log::warn!(RawLen = raw.len(); "Baselines: stored first-seen time unreadable; learning starts from now");
        }
    }
    match store.first_seen(t) {
        Ok(f) if f.since(t) > DAY => {
            log::warn!(FirstSeenMs = f.millis(), NowMs = t.millis(); "Baselines: first-seen time is in the future; moved back to now");
            match store.set_meta(FIRST_SEEN_KEY, &t.millis().to_string()) {
                Ok(()) => Some(t),
                Err(e) => {
                    log::warn!(ErrorChain = e.to_string().as_str(); "Baselines: could not store the corrected first-seen time");
                    Some(t)
                }
            }
        }
        Ok(f) => Some(f),
        Err(e) => {
            log::warn!(ErrorChain = e.to_string().as_str(); "Baselines: first-seen time unavailable; learning starts over");
            None
        }
    }
}

/// Logs where the learning stands at start (ER-27): the data folder's kind and the store's (a fresh or in-memory store
/// restarts the learning), the first-seen time and the days counted by the rule.
pub fn log_start(
    folder: &str,
    store: &str,
    first_seen: Option<Timestamp>,
    settings: &BaselineSettings,
    t: Timestamp,
    zone: &dyn LocalZone,
) {
    let days = first_seen.map_or(0, |f| learning_days(f, t, zone));
    let needed = settings.clamped().learning_days;
    let ready_at = first_seen.map_or(-1, |f| ready_time(f, needed, zone).millis());
    log::info!(
        DataFolder = folder,
        Store = store,
        FirstSeenMs = first_seen.map_or(-1, |f| f.millis()),
        DaysDone = days,
        DaysNeeded = needed,
        ReadyAtMs = ready_at,
        Enabled = settings.enabled,
        Rule = dyno_core::baseline::LEARNING_RULE;
        "Baselines learning at start"
    );
}

/// Baselines are learned from this many days of history.
pub const LEARN_DAYS: i64 = 28;
/// A learned set is reused this long.
pub const CACHE_FOR: Duration = Duration::from_secs(30 * 60);
/// The current value is the mean of this many minutes.
pub const RECENT_MINUTES: i64 = 5;
/// Alarms are evaluated this often ...
pub const EVALUATE_EVERY: Duration = Duration::from_secs(60);
/// ... and need this many evaluations in a row (five minutes) before they fire.
pub const ALARM_STREAK: u32 = 5;
/// Apps considered: the busiest by memory.
pub const MAX_APPS: usize = 12;
/// Items returned at most.
pub const MAX_ITEMS: usize = 30;

type AppKey = (String, BaselineMetric);
/// `(time, value)` pairs.
type Series = Vec<(Timestamp, f64)>;

struct Learned {
    at: Instant,
    system: Vec<(BaselineMetric, Baseline)>,
    apps: HashMap<AppKey, Baseline>,
    app_names: Vec<String>,
}

/// The cache and the alarm bookkeeping.
#[derive(Default)]
pub struct BaselineCentre {
    learned: Mutex<Option<Learned>>,
    persistence: Mutex<Persistence>,
}

impl BaselineCentre {
    /// An empty centre.
    pub fn new() -> BaselineCentre {
        BaselineCentre::default()
    }

    /// Drops what was learned (settings changed, or history was cleared).
    pub fn forget(&self) {
        *lock(&self.learned) = None;
    }

    /// Learns from the store if the cache is stale. `apps` are the apps to learn per-app baselines for. What can't be read is not learned as
    /// "nothing is usual here": the cache stays as it was.
    fn ensure(&self, store: &Store, apps: &[String], t: Timestamp, zone: &dyn LocalZone) -> Result<(), StoreError> {
        let mut cache = lock(&self.learned);
        let fresh = cache
            .as_ref()
            .is_some_and(|l| l.at.elapsed() < CACHE_FOR && apps.iter().all(|a| l.app_names.contains(a)));
        if fresh {
            return Ok(());
        }
        let from = t.minus(LEARN_DAYS * DAY);
        let points = store.points(Tier::QuarterHour, from, t)?;
        let disks = if cfg!(target_os = "macos") {
            from_one_count(&points, crate::old_history::reaches_to(store))
        } else {
            &points
        };
        let of = |m| if m == BaselineMetric::DiskWrite { disks } else { &points[..] };
        let system = BaselineMetric::SYSTEM
            .iter()
            .map(|m| (*m, learn(&series(of(*m), *m), zone)))
            .collect();
        let rows = if apps.is_empty() {
            Vec::new()
        } else {
            store.app_minutes_named(apps, from, t)?
        };
        let mut by_app: BTreeMap<&str, (Series, Series)> = BTreeMap::new();
        for r in &rows {
            let e = by_app.entry(r.app.as_str()).or_default();
            e.0.push((r.at, f64::from(r.cpu)));
            e.1.push((r.at, r.memory as f64));
        }
        let mut learned = HashMap::new();
        for (app, (cpu, mem)) in by_app {
            learned.insert((app.to_string(), BaselineMetric::AppCpu), learn(&cpu, zone));
            learned.insert((app.to_string(), BaselineMetric::AppMemory), learn(&mem, zone));
        }
        *cache = Some(Learned {
            at: Instant::now(),
            system,
            apps: learned,
            app_names: apps.to_vec(),
        });
        Ok(())
    }

    /// The comparison of the last minutes with the baselines.
    ///
    /// # Errors
    /// The store could not be read. Nobody takes that for a computer where nothing is unusual.
    pub fn overview(&self, shared: &Shared) -> Result<BaselineOverview, StoreError> {
        let mut overview = self.compare(shared, &[])?;
        overview.items.truncate(MAX_ITEMS);
        Ok(overview)
    }

    /// Every comparison, the unusual ones first. These `apps` are compared too when they aren't among the busiest.
    fn compare(&self, shared: &Shared, apps: &[String]) -> Result<BaselineOverview, StoreError> {
        let t = now();
        let (settings, zone, first_seen, recent, current_apps) = {
            let core = lock(&shared.core);
            let first = core.store.first_seen(t)?;
            let recent: Vec<SystemSample> = core
                .recent
                .iter()
                .filter(|s| t.since(s.at) <= RECENT_MINUTES * MINUTE)
                .cloned()
                .collect();
            let rows = core.store.app_minutes(t.minus(RECENT_MINUTES * MINUTE), t)?;
            let current = current_apps(&rows, &core.latest.groups, apps);
            (core.settings.baselines, core.zone.clone(), first, recent, current)
        };
        let learning = learning_status(&settings, Some(first_seen), t, zone.as_ref());
        let mut overview = BaselineOverview {
            at: t,
            learning,
            items: Vec::new(),
        };
        if !matches!(learning, Learning::Ready { .. }) {
            return Ok(overview);
        }
        let names: Vec<String> = current_apps.iter().map(|a| a.0.clone()).collect();
        {
            let core = lock(&shared.core);
            self.ensure(&core.store, &names, t, zone.as_ref())?;
        }
        let cache = lock(&self.learned);
        let Some(l) = cache.as_ref() else { return Ok(overview) };
        let mut items = Vec::new();
        for (metric, baseline) in &l.system {
            if let Some(v) = system_value(&recent, *metric) {
                items.push(item("System", *metric, v, &judge(baseline, *metric, v, t, zone.as_ref())));
            }
        }
        for (app, cpu, mem) in &current_apps {
            for (metric, v) in [(BaselineMetric::AppCpu, *cpu), (BaselineMetric::AppMemory, *mem)] {
                let (Some(v), Some(b)) = (v, l.apps.get(&(app.clone(), metric))) else {
                    continue;
                };
                items.push(item(app, metric, v, &judge(b, metric, v, t, zone.as_ref())));
            }
        }
        // Unusual first, then the strongest, then the rest in a stable order.
        items.sort_by_key(|i| {
            (
                std::cmp::Reverse(rank(&i.judgement)),
                i.subject != "System",
                i.subject.clone(),
                i.label.clone(),
            )
        });
        overview.items = items;
        Ok(overview)
    }

    /// Raises an alarm for each value that stayed strongly above its usual for [`ALARM_STREAK`] evaluations (only when the user turned
    /// baseline alarms on), and tells each open one how it stands now.
    pub fn evaluate_alarms(&self, shared: &Arc<Shared>) {
        let (settings, open): (BaselineSettings, _) = {
            let core = lock(&shared.core);
            (core.settings.baselines, open(&core.alarms.all()))
        };
        let t = now();
        if !settings.enabled || !settings.alarms {
            for (subject, metric) in open {
                tell(shared, &subject, metric, Condition::Over, t);
            }
            return;
        }
        let apps: Vec<String> = open
            .iter()
            .filter(|(_, metric)| BaselineMetric::APP.contains(metric))
            .map(|(app, _)| app.clone())
            .collect();
        let o = match self.compare(shared, &apps) {
            Ok(o) => o,
            Err(e) => {
                // What was raised stays, and what was counted: nobody knows whether the values are back.
                log::error!("dyno-agent: the baselines could not be compared, because the store could not be read: {e}");
                return;
            }
        };
        let mut seen = Vec::new();
        for i in &o.items {
            let key = format!("{}:{:?}", i.subject, i.metric);
            seen.push(key.clone());
            let fires = lock(&self.persistence).update(&key, stands(&i.judgement) == Condition::Holds, ALARM_STREAK);
            // The streak is for a new alarm. One that is open hears each time that it still stands.
            let is_open = open.iter().any(|(subject, metric)| *metric == i.metric && *subject == i.subject);
            if fires || (is_open && stands(&i.judgement) == Condition::Holds) {
                let value = parse_current(&i.current);
                observe(shared, from_baseline(&i.subject, i.metric, value, &i.judgement, true), t);
            }
        }
        lock(&self.persistence).retain(&seen);
        for (subject, metric) in open {
            let found = o.items.iter().find(|i| i.metric == metric && i.subject == subject);
            let condition = match found {
                Some(i) => stands(&i.judgement),
                None if BaselineMetric::APP.contains(&metric) && ended(&lock(&shared.core).latest.groups, &subject) => Condition::Over,
                None => Condition::NotKnown,
            };
            if condition != Condition::Holds {
                tell(shared, &subject, metric, condition, t);
            }
        }
    }
}

/// What the open baseline alarms are about: "System" or an app, and the value.
fn open(alarms: &[Alarm]) -> Vec<(String, BaselineMetric)> {
    let about = |a: &Alarm| {
        let name = Source::Baseline.name_in(&a.rule)?;
        let subject = a.key.strip_prefix(&a.rule)?.strip_prefix(':')?;
        let mut all = BaselineMetric::SYSTEM.into_iter().chain(BaselineMetric::APP);
        let metric = all.find(|m| m.key().eq_ignore_ascii_case(name))?;
        Some((subject.to_owned(), metric))
    };
    alarms.iter().filter(|a| a.state.holds()).filter_map(about).collect()
}

/// Whether the value is far above its usual. Without a baseline that can be relied on nobody can tell.
fn stands(j: &Judgement) -> Condition {
    match j.state {
        State::NoBaseline | State::NotJudged => Condition::NotKnown,
        State::Higher(Strength::Strong) if j.confidence < Confidence::Medium => Condition::NotKnown,
        State::Higher(Strength::Strong) => Condition::Holds,
        State::Higher(Strength::Notable) | State::Lower(_) | State::Usual => Condition::Over,
    }
}

/// Whether the app no longer runs. An empty list of apps is one that nobody has read yet.
fn ended(running: &[AppGroup], app: &str) -> bool {
    !running.is_empty() && running.iter().all(|g| g.name != app)
}

/// Tells the open alarm of this value how it stands.
fn tell(shared: &Arc<Shared>, subject: &str, metric: BaselineMetric, condition: Condition, t: Timestamp) {
    let mut o = from_baseline(subject, metric, 0.0, &Judgement::not_judged("Usual again", ""), false);
    o.condition = condition;
    observe(shared, o, t);
}

fn parse_current(text: &str) -> f64 {
    text.chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect::<String>()
        .parse()
        .unwrap_or(0.0)
}

fn rank(j: &Judgement) -> u8 {
    match j.state {
        State::Higher(Strength::Strong) | State::Lower(Strength::Strong) => 3,
        State::Higher(Strength::Notable) | State::Lower(Strength::Notable) => 2,
        State::Usual => 1,
        State::NotJudged | State::NoBaseline => 0,
    }
}

fn item(subject: &str, metric: BaselineMetric, v: f64, j: &Judgement) -> BaselineItem {
    BaselineItem {
        id: format!("{}:{subject}", metric.key()),
        subject: subject.into(),
        metric,
        label: metric.label().into(),
        current: metric.format(v),
        judgement: j.clone(),
    }
}

fn observe(shared: &Arc<Shared>, o: dyno_core::alarms::feed::Observation, t: Timestamp) {
    let mut core = lock(&shared.core);
    let core = &mut *core;
    let changes = core.alarms.observe(&core.store, o, t);
    for c in &changes {
        let _ = core.recorder.on_alarm(&core.store, c, t);
    }
    crate::sampler::push_alarm_changes(shared, changes);
}

/// Called by the background thread every minute.
pub fn evaluate_alarms(shared: &Arc<Shared>) {
    shared.baselines.evaluate_alarms(shared);
}

/// The points whose disk rates can be compared with those of today. On a Mac the Dyno before this one counted the internal drive twice,
/// and its history reaches to `copied_to`: beside it, today's writes would always be "lower than usual".
fn from_one_count(points: &[HistoryPoint], copied_to: Result<Option<Timestamp>, String>) -> &[HistoryPoint] {
    match copied_to {
        Ok(None) => points,
        Ok(Some(last)) => &points[points.partition_point(|p| p.at <= last)..],
        Err(why) => {
            log::warn!(Why = why.as_str(); "Baselines: disk writes are not learned, because nobody knows which of them an earlier Dyno counted");
            &[]
        }
    }
}

/// One metric's history as `(time, value)`; points without a reading are skipped.
fn series(points: &[HistoryPoint], m: BaselineMetric) -> Series {
    points
        .iter()
        .filter_map(|p| {
            let v = match m {
                BaselineMetric::Cpu => Some(f64::from(p.cpu)),
                BaselineMetric::Memory => Some(f64::from(p.memory)),
                BaselineMetric::DiskWrite => p.disk_write_bps,
                BaselineMetric::Network => p.net_rx_bps.zip(p.net_tx_bps).map(|(rx, tx)| rx + tx),
                BaselineMetric::Temperature => p.temperature.map(f64::from),
                BaselineMetric::Gpu => p.gpu.map(f64::from),
                BaselineMetric::AppCpu | BaselineMetric::AppMemory => None,
            }?;
            Some((p.at, v))
        })
        .collect()
}

fn mean(values: impl Iterator<Item = f64>) -> Option<f64> {
    let (sum, n) = values.fold((0.0, 0u32), |(s, n), v| (s + v, n + 1));
    (n > 0).then(|| sum / f64::from(n))
}

/// The recent mean of a system metric from the recent samples.
fn system_value(recent: &[SystemSample], m: BaselineMetric) -> Option<f64> {
    match m {
        BaselineMetric::Cpu => mean(recent.iter().map(|s| f64::from(s.cpu.total))),
        BaselineMetric::Memory => mean(recent.iter().map(|s| f64::from(s.memory_percent()))),
        BaselineMetric::DiskWrite => mean(recent.iter().filter_map(|s| s.disk_io.rates.value().map(|r| r.write_bps))),
        BaselineMetric::Network => mean(recent.iter().filter_map(|s| s.network_totals().value().map(|(rx, tx)| rx + tx))),
        BaselineMetric::Temperature => mean(recent.iter().filter_map(|s| s.hottest().map(|t| f64::from(t.celsius)))),
        BaselineMetric::Gpu => mean(recent.iter().filter_map(|s| s.gpu.value().map(|g| f64::from(g.utilization)))),
        BaselineMetric::AppCpu | BaselineMetric::AppMemory => None,
    }
}

/// Apps in the last minutes with their mean CPU and memory: the biggest by memory first, and then these `more`. Of the ones that are not
/// among each minute's busiest it is what they use now. A value that nobody could read is missing.
fn current_apps(rows: &[AppMinute], running: &[AppGroup], more: &[String]) -> Vec<(String, Option<f64>, Option<f64>)> {
    let mut by: BTreeMap<&str, (f64, f64, u32)> = BTreeMap::new();
    for r in rows {
        let e = by.entry(r.app.as_str()).or_default();
        e.0 += f64::from(r.cpu);
        e.1 += r.memory as f64;
        e.2 += 1;
    }
    let mut means: Vec<(&str, f64, f64)> = by
        .into_iter()
        .map(|(a, (c, m, n))| (a, c / f64::from(n), m / f64::from(n)))
        .collect();
    means.sort_by(|a, b| b.2.total_cmp(&a.2));
    let wanted = |(place, mean): &(usize, (&str, f64, f64))| *place < MAX_APPS || more.iter().any(|a| a == mean.0);
    let mut v: Vec<_> = means
        .into_iter()
        .enumerate()
        .filter(wanted)
        .map(|(_, (app, cpu, memory))| (app.to_owned(), Some(cpu), Some(memory)))
        .collect();
    for app in more {
        if v.iter().any(|(there, ..)| there == app) {
            continue;
        }
        if let Some(g) = running.iter().find(|g| g.name == *app) {
            let (cpu, memory) = (g.cpu.copied().map(f64::from), g.memory.copied().map(|m| m as f64));
            v.push((app.clone(), cpu, memory));
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_core::process::{Measured, UnavailableReason};

    fn point(at: i64, cpu: f32) -> HistoryPoint {
        HistoryPoint {
            at: Timestamp(at),
            cpu,
            memory: 40.0,
            temperature: Some(50.0),
            ..Default::default()
        }
    }

    #[test]
    fn items_have_stable_ids_from_the_metric_and_the_subject() {
        let j = judge(
            &Baseline::default(),
            BaselineMetric::Cpu,
            5.0,
            Timestamp(0),
            &dyno_core::time::FixedZone::UTC,
        );
        assert_eq!(item("System", BaselineMetric::Cpu, 5.0, &j).id, "cpu:System");
        assert_eq!(item("Chrome", BaselineMetric::AppMemory, 5.0, &j).id, "appMemory:Chrome");
        for m in BaselineMetric::SYSTEM.iter().chain(BaselineMetric::APP.iter()) {
            assert_eq!(serde_json::to_value(m).unwrap(), m.key(), "the key is the wire name");
        }
    }

    #[test]
    fn disk_writes_that_were_counted_twice_are_not_learned() {
        let points = [point(10, 1.0), point(20, 1.0), point(30, 1.0)];
        let learned = |copied_to| {
            let from = from_one_count(&points, copied_to);
            from.iter().map(|p| p.at.0).collect::<Vec<_>>()
        };
        assert_eq!(learned(Ok(None)), [10, 20, 30], "there was no earlier Dyno");
        assert_eq!(learned(Ok(Some(Timestamp(20)))), [30]);
        assert_eq!(learned(Ok(Some(Timestamp(40)))), [0; 0]);
        assert_eq!(learned(Err("junk".into())), [0; 0]);
    }

    /// The same through the store: a computer that writes as always is not unusual after the change.
    #[test]
    fn a_mac_that_writes_as_before_is_not_below_its_usual() {
        let store = Store::memory().unwrap();
        let zone = dyno_core::time::FixedZone::UTC;
        let t = Timestamp(100 * DAY);
        let counts = |store: &Store, from: i64, to: i64, bps: f64| {
            for quarter in from..to {
                let mut p = point(t.0 - quarter * 15 * MINUTE, 5.0);
                p.disk_write_bps = Some(bps);
                store.put_point(Tier::QuarterHour, &p).unwrap();
            }
        };
        counts(&store, 1, 20 * 96, 200e6);
        let judged = |store: &Store| {
            let centre = BaselineCentre::new();
            centre.ensure(store, &[], t, &zone).unwrap();
            let learned = lock(&centre.learned);
            let system = &learned.as_ref().unwrap().system;
            let (_, usual) = system.iter().find(|(m, _)| *m == BaselineMetric::DiskWrite).unwrap();
            judge(usual, BaselineMetric::DiskWrite, 100e6, t, &zone).state
        };
        assert!(matches!(judged(&store), State::Lower(_)), "it sees the step: {:?}", judged(&store));
        let note = serde_json::json!({"at": t.0, "until": t.0 - 15 * MINUTE, "folder": "", "rows": [], "missing": [], "unknown": [],
            "setAside": [], "wakes": 0, "wolDevices": 0, "files": dyno_core::old_history::TakenFiles::default(), "seen": true});
        store.set_meta("oldHistory.takenOver", &note.to_string()).unwrap();
        let state = judged(&store);
        if cfg!(target_os = "macos") {
            assert!(matches!(state, State::NoBaseline | State::NotJudged), "{state:?}");
        } else {
            assert!(matches!(state, State::Lower(_)), "only a Mac counted twice: {state:?}");
        }
    }

    #[test]
    fn series_skip_missing_readings() {
        let mut p = point(0, 10.0);
        p.temperature = None;
        let pts = [p, point(1, 20.0)];
        assert_eq!(series(&pts, BaselineMetric::Cpu).len(), 2);
        assert_eq!(series(&pts, BaselineMetric::Temperature).len(), 1);
        assert!(series(&pts, BaselineMetric::Gpu).is_empty());
        assert!(series(&pts, BaselineMetric::AppCpu).is_empty());
    }

    #[test]
    fn apps_are_ranked_by_memory_and_capped() {
        let rows: Vec<AppMinute> = (0..20)
            .flat_map(|i| {
                (0..2).map(move |m| AppMinute {
                    at: Timestamp(m * MINUTE),
                    app: format!("app{i}"),
                    cpu: 2.0,
                    memory: (i as u64 + 1) * 1_000,
                })
            })
            .collect();
        let apps = current_apps(&rows, &[], &[]);
        assert_eq!(apps.len(), MAX_APPS);
        assert_eq!(apps[0].0, "app19");
        assert_eq!((apps[0].1, apps[0].2), (Some(2.0), Some(20_000.0)));
    }

    fn running(name: &str, cpu: Measured<f32>) -> AppGroup {
        AppGroup {
            id: name.into(),
            name: name.into(),
            exe: None,
            pids: vec![1],
            started: None,
            cpu,
            memory: Measured::Value(500),
            disk_bps: Measured::Value(0.0),
            partial: false,
        }
    }

    /// An app that calmed down is no longer among the busiest: exactly then its open alarm has to end.
    #[test]
    fn an_app_with_an_open_alarm_is_compared_also_when_it_is_not_among_the_busiest() {
        let row = |app: &str, memory| AppMinute {
            at: Timestamp(0),
            app: app.into(),
            cpu: 9.0,
            memory,
        };
        let mut rows: Vec<_> = (0..MAX_APPS).map(|i| row(&format!("app{i}"), 1_000)).collect();
        rows.push(row("small", 10));
        let apps = [
            running("calm", Measured::Value(0.5)),
            running("secret", Measured::unavailable(UnavailableReason::NeedsAdmin)),
        ];
        let more = ["small", "calm", "secret", "gone"].map(String::from);
        let found = current_apps(&rows, &apps, &more);
        assert_eq!(
            found[MAX_APPS..],
            [
                ("small".to_owned(), Some(9.0), Some(10.0)),
                ("calm".to_owned(), Some(0.5), Some(500.0)),
                ("secret".to_owned(), None, Some(500.0)),
            ]
        );
        assert!(ended(&apps, "gone") && !ended(&apps, "calm"));
        assert!(!ended(&[], "gone"), "nobody has read the apps yet");
    }

    #[test]
    fn only_a_judgement_ends_an_alarm() {
        let of = |state, confidence| {
            stands(&Judgement {
                state,
                confidence,
                ..Judgement::not_judged("", "")
            })
        };
        for (state, confidence, wanted) in [
            (State::Higher(Strength::Strong), Confidence::Medium, Condition::Holds),
            (State::Higher(Strength::Strong), Confidence::Low, Condition::NotKnown),
            (State::Higher(Strength::Notable), Confidence::High, Condition::Over),
            (State::Usual, Confidence::Low, Condition::Over),
            (State::Lower(Strength::Strong), Confidence::High, Condition::Over),
            (State::NoBaseline, Confidence::Low, Condition::NotKnown),
            (State::NotJudged, Confidence::High, Condition::NotKnown),
        ] {
            assert_eq!(of(state, confidence), wanted, "{state:?} {confidence:?}");
        }
    }

    /// The alarm of each value is found again by what stands in the store. An app's name may hold a colon.
    #[test]
    fn an_open_alarm_says_what_it_is_about() {
        use dyno_core::alarms::{AlarmConfig, AlarmEngine};
        let mut e = AlarmEngine::new(AlarmConfig::default(), dyno_core::time::FixedZone::shared(0));
        let j = Judgement::not_judged("Higher than usual", "");
        let mut wanted: Vec<_> = BaselineMetric::SYSTEM.map(|m| ("System".to_owned(), m)).into();
        wanted.extend(BaselineMetric::APP.map(|m| ("App: one".to_owned(), m)));
        for (n, (subject, metric)) in wanted.iter().enumerate() {
            e.apply(from_baseline(subject, *metric, 1.0, &j, true).into_event(Timestamp(n as i64)));
        }
        let mut found = open(&e.alarms());
        let by = |m: &(String, BaselineMetric)| m.1.key();
        found.sort_by_key(by);
        wanted.sort_by_key(by);
        assert_eq!(found, wanted);
        e.apply(from_baseline("System", BaselineMetric::Cpu, 1.0, &j, false).into_event(Timestamp(99)));
        assert!(
            !open(&e.alarms()).contains(&("System".to_owned(), BaselineMetric::Cpu)),
            "it returned"
        );
    }

    #[test]
    fn current_values_come_from_the_recent_samples() {
        let mut platform = dyno_platform::fake::Fake::new().platform();
        let mut a = platform.sensors.sample(Timestamp(0)).unwrap();
        let mut b = a.clone();
        a.cpu.total = 10.0;
        b.cpu.total = 30.0;
        assert_eq!(system_value(&[a.clone(), b.clone()], BaselineMetric::Cpu), Some(20.0));
        assert_eq!(system_value(&[], BaselineMetric::Cpu), None);
        assert!(system_value(&[a], BaselineMetric::AppCpu).is_none());
        assert!(system_value(&[b], BaselineMetric::Network).is_some());
    }

    #[test]
    fn items_rank_unusual_first_and_parse_back() {
        let strong = Judgement {
            state: State::Higher(Strength::Strong),
            ..Judgement::not_judged("", "")
        };
        let usual = Judgement {
            state: State::Usual,
            ..Judgement::not_judged("", "")
        };
        assert!(rank(&strong) > rank(&usual) && rank(&usual) > rank(&Judgement::not_judged("", "")));
        assert_eq!(parse_current("72%"), 72.0);
        assert_eq!(parse_current("1.5 GB"), 1.5);
        assert_eq!(parse_current("x"), 0.0);
    }
}
