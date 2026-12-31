//! The link to the agent (ADR 0002, ADR 0025): finds the running agent, starts one when there is none, keeps one `paddock-ipc`
//! connection, forwards the windows' requests and fans the agent's pushes out to a [`Sink`].
//!
//! The supervision is a pure state machine ([`machine::Supervisor`]) with one owner thread ([`driver`], the generic
//! mechanism in [`crate::supervise`]): the phase says what the link waits for, every answer from the world carries the number
//! of the thing it is about, and every transition is published so the chip, a request and a test wait on a state and not
//! on a flag. [`AgentLink`] is the facade: its methods send events or read the published state.
//!
//! One agent per data folder: the agent itself refuses to start while another holds the folder's lock
//! ([`dyno_agent::instance`]), and the link never starts a second one while the one it started is held. It waits for a
//! starting agent on its run state, not on a clock (ADR 0031). Quitting ends exactly the process this app started, through
//! the handle it holds (rule 53), and decides that once.
//!
//! The login service: while launchd or systemd supervises the agent, the app starts no agent of its own and waits for the
//! service's. When the service is turned on while the app's own agent runs, the app hands over: it asks its agent to exit
//! and ends that process, and the service's agent, refused until then, takes the data folder. When it is turned off, the app
//! asks the former service's agent to exit over its connection (never a kill: it did not start it) and starts its own once
//! the data folder is free. A Windows `Run` entry starts nothing until the next logon, so there the app keeps its own agent.
#![cfg_attr(
    not(test),
    deny(clippy::let_underscore_must_use, clippy::let_underscore_future, clippy::let_underscore_untyped)
)]

pub mod driver;
#[cfg(any(target_os = "macos", test))]
pub mod launchd;
pub mod machine;
pub mod ports;
pub mod steps;

#[cfg(test)]
mod model;
#[cfg(test)]
mod tests;

use crate::dto::{AgentState, AgentStatus, CommandError, ErrorCode};
use crate::logging;
use crate::supervise::{run_owner, spawn_ticker, Transitions};
use dyno_agent::discovery::Discovery;
use dyno_agent::paths::Dirs;
use dyno_core::protocol::{LiveDetail, LiveUpdate, Message, Reply, Request};
use dyno_core::read_at::Wants;
use dyno_core::{activity::ActivityEntry, alerts::Alert};
#[cfg(any(target_os = "macos", test))]
pub use launchd::LaunchdLauncher;
use machine::{Event, Snapshot, Supervisor};
use paddock_ipc::{BodyPeer, IpcError};
use paddock_proc::StallCause;
pub use ports::{agent_exe, launch_route, Child, LaunchRoute, Launcher, ProcessLauncher};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

/// Every request fails after this long.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
/// How long the one remaining slow request may take: saving the inventory report (it reads the software list, which runs the
/// package tools). Everything else that can run long (finding files, reading the system logs, hashing a
/// file, the sleep, boot, app-usage and software reads) is a job: starting it answers at once and it reports progress and
/// accepts Cancel, so no request waits for it.
pub const EXTRAS_TIMEOUT: Duration = Duration::from_secs(120);

/// How long to wait for the agent's answer to `request`.
pub fn timeout_for(request: &Request) -> Duration {
    match request {
        // The agent's report files include the first inventory read, which runs the package and hardware tools.
        Request::SaveInventoryReport { .. } | Request::DiagnosticsFiles => EXTRAS_TIMEOUT,
        _ => REQUEST_TIMEOUT,
    }
}

// pace: how often the world is looked at while the link waits; it bounds nothing. A backoff of n seconds is n times
// `machine::TICKS_PER_SECOND` ticks.
const PACE: Duration = Duration::from_millis(100);
/// Failed attempts in a row before the status says `failed` (it keeps trying).
pub const FAILED_AFTER: u32 = 3;

