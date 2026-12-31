//! Throttling and hardware life in the agent (WP-23, WP-24): holds the three hardware readers, feeds the throttling
//! tracker from the sampler, reads SSD wear and battery capacity on a slow background cycle, stores the readings and
//! answers the Throttling and Lifespan requests. The judging is in `dyno_core::{throttle, lifespan}`; this module only
//! gathers inputs, persists and raises alarms. Slow reads (external tools) never run on the sampling thread or under the
//! core lock.

use crate::agent::{lock, now, Shared};
use crate::store::{hardware_kind, Store, StoreError};
use dyno_core::alarms::feed::{from_lifespan, from_throttle, Condition, Observation, Source};
use dyno_core::alarms::AlarmEvent;
use dyno_core::diagnosis::ThrottleContext;
use dyno_core::hardware::{BatteryCapacity, Confidence, DiskWear, DrivesRead, NoLimit, OsThrottle, NO_BATTERY};
use dyno_core::lifespan::{
    self, BatteryFacts, CapacityPoint, LifeForecast, LifeOutcome, LifeSubject, LifespanOverview, SsdFacts, WearPoint,
};
use dyno_core::metrics::{Reading, SystemSample};
use dyno_core::ports::{BatteryCapacitySource, DiskWearSource, ThrottleSignals};
use dyno_core::throttle::{self, InputStatus, PastEpisodes, Tells, ThrottleInput, ThrottleOverview, ThrottleTracker, TrackerEvent};
use dyno_core::time::{Timestamp, DAY, HOUR};
use paddock_jobs::{Answer, SingleFlight};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The OS's speed limit is read at most this often, and only while the CPU is busy or was limited.
pub const OS_SIGNAL_EVERY: Duration = Duration::from_secs(10);
/// CPU load from which the OS's limit is worth reading.
pub const BUSY_FOR_SIGNAL: f32 = 40.0;
/// A cached OS reading older than this is not used for a new input.
const OS_SIGNAL_FRESH: Duration = Duration::from_secs(30);
/// Slow readings (SSD wear, battery) are taken this often.
pub const SLOW_EVERY: Duration = Duration::from_secs(3 * 3600);
/// The first slow reading waits this long after the agent starts (the sampler comes first).
pub const SLOW_FIRST_AFTER: Duration = Duration::from_secs(20);
/// A reading is stored when the previous one is at least this old.
pub const STORE_EVERY_MS: i64 = 12 * HOUR;
/// Devices with no reading for this long are no longer shown.
pub const DEVICE_STALE_MS: i64 = 14 * DAY;
/// The Throttling page lists episodes of this many days.
pub const EPISODE_DAYS: i64 = 30;

struct State {
    tracker: ThrottleTracker,
    os: Reading<OsThrottle>,
    os_at: Option<Instant>,
    /// Whether the system reports a limit. `None`: Dyno has not asked yet, or no try has worked so far.
    reports_limit: Option<bool>,
    wear: Reading<DrivesRead>,
    battery: Reading<BatteryCapacity>,
    power_saver: Option<bool>,
}

impl State {
    /// The system's own speed limit as last read, or nothing known when that reading is older than [`OS_SIGNAL_FRESH`].
    fn fresh_limit(&self) -> OsThrottle {
        match (&self.os, self.os_at) {
            (Reading::Available(o), Some(t)) if t.elapsed() < OS_SIGNAL_FRESH => *o,
            _ => OsThrottle::default(),
        }
    }

    /// The same for the page, which says why nothing is known.
    fn limit_said(&self) -> Reading<OsThrottle> {
        match (&self.os, self.os_at) {
            (Reading::Available(_), at) if at.is_none_or(|t| t.elapsed() >= OS_SIGNAL_FRESH) => Reading::unavailable(LIMIT_NOT_READ),
            (said, _) => said.clone(),
        }
    }
}

/// Said instead of a speed limit that was read a while ago.
const LIMIT_NOT_READ: &str = "Not known right now: Dyno reads it only while the processor is busy.";

/// The hardware readers and what they last said.
pub struct HardwareCentre {
    signals: Mutex<Box<dyn ThrottleSignals>>,
    wear: Mutex<Box<dyn DiskWearSource>>,
    battery: Mutex<Box<dyn BatteryCapacitySource>>,
    state: Mutex<State>,
    /// A background re-read is running, or ran at this time.
    reread: Reread,
}

/// The re-read guard: the shared single-flight guard with the time the last read began, kept under its lock so the gap is judged in
/// the same hold as the request (Dyno ADR 0034, decision 3; [`SingleFlight`]).
#[derive(Default)]
struct Reread {
    flight: SingleFlight<(), ReadGap>,
}

/// What the gap rule needs under the guard's lock.
#[derive(Default)]
struct ReadGap {
    /// When the last read began (a request's read, or the one more that a request made while a read ran).
    last: Option<Instant>,
}

/// What the two rules that judge a request for a read take in, read in one hold of the lock that orders them (Dyno ADR 0034).
struct ReadFacts {
    /// A read is running.
    running: bool,
    /// The last read began less than the request's gap ago.
    inside_gap: bool,
}

/// The one decision of a request for a read (ADR 0135, option B: user, 2026-12-03, in chat). A request "at most once in
/// its gap" never causes a read inside the gap, whether the read it follows has ended or not (run 9602); a request with no gap that
/// meets a running read is not lost (the change it is about may be newer than that read). Pure; [`Reread::begin`] applies it.
/// [`Answer::Start`]: nothing runs and the gap is over, a read starts. [`Answer::Remember`]: a read runs and the request has no gap
/// to refuse it, one more read follows it. [`Answer::Refuse`]: nothing starts and nothing is remembered.
fn decide(facts: ReadFacts) -> Answer {
    let ReadFacts { running, inside_gap } = facts;
    match (running, inside_gap) {
        (false, false) => Answer::Start,
        (false, true) => Answer::Refuse,
        (true, false) => Answer::Remember,
        (true, true) => Answer::Refuse,
    }
}

