//! The sampling loop (ADR 0002): measures, writes history, lets the alerts react, and pushes a live update
//! to every subscriber. One thread; a panic in a tick is caught and the loop goes on.

use crate::agent::{lock, now, Shared, RECENT_SAMPLES};
use dyno_core::grouping::{group, AppGroup};
use dyno_core::metrics::{derive_pressure, MemoryPressure, SystemSample};
use dyno_core::ports::{PlatformError, ProcessSource, SystemSensors};
use dyno_core::process::{is_program, Measured, ProcessSample, UnavailableReason};
use dyno_core::protocol::{LiveDetail, LiveUpdate, Message, Overhead, OwnCost, TimelineEvent, TimelineEventKind};
use dyno_core::recorder::system_interval_ms;
use dyno_core::sampling::{intervals, Intervals, Load};
use dyno_core::time::Timestamp;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The most groups sent as "top" lists.
const TOP: usize = 6;
/// Other users' processes are folded into one "Other users" row (off while Dyno runs as administrator).
const GROUP_OTHER_USERS: bool = true;

/// What the loop keeps between ticks.
pub struct Sampler {
    sensors: Box<dyn SystemSensors>,
    processes: Box<dyn ProcessSource>,
    last_processes: Option<Instant>,
    /// `None` until the agent found itself in the list of processes.
    own: Option<OwnCost>,
    ticks: u64,
    /// Ticks in a row at which the system could not be measured.
    missed: u32,
    last_pinned: Option<Instant>,
    /// Where the process table came from (the helper's part of it), kept between the ticks that read it.
    provenance: dyno_core::others::ProcessProvenance,
    disks_failed: Failing,
    prune_failed: Failing,
    /// The system whose processes are listed, as [`std::env::consts::OS`] names it.
    os: &'static str,
}

/// A write that is tried again and again. Its failure is told once, and again when it is another one.
#[derive(Default)]
struct Failing(Option<String>);

impl Failing {
    /// What there is to say after a try.
    fn news(&mut self, tried: Result<(), crate::store::StoreError>) -> Option<String> {
        let failed = tried.err().map(|e| e.to_string());
        let is_news = failed != self.0;
        self.0 = failed;
        self.0.clone().filter(|_| is_news)
    }

    fn after(&mut self, what: &str, tried: Result<(), crate::store::StoreError>) {
        if let Some(why) = self.news(tried) {
            log::error!("dyno-agent: {what}, and it is tried again: {why}");
        }
    }
}

impl Sampler {
    /// A sampler over the two ports.
    pub fn new(sensors: Box<dyn SystemSensors>, processes: Box<dyn ProcessSource>) -> Sampler {
        Sampler {
            sensors,
            processes,
            last_processes: None,
            own: None,
            ticks: 0,
            missed: 0,
            last_pinned: None,
            provenance: Default::default(),
            disks_failed: Failing::default(),
            prune_failed: Failing::default(),
            os: std::env::consts::OS,
        }
    }

