//! Keep awake in the agent (ADR 0032 sections 2 and 8). The agent holds the OS object, so the hold survives closing the window
//! and dies with the agent; the pure [`AwakeMachine`] decides, this file runs its effects and feeds it events.
//!
//! One lock guards the machine and the hold, so a request and the power thread never interleave. Live work: the thread keeps
//! the normal priority (rule 52). A marker file `keep-awake.active` in the data folder says "a hold was active"; a clean stop
//! removes it, so finding it at the next start means Dyno crashed or was restarted and the hold is not taken again (D4).
//! Logs say every decision with the OS reference and no user content (ER-27).

use crate::agent::{lock, now, Core, Shared};
use dyno_core::activity::ActivityKind;
use dyno_core::metrics::Reading;
use dyno_core::ports::{IdleSignals, PowerActions};
use dyno_core::power::awake::{AwakeMachine, AwakeScope, AwakeSpec, Effect, Event, Inputs};
use dyno_core::power::energy::{PowerLogEntry, PowerLogKind, ALIVE_EVERY};
use dyno_core::power::idle::{Cause, IdleAction, IdleEffect, IdleEvent, IdleInputs, IdleMachine, IdleView, Moment, BEGAN};
use dyno_core::power::planned::Due;
use dyno_core::power::timed::{Order, TimedEnd, TimedRun};
use dyno_core::power::{Capability, PowerCaps, PowerView};
use dyno_core::process::{Measured, ProcessSample};
use dyno_core::time::Timestamp;
use paddock_power::{HoldRequest, KeepAwake, PowerError, PowerEvent, PowerOs, Scope, SleepWakeSource};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// How often an active hold looks at its conditions (the sampler's values, no new polling).
const ACTIVE_TICK: Duration = Duration::from_secs(2);
/// How long the thread sleeps when nothing is held (a request or an OS event wakes it earlier).
const IDLE_WAIT: Duration = Duration::from_secs(5);
/// How often the idle rule looks at the computer while it is on.
const IDLE_TICK: Duration = Duration::from_secs(5);
/// The exceptions are read (an external tool may run) only this close to the rule's idle time, or during a countdown.
const SIGNALS_LEAD_SECS: u64 = 60;

struct Inner {
    machine: AwakeMachine,
    keep: KeepAwake,
    /// Set when the OS said keep awake is not available here; cleared by the next success.
    unavailable: Option<String>,
}

/// The agent's keep-awake service.
pub struct PowerCentre {
    name: &'static str,
    inner: Mutex<Inner>,
    marker: PathBuf,
    events: Arc<dyn SleepWakeSource>,
    actions: Arc<dyn PowerActions>,
    signals: Arc<dyn IdleSignals>,
    idle: Mutex<IdleMachine>,
    /// Held for a whole round of the idle and timed rules.
    round: Mutex<()>,
    /// Where the steady time begins.
    began: std::time::Instant,
    /// What a test let pass, and by how much it set the computer's clock.
    passed_ms: AtomicI64,
    set_by_ms: AtomicI64,
    /// Generations of the views pushed to the apps (Dyno ADR 0034).
    views: dyno_core::newer::Generation,
    pending: Mutex<VecDeque<PowerEvent>>,
    wake: (Mutex<bool>, Condvar),
    /// Runs once right after the idle machine took a due timed action (tests only: holds that thread there).
    #[cfg(test)]
    after_timed_accept: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Runs when a countdown is over and nothing is noted yet.
    #[cfg(test)]
    at_zero: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Runs when it is decided how a turn ended, and that isn't noted yet.
    #[cfg(test)]
    before_note: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn scope(s: AwakeScope) -> Scope {
    match s {
        AwakeScope::System => Scope::System,
        AwakeScope::SystemAndDisplay => Scope::SystemAndDisplay,
    }
}

impl PowerCentre {
    /// A service over `os` and `events`; the OS lists its hold under `name`. A marker left by an agent that did not stop cleanly becomes the "Dyno restarted" notice.
    pub fn new(
        name: &'static str,
        os: Arc<dyn PowerOs>,
        events: Arc<dyn SleepWakeSource>,
        actions: Arc<dyn PowerActions>,
        signals: Arc<dyn IdleSignals>,
        marker: PathBuf,
    ) -> PowerCentre {
        let mut machine = AwakeMachine::new();
        if marker.exists() {
            log::info!(target: "dyno_agent::power", "keep-awake marker found: the last agent ended while holding; not taken again");
            machine.step(Event::Restarted, now());
            if let Err(e) = std::fs::remove_file(&marker) {
                log::warn!(target: "dyno_agent::power", "could not remove the keep-awake marker: {e}");
            }
        }
        PowerCentre {
            name,
            inner: Mutex::new(Inner {
                machine,
                keep: KeepAwake::new(os),
                unavailable: None,
            }),
            marker,
            events,
            actions,
            signals,
            idle: Mutex::new(IdleMachine::new(std::env::consts::OS)),
            round: Mutex::new(()),
            began: std::time::Instant::now(),
            passed_ms: AtomicI64::new(0),
            set_by_ms: AtomicI64::new(0),
            views: dyno_core::newer::Generation::new(),
            pending: Mutex::new(VecDeque::new()),
            wake: (Mutex::new(false), Condvar::new()),
            #[cfg(test)]
            after_timed_accept: Mutex::new(None),
            #[cfg(test)]
            at_zero: Mutex::new(None),
            #[cfg(test)]
            before_note: Mutex::new(None),
        }
    }

    /// The power view now.
    pub fn view(&self) -> PowerView {
        self.view_stamped().1
    }