impl Reread {
    /// Whether a read may start now (none runs and the last began at least `min_gap` ago); marks it running. A request that finds one
    /// running is remembered for [`Reread::end`], unless its gap refuses it first (see [`decide`]).
    fn begin(&self, min_gap: Duration) -> bool {
        let answer = self.flight.ask_with((), |gap, running| {
            let facts = ReadFacts {
                running,
                inside_gap: gap.last.is_some_and(|t| t.elapsed() < min_gap),
            };
            let answer = decide(facts);
            if answer == Answer::Start {
                gap.last = Some(Instant::now());
            }
            answer
        });
        answer == Answer::Start
    }

    /// The running read ended; true when a request came meanwhile and the caller reads once more (it stays running).
    fn end(&self) -> bool {
        self.flight
            .end_with(|gap, kept| {
                if kept.is_some() {
                    gap.last = Some(Instant::now());
                }
                None
            })
            .is_some()
    }
}

impl HardwareCentre {
    /// A centre over these readers.
    pub fn new(
        signals: Box<dyn ThrottleSignals>,
        wear: Box<dyn DiskWearSource>,
        battery: Box<dyn BatteryCapacitySource>,
    ) -> HardwareCentre {
        HardwareCentre {
            signals: Mutex::new(signals),
            wear: Mutex::new(wear),
            battery: Mutex::new(battery),
            reread: Reread::default(),
            state: Mutex::new(State {
                tracker: ThrottleTracker::new(),
                os: Reading::unavailable("Not read yet"),
                os_at: None,
                reports_limit: None,
                wear: Reading::unavailable("Not read yet"),
                // Until the first slow read there is nothing to say about a battery.
                battery: Reading::unavailable(NO_BATTERY),
                power_saver: None,
            }),
        }
    }

    /// Replaces the readers (tests, and a future helper-backed reader).
    pub fn replace_sources(
        &self,
        signals: Box<dyn ThrottleSignals>,
        wear: Box<dyn DiskWearSource>,
        battery: Box<dyn BatteryCapacitySource>,
    ) {
        *lock(&self.signals) = signals;
        *lock(&self.wear) = wear;
        *lock(&self.battery) = battery;
        let mut s = lock(&self.state);
        (s.os_at, s.reports_limit) = (None, None);
        s.os = Reading::unavailable("Not read yet");
    }

    /// Whether a re-read may start now: none is running and the last one began at least `min_gap` ago. Marks it running.
    fn begin_reread(&self, min_gap: Duration) -> bool {
        self.reread.begin(min_gap)
    }

    /// The running re-read ended; true when another request came meanwhile and one more read is due.
    fn end_reread(&self) -> bool {
        self.reread.end()
    }

    /// Remembers whether a battery-saving mode is on (from the facts, refreshed by the background cycle).
    pub fn set_power_saver(&self, on: Option<bool>) {
        lock(&self.state).power_saver = on;
    }

    /// What the diagnosis needs to name a throttling cause.
    pub fn context(&self) -> ThrottleContext {
        let s = lock(&self.state);
        ThrottleContext {
            os: s.fresh_limit(),
            power_saver: s.power_saver,
        }
    }

    /// Feeds one sample to the tracker; returns the episodes that started or ended. Reads the OS's speed limit (an
    /// external tool on macOS) at most every [`OS_SIGNAL_EVERY`] and only while it can matter.
    pub fn on_sample(&self, sample: &SystemSample) -> (Vec<TrackerEvent>, Option<Confidence>) {
        let (due, power_saver) = {
            let s = lock(&self.state);
            let limited = s.os.value().is_some_and(OsThrottle::limited);
            let stale = s.os_at.is_none_or(|t| t.elapsed() >= OS_SIGNAL_EVERY);
            (stale && (sample.cpu.total >= BUSY_FOR_SIGNAL || limited), s.power_saver)
        };
        if due {
            let (reading, reports) = match lock(&self.signals).read() {
                Ok(limit) => (Reading::Available(limit), Some(true)),
                Err(NoLimit::NotReported(why)) => (Reading::Unavailable(why), Some(false)),
                Err(NoLimit::NotRead(why)) => (Reading::Unavailable(why), None),
            };
            let mut s = lock(&self.state);
            // A yes stays, and a try that failed says neither yes nor no.
            s.reports_limit = s.reports_limit.max(reports);
            s.os = reading;
            s.os_at = Some(Instant::now());
        }
        let mut s = lock(&self.state);
        let os = s.fresh_limit();
        let events = s.tracker.push(ThrottleInput::from_sample(sample, power_saver, os));
        let confidence = s.tracker.reading().map(|r| r.confidence);
        (events, confidence)
    }

    /// How a throttling alarm of an earlier run stands ([`ThrottleTracker::calm`]).
    pub fn calm(&self) -> Option<Condition> {
        lock(&self.state).tracker.calm()
    }

    /// The Throttling page.
    pub fn throttle_overview(&self, store: &Store, sample: Option<&SystemSample>, t: Timestamp) -> ThrottleOverview {
        let (reading, current, os, reports_limit, power_saver) = {
            let s = lock(&self.state);
            (
                s.tracker.reading().cloned(),
                s.tracker.current(),
                s.limit_said(),
                s.reports_limit,
                s.power_saver,
            )
        };
        let past = match store.throttle_episodes(t.minus(EPISODE_DAYS * DAY)) {
            Ok(ended) => Reading::Available(PastEpisodes::of(ended, current.as_ref(), t)),
            Err(e) => {
                log::error!("dyno-agent: the throttling episodes could not be read from the store: {e}");
                Reading::unavailable(crate::store::UNREAD)
            }
        };
        ThrottleOverview {
            at: t,
            reading: reading.unwrap_or_else(|| throttle::detect(&[])),
            current,
            past,
            tells: match reports_limit {
                _ if sample.is_some_and(|s| clock(s).is_some()) => Tells::Yes,
                Some(true) => Tells::Yes,
                Some(false) => Tells::No,
                None => Tells::NotLookedYet,
            },
            inputs: inputs(sample, &os, power_saver),
        }
    }