/// What the link tells the rest of the app.
pub trait Sink: Send + Sync {
    /// A live update arrived.
    fn live(&self, update: LiveUpdate);
    /// An alert arrived.
    fn alert(&self, alert: Alert);
    /// An activity entry arrived.
    fn activity(&self, entry: ActivityEntry);
    /// An alarm changed (raised, acknowledged, cleared...).
    fn alarm(&self, _change: dyno_core::alarms::AlarmChange) {}
    /// A disk scan's status changed (at most four per second, a final one at the end).
    fn disk_scan(&self, _status: dyno_core::disk::scan::DiskScanStatus) {}
    /// The volumes mounted now changed.
    fn disk_volumes(&self, _volumes: dyno_core::process::ListOrReason<dyno_core::disk::volume::Volume>) {}
    /// A job's status changed (the newest of each job; a final state always arrives). The shell relays it as `paddock://jobs`.
    fn job(&self, _status: paddock_jobs::wire::WireSnapshot) {}
    /// A surface's widget layout was edited (by any window).
    fn widget_layout_changed(&self, _surface: dyno_core::widgets::DynoSurface) {}
    /// The power view changed (a hold started, ended or was ended by the OS).
    fn power_changed(&self, _view: dyno_core::power::PowerView) {}
    /// The Wake-on-LAN list changed (a save or remove from any window, or a wake that ended).
    fn wol_changed(&self, _view: dyno_core::wol::WolView) {}
    /// The scheduled wakes changed (a save, a cancel, or a schedule that ran).
    fn wakes_changed(&self, _view: dyno_core::power::schedule::WakesView) {}
    /// The agent gave up events this connection was too slow to take (its queues are bounded): the sink logs how many and reads the
    /// activity log, the alerts and the alarms again.
    fn events_lost(&self, _lost: dyno_core::protocol::LostEvents) {}
    /// The connection state changed.
    fn agent(&self, status: AgentStatus);
    /// A wait for the agent is taking long (`Some`, with its cause), or is over (`None`). The chip shows it with Retry.
    fn stalled(&self, _stall: Option<Stall>) {}
    /// A connection was made and is about to be used (before the first request goes over it): the start of the wait for the first
    /// live update.
    fn connection_made(&self) {}
    /// A connection was made: the shell reads what it needs from the agent (settings, for the tray).
    fn connected(&self, _link: &Arc<AgentLink>) {}
    /// The program files on disk are another build than the one this app started from (`true`): the app was updated while it ran.
    /// The link uses the agent of the new build, and the chip says to restart Dyno. `false` when that no longer holds.
    fn app_updated(&self, _updated: bool) {}
}

/// The agent as whoever asks it something sees it. [`AgentLink`] is the real one.
pub trait Agent: Send + Sync {
    /// Sends one request and waits for the answer.
    ///
    /// # Errors
    /// Why there is no answer, with the next step.
    fn call(&self, request: Request) -> Result<Reply, CommandError>;
    /// The same, with what the asker wants. `only`: when it is this agent that would get it.
    ///
    /// # Errors
    /// As [`Agent::call`], and when it is another one.
    fn call_as(&self, request: Request, wants: Wants, only: Option<&AgentRun>) -> Result<Reply, CommandError>;
    /// The same with a wait of at most `limit`.
    ///
    /// # Errors
    /// As [`Agent::call`].
    fn call_within(&self, request: Request, limit: Duration) -> Result<Reply, CommandError>;
    /// Whether the agent answers now.
    fn connected(&self) -> bool;
}

/// Asks for one kind of answer, which `take` takes out of the reply. The one way for whoever has no other use for another answer: that is
/// an error too, with the names of what was asked and of what came.
///
/// # Errors
/// As [`Agent::call`], and when the answer is of another kind.
pub fn ask_for<T>(link: &dyn Agent, request: Request, take: impl FnOnce(Reply) -> Option<T>) -> Result<T, CommandError> {
    let asked = steps::debug_variant_name(&request);
    let reply = link.call(request)?;
    let came = steps::debug_variant_name(&reply);
    take(reply).ok_or_else(|| {
        CommandError::internal(format!(
            "The agent gave another kind of answer than the one asked for ({came} for {asked}). Restart Dyno."
        ))
    })
}

impl Agent for AgentLink {
    fn call(&self, request: Request) -> Result<Reply, CommandError> {
        AgentLink::call(self, request)
    }
    fn call_as(&self, request: Request, wants: Wants, only: Option<&AgentRun>) -> Result<Reply, CommandError> {
        AgentLink::call_as(self, request, wants, only)
    }
    fn call_within(&self, request: Request, limit: Duration) -> Result<Reply, CommandError> {
        AgentLink::call_within(self, request, limit)
    }
    fn connected(&self) -> bool {
        AgentLink::connected(self)
    }
}

/// Tells the build key of the agent file the app would start now (cached by the file's stamp, so a call costs a `stat` unless
/// the file changed).
pub type WantedKey = Arc<dyn Fn() -> String + Send + Sync>;