    /// Runs until the agent is stopped.
    pub fn run(mut self, shared: &Arc<Shared>) {
        while !shared.stopped() {
            let started = Instant::now();
            let iv = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.tick(shared))) {
                Ok(iv) => iv,
                Err(_) => {
                    log::error!("dyno-agent: a sampling tick panicked; continuing");
                    Intervals {
                        system_ms: 2_000,
                        process_ms: 10_000,
                    }
                }
            };
            let spent = started.elapsed();
            shared.sleep(
                Duration::from_millis(u64::from(iv.system_ms))
                    .saturating_sub(spent)
                    .max(Duration::from_millis(50)),
            );
        }
    }

    /// One tick: returns the intervals to use next.
    pub fn tick(&mut self, shared: &Arc<Shared>) -> Intervals {
        let t = now();
        let (settings, recorder_on, on_battery) = {
            let core = lock(&shared.core);
            (
                core.settings.sampling,
                core.settings.flight_recorder,
                core.recent.back().is_some_and(|s| s.on_battery().value() == Some(&true)),
            )
        };
        let watching = shared.watching();
        // A process page opened, or its "Try again" was clicked: the helper is asked at once, not after its quiet window.
        if shared.take_processes_asked() {
            self.processes.retry_helper();
        }
        let own_cpu = self.cpu_for_pace();
        let iv = intervals(
            settings,
            Load {
                watching,
                on_battery,
                own_cpu,
            },
        );
        // The flight recorder wants a one-second system sample while that is cheap; the process table keeps its pace.
        let iv = Intervals {
            system_ms: system_interval_ms(iv.system_ms, recorder_on, on_battery, own_cpu),
            process_ms: iv.process_ms,
        };
        let mut sample = match self.sensors.sample(t) {
            Ok(sample) => sample,
            Err(why) => {
                self.not_measured(shared, &why);
                return iv;
            }
        };
        if std::mem::take(&mut self.missed) > 0 {
            log::info!("dyno-agent: the system can be measured again");
        }
        sample.at = t;
        let process_due = self
            .last_processes
            .is_none_or(|l| l.elapsed() >= Duration::from_millis(u64::from(iv.process_ms)))
            || (watching == Some(LiveDetail::Processes)
                && self
                    .last_processes
                    .is_none_or(|l| l.elapsed() >= Duration::from_millis(u64::from(iv.system_ms))));
        let table = process_due.then(|| {
            self.last_processes = Some(Instant::now());
            let listed = self.processes.processes();
            let (procs, no_programs) = listed.into_iter().partition(|p| is_program(self.os, p.pid));
            lock(&shared.core).latest.no_programs = no_programs;
            self.provenance = self.processes.provenance();
            let groups = group(&procs);
            self.measure_self(&procs, shared.cores);
            (procs, groups)
        });
        let overhead = Overhead {
            agent: self.own,
            sampling_interval_ms: iv.system_ms,
            process_interval_ms: iv.process_ms,
        };
        // Throttling is judged here (an external tool may be read, so never under the core lock).
        let (throttle_events, throttle_confidence) = shared.hardware.on_sample(&sample);
        self.record(shared, &sample, table, overhead, t);
        if !throttle_events.is_empty() {
            crate::hardware::handle_events(shared, throttle_events, throttle_confidence, t);
        }
        crate::hardware::settle_throttling(shared, t);
        self.read_pinned_counters(shared, t);
        self.ticks += 1;
        iv
    }

    /// A tick without a sample. Nothing is stored, so the charts have a gap there, and no rule counts the time as if it had looked.
    fn not_measured(&mut self, shared: &Shared, why: &PlatformError) {
        if self.missed == 0 {
            log::warn!("dyno-agent: the system could not be measured, no sample is taken until it can: {why}");
        }
        self.missed = self.missed.saturating_add(1);
        let mut core = lock(&shared.core);
        let core = &mut *core;
        core.alerts.not_measured();
        for o in core.custom.not_measured(&core.settings.custom_alerts, &core.alarms.raised_rules()) {
            push_alarm_changes(shared, core.alarms.observe(&core.store, o, now()));
        }
    }

    /// Gives the pinned performance counters history in the background (WP-12): a slow, bounded reading that never
    /// waits for the OS and stretches when Dyno's own CPU is over its budget.
    fn read_pinned_counters(&mut self, shared: &Arc<Shared>, t: Timestamp) {
        if self
            .last_pinned
            .is_some_and(|l| l.elapsed() < crate::counters::pinned_period(self.cpu_for_pace()))
        {
            return;
        }
        let pinned = lock(&shared.core).settings.counters.pinned.clone();
        if pinned.is_empty() {
            return;
        }
        self.last_pinned = Some(Instant::now());
        shared.counters.poll_pinned(&pinned, t);
    }

    /// What the agent itself needs, from the process table.
    fn measure_self(&mut self, procs: &[ProcessSample], cores: Option<usize>) {
        self.own = procs.iter().find(|p| p.pid == std::process::id()).map(|me| OwnCost {
            // The table counts in shares of the whole computer.
            cpu: match cores {
                Some(cores) => me.cpu.map(|share| share * cores as f32),
                None => Measured::unavailable(UnavailableReason::NotSupported),
            },
            memory: me.memory,
        });
    }

    /// For the pace alone: only a load that was measured slows the measuring down.
    fn cpu_for_pace(&self) -> f32 {
        self.own.and_then(|own| own.cpu.value().copied()).unwrap_or(0.0)
    }

    /// A tick's recording without a fresh process table (the store-writer contract harness).
    #[cfg(test)]
    pub(crate) fn record_for_test(&mut self, shared: &Arc<Shared>, sample: &SystemSample, overhead: Overhead, t: Timestamp) {
        self.record(shared, sample, None, overhead, t);
    }

    /// A tick's recording with a process table (the store-writer contract harness).
    #[cfg(test)]
    pub(crate) fn record_with_table_for_test(
        &mut self,
        shared: &Arc<Shared>,
        sample: &SystemSample,
        table: (Vec<ProcessSample>, Vec<AppGroup>),
        overhead: Overhead,
        t: Timestamp,
    ) {
        self.record(shared, sample, Some(table), overhead, t);
    }

    fn record(
        &mut self,
        shared: &Arc<Shared>,
        sample: &SystemSample,
        table: Option<(Vec<ProcessSample>, Vec<AppGroup>)>,
        overhead: Overhead,
        t: Timestamp,
    ) {
        let fresh = table.is_some();
        let mut core = lock(&shared.core);
        if let Some((procs, groups)) = table {
            core.latest.processes = procs;
            core.latest.groups = groups;
        }
        core.recent.push_back(sample.clone());
        while core.recent.len() > RECENT_SAMPLES {
            core.recent.pop_front();
        }
        let core = &mut *core;
        core.recorder.turn(core.settings.flight_recorder);
        core.recorder.record(sample, &core.latest.groups);
        // The tick's writes (history, disks, prune, alerts, alarms) are one transaction, not one commit per statement under the
        // core lock (rule 85; ADR 0108 DY-7). What they announce waits for the commit: an app is never told of an alert or an
        // alarm change that was not stored, and a tick that was not stored leaves the history writer as it was.
        let mut before = crate::tick_state::TickState::of(core);
        let batch = core.store.batch();
        let mut news: Vec<News> = Vec::new();
        let groups_for_history: &[AppGroup] = if fresh { &core.latest.groups } else { &[] };
        if let Err(e) = core.writer.record(&core.store, sample, groups_for_history) {
            log::error!("dyno-agent: history write failed: {e}");
        }
        if t.millis() % 900_000 < 5_000 {
            self.disks_failed.after(
                "the free space of the disks could not be stored",
                core.writer.record_disks(&core.store, sample),
            );
        }
        let pruned = core.writer.prune(&core.store, core.settings.retention, t);
        self.prune_failed.after("old history could not be cleared away", pruned);
        let settings = core.settings.alerts;
        let groups = core.latest.groups.clone();
        let new_alerts = core.alerts.tick(&settings, sample, &groups, &[]);
        let custom_rules = core.settings.custom_alerts.clone();
        let observations: Vec<_> = core.custom.evaluate(t, &custom_rules, sample, &core.alarms.raised_rules());
        if !new_alerts.is_empty() || !observations.is_empty() || core.alarms.tick_due(t) {
            before.touch_alarms();
        }
        for a in new_alerts {
            // Two writers per alert (rule 85; Dyno ADR 0008, "Store writers"). The alarm is the user's main signal: its change is
            // its own savepoint (inside `alert`), stored and announced even when the alert's own rows cannot be stored.
            let changes = core.alarms.alert(&core.store, &a);
            for c in &changes {
                let _ = core.recorder.on_alarm(&core.store, c, t);
            }
            news.push(News::Alarms(changes));
            // The alert's rows, the second savepoint: all or none for this alert.
            let stored = core.store.atomic(|| {
                core.store.put_alert(&a)?;
                core.store.put_event(&TimelineEvent {
                    at: a.at,
                    kind: TimelineEventKind::Alert,
                    label: a.title.clone(),
                })
            });
            match stored {
                Ok(()) => {
                    core.alerts.stored(&a.id);
                    news.push(News::Alert(a));
                }
                Err(e) => {
                    // Undone alone: its rows are rolled back and it is not announced; its cooldown is taken back for a few
                    // tries (each repeats the alarm), then kept.
                    if core.alerts.unfire(&a.id, crate::rollup::MAX_RECORD_TRIES) {
                        log::error!("dyno-agent: an alert could not be stored: {e}; it can fire again at the next tick");
                    } else {
                        log::error!(
                            tries = crate::rollup::MAX_RECORD_TRIES;
                            "dyno-agent: an alert could not be stored: {e}; after its tries it keeps its cooldown and is not tried again until that ends"
                        );
                    }
                }
            }
        }
        for o in observations {
            let changes = core.alarms.observe(&core.store, o, t);
            for c in &changes {
                let _ = core.recorder.on_alarm(&core.store, c, t);
            }
            news.push(News::Alarms(changes));
        }
        news.push(News::Alarms(core.alarms.tick(&core.store, t)));
        match batch.commit() {
            Ok(()) => {
                for n in news {
                    match n {
                        News::Alarms(changes) => push_alarm_changes(shared, changes),
                        News::Alert(a) => shared.broadcast_alert(&a),
                    }
                }
            }
            Err(e) => {
                before.restore(core);
                let withheld = news
                    .iter()
                    .map(|n| match n {
                        News::Alarms(c) => c.len(),
                        News::Alert(_) => 1,
                    })
                    .sum::<usize>();
                log::error!(
                    withheld = withheld;
                    "dyno-agent: the tick's history, alerts and alarm changes were not stored ({e}); they are not announced, and the tick's state is put back so the next tick writes and announces them again"
                );
            }
        }
        let pressure = sample
            .memory
            .pressure
            .value()
            .copied()
            .unwrap_or_else(|| derive_pressure(&sample.memory));
        let (listed, other_users) = self.provenance.split(&core.latest.processes, GROUP_OTHER_USERS);
        let listed_groups = if other_users.is_some() {
            group(&listed)
        } else {
            core.latest.groups.clone()
        };
        let live = LiveUpdate {
            system: sample.clone(),
            pressure,
            top_cpu: top(&listed_groups, |g| f64::from(g.cpu_read())),
            top_memory: top(&listed_groups, |g| g.memory_read() as f64),
            overhead,
            processes: Some(listed),
            groups: Some(listed_groups),
            other_users,
            // The temperatures are WP-CNT's; the process list and the "Other users" total say who read them (WP-PROC).
            via: dyno_core::read_via::LiveVia {
                temperatures: shared.climate.live_via(),
                processes: self.provenance.processes.clone(),
                others: self.provenance.others.clone(),
                processes_hint: self.provenance.hint.clone(),
            },
        };
        core.latest.live = Some(live.clone());
        drop_pressure_unused(pressure);
        drop(groups);
        push_live(shared, &live);
    }
}