    /// The power view now, with the generation taken in the same hold of both machines' locks (Dyno ADR 0034): every change of either machine
    /// is made under its lock, so a view with a higher generation is never older than one with a lower one, and `broadcast_power`'s slot
    /// refuses the older one whichever thread pushes last. Lock order: inner, then idle.
    pub fn view_stamped(&self) -> (u64, PowerView) {
        let inner = locked(&self.inner);
        let idle_machine = locked(&self.idle);
        let generation = self.views.next();
        let keep_awake = match &inner.unavailable {
            Some(reason) => Capability::CantTell { reason: reason.clone() },
            None => Capability::Known,
        };
        let awake = inner.machine.view();
        let (idle, timed) = (idle_machine.view(), idle_machine.timed_view());
        drop(idle_machine);
        drop(inner);
        let cap = |a: IdleAction| match self.actions.can(a) {
            Reading::Available(()) => Capability::Known,
            Reading::Unavailable(reason) => Capability::CantTell { reason },
        };
        let view = PowerView {
            awake,
            idle,
            timed,
            caps: PowerCaps {
                keep_awake,
                sleep: cap(IdleAction::Sleep),
                hibernate: cap(IdleAction::Hibernate),
                shut_down: cap(IdleAction::ShutDown),
            },
        };
        (generation, view)
    }

    /// Cuts the power thread's wait short.
    pub fn wake(&self) {
        *locked(&self.wake.0) = true;
        self.wake.1.notify_all();
    }

    /// Starts a hold. `enabled` is the setting; the agent validates whatever the UI sent.
    pub fn start(&self, shared: &Shared, spec: AwakeSpec, enabled: bool) -> Result<PowerView, String> {
        // Once the agent stops nothing new is held: the stop releases what is held and must not find a hold started after it.
        let Some(_pass) = shared.stop_gate.enter() else {
            return Err("Dyno is stopping; keep awake was not started.".into());
        };
        if !enabled {
            return Err("Keep awake is turned off in Settings.".into());
        }
        spec.validate()?;
        let at = now();
        let ends = {
            let core = lock(&shared.core);
            spec.deadline(at, core.zone.as_ref())
        };
        Ok(self.apply(shared, Event::Start { spec, ends }, at))
    }

    /// Releases the hold and clears a notice that it ended.
    pub fn stop(&self, shared: &Shared) -> PowerView {
        self.apply(shared, Event::Stop, now())
    }

    /// Feeds one event to the machine, runs the effects it asks for and what they lead to, pushes the view when it changed, and
    /// returns it.
    fn apply(&self, shared: &Shared, event: Event, at: Timestamp) -> PowerView {
        self.apply_with(shared, event, at, &|| {})
    }

    /// [`apply`](Self::apply) with `between` run after the view was read (and stamped) and before it is pushed: the moment another
    /// request can change the state and push a newer view (tests do it there).
    fn apply_with(&self, shared: &Shared, event: Event, at: Timestamp, between: &dyn Fn()) -> PowerView {
        let before = self.view();
        {
            let mut inner = locked(&self.inner);
            self.run(&mut inner, event, at);
        }
        let (generation, after) = self.view_stamped();
        between();
        if before != after {
            shared.broadcast_power(generation, &after);
        }
        after
    }

    fn run(&self, inner: &mut Inner, event: Event, at: Timestamp) {
        let mut queue = VecDeque::from([event]);
        while let Some(event) = queue.pop_front() {
            for effect in inner.machine.step(event, at) {
                match effect {
                    Effect::Log(text) => log::info!(target: "dyno_agent::power", "{text}"),
                    Effect::Release => {
                        inner.keep.release();
                    }
                    Effect::Acquire { scope: s, reason } => {
                        let request = HoldRequest::new(scope(s), self.name, &reason);
                        match inner.keep.hold(&request) {
                            Ok(info) => {
                                inner.unavailable = None;
                                queue.push_back(Event::Acquired { os_ref: info.os_ref });
                            }
                            Err(e) => {
                                if let PowerError::Unavailable { reason } = &e {
                                    inner.unavailable = Some(reason.clone());
                                }
                                queue.push_back(Event::AcquireFailed { why: failure_words(&e) });
                            }
                        }
                    }
                }
            }
        }
        self.sync_marker(inner.machine.is_active());
    }

    fn sync_marker(&self, active: bool) {
        let result = if active {
            if self.marker.exists() {
                return;
            }
            std::fs::write(&self.marker, b"1")
        } else {
            match std::fs::remove_file(&self.marker) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
                other => other,
            }
        };
        if let Err(e) = result {
            log::warn!(target: "dyno_agent::power", "could not update the keep-awake marker: {e}");
        }
    }

    /// One reading round for an active hold.
    fn tick(&self, shared: &Shared) {
        let watching = {
            let inner = locked(&self.inner);
            if !inner.machine.is_active() {
                return;
            }
            inner.machine.watching_process()
        };
        let inputs = read_inputs(shared, watching);
        self.apply(shared, Event::Tick(inputs), now());
    }

    fn drain_events(&self, shared: &Shared) {
        loop {
            let Some(event) = locked(&self.pending).pop_front() else { return };
            self.note(
                shared,
                if event == PowerEvent::Sleeping {
                    PowerLogKind::Slept
                } else {
                    PowerLogKind::Woke
                },
            );
            let (text, mapped) = match event {
                PowerEvent::Sleeping => (
                    "the computer went to sleep",
                    Event::OsEnded {
                        why: "the computer went to sleep".into(),
                    },
                ),
                PowerEvent::Woke => ("the computer woke", Event::Woke),
            };
            log::info!(target: "dyno_agent::power", "power event: {text}");
            if event == PowerEvent::Woke {
                // Volumes may have come or gone, and free space moved, while the computer slept.
                shared.disk.on_system_event("wake");
            }
            // Nothing that began before a sleep goes on after it. Both are told: the system may leave one of them out.
            self.idle_apply(shared, IdleEvent::Slept);
            self.apply(shared, mapped, now());
        }
    }

