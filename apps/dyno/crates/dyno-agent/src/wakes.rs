//! Scheduled wake in the agent (ADR 0032 section 5, D9). A schedule is armed for its next occurrence; the OS wake is set through the
//! route (Windows: the agent's own timer; macOS and the Linux package: the administrator helper's `ScheduleWake`), and when the time
//! comes the agent acts: stay awake, wake the chosen Wake-on-LAN computers, run one job from the fixed list. Off until the person
//! turns it on in Settings. A wake that passed while the computer was off or the agent was not running is "missed", never run late.
//!
//! Logs (ER-27): schedule id, when it was due, each action and its outcome, each OS wake set or refused with the OS's words. Never a
//! name of a schedule or of a computer.

use crate::agent::{lock, now, Shared};
use dyno_core::jobs::JobSpec;
use dyno_core::ports::PlatformError;
use dyno_core::power::awake::{AwakeScope, AwakeSpec, AwakeUntil};
use dyno_core::power::planned::Due;
use dyno_core::power::schedule::{
    advance, armed, fire, has_moved, tag_of, validate, DynoJob, LastRun, RowState, WakeInput, WakeRoute, WakeRouteState, WakeRow,
    WakeSchedule, WakesView,
};
use dyno_core::protocol::{AgentError, ErrorCode};
use dyno_core::time::Timestamp;
use dyno_core::wake::{WakeEntry, WakeScheduler, WakeTag};
use paddock_jobs::JobError;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, Weak};
use std::time::Duration;

/// How often the thread looks at the schedules (a due wake is acted on within this).
const TICK: Duration = Duration::from_secs(15);

/// The administrator helper as the wake route sees it.
pub trait HelperRoute: Send + Sync {
    /// `Ok` when the helper answers; else why not, in words with the next step.
    fn ready(&self) -> Result<(), HelperNeed>;
    /// The helper's wake requests.
    fn wakes(&self) -> &dyn WakeScheduler;
}

/// Why the helper cannot set a wake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelperNeed {
    /// This build has no helper at all.
    NotIncluded(String),
    /// The helper can be turned on or repaired from Settings.
    TurnOn(String),
}

fn bad(m: impl Into<String>) -> AgentError {
    AgentError::new(ErrorCode::BadRequest, m)
}

fn internal(m: impl Into<String>) -> AgentError {
    AgentError::new(ErrorCode::Internal, m)
}

/// A wake that may have stayed in the system.
struct Left {
    why: String,
    /// The last one that was planned; it does no more after that. `None`: that is not known.
    until: Option<Timestamp>,
}

/// What to say of a wake that stayed. It is forgotten when its time is over.
fn still_left(left: &mut Option<Left>, now: Timestamp) -> Result<(), JobError> {
    match left {
        Some(Left { until: Some(until), .. }) if *until <= now && !dyno_core::left_out(15) => *left = None,
        Some(Left { why, .. }) => {
            return Err(JobError::Failed(format!(
                "The helper is gone, but a planned wake may still be set in the system: {why} It can wake this computer once, at its time. \
                 You can quit Dyno and delete it all the same."
            )))
        }
        None => {}
    }
    Ok(())
}

/// While the helper leaves; however that ends, it is over then.
struct Leaves<'a>(&'a AtomicBool);

impl Drop for Leaves<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// The scheduled wakes.
pub struct WakeCentre {
    local: Option<Arc<dyn WakeScheduler>>,
    helper: Arc<dyn HelperRoute>,
    /// Why the wake of a schedule isn't set, by its number. The row says it.
    failures: Mutex<HashMap<u32, String>>,
    /// What went into the log last about each thing that is tried again and again, so that it stands there once.
    said: Mutex<HashMap<&'static str, String>>,
    /// Held by every change of the saved schedules and every sync of the OS wakes, from the first read to the last write: a sync that
    /// listed the OS wakes after a change had been saved, with the schedules it read before, cancelled the changed schedule's wake.
    exclusive: Mutex<()>,
    /// The helper is on its way out, so nothing is set through it.
    leaves: AtomicBool,
    /// Why a wake may still be set by a helper that is gone.
    left: Mutex<Option<Left>>,
    wait: (Mutex<bool>, Condvar),
}