fn drop_pressure_unused(_: MemoryPressure) {}

/// What a tick announces to the connected apps once its writes are stored, in the order it happened.
enum News {
    /// Alarm changes.
    Alarms(Vec<dyno_core::alarms::AlarmChange>),
    /// A new alert.
    Alert(dyno_core::alerts::Alert),
}

/// Pushes alarm changes to every connected app.
pub fn push_alarm_changes(shared: &Shared, changes: Vec<dyno_core::alarms::AlarmChange>) {
    for c in changes {
        shared.broadcast_alarm(&c);
    }
}

fn top(groups: &[AppGroup], key: impl Fn(&AppGroup) -> f64) -> Vec<AppGroup> {
    let mut v: Vec<AppGroup> = groups.to_vec();
    v.sort_by(|a, b| key(b).total_cmp(&key(a)));
    v.truncate(TOP);
    v
}

/// The update trimmed to what a subscriber asked for.
pub fn for_detail(mut live: LiveUpdate, detail: LiveDetail) -> LiveUpdate {
    if detail != LiveDetail::Processes {
        live.processes = None;
        live.groups = None;
    }
    live
}

fn push_live(shared: &Shared, live: &LiveUpdate) {
    for s in lock(&shared.subs).iter() {
        if let Some(d) = s.wants() {
            let _ = s.tx.try_send(Message::Live(Box::new(for_detail(live.clone(), d))));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_write_that_goes_on_failing_is_told_once() {
        let refused = || Err(rusqlite::Error::InvalidQuery.into());
        let mut failing = Failing::default();
        assert!(failing.news(refused()).is_some());
        assert_eq!(failing.news(refused()), None);
        assert_eq!(failing.news(Ok(())), None);
        assert!(failing.news(refused()).is_some(), "it had worked in between");
    }
    use dyno_core::process::{Measured, UnavailableReason};
    use dyno_core::time::{HOUR, MINUTE};
    use dyno_platform::fake::{process, quiet_sample, Fake};

    fn always_on() -> dyno_core::alarms::custom::CustomAlertRule {
        dyno_core::alarms::custom::CustomAlertRule {
            id: "always".into(),
            name: "Always".into(),
            metric: dyno_core::alarms::custom::CustomMetric::CpuTotal,
            op: dyno_core::alarms::custom::CustomOp::Below,
            limit: 1_000.0,
            for_secs: 0,
            severity: dyno_core::health::Severity::Warning,
            enabled: true,
        }
    }

    /// A window that subscribes gets the newest reading at once. One that the sampler takes in that moment is newer, so it has to come after it:
    /// else the window goes back to the older one, and stays there until the next.
    #[test]
    fn a_new_subscription_never_goes_back_to_an_older_reading() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let fake = Fake::new();
        let (shared, sensors, processes) = Shared::build(
            crate::paths::Dirs::at(tmp.path().join("data")),
            fake.platform(),
            Box::new(fake.clone()),
            Box::new(|_| Ok(())),
        )
        .unwrap();
        let (tx, rx) = std::sync::mpsc::sync_channel(64);
        let detail = Arc::new(std::sync::atomic::AtomicU8::new(1));
        lock(&shared.subs).push(crate::agent::Sub {
            id: 1,
            detail: detail.clone(),
            tx,
            scans: Default::default(),
            volumes: Default::default(),
            jobs: Default::default(),
            pending: Default::default(),
        });
        let sampler = std::cell::RefCell::new(Sampler::new(sensors, processes));
        let overhead = Overhead {
            agent: None,
            sampling_interval_ms: 2_000,
            process_interval_ms: 10_000,
        };
        let measures = |second: i64| {
            let t = Timestamp(HOUR + second * 1_000);
            sampler.borrow_mut().record(&shared, &quiet_sample(t), None, overhead, t);
        };
        measures(1);
        // The sampler's thread waits for the core as long as somebody else has it.
        let waits = std::cell::Cell::new(false);
        let between = || match shared.core.try_lock().map(drop) {
            Ok(()) => measures(2),
            Err(_) => waits.set(true),
        };
        crate::handlers::subscribe_with(&shared, &crate::handlers::Conn { detail }, LiveDetail::Summary, &between).unwrap();
        if waits.get() {
            measures(2);
        }
        let came: Vec<i64> = rx
            .try_iter()
            .filter_map(|m| match m {
                Message::Live(live) => Some((live.system.at.millis() - HOUR) / 1_000),
                _ => None,
            })
            .collect();
        assert_eq!(came, [1, 1, 2]);
    }

    /// A tick that raises an alarm, with a connected app listening; `refuse` makes the tick's commit fail. Returns the alarm
    /// messages the app was sent and the alarms stored.
    fn tick_with_alarm(refuse: bool) -> (usize, usize) {
        ticks_with_alarm(&[refuse])
    }

    /// Ticks one second apart on one agent, each refused or not; returns what the app was sent and the alarms stored at the end.
    fn ticks_with_alarm(refused: &[bool]) -> (usize, usize) {
        let (sent, stored) = ticks_with_alarm_kinds(refused);
        (sent.len(), stored)
    }

    /// [`ticks_with_alarm`], with the kind of each alarm change the app was sent.
    fn ticks_with_alarm_kinds(refused: &[bool]) -> (Vec<dyno_core::alarms::ChangeKind>, usize) {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let fake = Fake::new();
        let (shared, sensors, processes) = Shared::build(
            crate::paths::Dirs::at(tmp.path().join("data")),
            fake.platform(),
            Box::new(fake.clone()),
            Box::new(|_| Ok(())),
        )
        .unwrap();
        lock(&shared.core).settings.custom_alerts = vec![always_on()];
        let (tx, _rx) = std::sync::mpsc::sync_channel(64);
        let pending = Arc::new(crate::agent::Pending::default());
        lock(&shared.subs).push(crate::agent::Sub {
            id: 1,
            detail: Arc::new(std::sync::atomic::AtomicU8::new(1)),
            tx,
            scans: Default::default(),
            volumes: Default::default(),
            jobs: Default::default(),
            pending: pending.clone(),
        });
        let mut sampler = Sampler::new(sensors, processes);
        let commits = lock(&shared.core).store.count_commits();
        let overhead = Overhead {
            agent: None,
            sampling_interval_ms: 2_000,
            process_interval_ms: 10_000,
        };
        for (i, refuse) in refused.iter().enumerate() {
            commits.fail(*refuse);
            let t = Timestamp(HOUR + 1 + i as i64 * 1_000);
            sampler.record(&shared, &quiet_sample(t), None, overhead, t);
        }
        commits.fail(false);
        let mut alarms = Vec::new();
        pending.drain(&mut |m| {
            if let Message::Alarm(c) = m {
                alarms.push(c.kind);
            }
            true
        });
        let stored = lock(&shared.core).store.alarms(10).unwrap().len();
        (alarms, stored)
    }

    #[test]
    fn a_tick_without_a_reading_stores_nothing_and_no_rule_counts_it() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let fake = Fake::new();
        let (shared, sensors, processes) = Shared::build(
            crate::paths::Dirs::at(tmp.path().join("data")),
            fake.platform(),
            Box::new(fake.clone()),
            Box::new(|_| Ok(())),
        )
        .unwrap();
        let minute = dyno_core::alarms::custom::CustomAlertRule {
            for_secs: 60,
            ..always_on()
        };
        lock(&shared.core).settings.custom_alerts = vec![minute];
        let mut sampler = Sampler::new(sensors, processes);
        let measured = |sampler: &mut Sampler, secs: i64| {
            let t = Timestamp(HOUR + secs * 1_000);
            sampler.record(&shared, &quiet_sample(t), None, OVERHEAD, t);
            lock(&shared.core).store.alarms(10).unwrap().len()
        };
        assert_eq!(measured(&mut sampler, 0), 0);
        fake.with(|f| f.no_sample = Some("no processor load".into()));
        let before = lock(&shared.core).recent.len();
        sampler.tick(&shared);
        assert_eq!(lock(&shared.core).recent.len(), before, "a gap, and no calm sample of 0");
        assert_eq!(
            lock(&shared.core)
                .store
                .points(dyno_core::history::Tier::Raw, Timestamp(2 * HOUR), Timestamp(i64::MAX))
                .unwrap(),
            []
        );
        assert_eq!(measured(&mut sampler, 61), 0, "nobody saw that it held for the minute");
        assert_eq!(measured(&mut sampler, 122), 1);
        let unknown = || lock(&shared.core).alarms.all()[0].not_known_since;
        assert_eq!(unknown(), None);
        sampler.tick(&shared);
        assert!(unknown().is_some(), "nobody can tell whether it still holds");
        fake.with(|f| f.no_sample = None);
        sampler.tick(&shared);
        assert_eq!(lock(&shared.core).recent.len(), before + 3);
    }

    /// Review P2-1: a tick announces its alarms after they are stored, and not at all when its commit fails.
    #[test]
    fn a_tick_announces_its_alarms_only_once_they_are_stored() {
        assert_eq!(tick_with_alarm(false), (1, 1), "stored, then announced");
        assert_eq!(tick_with_alarm(true), (0, 0), "not stored, so not announced");
    }

    /// Third and fourth review D2, a measurement (apps/dyno/docs/performance.md, "Tick state with 5,000 alarms"): one tick under
    /// the core lock with `LOAD_LIMIT` alarms loaded, with and without alarm work (no copy of the engine either way), and the
    /// failed-commit path's reading of the alarms back from the store. Run: `cargo test --release -p dyno-agent --lib tick_state_cost -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement; run in release"]
    fn tick_state_cost_with_5000_alarms() {
        use dyno_core::alarms::{AlarmConfig, AlarmEngine, AlarmEvent};
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let fake = Fake::new();
        let (shared, sensors, processes) = Shared::build(
            crate::paths::Dirs::at(tmp.path().join("data")),
            fake.platform(),
            Box::new(fake.clone()),
            Box::new(|_| Ok(())),
        )
        .unwrap();
        {
            let mut core = lock(&shared.core);
            let mut e = AlarmEngine::new(AlarmConfig::default(), dyno_core::time::FixedZone::shared(0));
            let b = core.store.batch();
            for i in 0..5_000 {
                for c in e.apply(AlarmEvent::Raise {
                    rule: format!("alert:r{i}"),
                    key: format!("alert:r{i}:k"),
                    severity: dyno_core::health::Severity::Warning,
                    title: format!("Alarm number {i} with a title of a usual length"),
                    detail: "Some detail about what was seen, as a person reads it.".into(),
                    value: None,
                    metric: None,
                    ttl_ms: None,
                    at: Timestamp(1),
                }) {
                    core.store.put_alarm(&c.alarm).unwrap();
                }
            }
            b.commit().unwrap();
            core.alarms = crate::alarms::AlarmCentre::load(&core.store, AlarmConfig::default(), dyno_core::time::FixedZone::shared(0));
            assert_eq!(core.store.alarms(10_000).unwrap().len(), 5_000, "precondition: 5,000 alarms stored");
            assert!(
                core.alarms.exists(1) && core.alarms.exists(5_000),
                "precondition: all 5,000 alarms loaded"
            );
        }
        let mut sampler = Sampler::new(sensors, processes);
        let overhead = Overhead {
            agent: None,
            sampling_interval_ms: 2_000,
            process_interval_ms: 10_000,
        };
        let median = |mut v: Vec<std::time::Duration>| {
            v.sort();
            v[v.len() / 2]
        };
        // Warm: the first tick runs the alarm tick (due at once); the ones within 30 s after it have no alarm work.
        let t0 = HOUR + 1;
        sampler.record_for_test(&shared, &quiet_sample(Timestamp(t0)), overhead, Timestamp(t0));
        let quiet: Vec<_> = (1..=20)
            .map(|i| {
                let t = Timestamp(t0 + i * 1_000);
                let started = Instant::now();
                sampler.record_for_test(&shared, &quiet_sample(t), overhead, t);
                // clock: data — a measurement
                started.elapsed()
            })
            .collect();
        let reloads: Vec<_> = (0..20)
            .map(|_| {
                let mut core = lock(&shared.core);
                let started = Instant::now();
                let state = crate::tick_state::TickState::of(&core);
                assert!(!state.touched_alarms());
                let crate::agent::Core { alarms, store, .. } = &mut *core;
                alarms.reload(store);
                // clock: data — a measurement
                started.elapsed()
            })
            .collect();
        lock(&shared.core).settings.custom_alerts = vec![always_on()];
        let busy: Vec<_> = (21..=40)
            .map(|i| {
                let t = Timestamp(t0 + i * 1_000);
                let started = Instant::now();
                sampler.record_for_test(&shared, &quiet_sample(t), overhead, t);
                // clock: data — a measurement
                started.elapsed()
            })
            .collect();
        println!(
            "tick_state_cost: 5000 alarms; median of 20: quiet tick {:?}, tick with alarm work {:?}, tick state plus reading the alarms back (the failed-commit path) {:?}",
            median(quiet),
            median(busy),
            median(reloads)
        );
    }

    /// A connected agent and sampler for the alert tests, with the store's alerts table refusing inserts.
    fn refused_alerts_rig() -> (
        Arc<Shared>,
        Sampler,
        Arc<crate::agent::Pending>,
        std::sync::mpsc::Receiver<Message>,
        paddock_testkit::PrivateTemp,
    ) {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let fake = Fake::new();
        let (shared, sensors, processes) = Shared::build(
            crate::paths::Dirs::at(tmp.path().join("data")),
            fake.platform(),
            Box::new(fake.clone()),
            Box::new(|_| Ok(())),
        )
        .unwrap();
        let (tx, rx) = std::sync::mpsc::sync_channel(64);
        let pending = Arc::new(crate::agent::Pending::default());
        lock(&shared.subs).push(crate::agent::Sub {
            id: 1,
            detail: Arc::new(std::sync::atomic::AtomicU8::new(1)),
            tx,
            scans: Default::default(),
            volumes: Default::default(),
            jobs: Default::default(),
            pending: pending.clone(),
        });
        lock(&shared.core)
            .store
            .exec_for_test("CREATE TRIGGER no_alert BEFORE INSERT ON alerts BEGIN SELECT RAISE(ABORT, 'refused'); END;");
        (shared, Sampler::new(sensors, processes), pending, rx, tmp)
    }

    /// 0 B is no answer: the window would say that Dyno needs nothing.
    #[test]
    fn what_the_agent_needs_is_only_what_was_read_of_it() {
        let (_shared, mut sampler, _pending, _rx, _tmp) = refused_alerts_rig();
        assert_eq!(sampler.own, None);
        let me = process(std::process::id(), "dyno-agent", 0.5);
        sampler.measure_self(&[process(100, "busy", 60.0), me.clone()], Some(4));
        let own = sampler.own.unwrap();
        assert_eq!((own.cpu, own.memory), (Measured::Value(2.0), me.memory));
        let reason = UnavailableReason::NotPermitted;
        let (cpu, memory) = (Measured::Unavailable { reason }, Measured::Unavailable { reason });
        sampler.measure_self(&[ProcessSample { cpu, memory, ..me.clone() }], Some(4));
        assert_eq!(sampler.own, Some(OwnCost { cpu, memory }));
        sampler.measure_self(&[process(100, "busy", 60.0)], Some(4));
        assert_eq!(sampler.own, None, "the last value isn't one of now");
        // Without the number of processors its share of all of them says nothing about one.
        sampler.measure_self(std::slice::from_ref(&me), None);
        let own = sampler.own.unwrap();
        assert_eq!((own.cpu.value(), own.memory), (None, me.memory));
    }

    fn full_disk(t: Timestamp) -> SystemSample {
        let mut s = quiet_sample(t);
        s.disks.push(dyno_core::metrics::DiskSample {
            id: "d".into(),
            name: "Disk".into(),
            mount: "/".into(),
            total: 100,
            free: 1,
            removable: false,
            read_at: dyno_core::time::Timestamp(0),
        });
        s
    }

    /// What Windows lists: the time in which no processor had work as number 0, and two programs.
    fn windows_list() -> Vec<ProcessSample> {
        let idle = ProcessSample {
            exe: None,
            started: Measured::unavailable(UnavailableReason::NeedsAdmin),
            owner: dyno_core::process::Owner::System,
            ..process(0, dyno_core::process::IDLE_NAME, 61.0)
        };
        vec![idle, process(4, "System", 2.0), process(100, "busy.exe", 20.0)]
    }

    /// An agent on the system `os` that looked once at that list, with this socket.
    fn looked_once(os: &'static str, sockets: Vec<dyno_core::network::SocketRow>) -> (Arc<Shared>, Sampler, paddock_testkit::PrivateTemp) {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let fake = Fake::new();
        fake.with(|f| {
            f.processes = windows_list();
            f.sockets = sockets;
        });
        let (shared, sensors, processes) = Shared::build(
            crate::paths::Dirs::at(tmp.path().join("data")),
            fake.platform(),
            Box::new(fake.clone()),
            Box::new(|_| Ok(())),
        )
        .unwrap();
        let mut sampler = Sampler::new(sensors, processes);
        sampler.os = os;
        sampler.tick(&shared);
        (shared, sampler, tmp)
    }

    /// An hour with the same table: the names in the groups, in the live lists and in the stored minute, and the titles of the alerts.
    fn an_hour_with_the_windows_list(os: &'static str) -> [Vec<String>; 4] {
        let (shared, mut sampler, _tmp) = looked_once(os, vec![]);
        let t = now();
        for minute in 1..=60 {
            let t = t.plus(minute * MINUTE);
            sampler.record(&shared, &quiet_sample(t), None, OVERHEAD, t);
        }
        let core = lock(&shared.core);
        let names = |groups: &[AppGroup]| groups.iter().map(|g| g.name.clone()).collect::<Vec<_>>();
        let live = core.latest.live.as_ref().unwrap();
        let mut listed = names(&live.top_cpu);
        listed.extend(names(&live.top_memory));
        listed.extend(names(live.groups.as_ref().unwrap()));
        listed.extend(live.processes.as_ref().unwrap().iter().map(|p| p.name.clone()));
        let minutes = core.store.app_minutes(Timestamp(0), Timestamp(i64::MAX)).unwrap();
        [
            names(&core.latest.groups),
            listed,
            minutes.into_iter().map(|m| m.app).collect(),
            core.store.alerts(10).unwrap().into_iter().map(|a| a.title).collect(),
        ]
    }

    /// Dyno 1.2.2 and before: the time in which no processor had work stood first in the lists, and after 15 quiet minutes an alert said
    /// that it used too much.
    #[test]
    fn the_idle_time_of_windows_is_no_program_anywhere() {
        let holds_it = |names: &Vec<String>| names.iter().any(|n| n.contains(dyno_core::process::IDLE_NAME));
        let here = an_hour_with_the_windows_list("windows");
        assert_eq!(here.each_ref().map(holds_it), [false; 4], "{here:?}");
        assert!(here[..3].iter().all(|names| names.iter().any(|n| n == "System")), "{here:?}");
        assert_eq!(here[3], [] as [String; 0]);
        // Where number 0 is a program, each of the four shows it: so each of them is really looked at.
        let elsewhere = an_hour_with_the_windows_list("macos");
        assert_eq!(elsewhere.each_ref().map(holds_it), [true; 4], "{elsewhere:?}");
    }

    /// Windows gives a connection that is closed already to number 0. The Network page names it as before, and doesn't count it among those
    /// whose program is not known.
    #[test]
    fn a_closed_connection_keeps_the_name_that_windows_gives_its_owner() {
        use dyno_core::network::{NetworkQuery, Owner, Proto, SocketRow, SocketState};
        let address = |last| std::net::IpAddr::from([192, 0, 2, last]);
        let closed = SocketRow {
            proto: Proto::Tcp,
            local: address(1),
            local_port: 50_000,
            remote: Some((address(2), 443)),
            state: SocketState::TimeWait,
            pid: Some(0),
            inode: None,
        };
        let (shared, _sampler, _tmp) = looked_once("windows", vec![closed]);
        let wants = dyno_core::read_at::Wants::Anew;
        let page = shared.network.snapshot(&shared, NetworkQuery::default(), wants).unwrap();
        let owners: Vec<_> = page.connections.iter().map(|c| &c.owner).collect();
        assert!(
            matches!(owners[..], [Owner::Process { pid: 0, name, .. }] if name == dyno_core::process::IDLE_NAME),
            "{owners:?}"
        );
        assert_eq!(page.unknown_owners, 0);
        let map = shared.network.remote_rows(&shared).unwrap();
        assert_eq!(map, [(address(2), dyno_core::process::IDLE_NAME.to_string())]);
    }

    const OVERHEAD: Overhead = Overhead {
        agent: None,
        sampling_interval_ms: 2_000,
        process_interval_ms: 10_000,
    };

    /// The alarm change kinds and alert messages waiting for the app.
    fn drained(pending: &crate::agent::Pending) -> (Vec<dyno_core::alarms::ChangeKind>, usize) {
        let (mut alarms, mut alerts) = (Vec::new(), 0);
        pending.drain(&mut |m| {
            match m {
                Message::Alarm(c) => alarms.push(c.kind),
                Message::Alert(_) => alerts += 1,
                _ => {}
            }
            true
        });
        (alarms, alerts)
    }

    /// The tracker starts empty after a restart, so only the tick itself can say how the throttling alarm of the run before stands.
    #[test]
    fn a_tick_tells_a_throttling_alarm_of_an_earlier_run_how_it_stands() {
        let (shared, mut sampler, _pending, _rx, _tmp) = refused_alerts_rig();
        {
            let mut core = lock(&shared.core);
            let core = &mut *core;
            let raise = dyno_core::alarms::AlarmEvent::Raise {
                rule: "throttling:cpu".into(),
                key: "throttling:cpu".into(),
                severity: dyno_core::health::Severity::Warning,
                title: "Of an earlier run".into(),
                detail: String::new(),
                value: None,
                metric: None,
                ttl_ms: None,
                at: now(),
            };
            assert_eq!(core.alarms.apply(&core.store, raise).len(), 1);
        }
        for seconds in (1..=30).rev() {
            let at = now().minus(seconds * 1_000);
            let mut sample = sampler.sensors.sample(at).unwrap();
            sample.at = at;
            shared.hardware.on_sample(&sample);
        }
        let says = shared.hardware.calm().expect("half a minute without throttling");
        sampler.tick(&shared);
        let alarm = lock(&shared.core)
            .alarms
            .all()
            .into_iter()
            .find(|a| a.rule == "throttling:cpu")
            .unwrap();
        assert_eq!(!alarm.state.holds(), says == dyno_core::alarms::feed::Condition::Over, "{alarm:?}");
        assert!(!alarm.state.holds() || alarm.not_known_since.is_some(), "{alarm:?}");
    }

    /// Sixth review (rule 85): the alarm is the user's main signal, so a broken alerts table must not silence it. The alarm
    /// change is its own savepoint, stored and announced; the alert's rows are a second one, tried under the cap. With the
    /// alerts table refusing for 20 ticks the alarm is raised once and repeats at most MAX_RECORD_TRIES times.
    #[test]
    fn a_refused_alert_still_raises_its_alarm_and_repeats_it_at_most_its_tries() {
        let (shared, mut sampler, pending, _rx, _tmp) = refused_alerts_rig();
        let mut kinds = Vec::new();
        let mut alerts = 0;
        for i in 0..20 {
            let t = Timestamp(HOUR + 1 + i * 1_000);
            sampler.record(&shared, &full_disk(t), None, OVERHEAD, t);
            let (k, a) = drained(&pending);
            kinds.extend(k);
            alerts += a;
        }
        use dyno_core::alarms::ChangeKind::{Raised, Repeated};
        assert_eq!(kinds.iter().filter(|k| **k == Raised).count(), 1, "{kinds:?}");
        let repeats = kinds.iter().filter(|k| **k == Repeated).count();
        assert!(repeats <= crate::rollup::MAX_RECORD_TRIES as usize, "{kinds:?}");
        assert_eq!(alerts, 0, "an alert that was not stored is not announced");
        let core = lock(&shared.core);
        assert_eq!(core.store.alarms(10).unwrap().len(), 1, "the alarm is stored");
        assert_eq!(
            core.store.alarm_events(None, 500).unwrap().len(),
            1 + repeats,
            "each announced change is stored"
        );
    }

    /// Sixth review, the cap's positive control (it never silences an alert): the alerts table refuses for 20 ticks, then
    /// works again with the disk still full; ticking every 10 minutes for 7 hours raises the alarm exactly once and announces
    /// and stores the alert exactly once, at the end of the 6 h cooldown, and nothing before it. The alarm's own lifecycle
    /// goes on meanwhile: it returns once after each raise (30 minutes later, as its condition is not seen again during the
    /// cooldown), and never again at every tick (the engine fix of the same round).
    #[test]
    fn after_a_refusal_the_alert_comes_back_at_the_end_of_its_cooldown_and_not_before() {
        use dyno_core::alarms::ChangeKind::{Raised, Repeated, Returned};
        let (shared, mut sampler, pending, _rx, _tmp) = refused_alerts_rig();
        let start = HOUR + 1;
        for i in 0..20 {
            let t = Timestamp(start + i * 1_000);
            sampler.record(&shared, &full_disk(t), None, OVERHEAD, t);
        }
        let _ = drained(&pending);
        lock(&shared.core).store.exec_for_test("DROP TRIGGER no_alert;");
        let lifted = start + 20_000;
        let (mut raises, mut returns) = (Vec::new(), Vec::new());
        for i in 1..=42 {
            let t = Timestamp(lifted + i * 10 * MINUTE);
            sampler.record(&shared, &full_disk(t), None, OVERHEAD, t);
            let (alarms, alerts) = drained(&pending);
            let since = t.since(Timestamp(start));
            let raised = alarms.iter().filter(|k| matches!(k, Raised | Repeated)).count();
            if raised > 0 || alerts > 0 {
                raises.push((since, raised, alerts));
            }
            returns.extend(alarms.iter().filter(|k| **k == Returned).map(|_| since));
        }
        let stored = lock(&shared.core).store.alerts(100).unwrap().len();
        assert_eq!(raises.len(), 1, "one moment only: {raises:?}");
        let (at, alarms, alerts) = raises[0];
        assert_eq!((alarms, alerts, stored), (1, 1, 1), "{raises:?}");
        assert!(
            (6 * HOUR..6 * HOUR + 10 * MINUTE + 20_000).contains(&at),
            "at the 6 h cooldown: {at} ms"
        );
        assert_eq!(returns.len(), 2, "it returns once after each raise, not at every tick: {returns:?}");
        assert!(returns[0] < at && returns[1] > at, "{returns:?}");
    }

    /// 887: a full disk is not silent for the 6 hours of its waiting time because its alarm could not be stored, nor because the commit
    /// failed that would have stored it later.
    #[test]
    fn an_alarm_that_could_not_be_stored_is_raised_as_soon_as_it_can() {
        let (shared, mut sampler, pending, _rx, _tmp) = refused_alerts_rig();
        let commits = {
            let mut core = lock(&shared.core);
            core.store.exec_for_test(
                "DROP TRIGGER no_alert; CREATE TRIGGER no_alarm BEFORE INSERT ON alarms BEGIN SELECT RAISE(ABORT, 'refused'); END;",
            );
            core.store.count_commits()
        };
        let mut at = |minutes: i64| {
            let t = Timestamp(HOUR + 1 + minutes * MINUTE);
            sampler.record(&shared, &full_disk(t), None, OVERHEAD, t);
            drained(&pending)
        };
        assert_eq!(at(0), (vec![], 1), "the alert's own rows are stored");
        lock(&shared.core).store.exec_for_test("DROP TRIGGER no_alarm;");
        commits.fail(true);
        assert_eq!(at(1), (vec![], 0));
        commits.fail(false);
        let (told, alerts) = at(2);
        assert_eq!((told.first(), alerts), (Some(&dyno_core::alarms::ChangeKind::Raised), 0));
    }

    /// Fourth review P1: a writer that keeps failing (every alert row refused) costs only its own rows: 60 ticks still store
    /// their 60 raw points (the batch was failed by the alert and stored none).
    #[test]
    fn a_writer_that_keeps_failing_does_not_stop_the_history() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let fake = Fake::new();
        let (shared, sensors, processes) = Shared::build(
            crate::paths::Dirs::at(tmp.path().join("data")),
            fake.platform(),
            Box::new(fake.clone()),
            Box::new(|_| Ok(())),
        )
        .unwrap();
        let mut sampler = Sampler::new(sensors, processes);
        let overhead = Overhead {
            agent: None,
            sampling_interval_ms: 2_000,
            process_interval_ms: 10_000,
        };
        lock(&shared.core)
            .store
            .exec_for_test("CREATE TRIGGER no_alert BEFORE INSERT ON alerts BEGIN SELECT RAISE(ABORT, 'refused'); END;");
        let start = HOUR + 1;
        for i in 0..60 {
            let t = Timestamp(start + i * dyno_core::history::RAW_STEP_MS);
            let mut s = quiet_sample(t);
            s.disks.push(dyno_core::metrics::DiskSample {
                id: "d".into(),
                name: "Disk".into(),
                mount: "/".into(),
                total: 100,
                free: 1,
                removable: false,
                read_at: dyno_core::time::Timestamp(0),
            });
            sampler.record(&shared, &s, None, overhead, t);
        }
        let raw = lock(&shared.core)
            .store
            .points(dyno_core::history::Tier::Raw, Timestamp(start - 1), Timestamp(start + HOUR))
            .unwrap()
            .len();
        assert_eq!(raw, 60, "the history kept going");
    }

    /// Third review D1: an alert whose row is refused is not announced, and its cooldown is not kept: the next good tick fires it.
    #[test]
    fn an_alert_that_was_not_stored_fires_again_on_the_next_tick() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let fake = Fake::new();
        let (shared, sensors, processes) = Shared::build(
            crate::paths::Dirs::at(tmp.path().join("data")),
            fake.platform(),
            Box::new(fake.clone()),
            Box::new(|_| Ok(())),
        )
        .unwrap();
        let (tx, _rx) = std::sync::mpsc::sync_channel(64);
        let pending = Arc::new(crate::agent::Pending::default());
        lock(&shared.subs).push(crate::agent::Sub {
            id: 1,
            detail: Arc::new(std::sync::atomic::AtomicU8::new(1)),
            tx,
            scans: Default::default(),
            volumes: Default::default(),
            jobs: Default::default(),
            pending: pending.clone(),
        });
        let mut sampler = Sampler::new(sensors, processes);
        let overhead = Overhead {
            agent: None,
            sampling_interval_ms: 2_000,
            process_interval_ms: 10_000,
        };
        let full = |t: Timestamp| {
            let mut s = quiet_sample(t);
            s.disks.push(dyno_core::metrics::DiskSample {
                id: "d".into(),
                name: "Disk".into(),
                mount: "/".into(),
                total: 100,
                free: 1,
                removable: false,
                read_at: dyno_core::time::Timestamp(0),
            });
            s
        };
        let alerts = |pending: &crate::agent::Pending| {
            let mut n = 0;
            pending.drain(&mut |m| {
                n += usize::from(matches!(m, Message::Alert(_)));
                true
            });
            n
        };
        lock(&shared.core)
            .store
            .exec_for_test("CREATE TRIGGER no_alert BEFORE INSERT ON alerts BEGIN SELECT RAISE(ABORT, 'refused'); END;");
        let t = Timestamp(HOUR + 1);
        sampler.record(&shared, &full(t), None, overhead, t);
        assert_eq!(alerts(&pending), 0, "not stored, not announced");
        lock(&shared.core).store.exec_for_test("DROP TRIGGER no_alert;");
        let t = Timestamp(HOUR + 2_001);
        sampler.record(&shared, &full(t), None, overhead, t);
        assert_eq!(alerts(&pending), 1, "the cooldown of the alert that was not stored was not kept");
    }

    /// Second review: a tick that was not stored leaves the alarm engine, the alert and custom evaluators and the recorder as
    /// they were, so the next good tick raises, stores and announces the alarm.
    #[test]
    fn a_good_tick_after_a_failed_one_raises_the_alarm_again() {
        assert_eq!(ticks_with_alarm(&[true, false]), (1, 1));
        // The app never heard of it, so it is told of a new alarm, not a repeat of one the engine kept from the failed tick.
        assert_eq!(ticks_with_alarm_kinds(&[true, false]).0, [dyno_core::alarms::ChangeKind::Raised]);
    }

    /// DY-7 (ADR 0108, guard D): one sampler tick under the core lock writes its history, disks, prune, alerts and alarms in
    /// one transaction, not one autocommit statement each.
    #[test]
    fn a_sampler_tick_is_one_commit() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let fake = Fake::new();
        fake.add_process(process(100, "busy", 60.0));
        let (shared, sensors, processes) = Shared::build(
            crate::paths::Dirs::at(tmp.path().join("data")),
            fake.platform(),
            Box::new(fake.clone()),
            Box::new(|_| Ok(())),
        )
        .unwrap();
        let mut sampler = Sampler::new(sensors, processes);
        // A quarter-hour mark more than an hour after the epoch: the disks are due, the prune is due, every rollup tier runs.
        let t = Timestamp(4 * 900_000 + HOUR);
        let mut sample = quiet_sample(t);
        for i in 0..3 {
            sample.disks.push(dyno_core::metrics::DiskSample {
                id: format!("disk{i}"),
                name: "Disk".into(),
                mount: format!("/d{i}"),
                total: 100,
                free: 40,
                removable: false,
                read_at: dyno_core::time::Timestamp(0),
            });
        }
        let procs = vec![process(100, "busy", 60.0)];
        let groups = group(&procs);
        let overhead = Overhead {
            agent: None,
            sampling_interval_ms: 2_000,
            process_interval_ms: 10_000,
        };
        let commits = lock(&shared.core).store.count_commits();
        sampler.record(&shared, &sample, Some((procs, groups)), overhead, t);
        assert_eq!(commits.take(), 1, "one tick, one transaction");
        let core = lock(&shared.core);
        assert_eq!(core.store.disk_free(Timestamp(0), Timestamp(t.millis() + HOUR)).unwrap().len(), 3);
    }
}