/// Why a wait for the agent has gone on longer than usual. A wait is never given up on (ADR 0031): this is information
/// for the status chip, with a Retry that acts on the cause ([`AgentLink::retry`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stall {
    /// The login service is meant to start the agent, and has not.
    WaitingForService,
    /// A registration of the background service is under way (ADR 0056): the app starts no agent of its own until it ends.
    RegisteringService,
    /// The agent this app started is running but has not written its discovery file.
    AgentNotAnswering,
    /// Another agent holds the data folder and has not answered.
    OtherAgentHolds,
    /// A look at the system (the login service, the agent's files) or a connection is not answered.
    ServiceNotAnswering,
    /// Starting the agent fails again and again.
    AgentKeepsFailing,
    /// The agent this app started is stopped by the OS or another app (App Tamer): it is waited for, never ended (ADR 0031).
    AgentPaused,
    /// The app was updated while it ran and the agent is the new build, which it cannot speak to: nothing to retry, restart Dyno.
    AppUpdated,
    /// The agent is the installed file of another protocol, yet this app was not updated while it ran (a half-done install, a stale
    /// development binary): restarting does not help, reinstalling does.
    AgentMismatch,
    /// Agents of another build keep coming back after being asked to exit (another install or its login service starts them).
    OtherBuildKeepsComing,
}

impl From<StallCause> for Stall {
    /// Dyno's chip for a shared stall cause: a note or a stuck start is the agent not answering.
    fn from(cause: StallCause) -> Stall {
        match cause {
            StallCause::WaitingForSupervisor => Stall::WaitingForService,
            StallCause::HeldByOther => Stall::OtherAgentHolds,
            StallCause::Paused => Stall::AgentPaused,
            _ => Stall::AgentNotAnswering,
        }
    }
}

/// What the OS service manager says about the agent's login service.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct ServiceState {
    /// A service is registered (Quit then leaves the agent running).
    pub installed: bool,
    /// The service manager starts the agent now and restarts it when it exits (launchd `KeepAlive`, systemd
    /// `Restart=always`), so the app must not run an agent of its own beside it. A Windows `Run` entry only starts it
    /// at the next logon: installed, not supervising.
    pub supervises: bool,
    /// A registration this app made, or is about to make, is being waited for or is under way (ADR 0056: the plan for a start is
    /// `Await`, or a replace runs). The job may be absent or not yet answering, and the service's agent will come: the app neither
    /// starts an agent of its own nor retires one while this is true. False where nothing waits and in every state with no way
    /// forward (switched off, approval pending, a refused location, the attempts used up), so the app then falls back at once.
    pub pending: bool,
}

/// Work that must be done before the link decides anything about an agent.
pub type FirstLaunchHook = Box<dyn FnOnce() + Send>;

/// The OS could not say anything about the login service; whoever asked it has logged why.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ServiceNotKnown;

/// Asks the OS about the service (it may be slow: only the link's own thread and background threads call it).
pub type ServiceProbe = Arc<dyn Fn() -> Result<ServiceState, ServiceNotKnown> + Send + Sync>;

/// What to do about the discovery file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    /// Nothing is registered: start an agent.
    Spawn,
    /// An agent of this build: connect to it.
    Connect,
    /// An agent of another build (or protocol): ask it to exit, then start ours.
    Replace,
}

/// The decision for the discovery file's content. `app_version` is the build key (`dyno_agent::build_id::build_key`): the version,
/// and the build id of the agent file the app would start when it could read it, so another build of the same version is replaced.
pub fn plan(found: Option<&Discovery>, app_version: &str, protocol: u32) -> Plan {
    match found {
        None => Plan::Spawn,
        Some(d) if d.protocol == protocol && dyno_agent::build_id::matches_key(app_version, &d.version, &d.build) => Plan::Connect,
        Some(_) => Plan::Replace,
    }
}

/// How long to wait after `failures` failed attempts in a row: 1 s, 2 s, 4 s … at most 15 s.
pub fn backoff(failures: u32) -> Duration {
    Duration::from_secs((1u64 << failures.min(4)).min(15))
}

/// The state to report after `failures` failed attempts.
pub fn state_after_failures(failures: u32) -> AgentState {
    if failures >= FAILED_AFTER {
        AgentState::Failed
    } else {
        AgentState::Restarting
    }
}

/// Whether quitting the app stops the agent: only one this app started and no service keeps alive.
pub fn stop_agent_on_quit(started_by_this_app: bool, service_installed: bool) -> bool {
    started_by_this_app && !service_installed
}

/// What each window wants from the live stream. The agent keeps one subscription per connection, so the link asks for
/// the most any window wants (`processes` while a task manager is open). With no window it asks for `tray`: the menu bar
/// icons still need the system numbers, but nothing shows the process table, which the agent then reads at its unwatched
/// pace.
#[derive(Debug, Default)]
pub struct DetailVotes {
    votes: HashMap<String, LiveDetail>,
}