    /// The Lifespan page: one forecast per SSD and battery, from the stored readings.
    ///
    /// # Errors
    /// The store could not be read. Nobody takes that for a computer without an SSD and a battery.
    pub fn lifespan_overview(&self, store: &Store, t: Timestamp) -> Result<LifespanOverview, StoreError> {
        let (wear_now, battery_now) = {
            let s = lock(&self.state);
            (s.wear.clone(), s.battery.clone())
        };
        let mut forecasts = Vec::new();
        let ssds = store.hardware_devices(hardware_kind::SSD)?;
        for device in ssds {
            let rows: Vec<(Timestamp, DiskWear)> = store.hardware_readings(hardware_kind::SSD, &device)?;
            let Some((last_at, latest)) = rows.last().cloned() else { continue };
            if t.since(last_at) > DEVICE_STALE_MS {
                continue;
            }
            let points: Vec<WearPoint> = rows
                .iter()
                .map(|(at, w)| WearPoint {
                    at: *at,
                    percent_used: w.percent_used,
                    bytes_written: w.bytes_written,
                })
                .collect();
            let facts = SsdFacts {
                name: &latest.name,
                rated_bytes: latest.rated_bytes,
                power_on_hours: latest.power_on_hours,
            };
            forecasts.push(lifespan::ssd_life(&facts, &points, t));
        }
        if forecasts.iter().all(|f| f.subject != LifeSubject::Ssd) {
            let reason = match &wear_now {
                Reading::Unavailable(r) => r.clone(),
                Reading::Available(_) => "Dyno has not stored an SSD wear reading yet; the first one arrives within minutes.".into(),
            };
            forecasts.push(lifespan::unavailable(LifeSubject::Ssd, "SSD", &reason));
        }
        let batteries = store.hardware_devices(hardware_kind::BATTERY)?;
        let mut any_battery = false;
        for device in batteries {
            let rows: Vec<(Timestamp, BatteryCapacity)> = store.hardware_readings(hardware_kind::BATTERY, &device)?;
            let Some((last_at, latest)) = rows.last().cloned() else { continue };
            if t.since(last_at) > DEVICE_STALE_MS {
                continue;
            }
            let points: Vec<CapacityPoint> = rows
                .iter()
                .filter_map(|(at, c)| {
                    Some(CapacityPoint {
                        at: *at,
                        health_percent: c.health_percent()?,
                        cycles: c.cycles,
                    })
                })
                .collect();
            let facts = BatteryFacts {
                name: "Battery",
                rated_cycles: latest.rated_cycles,
                place: latest.place,
            };
            forecasts.push(lifespan::battery_life(&facts, &points, t));
            any_battery = true;
        }
        if !any_battery {
            match &battery_now {
                // A desktop has no battery: say nothing about one.
                Reading::Unavailable(r) if r.as_str() == NO_BATTERY => {}
                Reading::Unavailable(r) => forecasts.push(lifespan::unavailable(LifeSubject::Battery, "Battery", r)),
                Reading::Available(_) => {}
            }
        }
        Ok(LifespanOverview { at: t, forecasts })
    }

    /// Reads SSD wear and battery capacity now (slow: external tools), remembering the answers.
    fn read_slow(&self) -> (Reading<DrivesRead>, Reading<BatteryCapacity>) {
        let wear = lock(&self.wear).read();
        let battery = lock(&self.battery).read();
        let mut s = lock(&self.state);
        s.wear = wear.clone();
        s.battery = battery.clone();
        (wear, battery)
    }
}

const LIMIT_LABEL: &str = "The system's own speed limit";

/// The clock and the speed that it should reach, in MHz.
fn clock(sample: &SystemSample) -> Option<(u32, u32)> {
    let (now, full) = (sample.cpu.frequency_mhz, sample.cpu.base_frequency_mhz);
    (now > 0 && full > 0).then_some((now, full))
}

fn inputs(sample: Option<&SystemSample>, os: &Reading<OsThrottle>, power_saver: Option<bool>) -> Vec<InputStatus> {
    let status = |label: &str, ok: bool, yes: String, no: &str| InputStatus {
        label: label.into(),
        available: ok,
        detail: if ok { yes } else { no.into() },
    };
    let Some(sample) = sample else {
        let labels = ["CPU clock speed", "Temperature", LIMIT_LABEL, "Battery-saving mode"];
        return labels
            .map(|label| status(label, false, String::new(), "Dyno has not measured yet."))
            .into();
    };
    let clock = clock(sample);
    let temp = sample.hottest();
    vec![
        status(
            "CPU clock speed",
            clock.is_some(),
            clock.map_or(String::new(), |(now, full)| format!("{now} MHz of {full} MHz")),
            "This machine does not report the CPU's clock speed.",
        ),
        status(
            "Temperature",
            temp.is_some(),
            temp.map_or(String::new(), |t| format!("{} at {:.0} °C", t.label, t.celsius)),
            "This machine does not report a CPU temperature to apps.",
        ),
        match os {
            Reading::Available(o) => InputStatus {
                label: LIMIT_LABEL.into(),
                available: true,
                detail: o.speed_limit_percent.map_or_else(
                    || "Reported: no limit recorded".to_string(),
                    |p| format!("Reported: {p}% of full speed allowed"),
                ),
            },
            Reading::Unavailable(r) => InputStatus {
                label: LIMIT_LABEL.into(),
                available: false,
                detail: r.clone(),
            },
        },
        status(
            "Battery-saving mode",
            power_saver.is_some(),
            if power_saver == Some(true) { "On".into() } else { "Off".into() },
            "Not known yet.",
        ),
    ]
}

/// Raises or returns one observation: stores the alarm change and tells the connected apps.
fn observe(shared: &Arc<Shared>, o: Observation, t: Timestamp) {
    let mut core = lock(&shared.core);
    let core = &mut *core;
    let changes = core.alarms.observe(&core.store, o, t);
    for c in &changes {
        let _ = core.recorder.on_alarm(&core.store, c, t);
    }
    crate::sampler::push_alarm_changes(shared, changes);
}