impl WakeCentre {
    /// A centre: `local` is the agent's own wake timer where the OS has one, else the helper route is used.
    pub fn new(local: Option<Arc<dyn WakeScheduler>>, helper: Arc<dyn HelperRoute>) -> WakeCentre {
        WakeCentre {
            local,
            helper,
            failures: Mutex::new(HashMap::new()),
            said: Mutex::new(HashMap::new()),
            exclusive: Mutex::new(()),
            leaves: AtomicBool::new(false),
            left: Mutex::new(None),
            wait: (Mutex::new(false), Condvar::new()),
        }
    }

    fn exclusive(&self) -> std::sync::MutexGuard<'_, ()> {
        self.exclusive.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Cuts the thread's wait short.
    pub fn wake(&self) {
        *self.wait.0.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.wait.1.notify_all();
    }

    fn pause(&self, d: Duration) {
        let guard = self.wait.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut woken, _) = self
            .wait
            .1
            .wait_timeout_while(guard, d, |w| !*w)
            .unwrap_or_else(PoisonError::into_inner);
        *woken = false;
    }

    fn enabled(shared: &Shared) -> bool {
        lock(&shared.core).settings.power.wake.enabled
    }

    fn schedules(&self, shared: &Shared) -> Result<Vec<WakeSchedule>, AgentError> {
        lock(&shared.core)
            .store
            .wake_schedules()
            .map_err(|e| internal(format!("The scheduled wakes could not be read: {e}")))
    }

    /// Saves `s`, unless the agent has been asked to stop: the wake thread may be inside a helper call the stop does not wait for,
    /// and writes nothing after the stop.
    fn save(&self, shared: &Shared, s: &mut WakeSchedule) -> Result<(), AgentError> {
        shared
            .write_unless_stopped(|core| core.store.put_wake_schedule(s))
            .ok_or_else(|| internal("Dyno is stopping; the schedule was not saved.".to_string()))?
            .map(|_| ())
            .map_err(|e| internal(format!("The schedule could not be saved: {e}")))
    }

    /// Who sets the OS wake, and whether it can be done now.
    pub fn route_state(&self) -> WakeRouteState {
        if self.local.is_some() {
            return WakeRouteState::Agent {
                note: "Windows wakes the computer for a timer that Dyno sets, so a scheduled wake works while Dyno's agent is running. A computer that is shut down is not woken."
                    .into(),
                cant_tell: vec![
                    "Allow wake timers: Dyno can't tell. Check Power Options, Change advanced settings, Sleep.".into(),
                    "Modern Standby: Dyno can't tell whether wake timers fire on this computer.".into(),
                ],
            };
        }
        match self.helper.ready() {
            Ok(()) => WakeRouteState::HelperReady,
            Err(HelperNeed::NotIncluded(r)) => WakeRouteState::Unavailable {
                reason: format!("Setting a wake needs the administrator helper, and this build has none. {r} The macOS app and the Linux .deb package include it; an AppImage does not."),
            },
            Err(HelperNeed::TurnOn(r)) => WakeRouteState::NeedsHelper { reason: format!("Setting a wake needs the administrator helper. {r}") },
        }
    }

    /// Who sets the wakes now, or why nobody can. That stands in the log.
    fn scheduler(&self) -> Option<(&dyn WakeScheduler, WakeRoute)> {
        let Some(local) = &self.local else {
            if self.leaves.load(Ordering::SeqCst) {
                return None;
            }
            let ready = self.helper.ready().map_err(|need| match need {
                HelperNeed::NotIncluded(why) | HelperNeed::TurnOn(why) => why,
            });
            return self
                .went("no wake can be set or cancelled", ready)
                .map(|()| (self.helper.wakes(), WakeRoute::Helper));
        };
        Some((&**local, WakeRoute::Agent))
    }

    /// What came of `what`, which is tried again and again. Why it failed goes into the log, once for each reason.
    fn went<T>(&self, what: &'static str, came: Result<T, impl ToString>) -> Option<T> {
        let mut said = self.said.lock().unwrap_or_else(PoisonError::into_inner);
        match came {
            Ok(value) => {
                said.remove(what);
                Some(value)
            }
            Err(e) => {
                let why = e.to_string();
                if said.get(what) != Some(&why) {
                    log::warn!(target: "dyno_agent::wakes", "{what}: {why}");
                    said.insert(what, why);
                }
                None
            }
        }
    }

    fn fails(&self, id: u32, why: String) -> Option<String> {
        self.failures.lock().unwrap_or_else(PoisonError::into_inner).insert(id, why)
    }

    fn schedules_or_said(&self, shared: &Shared) -> Option<Vec<WakeSchedule>> {
        self.went("the schedules could not be read", self.schedules(shared).map_err(|e| e.message))
    }

    /// The Schedule tab's data.
    pub fn view(&self, shared: &Shared) -> Result<WakesView, AgentError> {
        let route = self.route_state();
        let paused = !Self::enabled(shared);
        let failures = self.failures.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let rows = self
            .schedules(shared)?
            .into_iter()
            .map(|entry| {
                let state = if !entry.enabled {
                    RowState::Off
                } else if paused {
                    RowState::Paused
                } else if let Some(why) = failures.get(&entry.id) {
                    RowState::Failed { why: why.clone() }
                } else {
                    match &route {
                        WakeRouteState::Agent { .. } => RowState::Armed { route: WakeRoute::Agent },
                        WakeRouteState::HelperReady => RowState::Armed { route: WakeRoute::Helper },
                        WakeRouteState::NeedsHelper { .. } => RowState::NeedsHelper,
                        WakeRouteState::Unavailable { reason } => RowState::Failed { why: reason.clone() },
                    }
                };
                WakeRow { entry, state }
            })
            .collect();
        Ok(WakesView { rows, route })
    }

    /// Adds or changes a schedule, arms it and sets its OS wake.
    pub fn set(&self, shared: &Shared, input: WakeInput) -> Result<WakesView, AgentError> {
        if !Self::enabled(shared) {
            return Err(bad("Scheduled wake is turned off in Settings."));
        }
        let _one_at_a_time = self.exclusive();
        let saved = self.schedules(shared)?;
        let devices = shared.wol.device_ids(shared)?;
        let valid = validate(&input, &saved, &devices).map_err(|e| bad(e.why))?;
        let zone = lock(&shared.core).zone.clone();
        let mut s = armed(&valid, now(), &*zone);
        let adding = s.id == 0;
        self.save(shared, &mut s)?;
        log::info!(target: "dyno_agent::wakes", "schedule {} {}: next wake {:?}", s.id, if adding { "added" } else { "changed" }, s.next_at.map(|t| t.0 / 1000));
        self.sync_one(&s);
        self.changed(shared)
    }

    /// Cancels a schedule and its OS wake.
    pub fn cancel(&self, shared: &Shared, id: u32) -> Result<WakesView, AgentError> {
        let _one_at_a_time = self.exclusive();
        lock(&shared.core)
            .store
            .delete_wake_schedule(id)
            .map_err(|e| internal(format!("The schedule could not be removed: {e}")))?;
        self.cancel_os(id);
        self.failures.lock().unwrap_or_else(PoisonError::into_inner).remove(&id);
        log::info!(target: "dyno_agent::wakes", "schedule {id} cancelled");
        self.changed(shared)
    }

    /// The view after a change, pushed to every connected app.
    fn changed(&self, shared: &Shared) -> Result<WakesView, AgentError> {
        let view = self.view(shared)?;
        shared.broadcast_wakes(&view);
        Ok(view)
    }

    fn cancel_os(&self, id: u32) {
        let Some((sched, _)) = self.scheduler() else { return };
        let Some(tag) = self.went("a schedule has no tag", WakeTag::parse(&tag_of(id)).map_err(|e| e.0)) else {
            return;
        };
        if let Err(e) = sched.cancel(&tag) {
            log::warn!(target: "dyno_agent::wakes", "the OS wake of schedule {id} could not be cancelled: {e}");
        }
    }

    /// Sets (or clears) the OS wake of one schedule through the route; a refusal is kept for the row.
    fn sync_one(&self, s: &WakeSchedule) {
        let id = s.id;
        let Some((sched, route)) = self.scheduler() else {
            self.failures.lock().unwrap_or_else(PoisonError::into_inner).remove(&id);
            return;
        };
        let Some(tag) = self.went("a schedule has no tag", WakeTag::parse(&tag_of(id)).map_err(|e| e.0)) else {
            return;
        };
        let result: Result<(), PlatformError> = match (s.enabled, s.next_at) {
            (true, Some(at)) => sched.schedule(&tag, at.0.div_euclid(1000)),
            _ => sched.cancel(&tag).map(|_| ()),
        };
        let mut failures = self.failures.lock().unwrap_or_else(PoisonError::into_inner);
        match result {
            Ok(()) => {
                failures.remove(&id);
                log::info!(target: "dyno_agent::wakes", "OS wake of schedule {id} synced through the {route:?} route");
            }
            Err(e) => {
                log::warn!(target: "dyno_agent::wakes", "OS wake of schedule {id} refused through the {route:?} route: {e}");
                failures.insert(id, e.to_string());
            }
        }
    }

    /// Does the `work` that takes the helper away. The wakes that it set would stay in the system, so they go first, and none is set until the
    /// work is over. The schedules stay. `is_there`: whether there is a helper to begin with.
    ///
    /// # Errors
    /// The work failed, or the helper is gone and a wake may still be set. That stays the answer until a helper has cleared them or the last
    /// one is over.
    pub fn without_any<T>(&self, shared: &Shared, is_there: bool, work: impl FnOnce() -> Result<T, JobError>) -> Result<T, JobError> {
        let _leaves = Leaves(&self.leaves);
        {
            let _one_at_a_time = self.exclusive();
            if is_there || dyno_core::left_out(14) {
                self.clears(shared);
            }
            self.leaves.store(!dyno_core::left_out(4), Ordering::SeqCst);
        }
        let done = work()?;
        still_left(&mut self.left.lock().unwrap_or_else(PoisonError::into_inner), now()).map(|()| done)
    }

    /// [`clear`](Self::clear), and what stays is remembered.
    fn clears(&self, shared: &Shared) {
        let left = self.clear(shared).err().map(|why| {
            log::warn!(target: "dyno_agent::wakes", "the helper goes, and a wake may still be set: {why}");
            let planned = self
                .schedules(shared)
                .inspect_err(|e| log::warn!(target: "dyno_agent::wakes", "{}", e.message));
            let last = |all: Vec<WakeSchedule>| all.iter().filter(|s| s.enabled).filter_map(|s| s.next_at).max();
            Left {
                why,
                // conformance: dropped-error — said in the log above; then the last one's time is not known
                until: planned.ok().and_then(last),
            }
        });
        *self.left.lock().unwrap_or_else(PoisonError::into_inner) = left;
    }

    /// Takes away every wake that the helper set, and looks whether they are gone.
    fn clear(&self, shared: &Shared) -> Result<(), String> {
        if self.local.is_some() {
            // The agent sets them itself.
            return Ok(());
        }
        if let Err(HelperNeed::NotIncluded(why) | HelperNeed::TurnOn(why)) = self.helper.ready() {
            // It doesn't answer. Where nothing is planned, nothing is set.
            let planned = self.schedules(shared).map_err(|e| e.message)?;
            let may_be = |s: &WakeSchedule| s.enabled && s.next_at.is_some_and(|at| at > now());
            return if Self::enabled(shared) && planned.iter().any(may_be) {
                Err(why)
            } else {
                Ok(())
            };
        }
        let sets = self.helper.wakes();
        let pending = || sets.list().map_err(|e| e.to_string());
        for wake in pending()? {
            sets.cancel(&wake.tag).map_err(|e| e.to_string())?;
        }
        match pending()?.len().min(if dyno_core::left_out(3) { 0 } else { usize::MAX }) {
            0 => Ok(()),
            left => Err(format!("The system still has {left} of them.")),
        }
    }

    /// Sets every OS wake from the saved schedules and cancels Dyno's wakes that no schedule owns (after a restart, a removal).
    pub fn sync_all(&self, shared: &Shared) {
        let _one_at_a_time = self.exclusive();
        let Some(all) = self.schedules_or_said(shared) else { return };
        let on = Self::enabled(shared);
        let zone = lock(&shared.core).zone.clone();
        for s in &all {
            if shared.stopped() {
                return;
            }
            let mut s = s.clone();
            let newly_armed = on && s.enabled && (s.next_at.is_none() || has_moved(&s, now(), &*zone));
            if newly_armed {
                s = armed(&s, now(), &*zone);
            }
            let mut for_os = s.clone();
            if !on {
                for_os.enabled = false;
            }
            // The OS wake first, then the saved time: a stop between the two leaves the schedule unarmed in the store, so the next
            // start arms it again, never a saved time the OS does not have.
            self.sync_one(&for_os);
            if newly_armed {
                if let Err(e) = self.save(shared, &mut s) {
                    log::error!(target: "dyno_agent::wakes", "schedule {}: its next time is not saved: {}", s.id, e.message);
                    self.fails(s.id, format!("Its next time could not be saved. {}", e.message));
                }
            }
        }
        if shared.stopped() {
            return;
        }
        if let Some((sched, _)) = self.scheduler() {
            let owned: Vec<String> = all.iter().filter(|s| on && s.enabled).map(|s| tag_of(s.id)).collect();
            match sched.list() {
                Ok(pending) => {
                    for WakeEntry { tag, .. } in pending.into_iter().filter(|w| !owned.iter().any(|o| o == w.tag.as_str())) {
                        if shared.stopped() {
                            return;
                        }
                        if let Err(e) = sched.cancel(&tag) {
                            log::warn!(target: "dyno_agent::wakes", "the wake {} that no schedule owns could not be cancelled: {e}", tag.as_str());
                        }
                    }
                }
                Err(e) => log::warn!(target: "dyno_agent::wakes", "the pending OS wakes could not be listed: {e}"),
            }
        }
    }

    /// The computer is in another time zone now, and the wake comes at the chosen time there. Says whether the page has something new.
    /// Saved first: at the next start the system's wake is set from what is saved.
    fn arms_anew(&self, shared: &Shared, mut s: WakeSchedule) -> bool {
        if let Err(e) = self.save(shared, &mut s) {
            let why = format!("The time zone changed, and its next time could not be saved. {}", e.message);
            let known = self.fails(s.id, why.clone());
            if known.as_ref() == Some(&why) {
                return false;
            }
            log::error!(target: "dyno_agent::wakes", "schedule {}: {why}", s.id);
            return true;
        }
        log::info!(target: "dyno_agent::wakes", "schedule {}: the time zone changed; next wake {:?}", s.id, s.next_at.map(|t| t.0 / 1000));
        self.sync_one(&s);
        true
    }

    /// One look at the schedules at `at`: acts on what is due, skips what was missed, and arms the next occurrence.
    pub fn tick(&self, shared: &Arc<Shared>, at: Timestamp) {
        if !Self::enabled(shared) {
            return;
        }
        let _one_at_a_time = self.exclusive();
        let Some(all) = self.schedules_or_said(shared) else { return };
        let zone = lock(&shared.core).zone.clone();
        let mut acted = false;
        for s in all {
            if shared.stopped() {
                return;
            }
            if has_moved(&s, at, &*zone) {
                acted |= self.arms_anew(shared, armed(&s, at, &*zone));
                continue;
            }
            let what = fire(&s, at);
            if what == Due::NotYet {
                continue;
            }
            let mut next = advance(&s, at, &*zone);
            // The saved next time and the actions together, behind the stop gate: a stop either waits for both or finds neither started.
            let Some(pass) = shared.stop_gate.enter() else { return };
            if shared.stopped() {
                return;
            }
            // Saved before it acts: a schedule that stays due in the store would act again at every look.
            let summary = match what {
                Due::Now => "Begun. How it ended is not known: Dyno stopped or could not save it.",
                _ => "Missed: the computer was off or Dyno was not running then.",
            };
            next.last_run = Some(LastRun {
                at,
                summary: summary.into(),
            });
            if let Err(e) = self.save(shared, &mut next) {
                let why = format!("It is due and has not acted. {}", e.message);
                let known = self.fails(s.id, why.clone());
                if known.as_ref() != Some(&why) {
                    log::error!(target: "dyno_agent::wakes", "schedule {}: {why}", s.id);
                    acted = true;
                }
                continue;
            }
            acted = true;
            if what == Due::Now {
                let summary = self.run_actions(shared, &s);
                next.last_run = Some(LastRun { at, summary });
                if let Err(e) = self.save(shared, &mut next) {
                    log::error!(target: "dyno_agent::wakes", "schedule {}: how it ended is not saved: {}", s.id, e.message);
                }
            }
            log::info!(target: "dyno_agent::wakes", "schedule {} due: {:?}", s.id, next.last_run.as_ref().map(|r| &r.summary));
            drop(pass);
            // The OS wake for the next time last: a helper call that the stop does not wait for. After a stop before it, the next start sets
            // every OS wake from what is saved.
            self.sync_one(&next);
        }
        if acted {
            let told = self.changed(shared).map(drop);
            self.went("the windows could not be told of the schedules", told.map_err(|e| e.message));
        }
    }

    /// The actions of a due schedule, each outcome in words.
    fn run_actions(&self, shared: &Arc<Shared>, s: &WakeSchedule) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let Some(minutes) = s.stay_awake_minutes {
            let enabled = lock(&shared.core).settings.power.keep_awake.enabled;
            let spec = AwakeSpec {
                scope: AwakeScope::System,
                until: AwakeUntil::For { minutes },
            };
            parts.push(match shared.power.start(shared, spec, enabled) {
                Ok(_) => format!("staying awake {minutes} min"),
                Err(e) => format!("could not stay awake ({e})"),
            });
        }
        let (mut woken, mut refused) = (0, 0);
        for id in &s.wake_devices {
            let started = shared.wol.check_wake(shared, *id).map_err(|e| e.message).and_then(|()| {
                shared
                    .jobs
                    .start(shared, JobSpec::WolWake { id: *id, test: false })
                    .map(|_| ())
                    .map_err(|e| e.message)
            });
            match started {
                Ok(()) => woken += 1,
                Err(e) => {
                    refused += 1;
                    log::warn!(target: "dyno_agent::wakes", "schedule {}: the wake of device {id} was not started: {e}", s.id);
                }
            }
        }
        if !s.wake_devices.is_empty() {
            parts.push(if refused == 0 {
                format!("started the wake of {woken} computer(s)")
            } else {
                format!("started the wake of {woken}, {refused} could not be woken")
            });
        }
        if let Some(job) = s.job {
            let spec = match job {
                DynoJob::SoftwareInventory => JobSpec::SoftwareInventory,
            };
            parts.push(match shared.jobs.start(shared, spec) {
                Ok(_) => "started its job".to_string(),
                Err(e) => format!("its job did not start ({})", e.message),
            });
        }
        parts.join("; ")
    }
}