impl DetailVotes {
    /// A window's wish.
    pub fn set(&mut self, window: &str, detail: LiveDetail) {
        self.votes.insert(window.to_string(), detail);
    }

    /// The window is gone.
    pub fn remove(&mut self, window: &str) {
        self.votes.remove(window);
    }

    /// What the connection should ask the agent for.
    pub fn effective(&self) -> LiveDetail {
        self.votes.values().copied().max_by_key(|d| d.rank()).unwrap_or(LiveDetail::Tray)
    }
}
/// Where a voice that is not a window's (the menu bar items) gives its live-detail wish: the link, or a fake in tests.
pub trait LiveVotes: Send + Sync {
    /// `Some` sets the wish of `voter`, `None` withdraws it. Returns at once.
    fn vote(self: Arc<Self>, voter: &str, detail: Option<LiveDetail>);
}

/// What to ask for instead when the agent refused `wanted` as unreadable: an agent older than the tray level cannot read
/// `Subscribe { tray }` (a new value inside a request loses the whole request), so it gets the summary it understood before.
pub fn older_agent_fallback(wanted: LiveDetail, error: &CommandError) -> Option<LiveDetail> {
    (wanted == LiveDetail::Tray && error.code == ErrorCode::BadRequest).then_some(LiveDetail::Summary)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // Every guarded value stays consistent if a holder panicked.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What the one thread knows that brings the subscription up to date. Whatever makes it due only marks it here ([`AgentLink::subscribe`]).
#[derive(Debug, Default)]
struct DetailWork {
    due: bool,
    /// On a new connection the agent knows of no subscription.
    anew: bool,
    /// The thread runs.
    runs: bool,
    /// So many requests failed one after the other.
    failures: u32,
}

/// A connection to an agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connection {
    /// The agent's private endpoint. Each agent makes one with a random name, so another agent has another one, and the same agent keeps it
    /// over a new connection.
    pub agent: AgentRun,
    /// How many connections the link has made, this one included.
    pub number: u64,
}

/// One run of the agent. Another run gives the same numbers to other things.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AgentRun(String);

impl AgentRun {
    /// Another one for each number.
    #[cfg(test)]
    pub(crate) fn made(n: u32) -> AgentRun {
        AgentRun(format!("made-{n}"))
    }
}

/// The connection manager: the facade over the supervisor. Its methods send an event to the owner thread or read what it
/// published; none of them decides anything about the agent.
pub struct AgentLink {
    pub(crate) dirs: Dirs,
    pub(crate) app_version: String,
    pub(crate) sink: Arc<dyn Sink>,
    pub(crate) launcher: Arc<dyn Launcher>,
    /// What requests go to (set by the supervisor's `UsePeer`).
    pub(crate) peer: Mutex<Option<Arc<BodyPeer<Message>>>>,
    /// The newest connection, also after its end.
    pub(crate) connection: Mutex<Option<Connection>>,
    votes: Mutex<DetailVotes>,
    /// The detail last sent over the current connection.
    sent: Mutex<Option<LiveDetail>>,
    detail: Mutex<DetailWork>,
    detail_due: Condvar,
    /// The last failed request's name and code, so a repeat is not told again.
    fail_gate: Mutex<steps::KeyedGate>,
    probe: Mutex<Option<ServiceProbe>>,
    /// Runs once on a worker before the first look at the world (see [`AgentLink::before_first_launch`]).
    before_first: Mutex<Option<FirstLaunchHook>>,
    events: Sender<Event>,
    inbox: Mutex<Option<Receiver<Event>>>,
    transitions: Transitions<Snapshot>,
    pace: Duration,
    /// The first pause before a subscription that failed is tried again.
    retry: Duration,
    tuning: machine::Tuning,
    /// `quit` was called (its answer is for the first call only).
    quit_called: AtomicBool,
    /// Where the build key the app wants is read now; without one it is `app_version` for good.
    wanted: Mutex<Option<WantedKey>>,
    /// The key the first read gave: the build this app started from.
    first_key: std::sync::OnceLock<String>,
    /// The program files changed under the running app (the last answer to [`AgentLink::wanted_key`] differs from the first).
    updated: AtomicBool,
}

impl AgentLink {
    /// A link for the agent in `dirs`.
    pub fn new(dirs: Dirs, app_version: &str, sink: Arc<dyn Sink>, launcher: Box<dyn Launcher>) -> Arc<AgentLink> {
        AgentLink::paced(dirs, app_version, sink, launcher, PACE)
    }