/// Tells the open alarm with this key how it stands.
fn tell(shared: &Arc<Shared>, key: String, condition: Condition, t: Timestamp) {
    let event = match condition {
        Condition::Holds => return,
        Condition::Over => AlarmEvent::Return { key, at: t },
        Condition::NotKnown => AlarmEvent::NotKnown { key, at: t },
    };
    let mut core = lock(&shared.core);
    let core = &mut *core;
    let changes = core.alarms.apply(&core.store, event);
    for c in &changes {
        let _ = core.recorder.on_alarm(&core.store, c, t);
    }
    crate::sampler::push_alarm_changes(shared, changes);
}

/// Ends the throttling alarm of an earlier run. The tracker starts empty, so it never says that this episode ended.
pub fn settle_throttling(shared: &Arc<Shared>, t: Timestamp) {
    let Some(condition) = shared.hardware.calm() else { return };
    let standing = lock(&shared.core).alarms.standing(Source::Throttling);
    for (_, key) in standing {
        tell(shared, key, condition, t);
    }
}

/// Whether a disk or battery needs attention. A forecast that could not be made says neither yes nor no, but what stood for the part before it
/// ended with that part.
fn needs(f: &LifeForecast) -> Condition {
    match f.outcome {
        LifeOutcome::TooLittleHistory { .. } if f.restarted_at.is_some() => Condition::Over,
        LifeOutcome::Unavailable { .. } | LifeOutcome::TooLittleHistory { .. } => Condition::NotKnown,
        _ => f.needs_attention().into(),
    }
}

/// How the alarm with this rule name and key stands whose disk or battery has no forecast any more: over when it is no longer in the computer.
fn gone(name: &str, key: &str, wear: &Reading<DrivesRead>, battery: &Reading<BatteryCapacity>) -> Condition {
    let is_gone = match name {
        "ssd" => {
            let ssd = key.strip_prefix("lifespan:ssd:").unwrap_or_default();
            wear.value().and_then(|drives| drives.is_gone(ssd)) == Some(true)
        }
        _ => match battery {
            Reading::Available(_) => true,
            Reading::Unavailable(why) => why.as_str() == NO_BATTERY,
        },
    };
    if is_gone {
        Condition::Over
    } else {
        Condition::NotKnown
    }
}

/// What the sampler does with the tracker's events: persists finished episodes and raises or returns the alarm.
pub fn handle_events(shared: &Arc<Shared>, events: Vec<TrackerEvent>, confidence: Option<Confidence>, t: Timestamp) {
    let (alarms, zone) = {
        let core = lock(&shared.core);
        (core.settings.hardware_alarms.throttling, core.zone.clone())
    };
    for e in events {
        match e {
            TrackerEvent::Started(ep) => {
                // Only with evidence: a hint (low confidence) is shown on the page but never raises an alarm.
                let c = confidence.unwrap_or(Confidence::Low);
                if alarms && c >= Confidence::Medium {
                    observe(shared, from_throttle(&ep, true, c, zone.as_ref()), t);
                }
            }
            TrackerEvent::Ended(ep) => {
                let _ = lock(&shared.core).store.put_throttle_episode(&ep);
                observe(shared, from_throttle(&ep, false, Confidence::Medium, zone.as_ref()), t);
            }
        }
    }
}

/// Reads SSD wear and battery capacity again now, off the caller's thread (ER-17), unless one is running or began less than
/// `min_gap` ago. Used after a tool is installed, when the Settings card is asked again and after a tool is removed, so a change
/// shows without waiting for the next slow cycle (hours away). Returns whether a read was started.
pub fn request_reread(shared: &Arc<Shared>, min_gap: Duration) -> bool {
    if !shared.hardware.begin_reread(min_gap) {
        log::debug!(target: "dyno::hardware", "SSD wear: a re-read was asked for but one ran or is running");
        return false;
    }
    log::info!(target: "dyno::hardware", "SSD wear: reading again on request");
    let shared = Arc::clone(shared);
    let spawned = std::thread::Builder::new().name("dyno-wear-reread".into()).spawn({
        let shared = Arc::clone(&shared);
        move || run_started_reread(&shared)
    });
    if let Err(e) = spawned {
        log::warn!(target: "dyno::hardware", "SSD wear: the re-read thread could not start: {e}");
        while shared.hardware.end_reread() {}
        return false;
    }
    true
}

/// The body of a read that [`Reread::begin`] allowed: reads, and once more for each request that came meanwhile.
fn run_started_reread(shared: &Arc<Shared>) {
    loop {
        slow_cycle(shared);
        if !shared.hardware.end_reread() {
            break;
        }
        log::info!(target: "dyno::hardware", "SSD wear: asked again while reading; reading once more");
    }
}

/// The scheduled slow cycle, on the background thread, through the same guard as a request: when a requested read is running it asks
/// for one more and returns, so no two slow cycles run at once (Dyno ADR 0034).
fn scheduled_slow_cycle(shared: &Arc<Shared>) {
    if shared.hardware.begin_reread(Duration::ZERO) {
        run_started_reread(shared);
    } else {
        log::debug!(target: "dyno::hardware", "SSD wear: the scheduled read found one running; it will read once more");
    }
}