    /// Notes a power event for the energy report (when the report is on). A store that cannot write is logged, never fatal.
    fn note(&self, shared: &Shared, kind: PowerLogKind) {
        let core = lock(&shared.core);
        if !core.settings.power.energy.enabled {
            return;
        }
        if let Err(e) = core.store.put_power_event(&PowerLogEntry { at: now(), kind }) {
            log::warn!(target: "dyno_agent::power", "could not note a power event ({kind:?}): {e}");
        }
    }

    /// The energy report for the last `days` days.
    pub fn energy(&self, shared: &Shared, days: u32) -> Result<dyno_core::power::energy::EnergyReport, String> {
        let at = now();
        let core = lock(&shared.core);
        let days = days.clamp(1, dyno_core::power::energy::MAX_DAYS);
        let since = at.minus(i64::from(days + 7) * dyno_core::time::DAY);
        let entries = core
            .store
            .power_events(since)
            .map_err(|e| format!("Dyno could not read its power log: {e}"))?;
        // The CPU energy the helper measured goes beside the estimate, never in its place (plan section 2.7).
        let (cpu_joules, cpu_via) = shared.climate.cpu_energy();
        Ok(
            dyno_core::power::energy::report(&entries, days, at, core.zone.as_ref(), &core.settings.power.energy)
                .with_cpu_energy(&cpu_joules, cpu_via),
        )
    }

    /// Releases the hold, removes the marker and notes that a warning which runs goes no further: a clean stop of the agent.
    fn shutdown(&self, shared: &Shared) {
        self.idle_apply(shared, IdleEvent::Stops);
        self.apply(shared, Event::Stop, now());
        self.note(shared, PowerLogKind::AgentStopped);
    }

    fn wait(&self, d: Duration) {
        let guard = locked(&self.wake.0);
        let (mut woken, _) = self
            .wake
            .1
            .wait_timeout_while(guard, d, |w| !*w)
            .unwrap_or_else(PoisonError::into_inner);
        *woken = false;
    }
}

impl PowerCentre {
    /// Where time stands for the idle and timed rules: the real time, plus whatever a test moved it by.
    fn moment(&self) -> Moment {
        let passed = self.passed_ms.load(Ordering::SeqCst);
        // An i64 of milliseconds is 292 million years.
        let steady = i64::try_from(self.began.elapsed().as_millis()).unwrap_or(i64::MAX);
        Moment {
            at: now().plus(passed + self.set_by_ms.load(Ordering::SeqCst)),
            steady_ms: steady.saturating_add(passed),
        }
    }

    /// Lets `ms` pass for this service (tests only: a 30 s countdown is never waited out).
    pub fn skew_clock(&self, ms: i64) {
        self.passed_ms.fetch_add(ms, Ordering::SeqCst);
    }

    /// Whether the countdown that runs stands in a window (tests only).
    pub fn countdown_is_shown(&self) -> bool {
        locked(&self.idle).is_shown()
    }

    /// Sets the clock that this service reads by `ms`, as a person or a sleep does (tests only).
    pub fn set_clock(&self, ms: i64) {
        self.set_by_ms.fetch_add(ms, Ordering::SeqCst);
    }

    /// Reads the idle and timed settings into the machine (at start, after every settings save and before each look).
    ///
    /// The settings are read and given to the machine under one hold of the core lock (core, then idle): the power thread's
    /// configure at start and a save's configure can run at once, and the one that read older settings must never be applied
    /// last, or the machine keeps rules the person has since switched on or off.
    pub fn configure_idle(&self, shared: &Shared) {
        let before = self.view();
        let effects = self.configure_locked(shared, &mut lock(&shared.core));
        self.idle_effects(shared, before, effects);
        self.wake();
    }

    /// Arms the timed actions that wait for no time yet, and gives the machine the settings as they are.
    fn configure_locked(&self, shared: &Shared, core: &mut Core) -> Vec<IdleEffect> {
        let zone = core.zone.clone();
        if core.settings.power.timed.arm(self.moment().at, zone.as_ref()) {
            core.note_in_settings(&shared.dirs);
        }
        let event = IdleEvent::Configure {
            idle: Box::new(core.settings.power.idle.clone()),
            timed: Box::new(core.settings.power.timed.clone()),
        };
        // Lock order: core, then idle; nothing takes core while holding idle.
        self.idle_step(event)
    }

    /// The one way to the machine. The time is read last of all: what came before may have taken long, and the computer may have slept.
    fn idle_step(&self, event: IdleEvent) -> Vec<IdleEffect> {
        let mut idle = locked(&self.idle);
        let now = self.moment();
        idle.step(event, now)
    }

    /// The person cancelled the countdown, the snoozed one or the wait after the request.
    pub fn idle_cancel(&self, shared: &Shared) -> PowerView {
        self.idle_apply(shared, IdleEvent::Cancel);
        self.view()
    }

    /// The person snoozed the countdown.
    pub fn idle_snooze(&self, shared: &Shared, minutes: u32) -> PowerView {
        self.idle_apply(shared, IdleEvent::Snooze { minutes });
        self.view()
    }

