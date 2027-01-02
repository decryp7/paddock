//! Keeps a child process healthy. The child is started lazily on first use; a call that crashes, hangs
//! or garbles the protocol kills it, fails with a clear error, and the next call starts a fresh one after
//! an exponential backoff. After [`SupervisorConfig::max_crashes`] failures within
//! [`SupervisorConfig::crash_window`] the child is quarantined: no more restarts until [`Supervisor::reset`].
//!
//! [`CrashLedger`] (the failure history and quarantine) and [`backoff_delay`] are usable on their own, for
//! supervisors with richer call sequencing (the AI engine reloads its model after a restart).

use crate::IpcError;
use serde::Serialize;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Failure history of a child (across restarts) and its quarantine.
pub struct CrashLedger {
    max: usize,
    window: Duration,
    crashes: Mutex<VecDeque<Instant>>,
    disabled: Mutex<Option<String>>,
    last: Mutex<Option<String>>,
    restarts: AtomicUsize,
}

impl CrashLedger {
    pub fn new(max: usize, window: Duration) -> Self {
        CrashLedger {
            max,
            window,
            crashes: Mutex::new(VecDeque::new()),
            disabled: Mutex::new(None),
            last: Mutex::new(None),
            restarts: AtomicUsize::new(0),
        }
    }

    pub fn max(&self) -> usize {
        self.max
    }

    pub fn window(&self) -> Duration {
        self.window
    }

    /// Failures within the window.
    pub fn recent(&self) -> usize {
        let mut c = lock(&self.crashes);
        while c.front().is_some_and(|t| t.elapsed() > self.window) {
            c.pop_front();
        }
        c.len()
    }

    /// Records a failure; when it is the `max`-th within the window the child is quarantined with the
    /// reason `quarantine(failures, reason)` builds. Returns whether it is quarantined now.
    pub fn record_failure(&self, reason: &str, quarantine: impl FnOnce(usize, &str) -> String) -> bool {
        lock(&self.crashes).push_back(Instant::now());
        *lock(&self.last) = Some(reason.to_string());
        let n = self.recent();
        if n >= self.max {
            *lock(&self.disabled) = Some(quarantine(n, reason));
            true
        } else {
            false
        }
    }

    /// Why the child is quarantined, if it is.
    pub fn disabled_reason(&self) -> Option<String> {
        lock(&self.disabled).clone()
    }

    /// The last failure.
    pub fn last_failure(&self) -> Option<String> {
        lock(&self.last).clone()
    }

    /// Lifts the quarantine and forgets the failures.
    pub fn reset(&self) {
        lock(&self.crashes).clear();
        *lock(&self.disabled) = None;
    }

    pub fn since_last_crash(&self) -> Option<Duration> {
        lock(&self.crashes).back().map(Instant::elapsed)
    }

    pub fn count_restart(&self) {
        self.restarts.fetch_add(1, Ordering::Relaxed);
    }

    pub fn restarts(&self) -> usize {
        self.restarts.load(Ordering::Relaxed)
    }

    /// Waits out the backoff owed after recent failures (none after a clean history), unless `stop` is asked for meanwhile.
    pub fn wait_backoff(&self, base: Duration, max: Duration, stop: &Stop) {
        let wait = backoff_delay(base, max, self.recent());
        // pace: the pause that is owed, in looks short enough to hear the stop
        while !stop.asked() && self.since_last_crash().is_some_and(|since| since < wait) {
            std::thread::sleep(crate::start_look::TICK.min(wait));
        }
    }
}

/// Tells a start that nobody wants it any more.
#[derive(Debug, Clone, Default)]
pub struct Stop(Arc<AtomicBool>);