/// One slow cycle: reads the hardware, stores the readings that are due and raises or returns the lifespan alarms.
pub fn slow_cycle(shared: &Arc<Shared>) {
    let (wear, battery) = shared.hardware.read_slow();
    match &wear {
        Reading::Available(d) => log::info!(target: "dyno::hardware", "SSD wear read: {} drive(s)", d.ssds.len()),
        Reading::Unavailable(why) => log::info!(target: "dyno::hardware", "SSD wear not read: {why}"),
    }
    let t = now();
    {
        let core = lock(&shared.core);
        if let Reading::Available(disks) = &wear {
            for d in &disks.ssds {
                store_if_due(&core.store, hardware_kind::SSD, &d.id, t, d);
            }
        }
        if let Reading::Available(b) = &battery {
            store_if_due(&core.store, hardware_kind::BATTERY, &b.id, t, b);
        }
    }
    let (forecasts, alarms) = {
        let core = lock(&shared.core);
        match shared.hardware.lifespan_overview(&core.store, t) {
            Ok(overview) => (overview.forecasts, core.settings.hardware_alarms.lifespan),
            // Nobody knows whether an alarm is over, so each stays as it is until the next cycle.
            Err(e) => return log::error!("dyno-agent: the hardware readings could not be read from the store: {e}"),
        }
    };
    let mut told = Vec::new();
    for f in forecasts {
        let o = from_lifespan(&f, if alarms { needs(&f) } else { Condition::Over });
        told.push(o.key());
        observe(shared, o, t);
    }
    let mut standing = lock(&shared.core).alarms.standing(Source::Lifespan);
    standing.retain(|(_, key)| !told.contains(key));
    for (name, key) in standing {
        let condition = if alarms {
            gone(&name, &key, &wear, &battery)
        } else {
            Condition::Over
        };
        tell(shared, key, condition, t);
    }
}

fn store_if_due<T: serde::Serialize>(store: &Store, kind: &str, device: &str, t: Timestamp, doc: &T) {
    let due = store
        .last_hardware_reading(kind, device)
        .ok()
        .flatten()
        .is_none_or(|last| t.since(last) >= STORE_EVERY_MS);
    if due {
        if let Err(e) = store.put_hardware_reading(kind, device, t, doc) {
            log::error!("dyno-agent: could not store a hardware reading: {e}");
        }
    }
}

/// The background thread's body: primes the facts (for the battery-saving flag), then runs the slow cycle every
/// [`SLOW_EVERY`], the facts every few minutes, and the baseline evaluation every minute. Stops with the agent.
pub fn run_background(shared: &Arc<Shared>) {
    let started = Instant::now();
    let (mut last_slow, mut last_facts, mut last_baselines): (Option<Instant>, Option<Instant>, Option<Instant>) = (None, None, None);
    while !shared.stopped() {
        std::thread::sleep(Duration::from_millis(500));
        if shared.stopped() {
            break;
        }
        let guarded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if last_facts.is_none_or(|t| t.elapsed() >= crate::agent::FACTS_TTL) && started.elapsed() >= Duration::from_secs(5) {
                last_facts = Some(Instant::now());
                let facts = crate::handlers::facts(shared, dyno_core::read_at::Wants::WhatIsKept)
                    .inspect_err(|e| log::warn!("dyno-agent: the facts about this computer could not be read: {}", e.message));
                // Not known when they could not be read.
                let plan = facts.ok().and_then(|f| f.into_value().power_plan.value().cloned());
                shared.hardware.set_power_saver(plan.map(|p| p.power_saver));
            }
            let slow_due = match last_slow {
                None => started.elapsed() >= SLOW_FIRST_AFTER,
                Some(t) => t.elapsed() >= SLOW_EVERY,
            };
            if slow_due {
                last_slow = Some(Instant::now());
                scheduled_slow_cycle(shared);
            }
            if last_baselines.is_none_or(|t| t.elapsed() >= crate::baselines::EVALUATE_EVERY)
                && started.elapsed() >= Duration::from_secs(30)
            {
                last_baselines = Some(Instant::now());
                crate::baselines::evaluate_alarms(shared);
            }
        }));
        if guarded.is_err() {
            log::error!("dyno-agent: a hardware background cycle panicked; continuing");
        }
    }
}

#[cfg(test)]
mod tests {
    /// Dyno ADR 0034 (P2-9): a request that arrives while a read runs (the tool was removed after that read began) is not lost: one more
    /// read follows, and a request while it runs asks for no more than one.
    #[test]
    fn a_request_while_a_read_runs_asks_for_one_more_read() {
        let r = Reread::default();
        assert!(r.begin(Duration::ZERO), "the first request starts a read");
        assert!(
            !r.begin(Duration::ZERO),
            "one is running: nothing starts, the request is remembered"
        );
        assert!(r.end(), "the read ended and a request came meanwhile: read again");
        assert!(!r.end(), "that was one more read, not one per request");
        assert!(r.begin(Duration::ZERO), "idle again: the next request starts a read");
    }

    /// Flaky in run 9602 (`asking_for_the_tool_offer_reads_the_disks_again_at_once_and_not_more_than_every_30_seconds`): a request with
    /// a gap that came while the read it follows was still running (it began a moment ago, inside the gap) was remembered, and a second
    /// read ran, so "not more than every 30 seconds" held only when the first read had already ended. The gap is judged first; the
    /// huge gap makes the test independent of the clock.
    #[test]
    fn a_request_inside_its_gap_is_not_remembered_by_a_running_read() {
        let r = Reread::default();
        assert!(r.begin(Duration::ZERO), "the first request starts a read");
        // clock: data — a gap longer than any test
        assert!(!r.begin(Duration::from_secs(3600)), "the read began inside the gap");
        assert!(!r.end(), "the read ends alone: no second read inside the gap");
        // A request with no gap (a tool installed or removed) is still remembered while a read runs.
        assert!(r.begin(Duration::ZERO));
        assert!(!r.begin(Duration::ZERO));
        assert!(r.end());
    }