    /// The person quits Dyno while this agent runs on. A countdown that runs ends as it does with the agent; a snoozed action stays planned.
    pub fn countdown_ends(&self, shared: &Shared) -> PowerView {
        if matches!(self.view().idle, IdleView::Countdown { .. }) {
            self.idle_apply(shared, IdleEvent::Stops);
        }
        self.view()
    }

    /// Dyno says that the countdown that ends at `deadline` stands in a window.
    pub fn countdown_shown(&self, shared: &Shared, deadline: Timestamp) -> PowerView {
        self.idle_apply(shared, IdleEvent::Shown { deadline });
        self.view()
    }

    /// Feeds one event to the idle machine, runs what it asks for and pushes the view when it changed.
    fn idle_apply(&self, shared: &Shared, event: IdleEvent) {
        let before = self.view();
        let effects = self.idle_step(event);
        self.idle_effects(shared, before, effects);
    }

    /// Runs what the idle machine asked for and pushes the view when it changed from `before`. Takes the core lock.
    fn idle_effects(&self, shared: &Shared, before: PowerView, effects: Vec<IdleEffect>) {
        let mut queue = VecDeque::from(effects);
        while let Some(effect) = queue.pop_front() {
            match effect {
                IdleEffect::Log(text) => log::info!(target: "dyno_agent::power", "{text}"),
                IdleEffect::ShowCountdown { action, deadline } => {
                    log::info!(target: "dyno_agent::power", "countdown to {} begins, it ends at {}", action.verb(), deadline.millis());
                }
                IdleEffect::HideCountdown => {}
                IdleEffect::Tell { title, words } => tell(shared, &mut lock(&shared.core), title, words),
                IdleEffect::Note { order, run } => {
                    #[cfg(test)]
                    if let Some(hook) = locked(&self.before_note).take() {
                        hook();
                    }
                    let mut core = lock(&shared.core);
                    core.settings.power.timed.note(&order, run.clone());
                    core.note_in_settings(&shared.dirs);
                    went(shared, &mut core, &order, &run);
                    queue.extend(self.configure_locked(shared, &mut core));
                }
                IdleEffect::Ready { order } => {
                    #[cfg(test)]
                    if let Some(hook) = locked(&self.at_zero).take() {
                        hook();
                    }
                    if let Some(order) = order {
                        queue.extend(self.note_asked(shared, &order));
                    }
                    // No lock and no disk between this and the request.
                    queue.extend(self.idle_step(IdleEvent::Ask));
                }
                IdleEffect::Act { action } => match self.actions.request(action) {
                    Ok(()) => {
                        log::info!(target: "dyno_agent::power", "the system took the {} request (the normal way, not forced)", action.verb())
                    }
                    Err(e) => {
                        log::warn!(target: "dyno_agent::power", "the system refused the {} request: {e}", action.verb());
                        queue.extend(self.idle_step(IdleEvent::ActFailed { why: e.to_string() }));
                    }
                },
            }
        }
        let (generation, after) = self.view_stamped();
        if before != after {
            shared.broadcast_power(generation, &after);
        }
    }

    /// Before the system is asked: afterwards there may be no time to write it. A countdown that was cancelled meanwhile has its own note,
    /// which this one must not cover; one that is cancelled from here on is noted after it.
    fn note_asked(&self, shared: &Shared, order: &Order) -> Vec<IdleEffect> {
        let mut core = lock(&shared.core);
        if !locked(&self.idle).counts(order) {
            return Vec::new();
        }
        let run = TimedRun {
            at: self.moment().at,
            end: TimedEnd::Asked,
            words: format!("Dyno asked the system to {}.", order.entry.action.verb()),
        };
        core.settings.power.timed.note(order, run.clone());
        core.note_in_settings(&shared.dirs);
        went(shared, &mut core, order, &run);
        self.configure_locked(shared, &mut core)
    }

    /// One reading round for the idle and timed rules, and one at a time: whoever comes meanwhile waits, and finds everything noted and asked
    /// that the round before decided.
    pub fn idle_tick(&self, shared: &Shared) {
        let _round = locked(&self.round);
        self.timed_tick(shared);
        if !locked(&self.idle).is_on() {
            return;
        }
        let inputs = self.idle_inputs(shared);
        self.idle_apply(shared, IdleEvent::Tick(Box::new(inputs)));
    }

    /// Starts the countdown of a timed action whose time has come, one at a time; the others stay due until they are too late.
    ///
    /// That it runs is on disk first: a one-time shutdown that nobody noted would come again after the restart. When that can't be written,
    /// the action doesn't start, the page says why, and the next round tries again. All of it happens under one hold of the core lock, so
    /// nobody sees the countdown of an entry that is still due.
    fn timed_tick(&self, shared: &Shared) {
        let before = self.view();
        let mut effects = Vec::new();
        {
            let mut core = lock(&shared.core);
            let zone = core.zone.clone();
            effects.extend(self.configure_locked(shared, &mut core));
            // Read after the machine looked at the clock, a line above.
            let awake_since = locked(&self.idle).awake_since();
            let at = self.moment().at;
            // Each one that is missed waits for its next time after this, so it ends.
            let order = loop {
                match core.settings.power.timed.look(awake_since, at) {
                    None => break None,
                    Some((order, Due::Missed)) => {
                        let run = TimedRun {
                            at,
                            end: TimedEnd::Missed,
                            words: MISSED.into(),
                        };
                        core.settings.power.timed.over(&order, run.clone(), zone.as_ref());
                        core.note_in_settings(&shared.dirs);
                        went(shared, &mut core, &order, &run);
                        effects.extend(self.configure_locked(shared, &mut core));
                    }
                    Some((order, _)) => break Some(Box::new(order)),
                }
            };
            if let Some(order) = order.filter(|_| locked(&self.idle).takes_timed()) {
                effects.extend(self.begin(shared, &mut core, order, at));
                #[cfg(test)]
                {
                    let hook = locked(&self.after_timed_accept).take();
                    if let Some(hook) = hook {
                        hook();
                    }
                }
            }
        }
        self.idle_effects(shared, before, effects);
    }