    /// A link that looks at the world every `pace` (tests shorten it; the thresholds are counted in ticks, so the pace
    /// changes how fast, never what).
    pub fn paced(dirs: Dirs, app_version: &str, sink: Arc<dyn Sink>, launcher: Box<dyn Launcher>, pace: Duration) -> Arc<AgentLink> {
        AgentLink::tuned(dirs, app_version, sink, launcher, pace, machine::Tuning::default())
    }

    /// [`AgentLink::paced`] with other counts (see [`machine::Tuning`]): a test that must not meet a stall, however loaded the
    /// machine is, counts a wait as long.
    pub fn tuned(
        dirs: Dirs,
        app_version: &str,
        sink: Arc<dyn Sink>,
        launcher: Box<dyn Launcher>,
        pace: Duration,
        tuning: machine::Tuning,
    ) -> Arc<AgentLink> {
        let (events, inbox) = channel();
        Arc::new(AgentLink {
            dirs,
            app_version: app_version.to_string(),
            sink,
            launcher: Arc::from(launcher),
            peer: Mutex::new(None),
            connection: Mutex::new(None),
            votes: Mutex::new(DetailVotes::default()),
            sent: Mutex::new(None),
            detail: Mutex::default(),
            detail_due: Condvar::new(),
            fail_gate: Mutex::new(steps::KeyedGate::default()),
            probe: Mutex::new(None),
            before_first: Mutex::new(None),
            events,
            inbox: Mutex::new(Some(inbox)),
            transitions: Transitions::new(Supervisor::new().snapshot_now()),
            pace,
            retry: pace * machine::TICKS_PER_SECOND,
            tuning,
            quit_called: AtomicBool::new(false),
            wanted: Mutex::new(None),
            first_key: std::sync::OnceLock::new(),
            updated: AtomicBool::new(false),
        })
    }

    /// Reads the wanted build key from `source` from now on (it is read on the link's worker threads, never the caller's: it may
    /// hash a file). The first answer is the build this app started from; a later different one means the app was updated while it
    /// ran, and the link then uses the agent of the new build instead of evicting it forever (Dyno lesson 2026-11-07).
    pub fn set_wanted_source(&self, source: WantedKey) {
        *lock(&self.wanted) = Some(source);
    }

    /// The build key to compare agents against, now. Tells the sink when the app turns out to be older than the files on disk.
    pub(crate) fn wanted_key(&self) -> String {
        let source = lock(&self.wanted).clone();
        let Some(source) = source else {
            return self.app_version.clone();
        };
        let key = source();
        // Only keys with a build id (the file was hashed) can tell a replaced file: a version-only key (the file could not be read yet)
        // is no baseline, and gaining a build id later is not an update.
        let Some(build) = dyno_agent::build_id::key_build(&key) else {
            return key;
        };
        let first = self.first_key.get_or_init(|| key.clone());
        // Latched: the files changed once, and this app is outdated from then on, whichever thread reads the key next.
        if dyno_agent::build_id::key_build(first) != Some(build) && !self.updated.swap(true, Ordering::SeqCst) {
            log::warn!(Started = first.as_str(), OnDisk = key.as_str(); "Dyno's program files changed while it ran");
            self.sink.app_updated(true);
        }
        key
    }

    /// Whether the program files on disk are a newer build than this running app.
    pub fn app_updated(&self) -> bool {
        self.updated.load(Ordering::SeqCst)
    }