    /// An alarm that stood when Dyno ended, on a computer whose readers `h` are.
    fn earlier_alarm(h: &HardwareCentre, rule: &str, key: &str) -> (paddock_testkit::PrivateTemp, Arc<Shared>) {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let fake = dyno_platform::fake::Fake::new();
        let (shared, _, _) = Shared::build(
            crate::paths::Dirs::at(tmp.path().join("data")),
            fake.platform(),
            Box::new(fake.clone()),
            Box::new(|_| Ok(())),
        )
        .unwrap();
        let take = |h: &HardwareCentre| {
            (
                std::mem::replace(&mut *lock(&h.signals), Box::new(FakeThrottle(vec![]))),
                h.read_slow(),
            )
        };
        let (signals, (wear, battery)) = take(h);
        shared
            .hardware
            .replace_sources(signals, Box::new(FakeWear(wear)), Box::new(FakeBattery(battery)));
        {
            let mut core = lock(&shared.core);
            let core = &mut *core;
            let raise = AlarmEvent::Raise {
                rule: rule.into(),
                key: key.into(),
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
        (tmp, shared)
    }

    /// Whether the earlier alarm is over, and whether it says that nobody knows.
    fn stands(shared: &Shared) -> (bool, bool) {
        let alarm = lock(&shared.core).alarms.all().remove(0);
        (!alarm.state.holds(), alarm.not_known_since.is_some())
    }

    /// The tracker starts empty after a restart, so no "ended" of it reaches the alarm of the run before.
    #[test]
    fn a_throttling_alarm_of_an_earlier_run_ends_when_the_processor_is_no_longer_slowed_down() {
        let (_tmp, shared) = earlier_alarm(&centre(Reading::unavailable("none")), "throttling:cpu", "throttling:cpu");
        let looks = |seconds: std::ops::Range<i64>, mhz: u32| {
            for s in seconds {
                shared.hardware.on_sample(&sample(s, 95.0, mhz));
                settle_throttling(&shared, now());
            }
            stands(&shared)
        };
        assert_eq!(looks(0..60, 1_650), (false, false), "still slowed down");
        assert_eq!(looks(1_000..1_015, 3_000), (false, false), "too early to say");
        assert_eq!(looks(1_015..1_030, 3_000), (true, false));
    }

    /// A Mac calls every battery "battery", so a new one only shows as a jump in the readings. What the old one was warned for is over.
    #[test]
    fn the_alarm_of_an_old_battery_ends_with_the_first_reading_of_a_new_one() {
        let holds = |full| BatteryCapacity {
            id: "battery".into(),
            design: 5_000,
            full,
            cycles: None,
            rated_cycles: None,
            place: None,
        };
        let after = |full| {
            let h = HardwareCentre::new(
                Box::new(FakeThrottle(vec![])),
                Box::new(FakeWear(Reading::unavailable("no smartctl"))),
                Box::new(FakeBattery(Reading::Available(holds(full)))),
            );
            let (_tmp, shared) = earlier_alarm(&h, "lifespan:battery", "lifespan:battery:Battery");
            {
                let core = lock(&shared.core);
                for days in 1..=40 {
                    let at = now().minus(days * DAY);
                    core.store
                        .put_hardware_reading(hardware_kind::BATTERY, "battery", at, &holds(3_600))
                        .unwrap();
                }
            }
            slow_cycle(&shared);
            stands(&shared)
        };
        assert_eq!(after(3_600), (false, false), "the old one is still in it");
        assert_eq!(after(5_000), (true, false));
    }

    /// An SSD that was taken out has no forecast any more, and a reader that fails says nothing about it.
    #[test]
    fn a_lifespan_alarm_ends_with_its_part_and_not_with_its_reader() {
        let of = |wear| {
            HardwareCentre::new(
                Box::new(FakeThrottle(vec![])),
                Box::new(FakeWear(wear)),
                Box::new(FakeBattery(Reading::unavailable("the tool failed"))),
            )
        };
        let after = |wear, rule: &str, key: &str| {
            let (_tmp, shared) = earlier_alarm(&of(wear), rule, key);
            slow_cycle(&shared);
            stands(&shared)
        };
        let ssd = |wear| after(wear, "lifespan:ssd", "lifespan:ssd:Taken Out");
        assert_eq!(ssd(Reading::Available(DrivesRead::default())), (true, false));
        assert_eq!(ssd(Reading::unavailable("no smartctl")), (false, true));
        let silent = DrivesRead {
            some_silent: true,
            ..DrivesRead::default()
        };
        assert_eq!(
            ssd(Reading::Available(silent)),
            (false, true),
            "it can be the one that gave no answer"
        );
        let without_its_wear = DrivesRead {
            without_wear: vec!["Taken Out".into()],
            ..DrivesRead::default()
        };
        assert_eq!(ssd(Reading::Available(without_its_wear)), (false, true), "it is still there");
        assert_eq!(
            after(
                Reading::Available(DrivesRead::default()),
                "lifespan:battery",
                "lifespan:battery:Battery"
            ),
            (false, true),
            "a battery that could not be read isn't a good one"
        );
    }

    /// Dyno ADR 0034: the scheduled slow cycle goes through the same guard as a requested read. With a requested read running it does not
    /// run a second `slow_cycle` beside it; it asks for one more read after it, and with none running it reads at once.
    #[test]
    fn the_scheduled_cycle_never_runs_beside_a_requested_read() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let fake = dyno_platform::fake::Fake::new();
        let (shared, _, _) = Shared::build(
            crate::paths::Dirs::at(tmp.path().join("data")),
            fake.platform(),
            Box::new(fake.clone()),
            Box::new(|_| Ok(())),
        )
        .unwrap();
        assert!(shared.hardware.begin_reread(Duration::ZERO), "a requested read is running");
        scheduled_slow_cycle(&shared);
        assert!(
            shared.hardware.end_reread(),
            "the scheduled cycle asked for one more read instead of running beside it"
        );
        assert!(!shared.hardware.end_reread());
        scheduled_slow_cycle(&shared);
        assert!(
            shared.hardware.begin_reread(Duration::ZERO),
            "idle: the scheduled cycle ran to its end and let go"
        );
    }

    /// Every combination of the two rules that judge a request (ADR 0135, user decision 2026-12-03, option B), written out by
    /// hand: a request inside its gap never causes a read, running or not (run 9602); a request with no gap is remembered while a
    /// read runs and starts one when idle.
    #[test]
    fn a_request_is_decided_over_every_combination_of_running_and_gap() {
        let table = [
            // (running, inside_gap) -> decision
            (false, false, Answer::Start),
            (false, true, Answer::Refuse),
            (true, false, Answer::Remember),
            (true, true, Answer::Refuse),
        ];
        for (running, inside_gap, want) in table {
            assert_eq!(
                decide(ReadFacts { running, inside_gap }),
                want,
                "running={running} inside_gap={inside_gap}"
            );
        }
    }

    #[test]
    fn a_request_inside_the_gap_of_an_idle_centre_starts_nothing_and_is_not_remembered() {
        // clock: data — a gap longer than any test
        const GAP: Duration = Duration::from_secs(3_600);
        let r = Reread::default();
        assert!(r.begin(GAP));
        assert!(!r.end());
        assert!(!r.begin(GAP), "the last read began a moment ago");
        assert!(!r.flight.is_running(), "and nothing is kept for a read that does not run");
        assert!(!r.end());
    }

    use super::*;
    use dyno_core::metrics::{BatterySample, PowerSource, Temperature};
    use dyno_core::time::SECOND;
    use dyno_platform::hardware::{FakeBattery, FakeThrottle, FakeWear};

    fn sample(at_s: i64, load: f32, mhz: u32) -> SystemSample {
        let mut platform = dyno_platform::fake::Fake::new().platform();
        let mut s = platform.sensors.sample(Timestamp(at_s * SECOND)).unwrap();
        s.at = Timestamp(at_s * SECOND);
        s.cpu.total = load;
        s.cpu.frequency_mhz = mhz;
        s.cpu.base_frequency_mhz = 3_000;
        s.battery = Reading::Available(Some(BatterySample {
            charge: 80.0,
            source: PowerSource::Ac,
            health: 90.0,
            cycles: None,
            seconds_to_empty: None,
            missing: None,
        }));
        s.temperatures = Reading::Available(vec![Temperature {
            label: "CPU".into(),
            celsius: 98.0,
            critical: Some(100.0),
        }]);
        s
    }

    fn centre(os: Reading<OsThrottle>) -> HardwareCentre {
        HardwareCentre::new(
            Box::new(FakeThrottle(vec![match os {
                Reading::Available(limit) => Ok(limit),
                Reading::Unavailable(why) => Err(NoLimit::NotReported(why)),
            }])),
            Box::new(FakeWear(Reading::unavailable("no smartctl"))),
            Box::new(FakeBattery(Reading::unavailable(NO_BATTERY))),
        )
    }

    #[test]
    fn busy_and_slow_for_long_enough_is_an_episode_with_the_systems_word_for_it() {
        let c = centre(Reading::Available(OsThrottle {
            thermal: Some(true),
            speed_limit_percent: Some(55),
            power: None,
        }));
        let mut started = None;
        for s in 0..60 {
            let (events, conf) = c.on_sample(&sample(s, 95.0, 1_650));
            if let Some(TrackerEvent::Started(e)) = events.into_iter().next() {
                started = Some((e, conf));
            }
        }
        let (ep, conf) = started.expect("an episode started");
        assert_eq!(ep.cause, throttle::ThrottleCause::Thermal);
        assert_eq!(conf, Some(Confidence::High));
        let store = Store::memory().unwrap();
        let o = c.throttle_overview(&store, Some(&sample(60, 95.0, 1_650)), Timestamp(60 * SECOND));
        assert!(o.current.is_some() && matches!(o.reading.verdict, throttle::Verdict::Throttled { .. }));
        assert_eq!(c.context().os.speed_limit_percent, Some(55));
        let labels: Vec<&str> = o.inputs.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "CPU clock speed",
                "Temperature",
                "The system's own speed limit",
                "Battery-saving mode"
            ]
        );
        assert!(o.inputs[2].detail.contains("55%") && o.inputs.iter().take(3).all(|i| i.available));
        assert!(!o.inputs[3].available);
    }

    /// 1.1.0 took a store that it could not read for a computer that was never throttled and has no drive.
    #[test]
    fn a_store_that_cannot_be_read_is_not_an_empty_one() {
        let c = centre(Reading::unavailable("never read"));
        let store = Store::memory().unwrap();
        assert!(c.lifespan_overview(&store, Timestamp(0)).is_ok());
        store.loses("throttle_episodes");
        store.loses("hardware_readings");
        let past = c.throttle_overview(&store, None, Timestamp(0)).past;
        assert_eq!(past, Reading::unavailable(crate::store::UNREAD));
        assert!(c.lifespan_overview(&store, Timestamp(0)).is_err());
    }

    #[test]
    fn before_the_first_measurement_nothing_is_said_about_the_computer() {
        let c = centre(Reading::unavailable("never read"));
        let overview = c.throttle_overview(&Store::memory().unwrap(), None, Timestamp(0));
        assert_eq!(overview.tells, Tells::NotLookedYet);
        let all = overview.inputs;
        assert!(
            all.len() == 4 && all.iter().all(|i| i.detail == "Dyno has not measured yet."),
            "{all:?}"
        );
    }

    #[test]
    fn a_speed_limit_from_a_while_ago_is_not_one_of_now() {
        let c = centre(Reading::Available(OsThrottle {
            speed_limit_percent: Some(55),
            ..OsThrottle::default()
        }));
        c.on_sample(&sample(0, 95.0, 1_650));
        let (now, store) = (sample(0, 95.0, 1_650), Store::memory().unwrap());
        let said = |c: &HardwareCentre| c.throttle_overview(&store, Some(&now), Timestamp(0)).inputs[2].clone();
        assert!(said(&c).available && c.context().os.speed_limit_percent == Some(55));
        lock(&c.state).os_at = Instant::now().checked_sub(OS_SIGNAL_FRESH);
        assert_eq!(c.context().os, OsThrottle::default(), "a diagnosis doesn't name it as the cause");
        assert_eq!((said(&c).available, said(&c).detail.as_str()), (false, LIMIT_NOT_READ));
    }

    /// A Mac reports no base speed, and its limit is read only while it is busy.
    #[test]
    fn a_computer_that_reports_a_limit_does_so_also_while_it_is_idle() {
        let c = centre(Reading::Available(OsThrottle {
            thermal: Some(false),
            ..OsThrottle::default()
        }));
        let of = |load| {
            let mut sample = sample(0, load, 3_200);
            sample.cpu.base_frequency_mhz = 0;
            sample
        };
        let (store, idle) = (Store::memory().unwrap(), of(3.0));
        let tells = |c: &HardwareCentre| c.throttle_overview(&store, Some(&idle), Timestamp(0)).tells;
        c.on_sample(&idle);
        assert_eq!(tells(&c), Tells::NotLookedYet);
        c.on_sample(&of(95.0));
        assert_eq!(tells(&c), Tells::Yes);
        lock(&c.state).os_at = Instant::now().checked_sub(OS_SIGNAL_FRESH);
        assert_eq!(tells(&c), Tells::Yes, "however long ago that was");
        *lock(&c.signals) = Box::new(FakeThrottle(vec![Err(NoLimit::NotRead("It did not answer.".into()))]));
        lock(&c.state).os_at = None;
        c.on_sample(&of(95.0));
        assert_eq!(tells(&c), Tells::Yes, "one failed try doesn't take it back");
        let blind = centre(Reading::unavailable("Windows does not say"));
        *lock(&blind.signals) = Box::new(FakeThrottle(vec![
            Err(NoLimit::NotRead("It did not start.".into())),
            Err(NoLimit::NotReported("Windows does not say".into())),
        ]));
        blind.on_sample(&of(95.0));
        assert_eq!(tells(&blind), Tells::NotLookedYet, "the first try failed");
        lock(&blind.state).os_at = None;
        blind.on_sample(&of(95.0));
        assert_eq!(tells(&blind), Tells::No);
    }

    #[test]
    fn an_idle_machine_never_asks_the_system_and_is_not_throttled() {
        let c = centre(Reading::unavailable("never read"));
        for s in 0..40 {
            let (events, _) = c.on_sample(&sample(s, 3.0, 800));
            assert!(events.is_empty());
        }
        let store = Store::memory().unwrap();
        let o = c.throttle_overview(&store, None, Timestamp(40 * SECOND));
        assert_eq!(o.reading.verdict, throttle::Verdict::NotBusy);
        assert_eq!(o.past, Reading::Available(PastEpisodes::default()));
        assert!(o.inputs.iter().all(|i| !i.available), "{:?}", o.inputs);
        assert_eq!(c.context().os, OsThrottle::default());
    }

    #[test]
    fn a_missing_sensor_is_cannot_tell_not_a_guess() {
        let c = centre(Reading::unavailable("Windows does not say"));
        let mut s = sample(0, 90.0, 0);
        s.cpu.base_frequency_mhz = 0;
        s.temperatures = Reading::unavailable("none");
        for i in 0..20 {
            s.at = Timestamp(i * SECOND);
            assert!(c.on_sample(&s).0.is_empty());
        }
        let o = c.throttle_overview(&Store::memory().unwrap(), Some(&s), Timestamp(20 * SECOND));
        assert_eq!(o.reading.verdict, throttle::Verdict::CannotTell);
        assert!(o.inputs[2].detail.contains("Windows does not say"));
    }

    #[test]
    fn lifespan_comes_from_stored_readings_and_says_why_when_there_are_none() {
        let c = centre(Reading::unavailable("x"));
        let store = Store::memory().unwrap();
        // Nothing stored and no reader: the SSD says why, the desktop has no battery card.
        let o = c.lifespan_overview(&store, Timestamp(0)).unwrap();
        assert_eq!(o.forecasts.len(), 1);
        assert!(
            matches!(&o.forecasts[0].outcome, lifespan::LifeOutcome::Unavailable { reason } if reason == "no smartctl")
                || o.forecasts[0].explanation.contains("Not read yet")
        );
        // 80 days of twice-daily battery readings, falling 0.03 points a day.
        let t0 = 1_000 * DAY;
        for i in 0..160 {
            let at = Timestamp(t0 + i * 12 * HOUR);
            let full = 5_000 - (i as u32) * 3 / 2 / 2;
            store
                .put_hardware_reading(
                    hardware_kind::BATTERY,
                    "b1",
                    at,
                    &BatteryCapacity {
                        id: "b1".into(),
                        design: 5_500,
                        full,
                        cycles: Some(100 + i as u32 / 4),
                        rated_cycles: Some(1_000),
                        place: None,
                    },
                )
                .unwrap();
        }
        let now = Timestamp(t0 + 160 * 12 * HOUR);
        let o = c.lifespan_overview(&store, now).unwrap();
        let battery = o
            .forecasts
            .iter()
            .find(|f| f.subject == LifeSubject::Battery)
            .expect("a battery forecast");
        assert!(battery.readings >= 100, "{battery:?}");
        assert!(battery.mid_days().is_some(), "{battery:?}");
        // A device not seen for weeks drops out.
        let later = c.lifespan_overview(&store, now.plus(40 * DAY)).unwrap();
        assert!(later.forecasts.iter().all(|f| f.subject != LifeSubject::Battery));
    }

    #[test]
    fn slow_readings_are_stored_at_most_twice_a_day() {
        let store = Store::memory().unwrap();
        let b = BatteryCapacity {
            id: "b".into(),
            design: 100,
            full: 90,
            cycles: None,
            rated_cycles: None,
            place: None,
        };
        store_if_due(&store, hardware_kind::BATTERY, "b", Timestamp(0), &b);
        store_if_due(&store, hardware_kind::BATTERY, "b", Timestamp(HOUR), &b);
        store_if_due(&store, hardware_kind::BATTERY, "b", Timestamp(13 * HOUR), &b);
        let rows: Vec<(Timestamp, BatteryCapacity)> = store.hardware_readings(hardware_kind::BATTERY, "b").unwrap();
        assert_eq!(rows.len(), 2);
    }
}