    fn begin(&self, shared: &Shared, core: &mut Core, order: Box<Order>, at: Timestamp) -> Vec<IdleEffect> {
        let zone = core.zone.clone();
        let countdown_secs = core.settings.power.idle.countdown_secs;
        let run = TimedRun {
            at,
            end: TimedEnd::Began,
            words: BEGAN.into(),
        };
        let noted = core.write_settings_first(&shared.dirs, |settings| {
            settings.power.timed.over(&order, run, zone.as_ref());
            Ok(())
        });
        let mut effects = Vec::new();
        let event = match noted {
            Ok(()) => {
                log::info!(target: "dyno_agent::power", "timed entry {} is due and noted as run", order.entry.id);
                effects.extend(self.configure_locked(shared, core));
                IdleEvent::TimedDue { order, countdown_secs }
            }
            Err(e) => IdleEvent::TimedNotKept { order, why: e.message },
        };
        effects.extend(self.idle_step(event));
        effects
    }

    fn idle_inputs(&self, shared: &Shared) -> IdleInputs {
        let idle_secs = match lock_activity(shared) {
            Some(v) => Reading::Available(v),
            None => Reading::Unavailable("this system gives Dyno no idle time".into()),
        };
        // Only the idle rule asks for them, and it takes a program of the system each time.
        let wanted = {
            let m = locked(&self.idle);
            let near = |idle: &u64| *idle + SIGNALS_LEAD_SECS >= u64::from(m.settings().after_secs);
            match m.view() {
                IdleView::Countdown { cause, .. } => cause == Cause::Idle,
                _ => m.settings().enabled && idle_secs.value().is_some_and(near),
            }
        };
        let signals = wanted.then(|| self.signals.read());
        let not_yet = || Reading::Unavailable("not read yet: the computer has not been idle long enough".to_string());
        let core = lock(&shared.core);
        let sample = core.recent.back();
        fn no_sample<T>() -> Reading<T> {
            Reading::Unavailable("Dyno has not measured the computer yet".to_string())
        }
        let processes = &core.latest.processes;
        IdleInputs {
            idle_secs,
            on_battery: sample.map_or_else(no_sample, |s| s.on_battery()),
            audio: signals.as_ref().map_or_else(not_yet, |s| s.audio.clone()),
            full_screen: signals.as_ref().map_or_else(not_yet, |s| s.full_screen.clone()),
            stay_awake: signals
                .as_ref()
                .map_or_else(|| Reading::Unavailable("not read yet".to_string()), |s| s.stay_awake.clone()),
            cpu_pct: sample.map_or_else(no_sample::<f32>, |s| Reading::Available(s.cpu.total)),
            disk_bps: sample.map_or_else(no_sample, |s| Reading::Available(s.disk_io.read_bps + s.disk_io.write_bps)),
            net_bps: sample.map_or_else(no_sample, |s| {
                let (rx, tx) = s.network_totals();
                Reading::Available(rx + tx)
            }),
            programs: if processes.is_empty() {
                no_sample()
            } else {
                Reading::Available(processes.iter().map(|p| p.name.clone()).collect())
            },
        }
    }
}

/// Why a planned time was not kept when the agent finds it too late.
const MISSED: &str = "The computer was off or asleep at that time, its clock was changed, Dyno was not running, or another action was on.";

/// Writes into the activity that something was not carried out, for whoever opens Dyno later.
fn tell(shared: &Shared, core: &mut Core, title: String, words: String) {
    let entry = core.log(now(), ActivityKind::System, title, words);
    shared.broadcast_activity(&entry);
}

/// Logs how the turn of a timed action went, and tells what the person expected and didn't get.
fn went(shared: &Shared, core: &mut Core, order: &Order, run: &TimedRun) {
    log::info!(target: "dyno_agent::power", "timed entry {}: {:?}: {}", order.entry.id, run.end, run.words);
    if run.end.is_news() {
        let title = format!("{} was not carried out", order.entry.title());
        tell(shared, core, title, run.words.clone());
    }
}

fn lock_activity(shared: &Shared) -> Option<u64> {
    lock(&shared.ports.activity).idle_secs()
}

fn failure_words(e: &PowerError) -> String {
    match e {
        PowerError::Unavailable { reason } => format!("Keep awake is not available here: {reason}"),
        PowerError::Os { call, code, detail } => format!("The system refused to stay awake ({call}, code {code}: {detail})."),
        PowerError::Invalid(m) => format!("Dyno asked for a hold the system could not take: {m}"),
    }
}

/// The sampler's latest values as the machine's inputs.
fn read_inputs(shared: &Shared, watching: Option<dyno_core::process::ProcessRef>) -> Inputs {
    let core = lock(&shared.core);
    let sample = core.recent.back();
    let processes = &core.latest.processes;
    Inputs {
        cpu_pct: sample.map(|s| s.cpu.total),
        net_bytes_per_s: sample.map(|s| {
            let (rx, tx) = s.network_totals();
            rx + tx
        }),
        disk_bytes_per_s: sample.map(|s| s.disk_io.read_bps + s.disk_io.write_bps),
        programs: (!processes.is_empty()).then(|| processes.iter().map(|p| p.name.clone()).collect()),
        process_alive: watching.and_then(|w| alive(processes, w)),
        watched: watching,
    }
}