    /// Runs the supervisor on its own thread (the owner) and its pace.
    pub fn spawn(self: &Arc<Self>) -> std::io::Result<std::thread::JoinHandle<()>> {
        let inbox = lock(&self.inbox)
            .take()
            .ok_or_else(|| std::io::Error::other("the link is already running"))?;
        let mut executor = driver::Executor::new(self.clone(), self.events.clone())?;
        let mut phases = steps::GuardedPhaseLog::new(std::time::Instant::now());
        let owner = run_owner(
            "dyno-link",
            Supervisor::with_tuning(self.tuning),
            inbox,
            self.transitions.clone(),
            move |command| executor.execute(command),
            // One line per change of phase, none per tick: the story of a slow connect (which phase, for how long).
            move |snapshot| match phases.observe(snapshot, std::time::Instant::now()) {
                Some(steps::PhaseLine::Change(c)) => {
                    log::info!(From = c.from, To = c.to, InPhaseMs = c.in_phase_ms, SinceBeginMs = c.since_begin_ms; "Agent link phase");
                }
                Some(steps::PhaseLine::Flapping { changes }) => {
                    log::warn!(Changes = changes, WindowSeconds = steps::FLAP_WINDOW.as_secs(); "Agent link phase is flapping; its changes are not told one by one");
                }
                None => {}
            },
        )?;
        match lock(&self.before_first).take() {
            None => driver::deliver(&self.events, Event::Begin),
            Some(hook) => {
                // On a worker, never the caller's thread or the owner's: the hook may open System Settings or wait on
                // systemctl (ER-17). The link looks at the world only after it; a panicking hook still lets it begin.
                let events = self.events.clone();
                let worker = std::thread::Builder::new().name("dyno-before-first".into()).spawn(move || {
                    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(hook)).is_err() {
                        log::error!("The work before the agent link's first look panicked; the link starts without it");
                    }
                    driver::deliver(&events, Event::Begin);
                });
                if let Err(e) = worker {
                    log::error!(Error:% = e; "The work before the agent link's first look could not start; the link starts without it");
                    driver::deliver(&self.events, Event::Begin);
                }
            }
        }
        spawn_ticker(
            "dyno-pace",
            self.pace,
            self.events.clone(),
            || Event::Tick,
            self.transitions.clone(),
        )?;
        Ok(owner)
    }

    /// Work to do on a worker thread before the link's first look at the world and so before its first launch: the first run's
    /// registration of the login service goes here, so the link finds a supervising service and starts no agent beside it.
    /// Set before [`AgentLink::spawn`]; the link begins when the hook returns.
    pub fn before_first_launch(&self, hook: FirstLaunchHook) {
        *lock(&self.before_first) = Some(hook);
    }

    /// What the supervisor published.
    pub fn transitions(&self) -> &Transitions<Snapshot> {
        &self.transitions
    }

    /// The Retry of the status chip: acts on the wait in progress (ends and relaunches the agent this app started and
    /// that does not answer, starts the app's own agent when the login service starts none, looks again when another
    /// agent holds the data folder). It names the stall shown now, so a Retry for a wait that is over does nothing.
    pub fn retry(&self) {
        let stall = self.transitions.current().stall.map(|(id, _)| id);
        driver::deliver(&self.events, Event::Retry { stall });
    }

    /// Makes a new connection in the place of one that is open but silent. Without a connection it is [`AgentLink::retry`].
    pub fn reconnect(&self) {
        // Cloned out of the lock, because closing tells the supervisor.
        let open = lock(&self.peer).clone().filter(|p| !p.is_closed());
        match open {
            Some(peer) => {
                logging::info("the connection to the agent is closed on request, and a new one is made");
                peer.close();
            }
            None => self.retry(),
        }
    }

    /// How to ask the OS about the login service. Without one, no service supervises the agent.
    pub fn set_service_probe(&self, probe: ServiceProbe) {
        *lock(&self.probe) = Some(probe);
    }

    pub(crate) fn probe(&self) -> Option<ServiceProbe> {
        lock(&self.probe).clone()
    }

    /// The login service may have changed (the switch was turned, or a connection was made): the supervisor asks the OS,
    /// then hands the agent over to the service, or takes it back from a service that was removed. Returns at once.
    pub fn refresh_service(&self) {
        driver::deliver(&self.events, Event::ServiceChanged);
    }

    /// Records whether a service keeps the agent alive (decides what quitting does).
    pub fn set_service_installed(&self, installed: bool) {
        driver::deliver(&self.events, Event::ServiceInstalled(installed));
    }

    /// Whether this app started the agent it talks to.
    pub fn started_by_this_app(&self) -> bool {
        self.transitions.current().started_by_this_app()
    }

    /// The connection it has, or had last.
    pub fn connection(&self) -> Option<Connection> {
        lock(&self.connection).clone()
    }

    /// Whether the link is connected.
    pub fn connected(&self) -> bool {
        self.transitions.current().connected()
    }

    /// Waits until the link is connected; false when `bound` passed first (a caller with a recorded product limit).
    pub fn wait_connected(&self, bound: Duration) -> bool {
        self.transitions.wait_until_for(bound, Snapshot::connected).is_some()
    }

    // ------------------------------------------------------------------------------------------------ requests

    /// Sends one request and returns the reply. A `Subscribe` is not forwarded as is: it is a window's wish
    /// ([`AgentLink::wish`]). Never call it on the owner thread: it may wait for the connection.
    pub fn call(&self, request: Request) -> Result<Reply, CommandError> {
        let timeout = timeout_for(&request);
        self.call_within(request, timeout)
    }

    /// [`AgentLink::call`] with the caller's own time limit (an MCP tool must answer inside the server's call limit, or the server
    /// abandons the call and the thread stays blocked here).
    pub fn call_within(&self, request: Request, timeout: Duration) -> Result<Reply, CommandError> {
        self.send(request, Wants::WhatIsKept, timeout, None)
    }

    /// [`AgentLink::call`] with what the asker wants. `only`: when the request goes to this agent, because its numbers mean something else
    /// to another one.
    pub fn call_as(&self, request: Request, wants: Wants, only: Option<&AgentRun>) -> Result<Reply, CommandError> {
        let timeout = timeout_for(&request);
        self.send(request, wants, timeout, only)
    }

    fn send(&self, request: Request, wants: Wants, timeout: Duration, only: Option<&AgentRun>) -> Result<Reply, CommandError> {
        debug_assert!(
            std::thread::current().name() != Some("dyno-link"),
            "a request on the supervisor's owner thread would block it"
        );
        let name = steps::debug_variant_name(&request);
        let Some(peer) = self.peer_or_wait() else {
            return Err(self.failed(&name, CommandError::unavailable(), None));
        };
        // Read after the connection was taken: the name of an agent is written before its connection can be had.
        if only.is_some_and(|only| self.connection().is_none_or(|now| now.agent != *only)) {
            let error = CommandError::new(
                ErrorCode::NotFound,
                "This is from before Dyno's agent was started again. Look again.",
            );
            return Err(self.failed(&name, error, None));
        }
        let mut chain = None;
        let asks = Message::Request {
            request: Box::new(request),
            wants,
        };
        // A test's machine can stand still for a minute. There a late answer is an answer, and only one that never comes is a fault.
        #[cfg(test)]
        let timeout = timeout.max(paddock_testkit::HANG_GUARD);
        let result = match peer.call(asks, timeout) {
            Ok(Message::Reply(r)) => (*r).map_err(CommandError::from),
            Ok(_) => Err(CommandError::internal("The agent sent something unexpected.")),
            Err(IpcError::Timeout) => Err(CommandError::new(ErrorCode::Timeout, "The agent did not answer in time.")),
            Err(IpcError::Closed(_)) => Err(CommandError::unavailable()),
            Err(e) => {
                chain = Some(e.to_string());
                Err(CommandError::new(ErrorCode::Internal, format!("The agent link failed: {e}")))
            }
        };
        if result.is_ok() {
            lock(&self.fail_gate).reset(&name);
        }
        result.map_err(|e| self.failed(&name, e, chain))
    }

    /// Tells the log that a request failed (its variant name and the error's code and words, never the request's fields), once
    /// per change of name and code: a window polling an agent that is down writes one line, not one per poll.
    fn failed(&self, request: &str, error: CommandError, chain: Option<String>) -> CommandError {
        // Keyed by the request's name: polls that alternate (the 15 s throttling poll, the 60 s baselines poll) each tell their own.
        let code = format!("{:?}", error.code);
        if lock(&self.fail_gate).changed(request, &code) {
            log::warn!(
                Request = request,
                ErrorCode = code.as_str(),
                ErrorChain = chain.as_deref().unwrap_or(""),
                Shown = error.message.as_str();
                "Agent request failed"
            );
        }
        error
    }

    /// The connection. Before the very first one has been made, a request waits for it, or for a shown stall or a failure
    /// (the window asks for data the moment it opens, usually before the agent has answered; the wait is on the state, not
    /// on a clock). After a first connection, requests fail fast instead.
    fn peer_or_wait(&self) -> Option<Arc<BodyPeer<Message>>> {
        // A connection the supervisor has published (`UsePeer`) is used at once. Its snapshot follows the step that made it,
        // so a request that starts in between (the worker that subscribes right after a connect) must not read the older
        // snapshot, which may say "settled, not connected" (a stall had been shown) and fail it as unavailable.
        let live = || lock(&self.peer).clone().filter(|p| !p.is_closed());
        if let Some(p) = live() {
            return Some(p);
        }
        // (a link that was spawned but has not taken its first step is still Idle: that is not an answer)
        let spawned = lock(&self.inbox).is_none();
        let snapshot = self
            .transitions
            .wait_until(|s| s.settled() && !(spawned && s.phase == machine::Phase::Idle));
        if !snapshot.connected() {
            return None;
        }
        live()
    }

    /// How much detail `voter` (a page, or the menu bar) wants, or nothing any more. Returns at once: the wish holds from now on, and the
    /// agent hears of it from a thread beside.
    pub fn wish(self: &Arc<Self>, voter: &str, detail: Option<LiveDetail>) {
        match detail {
            Some(detail) => lock(&self.votes).set(voter, detail),
            None => lock(&self.votes).remove(voter),
        }
        self.subscribe(false);
    }

    /// The person asks once more for what the windows have, over the same connection: the agent then asks its administrator helper again.
    pub fn try_again(self: &Arc<Self>) {
        self.subscribe(true);
    }

    /// The one mark that the subscription is due, whatever the reason: a wish, or a new connection or "Try again" (`anew`). The thread that reads it is
    /// started when none runs, and is the only one that asks the agent; what it fails to bring about it tries again itself.
    fn subscribe(self: &Arc<Self>, anew: bool) {
        let mut work = lock(&self.detail);
        work.due = true;
        work.anew |= anew;
        self.detail_due.notify_all();
        if std::mem::replace(&mut work.runs, true) {
            return;
        }
        let me = self.clone();
        let spawned = std::thread::Builder::new()
            .name("dyno-detail".into())
            .spawn(move || me.subscribe_until_nothing_is_due());
        if let Err(e) = spawned {
            work.runs = false;
            logging::warn(&format!("the detail thread could not be started: {e}"));
        }
    }

    /// Of all wishes only the newest counts. A request that failed on a connection that stays open is tried again, each time after a longer
    /// pause ([`backoff`]). When the connection is gone the thread ends; the next connection marks the subscription as due.
    fn subscribe_until_nothing_is_due(&self) {
        loop {
            {
                let mut work = lock(&self.detail);
                if !std::mem::take(&mut work.due) {
                    (work.runs, work.failures) = (false, 0);
                    return;
                }
                if std::mem::take(&mut work.anew) {
                    *lock(&self.sent) = None;
                }
            }
            let Err(e) = self.sync_detail() else {
                lock(&self.detail).failures = 0;
                continue;
            };
            logging::warn(&format!("the detail subscription could not be brought up to date: {}", e.message));
            let quits = || self.quit_called.load(Ordering::SeqCst);
            let mut work = lock(&self.detail);
            if self.connected() && !quits() {
                let pause = self.retry * u32::try_from(backoff(work.failures).as_secs()).unwrap_or(u32::MAX);
                work.failures += 1;
                // A new wish, a new connection and Quit end the pause.
                let waited = self.detail_due.wait_timeout_while(work, pause, |work| !work.due && !quits());
                work = waited.unwrap_or_else(|e| e.into_inner()).0;
                work.due = !quits();
            }
        }
    }

    /// What the windows and the menu bar want together.
    #[cfg(test)]
    pub(crate) fn wanted_detail(&self) -> LiveDetail {
        lock(&self.votes).effective()
    }

    /// Brings the agent's subscription up to what the windows want, for [`Self::subscribe_until_nothing_is_due`] alone. No lock is held
    /// across the request (ER-17).
    fn sync_detail(&self) -> Result<(), CommandError> {
        let wanted = lock(&self.votes).effective();
        if *lock(&self.sent) == Some(wanted) {
            return Ok(());
        }
        match self.call(Request::Subscribe { detail: wanted }) {
            Ok(_) => {}
            Err(e) => {
                let Some(instead) = older_agent_fallback(wanted, &e) else {
                    return Err(e);
                };
                logging::warn(&format!("the agent cannot read the {wanted:?} live level; asking for {instead:?}"));
                self.call(Request::Subscribe { detail: instead })?;
            }
        }
        *lock(&self.sent) = Some(wanted);
        Ok(())
    }

    /// A connection was made (run off the owner thread): the subscription starts anew, and the shell reads what it needs.
    pub(crate) fn on_connected(self: &Arc<Self>) {
        self.sink.connection_made();
        self.subscribe(true);
        self.sink.connected(self);
    }

    /// The quit decision for this link: ends the agent this app started unless a service keeps it, decided once at the
    /// moment of the call (see [`stop_agent_on_quit`]). Waits until the supervisor has stopped and returns whether an agent
    /// of this app was stopped. Only the first call answers `true`.
    pub fn quit(&self) -> bool {
        if self.quit_called.swap(true, Ordering::SeqCst) {
            return false;
        }
        // Under the lock, so that it can't come between that thread's look and its pause.
        let work = lock(&self.detail);
        self.detail_due.notify_all();
        drop(work);
        if lock(&self.inbox).is_some() {
            return false; // never run: nothing to stop
        }
        driver::deliver(&self.events, Event::Quit);
        let snapshot = self.transitions.wait_until(Snapshot::stopped);
        snapshot.outcome().is_some_and(|o| o.stopped_own)
    }
}

impl LiveVotes for AgentLink {
    fn vote(self: Arc<Self>, voter: &str, detail: Option<LiveDetail>) {
        self.wish(voter, detail);
    }
}