impl Stop {
    pub fn ask(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn asked(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// Delay before a restart after `recent` failures: `base`, doubling per failure, at most `max`; zero
/// after none.
pub fn backoff_delay(base: Duration, max: Duration, recent: usize) -> Duration {
    if recent == 0 {
        return Duration::ZERO;
    }
    (base * 2u32.saturating_pow(recent.min(31) as u32 - 1)).min(max)
}

/// A live connection to one child.
pub trait Connection: Send + Sync + 'static {
    fn pid(&self) -> Option<u32>;
    /// Stops the child immediately and reaps it.
    fn kill(&self);
    /// Stops a child whose connection broke: how it ended on its own is recorded first where the connection can tell
    /// (a crash stays a crash, not "stopped by Debrief"). [`Connection::kill`] where it cannot.
    fn kill_after_failure(&self) {
        self.kill();
    }
    /// `e` with the reason the connection knows: a broken connection doesn't say by itself that Debrief stopped the child.
    fn why(&self, e: IpcError) -> IpcError {
        e
    }
}

#[derive(Debug, Clone)]
pub struct SupervisorConfig {
    /// Names the child in messages ("plugin \"x\"").
    pub label: String,
    pub max_crashes: usize,
    pub crash_window: Duration,
    pub backoff_base: Duration,
    pub backoff_max: Duration,
    /// The child's log (see [`crate::child_log`]): a quarantine is recorded there too.
    pub log: Option<crate::child_log::ChildLogSpec>,
    /// A start ends with the last caller that waits for it: for a child that must not come up when nobody asks for it any more (an
    /// elevated one). Else it goes on for whoever needs the child next.
    pub start_while_wanted: bool,
}

impl SupervisorConfig {
    pub fn new(label: impl Into<String>) -> Self {
        SupervisorConfig {
            label: label.into(),
            max_crashes: 3,
            crash_window: Duration::from_secs(600),
            backoff_base: Duration::from_millis(500),
            backoff_max: Duration::from_secs(8),
            log: None,
            start_while_wanted: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ChildState {
    /// Not started yet, or stopped after a failure (restarted on next use).
    Stopped,
    Running,
    /// No more restarts until reset.
    Quarantined,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChildStatus {
    pub state: ChildState,
    pub pid: Option<u32>,
    pub crashes_in_window: usize,
    pub restarts: usize,
    /// Why it is quarantined, or the last failure.
    pub reason: Option<String>,
}

/// Starts a child. It ends the start when the stop is asked for.
type Launch<C> = Box<dyn Fn(&Stop) -> Result<C, IpcError> + Send + Sync>;
/// Restores a child's state after it started: given the connection, whether it is a restart, and the stop of the start.
type Restore<C> = Box<dyn Fn(&C, bool, &Stop) -> Result<(), IpcError> + Send + Sync>;

/// A connection handed to a caller, tagged with the generation it belongs to.
pub struct Lease<C> {
    pub conn: Arc<C>,
    generation: u64,
}

/// What a supervisor holds, for its callers and for the thread of a start.
struct Shared<C> {
    me: Weak<Shared<C>>,
    cfg: SupervisorConfig,
    ledger: Arc<CrashLedger>,
    launch: Launch<C>,
    restore: Option<Restore<C>>,
    child: Mutex<Current<C>>,
    /// A start is over, or the child no longer stands aside.
    started: Condvar,
    /// Children that [`Supervisor::retire`] took out of use while calls still ran on them.
    retired: Mutex<Vec<Weak<C>>>,
}

struct Current<C> {
    /// The live connection and its generation.
    live: Option<(u64, Arc<C>)>,
    /// The start that goes on, by its number.
    starting: Option<(u64, Stop)>,
    /// The last start that failed, and why.
    failed: Option<(u64, IpcError)>,
    /// How often a start began, and how often one worked.
    starts: u64,
    generation: u64,
    /// How often its owner gave the child up, whether one was there or not.
    given_up: u64,
    /// The child of this generation stands aside ([`crate::gate::Owner::set_aside`]): it comes back, or it ends. Whoever needs it waits.
    aside: Option<u64>,
    /// How often [`Supervisor::shutdown`] told those who wait to give up.
    shutdowns: u64,
    /// How many callers wait for the child to start.
    waiting: usize,
}

/// Supervises one child; see the module docs. Calls run concurrently on the shared connection; a failure
/// restarts the child once, however many calls saw it. A start runs on a thread of its own, and everybody who needs the child waits for
/// the same one: a caller who stops waiting ends nothing for the others.
pub struct Supervisor<C: Connection> {
    shared: Arc<Shared<C>>,
}

impl<C: Connection> crate::gate::Owner for Shared<C> {
    fn set_aside(&self) -> crate::gate::Child {
        let mut child = lock(&self.child);
        // A call takes its hold on the child under this lock, so nobody else has one now.
        match child.live.take_if(|(_, conn)| Arc::strong_count(conn) == 1) {
            Some((generation, conn)) => {
                child.aside = Some(generation);
                crate::gate::Child::Aside(Box::new(Aside {
                    of: self.me.clone(),
                    generation,
                    given_up: child.given_up,
                    conn: Some(conn),
                }))
            }
            None if child.live.is_some() => crate::gate::Child::Works,
            None => crate::gate::Child::None,
        }
    }
}

/// A child that no call reaches for the moment. Dropped, it ends, and whoever waited for it begins the next start.
struct Aside<C: Connection> {
    of: Weak<Shared<C>>,
    generation: u64,
    given_up: u64,
    /// Until it is put back.
    conn: Option<Arc<C>>,
}

impl<C: Connection> Drop for Aside<C> {
    fn drop(&mut self) {
        let Some(shared) = self.of.upgrade() else {
            return;
        };
        let mut child = lock(&shared.child);
        child.aside.take_if(|generation| *generation == self.generation);
        drop(child);
        shared.started.notify_all();
    }
}

impl<C: Connection> crate::gate::Aside for Aside<C> {
    fn pid(&self) -> Option<u32> {
        self.conn.as_ref()?.pid()
    }

    fn put_back(mut self: Box<Self>) {
        let Some(shared) = self.of.upgrade() else {
            return;
        };
        let mut child = lock(&shared.child);
        // Else it was stopped or replaced meanwhile, and ends here.
        if child.live.is_none() && child.given_up == self.given_up {
            child.live = self.conn.take().map(|conn| (self.generation, conn));
        }
    }
}

impl<C: Connection> Shared<C> {
    /// Takes the live child out of use, if it is the one that `is` means. It ends with the last call on it.
    fn retire_if(&self, is: impl FnOnce(&C) -> bool) {
        let mut child = lock(&self.child);
        if child.live.is_none() {
            // Nor does one come back that is set aside at this moment.
            child.given_up += 1;
            child.aside = None;
            self.started.notify_all();
        }
        let Some((_, conn)) = child.live.take_if(|(_, c)| is(c)) else {
            return;
        };
        let mut retired = lock(&self.retired);
        retired.retain(|c| c.strong_count() > 0);
        retired.push(Arc::downgrade(&conn));
        drop(retired);
        drop(child);
        // May be the last who holds it, and then ends it: nobody waits for that under the lock.
        drop(conn);
    }

    fn quarantined(&self) -> Result<(), IpcError> {
        match self.ledger.disabled_reason() {
            Some(r) => Err(IpcError::Spawn(r)),
            None => Ok(()),
        }
    }

    fn launched(&self, restarted: bool, stop: &Stop) -> Result<C, IpcError> {
        self.ledger.wait_backoff(self.cfg.backoff_base, self.cfg.backoff_max, stop);
        if stop.asked() {
            return Err(IpcError::Cancelled);
        }
        self.quarantined()?;
        let conn = (self.launch)(stop)?;
        if let Some(restore) = &self.restore {
            if let Err(e) = restore(&conn, restarted, stop) {
                let e = conn.why(e);
                conn.kill();
                return Err(e);
            }
        }
        Ok(conn)
    }

    /// The start with this number, from the backoff to its end.
    fn start(&self, number: u64, restarted: bool, stop: &Stop) {
        let launched = paddock_jobs::caught(|| self.launched(restarted, stop))
            .unwrap_or_else(|_| Err(IpcError::Spawn(format!("starting {} failed inside Debrief", self.cfg.label))));
        // A person's no and a stop say nothing about the child. Everything else counts, also a restore that it answered with an error, and a
        // start that ends at the memory cap: it would do so each time.
        match &launched {
            Err(IpcError::Denied(_) | IpcError::NotNow(_) | IpcError::Cancelled | IpcError::NotRunning | IpcError::Stopped) | Ok(_) => {}
            Err(e) if !stop.asked() => self.record(e),
            Err(_) => {}
        }
        let mut child = lock(&self.child);
        match launched {
            // It was stopped, which is no failure of the child. It has ended before the start counts as over. Whoever still waits begins the
            // next start, unless a shutdown has told them to give up.
            launched if stop.asked() => {
                if let Ok(conn) = launched {
                    conn.kill();
                }
            }
            Ok(conn) => {
                child.generation += 1;
                child.live = Some((child.generation, Arc::new(conn)));
            }
            Err(e) => child.failed = Some((number, e)),
        }
        child.starting = None;
        drop(child);
        self.started.notify_all();
    }

    fn record(&self, e: &IpcError) {
        let label = self.cfg.label.clone();
        let minutes = (self.cfg.crash_window.as_secs() / 60).max(1);
        let quarantined = self.ledger.record_failure(&e.to_string(), |n, reason| {
            format!("{label} failed {n} times in {minutes} minutes (last: {reason}) and was stopped; reset it to try again")
        });
        if let (true, Some(log)) = (quarantined, &self.cfg.log) {
            crate::child_log::get(log).quarantined(&self.ledger.disabled_reason().unwrap_or_default());
        }
    }
}

impl<C: Connection> Supervisor<C> {
    pub fn new(cfg: SupervisorConfig, launch: impl Fn(&Stop) -> Result<C, IpcError> + Send + Sync + 'static) -> Self {
        Supervisor::made(cfg, Box::new(launch), None)
    }

    /// Runs `restore` on every child right after it started (`restarted` is false for the first one): the store worker reopens its
    /// stores, a plugin gets its settings again. A failing restore counts as a failed start.
    pub fn with_restore(
        cfg: SupervisorConfig,
        launch: impl Fn(&Stop) -> Result<C, IpcError> + Send + Sync + 'static,
        restore: impl Fn(&C, bool, &Stop) -> Result<(), IpcError> + Send + Sync + 'static,
    ) -> Self {
        Supervisor::made(cfg, Box::new(launch), Some(Box::new(restore)))
    }

    fn made(cfg: SupervisorConfig, launch: Launch<C>, restore: Option<Restore<C>>) -> Self {
        let shared = Arc::new_cyclic(|me| Shared {
            me: me.clone(),
            ledger: Arc::new(CrashLedger::new(cfg.max_crashes, cfg.crash_window)),
            cfg,
            launch,
            restore,
            child: Mutex::new(Current {
                live: None,
                starting: None,
                failed: None,
                starts: 0,
                generation: 0,
                given_up: 0,
                aside: None,
                shutdowns: 0,
                waiting: 0,
            }),
            started: Condvar::new(),
            retired: Mutex::new(Vec::new()),
        });
        let owner: Weak<dyn crate::gate::Owner> = Arc::downgrade(&(shared.clone() as Arc<dyn crate::gate::Owner>));
        crate::gate::owns(owner);
        Supervisor { shared }
    }

    pub fn ledger(&self) -> &Arc<CrashLedger> {
        &self.shared.ledger
    }

    pub fn label(&self) -> &str {
        &self.shared.cfg.label
    }

    /// The live connection, starting the child if there is none (after the backoff owed).
    pub fn lease(&self) -> Result<Lease<C>, IpcError> {
        self.lease_while(|| true)
    }

    /// [`Supervisor::lease`] for a caller who may stop waiting: `go_on` is asked again and again while the child starts, and its no is
    /// [`IpcError::Cancelled`]. The start goes on for whoever needs the child next (but see [`SupervisorConfig::start_while_wanted`]);
    /// [`Supervisor::shutdown`] ends it, for those who wait for it too: they hear [`IpcError::Stopped`].
    pub fn lease_while(&self, go_on: impl FnMut() -> bool) -> Result<Lease<C>, IpcError> {
        self.shared.quarantined()?;
        lock(&self.shared.child).waiting += 1;
        let lease = self.started(go_on);
        let mut child = lock(&self.shared.child);
        child.waiting -= 1;
        if let (0, true, Some((_, stop))) = (child.waiting, self.shared.cfg.start_while_wanted, &child.starting) {
            stop.ask();
        }
        lease
    }

    /// The live connection once it is there, for a caller who is counted as waiting.
    fn started(&self, mut go_on: impl FnMut() -> bool) -> Result<Lease<C>, IpcError> {
        let mut waits_for = None;
        let mut child = lock(&self.shared.child);
        // Set once this caller has waited for a child that stands aside.
        let mut shutdowns = None;
        loop {
            if let Some((generation, conn)) = child.live.as_ref() {
                return Ok(Lease {
                    conn: conn.clone(),
                    generation: *generation,
                });
            }
            match (&child.failed, waits_for) {
                (Some((number, e)), Some(mine)) if *number >= mine => return Err(e.clone()),
                _ => {}
            }
            if false && shutdowns.is_some_and(|then| then != child.shutdowns) {
                return Err(IpcError::Stopped);
            }
            let number = match &child.starting {
                _ if child.aside.is_some() => {
                    shutdowns = Some(child.shutdowns);
                    None
                }
                // It is being stopped: whoever comes now needs the next one.
                Some((_, stop)) if waits_for.is_none() && stop.asked() => None,
                Some((number, _)) => Some(*number),
                None => Some(self.begin(&mut child)?),
            };
            waits_for = number;
            let waited = self.shared.started.wait_timeout(child, crate::start_look::TICK);
            drop(waited.unwrap_or_else(|p| p.into_inner()));
            if !go_on() {
                return Err(IpcError::Cancelled);
            }
            child = lock(&self.shared.child);
        }
    }

    /// Begins a start on a thread of its own and says its number.
    fn begin(&self, child: &mut Current<C>) -> Result<u64, IpcError> {
        self.shared.quarantined()?;
        let (number, restarted, stop) = (child.starts + 1, child.generation > 0, Stop::default());
        let (shared, its_stop) = (self.shared.clone(), stop.clone());
        std::thread::Builder::new()
            .name("debrief-child-start".into())
            .spawn(move || shared.start(number, restarted, &its_stop))
            .map_err(|e| IpcError::Spawn(format!("{} can't be started, because there is no thread for it: {e}", self.label())))?;
        child.starts = number;
        child.starting = Some((number, stop));
        Ok(number)
    }

    /// The failure `e` of a call on `lease`, with the reason the connection knows ([`Connection::why`]), reported to the supervisor.
    pub fn failed(&self, lease: &Lease<C>, e: IpcError) -> IpcError {
        let e = lease.conn.why(e);
        self.report(lease, &e);
        e
    }

    /// Tells the supervisor a call on `lease` failed. A process failure (anything but a typed remote error) kills that child and counts a
    /// failure, once per child however many calls report it. A plugin stopped at its memory cap in a call is restarted like any other, but
    /// not counted ([`IpcError::counts_as_failure`]). The store's worker is counted then too: its client reports the broken connection, not
    /// the reason.
    pub fn report(&self, lease: &Lease<C>, e: &IpcError) {
        if !e.is_process_failure() {
            return;
        }
        let dead = {
            let mut child = lock(&self.shared.child);
            match child.live.as_ref() {
                Some((g, _)) if *g == lease.generation => child.live.take(),
                _ => None,
            }
        };
        if let Some((_, conn)) = dead {
            conn.kill_after_failure();
            self.shared.ledger.count_restart();
            if e.counts_as_failure() {
                self.shared.record(e);
            }
        }
    }

    /// Takes the child of `lease` out of use without counting a failure: the next call gets a fresh one. This one is stopped with the last
    /// call that runs on it, so a call of somebody else ends as it would have.
    pub fn retire(&self, lease: &Lease<C>) {
        self.retire_if(|c| std::ptr::eq(c, &*lease.conn));
    }

    /// [`Supervisor::retire`] for the live child, if it is the one that `is` means.
    pub fn retire_if(&self, is: impl FnOnce(&C) -> bool) {
        self.shared.retire_if(is);
    }

    /// The live connection if there is one. It starts nothing. For a child that stands aside it waits until it is back or ends.
    pub fn running(&self) -> Option<Lease<C>> {
        let aside = |child: &mut Current<C>| child.aside.is_some();
        let child = self.shared.started.wait_while(lock(&self.shared.child), aside);
        let child = child.unwrap_or_else(|p| p.into_inner());
        child.live.as_ref().map(|(generation, conn)| Lease {
            conn: conn.clone(),
            generation: *generation,
        })
    }

    /// Runs `f` on the live connection (starting the child if needed); a process failure is reported.
    pub fn call<R>(&self, f: impl FnOnce(&C) -> Result<R, IpcError>) -> Result<R, IpcError> {
        let lease = self.lease()?;
        f(&lease.conn).map_err(|e| self.failed(&lease, e))
    }

    /// The child's state now (does not start it).
    pub fn status(&self) -> ChildStatus {
        let child = lock(&self.shared.child);
        let ledger = &self.shared.ledger;
        let disabled = ledger.disabled_reason();
        ChildStatus {
            state: if disabled.is_some() {
                ChildState::Quarantined
            } else if child.live.is_some() || child.aside.is_some() {
                ChildState::Running
            } else {
                ChildState::Stopped
            },
            pid: child.live.as_ref().and_then(|(_, c)| c.pid()),
            crashes_in_window: ledger.recent(),
            restarts: ledger.restarts(),
            reason: disabled.or_else(|| ledger.last_failure()),
        }
    }

    /// Stops the child (it is started again on next use), and those that were taken out of use and still have calls. A start that goes on
    /// is stopped too, and waited for. Whoever waits for it hears [`IpcError::Stopped`].
    pub fn shutdown(&self) {
        self.stopped(true);
    }

    /// [`Supervisor::shutdown`] because the next child starts otherwise: whoever waits for the start that is stopped gets that one.
    pub fn start_over(&self) {
        self.stopped(false);
    }

    fn stopped(&self, for_those_who_wait_too: bool) {
        let mut child = lock(&self.shared.child);
        if let Some((number, stop)) = child.starting.clone() {
            if for_those_who_wait_too {
                child.failed = Some((number, IpcError::Stopped));
            }
            stop.ask();
            while child.starting.as_ref().is_some_and(|(n, _)| *n == number) {
                child = self.shared.started.wait(child).unwrap_or_else(|p| p.into_inner());
            }
        }
        let current = child.live.take().map(|(_, conn)| conn);
        // One that is set aside at this moment doesn't come back.
        child.given_up += 1;
        child.aside = None;
        child.shutdowns += u64::from(for_those_who_wait_too);
        drop(child);
        self.shared.started.notify_all();
        let retired = std::mem::take(&mut *lock(&self.shared.retired));
        for conn in current.into_iter().chain(retired.iter().filter_map(Weak::upgrade)) {
            conn.kill();
        }
    }

    /// Lifts a quarantine.
    pub fn reset(&self) {
        self.shared.ledger.reset();
    }
}

impl<C: Connection> Drop for Supervisor<C> {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    struct Fake {
        pid: u32,
        killed: Arc<AtomicBool>,
    }

    /// The connections a supervisor stopped because a call broke (rather than at a shutdown).
    static AFTER_FAILURE: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());

    impl Connection for Fake {
        fn pid(&self) -> Option<u32> {
            Some(self.pid)
        }
        fn kill(&self) {
            self.killed.store(true, Ordering::SeqCst);
        }
        fn kill_after_failure(&self) {
            lock(&AFTER_FAILURE).push(self.pid);
            self.kill();
        }
    }

    fn cfg() -> SupervisorConfig {
        SupervisorConfig {
            backoff_base: Duration::from_millis(1),
            backoff_max: Duration::from_millis(4),
            ..SupervisorConfig::new("child \"t\"")
        }
    }

    /// A child (pid 1) that stands aside, and `meanwhile` once a caller waits for it. What the caller got, and how many children were started.
    fn who_comes_while_it_stands_aside(
        meanwhile: impl FnOnce(&Supervisor<Fake>, Box<dyn crate::gate::Aside>),
    ) -> (Result<Option<u32>, IpcError>, u64) {
        let starts = Arc::new(AtomicU64::new(0));
        let n = starts.clone();
        let sup = Supervisor::new(cfg(), move |_| {
            let pid = n.fetch_add(1, Ordering::SeqCst) + 1;
            let (pid, killed) = (u32::try_from(pid).unwrap(), Arc::default());
            Ok(Fake { pid, killed })
        });
        drop(sup.lease().unwrap());
        let crate::gate::Child::Aside(aside) = crate::gate::Owner::set_aside(&*sup.shared) else {
            panic!("no call runs on it");
        };
        let (looked, looks) = std::sync::mpsc::channel();
        let got = std::thread::scope(|scope| {
            let sup = &sup;
            let comes = scope.spawn(move || {
                let waits = || {
                    looked.send(()).unwrap();
                    true
                };
                sup.lease_while(waits).map(|lease| lease.conn.pid())
            });
            looks.recv().unwrap();
            meanwhile(sup, aside);
            comes.join().unwrap()
        });
        (got, starts.load(Ordering::SeqCst))
    }

    #[test]
    fn a_call_that_comes_while_its_child_stands_aside_runs_on_it_once_it_is_back() {
        let (got, starts) = who_comes_while_it_stands_aside(|_, aside| aside.put_back());
        assert_eq!((got.unwrap(), starts), (Some(1), 1));
    }

    #[test]
    fn a_call_that_comes_while_its_child_stands_aside_gets_the_next_one_when_it_ends() {
        let (got, starts) = who_comes_while_it_stands_aside(|_, aside| drop(aside));
        assert_eq!((got.unwrap(), starts), (Some(2), 2));
    }

    #[test]
    fn a_shutdown_sends_away_who_waits_for_a_child_that_stands_aside() {
        let (got, starts) = who_comes_while_it_stands_aside(|sup, aside| {
            sup.shutdown();
            aside.put_back();
        });
        assert!(matches!(got, Err(IpcError::Stopped)), "{got:?}");
        assert_eq!(starts, 1, "nothing starts after a shutdown");
    }

    #[test]
    fn backoff_doubles_up_to_the_cap() {
        let (b, m) = (Duration::from_millis(500), Duration::from_secs(8));
        assert_eq!(backoff_delay(b, m, 0), Duration::ZERO);
        assert_eq!(backoff_delay(b, m, 1), b);
        assert_eq!(backoff_delay(b, m, 3), Duration::from_secs(2));
        assert_eq!(backoff_delay(b, m, 40), m);
    }

    #[test]
    fn the_ledger_quarantines_after_max_failures_in_the_window() {
        let l = CrashLedger::new(2, Duration::from_secs(60));
        assert_eq!((l.max(), l.window()), (2, Duration::from_secs(60)));
        assert!(!l.record_failure("a", |_, _| unreachable!()));
        assert!(l.record_failure("b", |n, r| format!("{n}:{r}")));
        assert_eq!(l.disabled_reason().as_deref(), Some("2:b"));
        assert_eq!(l.last_failure().as_deref(), Some("b"));
        assert!(l.since_last_crash().is_some());
        l.reset();
        assert_eq!((l.recent(), l.disabled_reason()), (0, None));
        // Old failures leave the window.
        let l = CrashLedger::new(2, Duration::from_millis(5));
        l.record_failure("a", |_, _| String::new());
        std::thread::sleep(Duration::from_millis(10));
        assert_eq!(l.recent(), 0);
        l.wait_backoff(Duration::from_millis(1), Duration::from_millis(1), &Stop::default());
    }

    /// A child taken out of use ends with its last call, a fresh one takes the next call, and a shutdown stops both.
    #[test]
    fn a_retired_child_is_replaced_at_once_and_ends_with_its_last_call() {
        struct Told(u32, Arc<Mutex<Vec<u32>>>);
        impl Connection for Told {
            fn pid(&self) -> Option<u32> {
                Some(self.0)
            }
            fn kill(&self) {
                lock(&self.1).push(self.0);
            }
        }
        impl Drop for Told {
            fn drop(&mut self) {
                if !lock(&self.1).contains(&self.0) {
                    self.kill();
                }
            }
        }
        let (ended, launches) = (Arc::new(Mutex::new(Vec::new())), AtomicU64::new(0));
        let told = ended.clone();
        let sup = Supervisor::new(cfg(), move |_| {
            Ok(Told(launches.fetch_add(1, Ordering::SeqCst) as u32, told.clone()))
        });
        let (cancelled, other) = (sup.lease().unwrap(), sup.lease().unwrap());
        sup.retire(&cancelled);
        assert_eq!(sup.call(|c| Ok(c.pid())).unwrap(), Some(1), "the next call gets a fresh child");
        sup.retire(&cancelled);
        drop(cancelled);
        assert!(lock(&ended).is_empty(), "another call still runs on it");
        assert_eq!(other.conn.pid(), Some(0));
        drop(other);
        assert_eq!(*lock(&ended), [0]);
        let status = sup.status();
        assert_eq!(
            (status.pid, status.crashes_in_window),
            (Some(1), 0),
            "no failure, and the fresh one stays"
        );
        let running = sup.lease().unwrap();
        sup.retire(&running);
        sup.lease().unwrap();
        sup.shutdown();
        assert_eq!(*lock(&ended), [0, 2, 1], "a shutdown waits for no call");
    }

    #[test]
    fn children_start_lazily_restart_after_failures_and_are_quarantined() {
        let launches = Arc::new(AtomicU64::new(0));
        let killed = Arc::new(AtomicBool::new(false));
        let (l2, k2) = (launches.clone(), killed.clone());
        let sup = Supervisor::new(cfg(), move |_| {
            let n = l2.fetch_add(1, Ordering::SeqCst) as u32;
            Ok(Fake {
                pid: 100 + n,
                killed: k2.clone(),
            })
        });
        assert_eq!(sup.label(), "child \"t\"");
        assert_eq!(sup.status().state, ChildState::Stopped);
        assert_eq!(launches.load(Ordering::SeqCst), 0, "lazy");
        assert_eq!(sup.call(|c| Ok(c.pid())).unwrap(), Some(100));
        assert_eq!(sup.status().state, ChildState::Running);
        assert_eq!(sup.status().pid, Some(100));
        // A typed remote error is not a failure of the child.
        let remote = IpcError::Remote(crate::RemoteError::new(1, "no"));
        assert_eq!(sup.call(|_| Err::<(), _>(remote.clone())).unwrap_err(), remote);
        assert_eq!(sup.status().crashes_in_window, 0);
        // A crash kills it; the next call starts a new one.
        assert_eq!(
            sup.call(|_| Err::<(), _>(IpcError::Died("x".into()))).unwrap_err(),
            IpcError::Died("x".into())
        );
        assert!(killed.load(Ordering::SeqCst));
        assert_eq!(
            *lock(&AFTER_FAILURE),
            [100],
            "a broken child is stopped as one that failed, so its own end is kept"
        );
        assert_eq!(sup.status().state, ChildState::Stopped);
        assert_eq!(sup.call(|c| Ok(c.pid())).unwrap(), Some(101));
        // Two calls seeing the same dead child count once.
        let lease = sup.lease().unwrap();
        sup.report(&lease, &IpcError::Timeout);
        sup.report(&lease, &IpcError::Timeout);
        assert_eq!(sup.status().crashes_in_window, 2);
        assert_eq!(sup.status().restarts, 2);
        // The third failure quarantines.
        let _ = sup.call(|_| Err::<(), _>(IpcError::Protocol("garbage".into())));
        let st = sup.status();
        assert_eq!(st.state, ChildState::Quarantined);
        assert!(st.reason.as_deref().unwrap().contains("failed 3 times"), "{st:?}");
        let n = launches.load(Ordering::SeqCst);
        assert!(matches!(sup.call(|_| Ok(())), Err(IpcError::Spawn(_))));
        assert_eq!(launches.load(Ordering::SeqCst), n, "no restart while quarantined");
        sup.reset();
        assert!(sup.call(|_| Ok(())).is_ok());
        sup.shutdown();
        assert_eq!(sup.status().state, ChildState::Stopped);
    }

    /// A child that Debrief stops at its memory limit: a call only sees that the connection broke.
    struct Full;

    const AT_ITS_LIMIT: IpcError = IpcError::OverMemory(crate::memory_watch::MemoryUse {
        used: 65,
        peak: 65,
        limit: 64,
    });

    impl Connection for Full {
        fn pid(&self) -> Option<u32> {
            None
        }
        fn kill(&self) {}
        fn why(&self, e: IpcError) -> IpcError {
            match e {
                IpcError::Died(_) => AT_ITS_LIMIT,
                e => e,
            }
        }
    }

    #[test]
    fn a_child_stopped_at_its_memory_limit_in_a_call_is_not_counted() {
        let sup = Supervisor::new(cfg(), |_| Ok(Full));
        for _ in 0..=sup.ledger().max() {
            assert_eq!(sup.call(|_| Err::<(), _>(IpcError::Died("broken".into()))), Err(AT_ITS_LIMIT));
            assert_eq!(sup.status().crashes_in_window, 0);
        }
        assert_eq!(sup.call(|_| Ok(())), Ok(()), "the next child starts");
    }

    /// A start that ends at the memory limit would do so each time: it counts, and the reason is named.
    #[test]
    fn a_child_stopped_at_its_memory_limit_in_its_start_is_switched_off_in_the_end() {
        let sup = Supervisor::with_restore(cfg(), |_| Ok(Full), |_, _, _| Err(IpcError::Died("broken".into())));
        for n in 1..=sup.ledger().max() {
            assert_eq!(sup.lease().map(drop), Err(AT_ITS_LIMIT));
            assert_eq!(sup.status().crashes_in_window, n);
        }
        let status = sup.status();
        assert_eq!(status.state, ChildState::Quarantined);
        assert!(status.reason.as_deref().unwrap().contains("memory cap"), "{status:?}");
    }

    #[test]
    fn the_restore_hook_runs_after_every_start_and_can_fail_it() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (s2, fail) = (seen.clone(), Arc::new(AtomicBool::new(false)));
        let f2 = fail.clone();
        let killed = Arc::new(AtomicBool::new(false));
        let k2 = killed.clone();
        // The child lives and answers, but not as it should.
        let refused = || IpcError::Remote(crate::RemoteError::new(1, "cannot reload"));
        let launch = move |_: &Stop| {
            Ok(Fake {
                pid: 1,
                killed: k2.clone(),
            })
        };
        let sup = Supervisor::with_restore(cfg(), launch, move |_c, restarted, _| {
            s2.lock().unwrap().push(restarted);
            if f2.load(Ordering::SeqCst) {
                Err(refused())
            } else {
                Ok(())
            }
        });
        sup.call(|_| Ok(())).unwrap();
        let _ = sup.call(|_| Err::<(), _>(IpcError::Died("x".into())));
        sup.call(|_| Ok(())).unwrap();
        assert_eq!(*seen.lock().unwrap(), [false, true]);
        // A failing restore is a failed start: the child is killed and the failure counts.
        sup.shutdown();
        killed.store(false, Ordering::SeqCst);
        fail.store(true, Ordering::SeqCst);
        assert_eq!(sup.call(|_| Ok(())).unwrap_err(), refused());
        assert!(killed.load(Ordering::SeqCst));
        assert_eq!(sup.status().state, ChildState::Stopped);
        assert_eq!(sup.status().crashes_in_window, 2);
    }

    #[test]
    fn launch_failures_count_and_quarantine() {
        let log = crate::child_log::ChildLogSpec::new("supervisor-quarantine-test", crate::child_log::ChildKind::Plugin);
        let c = SupervisorConfig { log: Some(log), ..cfg() };
        let sup: Supervisor<Fake> = Supervisor::new(c, |_| Err(IpcError::Spawn("no such file".into())));
        for _ in 0..3 {
            assert!(matches!(sup.lease(), Err(IpcError::Spawn(_))));
        }
        assert_eq!(sup.status().state, ChildState::Quarantined);
        assert!(sup.status().reason.unwrap().contains("no such file"));
        // The quarantine is in the child's log, with its reason.
        let s = crate::child_log::find("supervisor-quarantine-test").unwrap().status();
        assert!(s.quarantined && s.quarantine_reason.unwrap().contains("failed 3 times"));
    }

    /// A child whose start goes on until it is let go or stopped, and how often one began.
    fn held() -> (Supervisor<Fake>, Arc<AtomicBool>, Arc<AtomicU64>) {
        held_as(cfg())
    }

    fn held_as(cfg: SupervisorConfig) -> (Supervisor<Fake>, Arc<AtomicBool>, Arc<AtomicU64>) {
        let (go, begun) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU64::new(0)));
        let (goes, begins) = (go.clone(), begun.clone());
        let sup = Supervisor::new(cfg, move |stop| {
            begins.fetch_add(1, Ordering::SeqCst);
            while !goes.load(Ordering::SeqCst) {
                if stop.asked() {
                    return Err(IpcError::Cancelled);
                }
                std::thread::yield_now();
            }
            Ok(Fake {
                pid: 7,
                killed: Arc::default(),
            })
        });
        (sup, go, begun)
    }

    /// Waits for the child for so many looks.
    fn waits(sup: &Supervisor<Fake>, looks: u32) -> Result<Option<u32>, IpcError> {
        let mut left = looks;
        let lease = sup.lease_while(|| {
            left -= 1;
            left > 0
        })?;
        Ok(lease.conn.pid())
    }

    #[test]
    fn whoever_stops_waiting_for_a_start_ends_it_for_nobody_else() {
        let (sup, go, begun) = held();
        assert_eq!(waits(&sup, 1), Err(IpcError::Cancelled));
        assert_eq!(waits(&sup, 3), Err(IpcError::Cancelled));
        assert_eq!(sup.status().state, ChildState::Stopped, "the start holds up nobody who asks");
        go.store(true, Ordering::SeqCst);
        assert_eq!(sup.call(|c| Ok(c.pid())).unwrap(), Some(7));
        assert_eq!(begun.load(Ordering::SeqCst), 1, "one start for all three");
        assert_eq!(sup.status().crashes_in_window, 0, "a cancel is no failure of the child");
    }

    /// A no of the person, or a system that can't do it, says nothing about the child: the next call asks again.
    #[test]
    fn a_start_that_was_refused_is_no_failure_of_the_child() {
        let sup = Supervisor::new(cfg(), |_| Err::<Fake, _>(IpcError::Denied("no".into())));
        for _ in 0..2 * cfg().max_crashes {
            assert!(matches!(sup.lease(), Err(IpcError::Denied(_))));
        }
        let status = sup.status();
        assert_eq!((status.state, status.crashes_in_window), (ChildState::Stopped, 0));
    }

    #[test]
    fn whoever_waits_for_a_start_that_a_shutdown_stops_begins_no_other() {
        let (sup, _go, begun) = held();
        let looks = AtomicU64::new(0);
        std::thread::scope(|s| {
            let waiter = s.spawn(|| {
                sup.lease_while(|| {
                    looks.fetch_add(1, Ordering::SeqCst);
                    true
                })
                .map(drop)
            });
            paddock_testkit::wait_until("somebody waits for the start", || looks.load(Ordering::SeqCst) > 0);
            sup.shutdown();
            assert_eq!(waiter.join().unwrap(), Err(IpcError::Stopped), "nobody cancelled");
        });
        assert_eq!(begun.load(Ordering::SeqCst), 1);
    }

    /// Whoever waits while the child has to start otherwise gets the child of the next start.
    #[test]
    fn whoever_waits_for_a_start_that_begins_again_gets_the_next_child() {
        let begun = Arc::new(AtomicU64::new(0));
        let begins = begun.clone();
        let sup = Supervisor::new(cfg(), move |stop| {
            let number = begins.fetch_add(1, Ordering::SeqCst) as u32 + 1;
            while number == 1 && !stop.asked() {
                std::thread::yield_now();
            }
            Ok(Fake {
                pid: number,
                killed: Arc::default(),
            })
        });
        std::thread::scope(|s| {
            let waiter = s.spawn(|| sup.lease().map(|lease| lease.conn.pid()));
            paddock_testkit::wait_until("the first start goes on", || begun.load(Ordering::SeqCst) == 1);
            sup.start_over();
            assert_eq!(waiter.join().unwrap(), Ok(Some(2)));
        });
        assert_eq!(sup.status().crashes_in_window, 0);
    }

    /// The last who waits takes the start with him where a child may come up only for somebody, and whoever asks then gets a new one.
    #[test]
    fn a_start_for_those_who_wait_ends_with_the_last_of_them() {
        for only_while_wanted in [true, false] {
            let (sup, go, begun) = held_as(SupervisorConfig {
                start_while_wanted: only_while_wanted,
                ..cfg()
            });
            std::thread::scope(|s| {
                let other = s.spawn(|| waits(&sup, 4));
                assert_eq!(waits(&sup, 1), Err(IpcError::Cancelled));
                assert_eq!(other.join().unwrap(), Err(IpcError::Cancelled));
            });
            let asked_to_stop = lock(&sup.shared.child).starting.as_ref().is_none_or(|(_, stop)| stop.asked());
            assert_eq!(asked_to_stop, only_while_wanted);
            go.store(true, Ordering::SeqCst);
            assert_eq!(sup.call(|c| Ok(c.pid())).unwrap(), Some(7));
            assert!(begun.load(Ordering::SeqCst) <= if only_while_wanted { 3 } else { 1 });
            assert_eq!(sup.status().crashes_in_window, 0);
        }
    }

    #[test]
    fn a_shutdown_ends_a_start_that_goes_on() {
        let (sup, go, begun) = held();
        assert_eq!(waits(&sup, 1), Err(IpcError::Cancelled));
        sup.shutdown();
        let status = sup.status();
        assert_eq!((status.state, status.crashes_in_window), (ChildState::Stopped, 0));
        go.store(true, Ordering::SeqCst);
        assert_eq!(sup.call(|c| Ok(c.pid())).unwrap(), Some(7));
        assert_eq!(sup.status().crashes_in_window, 0);
        assert!(begun.load(Ordering::SeqCst) <= 2);
    }
}