/// Whether the very process (pid and start time) is in the table; `None` when the table is empty or the start time of the
/// match is unknown on one side (rule 53: never act on a pid alone).
fn alive(processes: &[ProcessSample], w: dyno_core::process::ProcessRef) -> Option<bool> {
    if processes.is_empty() {
        return None;
    }
    let Some(p) = processes.iter().find(|p| p.pid == w.pid) else {
        return Some(false);
    };
    match (w.started, &p.started) {
        (Some(want), Measured::Value(have)) => Some(want == *have),
        _ => None,
    }
}

/// The power thread: OS sleep and wake notifications, a reading round every few seconds while a hold is active, and the
/// clock deadline. Ends when the agent stops, releasing the hold.
pub fn run(shared: &Arc<Shared>) {
    // Live work (rule 52): a person waits on it, so it is never lowered to a starvable level.
    dyno_platform::priority::set_current_thread(dyno_platform::priority::ThreadRole::Live);
    let centre = shared.power.clone();
    let sink_centre = centre.clone();
    let subscription = centre.events.subscribe(Arc::new(move |e| {
        locked(&sink_centre.pending).push_back(e);
        sink_centre.wake();
    }));
    if let Err(e) = &subscription {
        log::warn!(target: "dyno_agent::power", "no sleep and wake notifications: {e}; a hold the OS ends is not re-taken on wake");
    }
    centre.note(shared, PowerLogKind::AgentStarted);
    centre.configure_idle(shared);
    let mut next_alive = std::time::Instant::now() + Duration::from_millis(ALIVE_EVERY as u64);
    while !shared.stopped() {
        if std::time::Instant::now() >= next_alive {
            centre.note(shared, PowerLogKind::Alive);
            next_alive = std::time::Instant::now() + Duration::from_millis(ALIVE_EVERY as u64);
        }
        centre.drain_events(shared);
        centre.tick(shared);
        centre.idle_tick(shared);
        let wait = {
            let inner = locked(&centre.inner);
            if inner.machine.is_active() {
                inner.machine.next_deadline().map_or(ACTIVE_TICK, |d| {
                    Duration::from_millis(u64::try_from(d.since(now())).unwrap_or(0).max(50)).min(ACTIVE_TICK)
                })
            } else {
                IDLE_WAIT
            }
        };
        let (idle_on, deadline) = {
            let m = locked(&centre.idle);
            (m.is_on(), m.next_deadline())
        };
        let wait = if idle_on {
            let until = deadline.map_or(IDLE_TICK, |d| {
                Duration::from_millis(u64::try_from(d.since(centre.moment().at)).unwrap_or(0).max(50))
            });
            wait.min(IDLE_TICK).min(until)
        } else {
            wait
        };
        centre.wait(wait);
    }
    drop(subscription);
    centre.shutdown(shared);
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_core::power::timed::{Repeat, TimedAction};
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc::channel;

    /// A guard against a hung run, never the expected wait.
    const HANG_GUARD: Duration = Duration::from_secs(30);

    /// "While a program runs" follows the very program that was chosen. Another one with its number isn't it.
    #[test]
    fn a_program_is_known_by_its_number_and_its_start() {
        use dyno_core::process::ProcessRef;
        let mut table = vec![dyno_platform::fake::process(100, "backup", 1.0)];
        table[0].started = Measured::Value(Timestamp(7_000));
        let of = |pid, started: Option<i64>| ProcessRef {
            pid,
            started: started.map(Timestamp),
        };
        for (what, chosen, expected) in [
            ("it runs", of(100, Some(7_000)), Some(true)),
            ("its number belongs to a later one", of(100, Some(6_000)), Some(false)),
            ("its number belongs to nobody", of(101, Some(7_000)), Some(false)),
            ("nobody knows when the chosen one began", of(100, None), None),
        ] {
            assert_eq!(alive(&table, chosen), expected, "{what}");
        }
        assert_eq!(alive(&[], of(100, Some(7_000))), None, "no table");
        table[0].started = Measured::Unavailable {
            reason: dyno_core::process::UnavailableReason::NotSupported,
        };
        assert_eq!(alive(&table, of(100, Some(7_000))), None, "nobody knows when this one began");
    }

    /// Dyno ADR 0034: a hold starts and its view is read and stamped; before it is pushed, the hold is stopped and that (newer) view is
    /// pushed. The older view then arrives last and must be refused: the app ends with "not held", the state the agent ended in.
    #[test]
    fn a_power_view_read_before_a_newer_change_is_not_pushed_over_it() {
        use dyno_core::power::awake::{AwakeScope, AwakeSpec, AwakeUntil, AwakeView};
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let fake = dyno_platform::fake::Fake::new();
        let (shared, _, _) = Shared::build(
            crate::paths::Dirs::at(tmp.path().join("data")),
            fake.platform(),
            Box::new(fake.clone()),
            Box::new(|_| Ok(())),
        )
        .unwrap();
        let pending = Arc::new(crate::agent::Pending::default());
        let (tx, _rx) = std::sync::mpsc::sync_channel(1);
        lock(&shared.subs).push(crate::agent::Sub {
            id: 1,
            detail: Arc::new(std::sync::atomic::AtomicU8::new(1)),
            tx,
            scans: Default::default(),
            volumes: Default::default(),
            jobs: Default::default(),
            pending: pending.clone(),
        });
        let spec = AwakeSpec {
            scope: AwakeScope::System,
            until: AwakeUntil::Indefinite,
        };
        let at = now();
        let centre = &shared.power;
        let started = centre.apply_with(&shared, Event::Start { spec, ends: None }, at, &|| {
            drop(centre.apply(&shared, Event::Stop, at))
        });
        assert!(
            matches!(started.awake, AwakeView::Holding { .. }),
            "the start's own caller got the view it read"
        );
        let told = pending.power.take().expect("the app was told");
        assert_eq!(told.awake, AwakeView::Off, "the app ends in the state the agent ended in");
    }

    /// An agent without its threads, so each look is the test's. It is planned to sleep each day at noon.
    fn without_threads() -> (impl Sized, Arc<Shared>, Arc<dyno_platform::fake::FakePowerActions>) {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let fake = dyno_platform::fake::Fake::new();
        let mut platform = fake.platform();
        let actions = Arc::new(dyno_platform::fake::FakePowerActions::default());
        platform.power.actions = actions.clone();
        let dirs = crate::paths::Dirs::at(tmp.path().join("data"));
        let (shared, _, _) = Shared::build(dirs, platform, Box::new(fake.clone()), Box::new(|_| Ok(()))).unwrap();
        {
            let mut core = lock(&shared.core);
            core.settings.power.timed.enabled = true;
            core.settings.power.timed.entries = vec![TimedAction::new(7, IdleAction::Sleep, 12 * 60, Repeat::Daily)];
        }
        shared.power.configure_idle(&shared);
        (tmp, shared, actions)
    }

    /// The note that the system is asked goes to the disk first, and that takes time. What the person does meanwhile still counts.
    #[test]
    fn nothing_is_asked_after_a_cancel_while_it_is_being_noted() {
        type Happens = fn(&Shared);
        fn off(shared: &Shared) {
            lock(&shared.core).settings.power.timed.enabled = false;
            shared.power.configure_idle(shared);
        }
        let table: [(&str, Happens, usize, TimedEnd); 5] = [
            ("nothing", |_| (), 1, TimedEnd::Asked),
            ("a cancel", |s| drop(s.power.idle_cancel(s)), 0, TimedEnd::Cancelled),
            ("a snooze", |s| drop(s.power.idle_snooze(s, 5)), 0, TimedEnd::Began),
            ("switched off", off, 0, TimedEnd::Missed),
            ("a slow disk", |s| s.power.skew_clock(11_000), 0, TimedEnd::Missed),
        ];
        for (what, happens, asked, end) in table {
            let (_tmp, shared, actions) = without_threads();
            let run = |ms| {
                shared.power.skew_clock(ms);
                shared.power.idle_tick(&shared);
            };
            let entry = || lock(&shared.core).settings.power.timed.entries[0].clone();
            run(entry().next_at.unwrap().since(now()));
            assert_eq!(entry().last_run.unwrap().end, TimedEnd::Began, "{what}");
            let theirs = shared.clone();
            *locked(&shared.power.at_zero) = Some(Box::new(move || happens(&theirs)));
            for _ in 0..13 {
                run(5_000);
            }
            assert!(locked(&shared.power.at_zero).is_none(), "{what}: the countdown came to its end");
            assert_eq!(actions.requests().len(), asked, "{what}");
            assert_eq!(entry().last_run.unwrap().end, end, "{what}");
        }
    }

    /// Somebody planned a shutdown and quits or updates Dyno while the warning runs. Nothing goes on with it, so it is told.
    #[test]
    fn a_warning_that_the_agents_end_cuts_off_is_told() {
        for (what, snoozed) in [("the warning runs", false), ("it is snoozed", true)] {
            let (_tmp, shared, actions) = without_threads();
            let entry = || lock(&shared.core).settings.power.timed.entries[0].clone();
            shared.power.skew_clock(entry().next_at.unwrap().since(now()));
            shared.power.idle_tick(&shared);
            assert!(matches!(shared.power.view().idle, IdleView::Countdown { .. }), "{what}");
            if snoozed {
                shared.power.idle_snooze(&shared, 5);
            }
            shared.request_stop();
            run(&shared);
            let last = entry().last_run.unwrap();
            assert_eq!(
                (last.end, last.words.as_str()),
                (TimedEnd::Missed, "Dyno was closed or updated meanwhile."),
                "{what}"
            );
            let kept: dyno_core::settings::Settings =
                serde_json::from_str(&std::fs::read_to_string(shared.dirs.settings()).unwrap()).unwrap();
            assert_eq!(kept.power.timed.entries[0].last_run, Some(last), "{what}: the next agent reads it");
            let told = lock(&shared.core).store.activity(10).unwrap();
            assert!(
                told.iter()
                    .any(|e| e.title.ends_with("was not carried out") && e.detail.contains("updated meanwhile")),
                "{what}: {told:?}"
            );
            assert!(actions.requests().is_empty(), "{what}");
        }
    }

    /// The person quits Dyno, and a service keeps the agent: nobody could cancel the countdown any more. What only waits stays planned.
    #[test]
    fn a_quit_ends_the_countdown_and_nothing_that_waits() {
        for (what, counts, snoozed, end) in [
            ("nothing has begun", false, false, None),
            ("the warning runs", true, false, Some(TimedEnd::Missed)),
            ("it is snoozed", true, true, Some(TimedEnd::Began)),
        ] {
            let (_tmp, shared, actions) = without_threads();
            let entry = || lock(&shared.core).settings.power.timed.entries[0].clone();
            let next = entry().next_at;
            if counts {
                shared.power.skew_clock(next.unwrap().since(now()));
                shared.power.idle_tick(&shared);
            }
            if snoozed {
                shared.power.idle_snooze(&shared, 5);
            }
            let view = shared.power.countdown_ends(&shared);
            assert!(!matches!(view.idle, IdleView::Countdown { .. }), "{what}");
            assert_eq!(entry().last_run.map(|run| run.end), end, "{what}");
            assert_eq!(view.timed.snoozed.is_some(), snoozed, "{what}");
            assert_eq!(entry().next_at == next, !counts, "{what}");
            assert!(actions.requests().is_empty(), "{what}");
        }
    }

    /// How a turn ended is decided first and noted after it. Whatever comes in between, nothing begins or is asked, and the note is made.
    #[test]
    fn a_countdown_that_is_over_stays_over_while_its_end_is_being_noted() {
        type Happens = fn(&Shared);
        let table: [(&str, Happens); 5] = [
            ("nothing", |_| ()),
            ("a cancel", |s| drop(s.power.idle_cancel(s))),
            ("a snooze", |s| drop(s.power.idle_snooze(s, 5))),
            ("the settings as they still are", |s| s.power.configure_idle(s)),
            ("a sleep", |s| s.power.idle_apply(s, IdleEvent::Slept)),
        ];
        for (what, happens) in table {
            let (_tmp, shared, actions) = without_threads();
            let run = |ms| {
                shared.power.skew_clock(ms);
                shared.power.idle_tick(&shared);
            };
            let entry = || lock(&shared.core).settings.power.timed.entries[0].clone();
            run(entry().next_at.unwrap().since(now()));
            let IdleView::Countdown { deadline, .. } = shared.power.view().idle else {
                panic!("{what}: no countdown")
            };
            shared.power.countdown_shown(&shared, deadline);
            let theirs = shared.clone();
            let another_waits = Arc::new(AtomicBool::new(false));
            let saw = another_waits.clone();
            *locked(&shared.power.before_note) = Some(Box::new(move || {
                saw.store(theirs.power.round.try_lock().is_err(), Ordering::SeqCst);
                happens(&theirs);
                assert!(!matches!(theirs.power.view().idle, IdleView::Countdown { .. }));
            }));
            shared.power.set_clock(-3_600_000);
            run(1_000);
            assert!(locked(&shared.power.before_note).is_none(), "{what}: the end was noted");
            assert!(
                another_waits.load(Ordering::SeqCst),
                "{what}: another round would begin before the end is noted"
            );
            assert_eq!(entry().last_run.unwrap().end, TimedEnd::Missed, "{what}");
            for _ in 0..80 {
                run(5_000);
            }
            assert!(actions.requests().is_empty(), "{what}");
            assert_eq!(entry().last_run.unwrap().end, TimedEnd::Missed, "{what}");
        }
    }

    /// The agent's own power thread and a caller of [`PowerCentre::idle_tick`] (the tests) both run the timed rule. Whoever
    /// starts the countdown must have noted the entry as run before anyone can read the settings: otherwise the other caller
    /// can count down, act, and read a once entry that is not done (train 14, run 8283, `tests/power.rs:592`).
    #[test]
    fn a_timed_entry_is_noted_as_run_before_anyone_can_read_the_settings_after_its_countdown_starts() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let dirs = crate::paths::Dirs::at(tmp.path().join("data"));
        std::fs::create_dir_all(dirs.root()).unwrap();
        let fake = dyno_platform::fake::Fake::new();
        let running = crate::Running::start(dirs, fake.platform(), Box::new(fake.clone()), Box::new(|_| Ok(()))).unwrap();
        let shared = running.shared.clone();
        // Hold the power thread right after its machine took the timed action, and tell the test.
        let (accepted_tx, accepted_rx) = channel();
        let (go_tx, go_rx) = channel::<()>();
        *locked(&shared.power.after_timed_accept) = Some(Box::new(move || {
            accepted_tx.send(()).unwrap();
            let _ = go_rx.recv_timeout(HANG_GUARD);
        }));
        // Switching the rule on runs on its own thread. The hook holds the core lock while it waits for `go`, and the power
        // thread may take the action from its own start configure before this configure runs: the thread that releases the
        // hook must never wait for the core lock itself (it did, and waited out the guard: train 14's stress, 1 of 3).
        let enable = {
            let shared = shared.clone();
            std::thread::spawn(move || {
                // Dyno is awake before the entry's time.
                shared.power.idle_tick(&shared);
                {
                    let mut core = lock(&shared.core);
                    // The next minute, and the clock goes on to it below.
                    let minute = Timestamp(now().millis().div_euclid(60_000) * 60_000 + 60_000);
                    core.settings.power.timed.enabled = true;
                    core.settings.power.timed.entries = vec![TimedAction {
                        next_at: Some(minute),
                        ..TimedAction::new(
                            7,
                            IdleAction::Hibernate,
                            dyno_core::time::local_minute(minute, core.zone.as_ref()),
                            Repeat::Once,
                        )
                    }];
                }
                shared.power.skew_clock(60_000);
                // Configuring wakes the power thread, which finds the entry due.
                shared.power.configure_idle(&shared);
            })
        };
        accepted_rx
            .recv_timeout(HANG_GUARD)
            .expect("the power thread never took the timed action");
        let read = match shared.core.try_lock() {
            // Nobody can read the settings while the countdown is being started: that is the fix.
            Err(std::sync::TryLockError::WouldBlock) => None,
            Err(std::sync::TryLockError::Poisoned(e)) => Some(e.into_inner().settings.power.timed.entries[0].done),
            Ok(core) => Some(core.settings.power.timed.entries[0].done),
        };
        go_tx.send(()).expect("the hook waited out the guard: the test held it too long");
        enable.join().unwrap();
        if let Some(done) = read {
            assert!(done, "a once entry does not run again");
        }
        assert!(lock(&shared.core).settings.power.timed.entries[0].done);
        running.stop();
    }
}