/// The helper as the real agent reaches it: through `Shared`'s helper centre (looked up at each call, so it is never stale).
pub struct SharedHelper {
    shared: Weak<Shared>,
    wakes: LinkWakes,
}

impl SharedHelper {
    /// A route over the agent's own state.
    pub fn new(shared: Weak<Shared>) -> SharedHelper {
        SharedHelper {
            wakes: LinkWakes(shared.clone()),
            shared,
        }
    }
}

/// The helper's wake requests as a [`WakeScheduler`].
pub struct LinkWakes(Weak<Shared>);

fn gone() -> PlatformError {
    PlatformError::Failed("Dyno is shutting down.".into())
}

impl WakeScheduler for LinkWakes {
    fn schedule(&self, tag: &WakeTag, at_utc: i64) -> Result<(), PlatformError> {
        self.0.upgrade().ok_or_else(gone)?.helper.link().schedule_wake(tag, at_utc)
    }
    fn cancel(&self, tag: &WakeTag) -> Result<bool, PlatformError> {
        self.0.upgrade().ok_or_else(gone)?.helper.link().cancel_wake(tag)
    }
    fn list(&self) -> Result<Vec<WakeEntry>, PlatformError> {
        self.0.upgrade().ok_or_else(gone)?.helper.link().list_wakes()
    }
}

impl HelperRoute for SharedHelper {
    fn ready(&self) -> Result<(), HelperNeed> {
        use dyno_core::helper_wire::HelperState;
        let Some(shared) = self.shared.upgrade() else {
            return Err(HelperNeed::NotIncluded("Dyno is shutting down.".into()));
        };
        let status = shared.helper.status();
        match status.state {
            HelperState::Ready | HelperState::UpdateAvailable => Ok(()),
            HelperState::NotIncluded => Err(HelperNeed::NotIncluded(status.message)),
            _ => Err(HelperNeed::TurnOn(status.message)),
        }
    }

    fn wakes(&self) -> &dyn WakeScheduler {
        &self.wakes
    }
}

/// The scheduled-wake thread: arms and syncs at the start, then looks at the schedules every few seconds until the agent stops.
pub fn run(shared: &Arc<Shared>) {
    // Live work (rule 52): a wake is acted on at its time.
    dyno_platform::priority::set_current_thread(dyno_platform::priority::ThreadRole::Live);
    shared.wakes.sync_all(shared);
    while !shared.stopped() {
        shared.wakes.pause(TICK);
        if shared.stopped() {
            break;
        }
        shared.wakes.tick(shared, now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wake_that_was_left_is_over_after_its_time_and_never_when_that_is_not_known() {
        let mut left = Some(Left {
            why: "The system keeps it.".into(),
            until: Some(Timestamp(1_000)),
        });
        assert!(still_left(&mut left, Timestamp(999)).is_err());
        assert!(still_left(&mut left, Timestamp(1_000)).is_ok() && left.is_none());
        assert!(still_left(&mut left, Timestamp(999)).is_ok(), "it was forgotten");
        left = Some(Left {
            why: String::new(),
            until: None,
        });
        assert!(still_left(&mut left, Timestamp(i64::MAX)).is_err());
    }
}
