//! What Quit does to the agent, in words and in steps (Dyno 1.1.0): the label of Quit from the real service state, the
//! "Quit and stop measuring" sequence over the service port with a read-back, and the marker that tells the next start the
//! agent was stopped on request (not a crash) so it brings the service back.
//!
//! Pure over the [`System`] port and plain closures: the tests use the shared fakes and a temporary folder, never the real
//! launchd, systemd or the user's Dyno (ER-14).

use crate::link::ServiceState;
use dyno_core::limits::at_most;
use paddock_service::stop::{stop, StopError, StopMechanism, StopTimings, Stopped};
use paddock_service::System;
use std::path::Path;
use std::time::{Duration, Instant};

/// The id of the "Quit and stop measuring" entry in the tray menu.
pub const QUIT_STOP_ID: &str = "dyno.quit-stop";

/// The menu entry that stops the agent too.
pub const QUIT_STOP_LABEL: &str = "Quit and stop measuring";

/// Quit, where nothing is said about the measuring.
pub const QUIT_LABEL: &str = "Quit Dyno";

/// Whether the agent keeps running after a plain Quit: a service is installed and supervises it.
pub fn keeps_measuring(service: ServiceState) -> bool {
    service.installed && service.supervises
}

/// The text of Quit says what happens to the measuring. `None`: the system has not answered yet, so it promises nothing.
pub fn quit_label(keeps: Option<bool>) -> &'static str {
    match keeps {
        Some(true) => "Quit Dyno (keeps measuring)",
        Some(false) => "Quit Dyno (stops measuring)",
        None => QUIT_LABEL,
    }
}

/// What the next start does about a stopped service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resume {
    /// Nothing: the agent was not stopped on request, or a service already supervises one (never a second agent).
    Nothing,
    /// Start the service again: it was stopped on request and nothing supervises now.
    StartService,
}

/// Decides at the start: the service is started again only when the stop marker is there and the installed service
/// supervises nothing. A supervising service already runs the agent, so no second one is started.
pub fn resume_after_stop(marker_present: bool, service: ServiceState) -> Resume {
    if marker_present && service.installed && !service.supervises {
        Resume::StartService
    } else {
        Resume::Nothing
    }
}

/// The service's record in Dyno's data folder: the "stopped on request" marker is part of it (ADR 0056), so it is written
/// atomically with the rest, and a resume clears it only when the resume is done.
fn record(root: &Path) -> paddock_service::record::RecordFile {
    paddock_service::record::RecordFile::new(root, dyno_core::names::LOGIN.service)
}

/// Writes the marker (before anything is stopped, so a crash in between still tells the truth). It waits for the repair lock a
/// start repair may hold (its steps write the same record), up to 30 s, so the two writes never race.
pub fn write_marker(root: &Path, now_ms: i64) -> std::io::Result<()> {
    write_marker_with(root, now_ms, || std::thread::sleep(Duration::from_millis(100)))
}

/// [`write_marker`] with the pause between two looks at the lock given (the seam a test uses to release the lock when the
/// writer has seen it taken and is about to wait).
fn write_marker_with(root: &Path, now_ms: i64, mut pause: impl FnMut()) -> std::io::Result<()> {
    paddock_env::create_private_dir_all(root)?;
    let record = record(root);
    let mut lock = record.lock();
    for _ in 0..300 {
        if lock.is_some() {
            break;
        }
        pause();
        lock = record.lock();
    }
    if lock.is_none() {
        log::warn!("The service repair lock stayed taken; the stop marker is written without it");
    }
    record
        .set_resume_pending(Some(u64::try_from(now_ms).unwrap_or(0)))
        .map_err(std::io::Error::other)
}

/// Reads the marker without removing it: when the agent was stopped on request, and the time of the request in ms.
pub fn peek_marker(root: &Path) -> Option<u64> {
    record(root).resume_pending()
}

/// Removes the marker (the resume is done, or the stop did not happen).
pub fn clear_marker(root: &Path) {
    let record = record(root);
    let _lock = record.lock();
    if let Err(e) = record.set_resume_pending(None) {
        log::warn!(Error = e.to_string().as_str(); "The stop marker could not be removed");
    }
}

/// Proof that no agent of this Dyno runs any more and nothing starts one: neither the service's nor the app's own. Only [`what_is_left`] makes it,
/// which knows of all, so nobody can take one of them for the others.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AllGone(());

#[cfg(test)]
impl AllGone {
    pub(crate) const MADE_UP: AllGone = AllGone(());
}

/// What a finished stop did, for the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StopReport {
    /// The service manager held a job and confirmed it gone.
    pub service: Option<Stopped>,
    /// An agent was found and asked to exit (`false`: none found).
    pub asked: bool,
}

/// How an agent that does not belong to a service is asked to exit.
pub trait DirectAgent {
    /// Asks the agent in the data folder to exit; `Ok(false)` when none was found.
    fn ask_to_exit(&mut self) -> Result<bool, String>;
    /// Whether the agent that was asked has left (its process, by identity).
    ///
    /// # Errors
    /// That can't be found out, and the next step.
    fn gone(&mut self) -> Result<bool, String>;
}

/// "Quit and stop measuring": stops the service's job (when one supervises), asks any agent still answering to exit and reads the
/// result back. `Ok` only when the OS confirms the job is gone and no agent is left. When it is not known whether a service supervises
/// (`service` is an error), the agent is asked all the same, and the result is that error: a service would start it again.
///
/// # Errors
/// What did not work and the next step.
pub fn stop_measuring(
    sys: &mut dyn System,
    service: Result<Option<StopMechanism>, String>,
    direct: &mut dyn DirectAgent,
    timings: StopTimings,
) -> Result<StopReport, String> {
    let service = match service {
        Ok(Some(m)) => Ok(Some(stop(sys, &m, timings).map_err(|StopError(e)| e)?)),
        Ok(None) => Ok(None),
        Err(not_known) => Err(not_known),
    };
    let asked = direct.ask_to_exit()?;
    let mut waited = Duration::ZERO;
    while asked && !direct.gone()? {
        if waited >= timings.gone_wait {
            return Err(format!(
                "The agent was asked to exit but still answers. Quit Dyno, then end {} in Activity Monitor or Task Manager.",
                dyno_core::names::AGENT
            ));
        }
        sys.pause(timings.poll);
        waited += timings.poll;
    }
    Ok(StopReport { service: service?, asked })
}

/// What the start did about a stop on request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartOutcome {
    /// No marker: the agent was not stopped on request.
    NoMarker,
    /// The agent had been stopped on request; nothing had to start (a service already supervises, or none is installed).
    StoppedOnRequest,
    /// The agent had been stopped on request and the service was started again (`Ok`) or could not be (`Err`).
    Resumed(Result<bool, String>),
}

/// At the start, before the link decides anything: tells the log when the agent had been stopped on request (so it is not read as
/// a crash), and starts the service again when it is installed and nothing supervises it. The marker is read once.
pub fn resume_at_start(
    root: &Path,
    state: &dyn Fn() -> Result<ServiceState, String>,
    location: Result<(), String>,
    service: &mut dyn crate::login::AgentService,
) -> StartOutcome {
    start_again(root, state, location, service, Files::AsBefore)
}

/// Whether an update has replaced Dyno's files since the service was stopped.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Files {
    /// They are the same.
    AsBefore,
    /// They may be new ones, and this process is still the Dyno of before.
    Replaced,
}

fn start_again(
    root: &Path,
    state: &dyn Fn() -> Result<ServiceState, String>,
    location: Result<(), String>,
    service: &mut dyn crate::login::AgentService,
    files: Files,
) -> StartOutcome {
    let Some(at) = peek_marker(root) else {
        return StartOutcome::NoMarker;
    };
    log::info!(RequestedAtMs = at; "The agent had been stopped on request (Quit and stop measuring), not by a crash");
    // From a place the bundle cannot register from (a disk image, a translocated copy) nothing is decided and nothing is
    // removed, on every branch: the marker stays for the start from the right place (it is only peeked at until the resume
    // is done, so a crash in between loses nothing either).
    if let Err(e) = location {
        log::warn!(Error = e.as_str(); "After a stop on request: the service is not started again from here; the marker is kept");
        return StartOutcome::Resumed(Err(e));
    }
    let state = match state() {
        Ok(state) => state,
        Err(why) => {
            log::warn!("After a stop on request: whether a service is there to start again is not known ({why}); the marker is kept, and the next start tries again");
            return StartOutcome::Resumed(Err(why));
        }
    };
    match resume_after_stop(true, state) {
        Resume::Nothing => {
            clear_marker(root);
            log::info!(Installed = state.installed, Supervises = state.supervises; "After a stop on request: no service to start again");
            StartOutcome::StoppedOnRequest
        }
        Resume::StartService => {
            let began = std::time::Instant::now();
            let result = match files {
                Files::AsBefore => service.resume(),
                Files::Replaced => service.resume_replaced(),
            };
            // A resume that did not fail is done; one that failed keeps the marker, so the next start tries again (the repair
            // is bounded by its attempts).
            if result.is_ok() {
                clear_marker(root);
            }
            let ms = u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX);
            match &result {
                Ok(true) => log::info!(Ms = ms; "After a stop on request: the service was started again (the system holds its job)"),
                Ok(false) => log::info!(Ms = ms; "After a stop on request: there is no service to start; Dyno starts an agent of its own"),
                Err(e) => {
                    log::warn!(Error = e.as_str(), Ms = ms; "After a stop on request: the agent service could not be started again; Dyno starts an agent of its own")
                }
            }
            StartOutcome::Resumed(result)
        }
    }
}

/// The lock that an agent holds can't be looked at: that is neither "it runs" nor "it is gone".
fn lock_not_known() -> String {
    format!(
        "The agent's lock in Dyno's data folder could not be looked at, so Dyno cannot tell whether an agent runs. Check that the folder is \
         readable, then end {} in Activity Monitor or Task Manager if it runs.",
        dyno_core::names::AGENT
    )
}

/// Whether no agent holds the data folder any more.
fn let_go(dirs: &dyno_agent::paths::Dirs) -> Result<bool, String> {
    use paddock_proc::HeldState;
    match dyno_agent::instance::held_state(dirs) {
        HeldState::Free => Ok(true),
        HeldState::Held => Ok(false),
        HeldState::Unknown => Err(lock_not_known()),
    }
}

/// The agent in Dyno's data folder, asked through its own connection (what `dyno-agent stop` does). Which process it is comes from
/// the discovery file's pid and start time ([`paddock_proc::ProcessId`], rule 53): a pid that was handed on is not the agent, and an
/// agent that is alive but does not answer is an error, never "gone".
pub struct LiveAgent {
    dirs: dyno_agent::paths::Dirs,
    target: Option<paddock_proc::ProcessId>,
    /// How long a held lock with no usable discovery file is waited on (an agent that is already exiting) before it is an error.
    wait: Duration,
    /// The pause between two looks at a held lock (a seam: a test releases the lock in it).
    pause: Box<dyn FnMut() + Send>,
}

impl LiveAgent {
    /// The agent of `dirs`, not yet asked.
    pub fn new(dirs: dyno_agent::paths::Dirs) -> LiveAgent {
        LiveAgent {
            dirs,
            target: None,
            wait: at_most(StopTimings::default().gone_wait),
            pause: Box::new(|| std::thread::sleep(Duration::from_millis(100))),
        }
    }

    /// No usable discovery file (missing, unreadable, or naming a process that is gone): what the lock says. An agent that is
    /// already exiting has removed its file and may hold the lock a little longer, so a held lock is waited on for `wait` first.
    fn without_a_named_agent(&mut self, file_present: bool) -> Result<bool, String> {
        use paddock_proc::HeldState;
        let began = std::time::Instant::now();
        loop {
            match dyno_agent::instance::held_state(&self.dirs) {
                HeldState::Free => {
                    log::info!(FilePresent = file_present; "No agent found: no process is named by the discovery file and the data folder's lock is free");
                    return Ok(false);
                }
                HeldState::Unknown => {
                    return Err(lock_not_known());
                }
                HeldState::Held if began.elapsed() >= self.wait => {
                    return Err(format!("An agent holds this data folder, but the discovery file that names it is missing or unreadable, so Dyno cannot ask it to exit. End {} in Activity Monitor or Task Manager.", dyno_core::names::AGENT));
                }
                HeldState::Held => (self.pause)(),
            }
        }
    }

    /// The same with another pause between two looks at a held lock.
    #[cfg(test)]
    #[must_use]
    fn with_pause(mut self, pause: impl FnMut() + Send + 'static) -> LiveAgent {
        self.pause = Box::new(pause);
        self
    }

    /// The same with another wait for a lock that is held while no discovery file names the agent.
    #[must_use]
    pub fn with_wait(mut self, wait: Duration) -> LiveAgent {
        self.wait = wait;
        self
    }
}

impl DirectAgent for LiveAgent {
    fn ask_to_exit(&mut self) -> Result<bool, String> {
        // The discovery file is only a hint (rule 53): the lock the agent holds says whether one runs here at all.
        let file = dyno_agent::discovery::Discovery::read(&self.dirs.discovery());
        let id = file.as_ref().and_then(|f| paddock_proc::ProcessId::of_recorded(f.pid, f.started));
        let Some(id) = id else {
            return self.without_a_named_agent(file.is_some());
        };
        let (peer, _) = dyno_agent::cli::connect(&self.dirs).map_err(|e| {
            format!(
                "The agent ({id}) is running but does not answer: {e} End {} in Activity Monitor or Task Manager.",
                dyno_core::names::AGENT
            )
        })?;
        self.target = Some(id);
        log::info!(Pid = id.pid(); "Asking the agent to exit (Quit and stop measuring)");
        // The agent may end the connection as it exits, so a missing reply is not a failure: the process itself is the read-back.
        if let Err(e) = dyno_agent::cli::ask(&peer, dyno_core::protocol::Request::Shutdown) {
            log::info!(Error = e.as_str(); "No reply to the shutdown request; reading the process instead");
        }
        Ok(true)
    }

    fn gone(&mut self) -> Result<bool, String> {
        match self.target {
            Some(id) => Ok(confirmed_gone(id.presence())),
            None => let_go(&self.dirs),
        }
    }
}

/// Whether a look at the process confirms it left: only a proven `Gone`. An unreadable process table or start time is not a
/// confirmed stop (ER-33): the stop is then reported as not confirmed, with the next step.
fn confirmed_gone(p: paddock_proc::Presence) -> bool {
    p == paddock_proc::Presence::Gone
}

/// An agent that no service runs and that this app didn't start, such as one that is left from a crash of the app.
struct LeftAgent(LiveAgent);

impl DirectAgent for LeftAgent {
    fn ask_to_exit(&mut self) -> Result<bool, String> {
        self.0.ask_to_exit()
    }
    /// It let go of the data folder. That is what the next start needs; the process may take a moment longer.
    fn gone(&mut self) -> Result<bool, String> {
        let_go(&self.0.dirs)
    }
}

/// The first part of every way to quit, and the only one: after it nothing starts an agent any more. The service's work that runs comes to
/// an end and none begins, then `notes` writes down what the next start has to know, and then the link ends with its own agent.
/// Answers what `notes` does, and whether the service's work ended.
fn close<T>(steps: &mut dyn StopSteps, notes: impl FnOnce(&mut dyn StopSteps) -> T) -> (T, bool) {
    let ended = steps.end_service_work();
    if !ended {
        log::warn!(
            "The work on the service did not stop within {} s; the end goes on",
            REPAIR_END_WAIT.as_secs()
        );
    }
    let noted = notes(steps);
    steps.quit_link();
    (noted, ended)
}

/// Whether something still measures after a quit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Left {
    /// No agent holds the data folder any more, and no service starts one.
    Nothing(AllGone),
    /// A service runs the agent. Quit says "keeps measuring" then ([`quit_label`]).
    TheService,
    /// Every agent is gone, but the work on the service didn't end in time and may start one again.
    Perhaps,
}

/// The one place that knows of both agents (`_` says so) and of the work that could start one again.
fn what_is_left(work_ended: bool, _: StopReport) -> Left {
    if work_ended {
        Left::Nothing(AllGone(()))
    } else {
        Left::Perhaps
    }
}

/// Only the proof lets an update in: the service's agent runs from the files that it would replace.
impl From<Left> for paddock_desktop::windows::Ended {
    fn from(left: Left) -> Self {
        match left {
            Left::Nothing(AllGone(())) => Self::Everything,
            Left::TheService | Left::Perhaps => Self::SomethingRunsOn,
        }
    }
}

/// So long a plain Quit may take: the service's work, then the agent, each within its limit. The end of a benchmark is part of the agent's.
/// The end of the link and the question whether a service runs the agent come on top; they take moments, and whoever limits the whole adds
/// something for them.
pub fn longest_quit(timings: StopTimings) -> Duration {
    REPAIR_END_WAIT + timings.gone_wait
}

/// A plain Quit: the agent ends too, unless a service runs it. It waits until the agent is gone, so call it on a thread of its own.
///
/// # Errors
/// An agent may still run, and why. The app ends all the same.
pub fn quit_plainly(steps: &mut ThisDyno, timings: StopTimings) -> Result<Left, String> {
    let timings = StopTimings {
        gone_wait: at_most(timings.gone_wait.saturating_sub(end_what_needs_dyno(&steps.link))),
        ..timings
    };
    let ((), work_ended) = close(steps, |_| ());
    let service = steps
        .login
        .service(crate::service_ops::OpCancel::only_to_look())
        .state()
        .map_err(|why| format!("Whether a service keeps the agent running is not known, so the agent is left alone. {why}"))?;
    if keeps_measuring(service) {
        return Ok(Left::TheService);
    }
    let mut left = LeftAgent(LiveAgent::new(steps.link.dirs.clone()).with_wait(timings.gone_wait));
    let report = stop_measuring(steps.login.system(None).as_mut(), Ok(None), &mut left, timings)?;
    log::info!(Asked = report.asked; "Quit: no agent holds the data folder any more");
    Ok(what_is_left(work_ended, report))
}

/// Whether a service runs the agent. Its state alone can't say it: a system that gives no answer about the job reads as "does not supervise"
/// there. So the job is asked about once more, as before a stop.
///
/// # Errors
/// Nobody could say it, and why.
pub(crate) fn measures_now(service: &mut dyn crate::login::AgentService) -> Result<bool, String> {
    let state = service.state()?;
    if !state.installed || state.supervises {
        return Ok(keeps_measuring(state));
    }
    let not_said = "The system did not say whether the service runs.";
    match service.stop_mechanism() {
        Ok(None) => Ok(false),
        // Switched off and still running, for example, or a job that launchd can't start.
        Ok(Some(_)) => Err("The system holds the service, and whether it runs is not known.".into()),
        // Its text tells how to stop the service, and nobody wants that here.
        Err(why) => {
            log::warn!(Error = why.as_str(); "Whether the service runs is not known");
            Err(not_said.into())
        }
    }
}

/// Starts the service again that was stopped for an update, when no new version of Dyno does it: the program stays, or it is gone for good. An
/// agent without a service doesn't come back. When the service can't be started, the marker stays for the next start. It waits for the
/// system, so call it on a thread of its own. `work` is from [`crate::service_ops::ServiceOps::begin_again`]. Whether a service keeps
/// measuring now.
///
/// # Errors
/// The system could not say it, and why.
pub fn bring_back(steps: &ThisDyno, work: &crate::service_ops::Operation, files: Files) -> Result<bool, String> {
    let state = || steps.login.service(crate::service_ops::OpCancel::only_to_look()).state();
    let mut service = steps.login.service(work.cancel());
    let outcome = start_again(steps.link.dirs.root(), &state, steps.login.location(), service.as_mut(), files);
    log::info!("After an update that this Dyno prepared: {outcome:?}");
    if outcome == StartOutcome::Resumed(Ok(true)) {
        return Ok(true);
    }
    measures_now(steps.login.service(crate::service_ops::OpCancel::only_to_look()).as_mut()).inspect_err(
        |why| log::warn!(Error = why.as_str(); "After an update that this Dyno prepared: whether the service measures again is not known"),
    )
}

/// Nobody could cancel a benchmark or a countdown any more when a service keeps its agent. The link ends after this, so the agent is asked
/// first. Tells how long that took.
fn end_what_needs_dyno(link: &crate::link::AgentLink) -> Duration {
    let begun = Instant::now();
    if !link.connected() {
        log::info!("Quit: no agent answers, so no benchmark and no countdown is cancelled");
        return begun.elapsed();
    }
    // The countdown first: it can cost open work.
    match link.call_within(dyno_core::protocol::Request::PowerCountdownEnds, CANCEL_WAIT) {
        Ok(_) => log::info!("Quit: a countdown that runs is called off"),
        Err(e) => {
            log::warn!(Error = e.message.as_str(); "Quit: the agent didn't say whether it called off the countdown, so one may still run")
        }
    }
    match link.call_within(dyno_core::protocol::Request::CancelBenchmark, CANCEL_WAIT) {
        Ok(_) => log::info!("Quit: a benchmark that runs is cancelled"),
        Err(e) => {
            log::warn!(Error = e.message.as_str(); "Quit: the agent didn't say whether it cancelled the benchmark, so one may still run")
        }
    }
    begun.elapsed()
}

/// Notes the stop on request for the next start, before anything is stopped: a crash in between still tells the truth.
fn note_the_stop(root: &Path, now_ms: i64) {
    if let Err(e) = write_marker(root, now_ms) {
        log::warn!(Error = e.to_string().as_str(); "The stop marker could not be written, so the next start may not bring the service back");
    }
}

/// What is left to do after the stop: the log and, when the stop is not confirmed, the message for the user. The marker stays in every
/// case: the agent may be gone (only the service could not be asked, or the look at the end failed), and then the next start has to bring
/// the service back. When the agent did run on, the next start sees its service at work and clears the marker.
fn after_the_stop(result: Result<StopReport, String>, took: Duration) -> Result<StopReport, String> {
    let ms = u64::try_from(took.as_millis()).unwrap_or(u64::MAX);
    match result {
        Ok(report) => {
            let outcome = if report.service.is_some() || report.asked {
                "Quit and stop measuring: the system confirms the agent is gone"
            } else {
                "Quit and stop measuring: no agent was found"
            };
            log::info!(Ms = ms, Service = format!("{:?}", report.service).as_str(), Asked = report.asked; "{outcome}");
            Ok(report)
        }
        Err(e) => {
            log::error!(Ms = ms, Error = e.as_str(); "Quit and stop measuring: the agent could not be confirmed gone; the next start brings the service back when it is gone");
            Err(format!("Dyno could not confirm that the agent stopped. {e}"))
        }
    }
}

/// So long Quit waits for the agent to say that it cancelled a benchmark. One that hangs has no answer.
const CANCEL_WAIT: Duration = Duration::from_secs(2);
/// How long the stop waits for a repair of the service that is running.
const REPAIR_END_WAIT: Duration = Duration::from_secs(10);
/// How long one command of the service manager may take during the stop.
const STOP_COMMAND_LIMIT: Duration = Duration::from_secs(10);

/// So long [`stop_all`] may take: the service's work, the end of the service's agent and of one that no service runs, and the commands
/// around them.
pub fn longest_stop() -> Duration {
    REPAIR_END_WAIT + StopTimings::default().gone_wait * 2 + STOP_COMMAND_LIMIT * 5
}

/// What "Quit and stop measuring" does, one step per function, in the order in which [`stop_all`] calls them.
/// [`ThisDyno`] is the real one.
pub trait StopSteps {
    /// The data folder, where the marker is written.
    fn root(&self) -> std::path::PathBuf;
    /// How the service's agent is stopped (`None`: no service runs it), or why that is not known.
    ///
    /// # Errors
    /// The service manager could not be asked.
    fn mechanism(&mut self) -> Result<Option<StopMechanism>, String>;
    /// Ends the repairs and changes of the service that are running and lets no new one start: the agent must not come back after the
    /// stop. `false` when one of them did not end in time.
    fn end_service_work(&mut self) -> bool;
    /// The link starts no agent from now on, and ends the one that it started itself.
    fn quit_link(&mut self);
    /// Stops the agent and looks whether it is gone.
    ///
    /// # Errors
    /// It could not be confirmed, with the next step.
    fn stop_agent(&mut self, service: Result<Option<StopMechanism>, String>) -> Result<StopReport, String>;
}

/// [`StopSteps`] for the running app.
pub struct ThisDyno {
    /// The link to the agent.
    pub link: std::sync::Arc<crate::link::AgentLink>,
    /// The service operations of the app.
    pub ops: std::sync::Arc<crate::service_ops::ServiceOps>,
    /// Start at login, as this system does it.
    pub login: std::sync::Arc<dyn crate::login::LoginSystem>,
}

impl StopSteps for ThisDyno {
    fn root(&self) -> std::path::PathBuf {
        self.link.dirs.root().to_path_buf()
    }
    fn mechanism(&mut self) -> Result<Option<StopMechanism>, String> {
        self.login.service(crate::service_ops::OpCancel::only_to_look()).stop_mechanism()
    }
    fn end_service_work(&mut self) -> bool {
        self.ops.quit();
        self.ops.wait(at_most(REPAIR_END_WAIT))
    }
    fn quit_link(&mut self) {
        self.link.quit();
    }
    fn stop_agent(&mut self, service: Result<Option<StopMechanism>, String>) -> Result<StopReport, String> {
        let mut sys = self.login.system(Some(STOP_COMMAND_LIMIT));
        stop_measuring(
            sys.as_mut(),
            service,
            &mut LiveAgent::new(self.link.dirs.clone()),
            StopTimings {
                gone_wait: at_most(StopTimings::default().gone_wait),
                ..StopTimings::default()
            },
        )
    }
}

/// "Quit and stop measuring", before the program ends. First nothing may start another agent (the running service work ends, then the link),
/// then the service's job and any agent that still answers are stopped and looked at again. It waits for the system, so call it on a thread
/// of its own. Called again after an error it tries the same once more.
///
/// # Errors
/// It is not confirmed that the agent is gone; what the person can do.
pub fn stop_all(steps: &mut dyn StopSteps) -> Result<Left, String> {
    let began = std::time::Instant::now();
    let (mechanism, work_ended) = close(steps, |steps| {
        // Asked only now: the work that has just ended may have started the service or taken it away.
        let mechanism = steps.mechanism();
        log::info!(Service = format!("{mechanism:?}").as_str(); "Quit and stop measuring: begin");
        note_the_stop(&steps.root(), crate::link::ports::now_ms());
        mechanism
    });
    let report = after_the_stop(steps.stop_agent(mechanism), began.elapsed())?;
    Ok(what_is_left(work_ended, report))
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_service::port::Output;
    use paddock_service::testing::FakeSystem;

    const SUPERVISED: ServiceState = ServiceState {
        installed: true,
        supervises: true,
        pending: false,
    };
    const STOPPED_SERVICE: ServiceState = ServiceState {
        installed: true,
        supervises: false,
        pending: false,
    };
    const NONE: ServiceState = ServiceState {
        installed: false,
        supervises: false,
        pending: false,
    };
    const FAST: StopTimings = StopTimings {
        gone_wait: Duration::from_secs(2),
        poll: Duration::from_millis(500),
    };

    #[test]
    fn quit_says_what_happens_to_the_measuring() {
        let says = |service| quit_label(Some(keeps_measuring(service)));
        assert_eq!(says(SUPERVISED), "Quit Dyno (keeps measuring)");
        assert_eq!(
            says(STOPPED_SERVICE),
            "Quit Dyno (stops measuring)",
            "installed but nothing supervises: Quit ends it"
        );
        assert_eq!(says(NONE), "Quit Dyno (stops measuring)");
        assert_eq!(quit_label(None), "Quit Dyno", "not known yet");
        assert_eq!(QUIT_STOP_LABEL, "Quit and stop measuring");
    }

    #[test]
    fn a_stop_on_request_starts_the_service_again_at_the_next_start_but_never_a_second_agent() {
        assert_eq!(resume_after_stop(true, STOPPED_SERVICE), Resume::StartService);
        assert_eq!(
            resume_after_stop(false, STOPPED_SERVICE),
            Resume::Nothing,
            "no marker: the user's own stop is not undone"
        );
        assert_eq!(
            resume_after_stop(true, SUPERVISED),
            Resume::Nothing,
            "a supervising service already runs the agent"
        );
        assert_eq!(
            resume_after_stop(true, NONE),
            Resume::Nothing,
            "no service: the app starts the agent itself"
        );
    }

    #[test]
    fn the_marker_waits_for_the_repair_lock_instead_of_racing_the_repair() {
        let dir = temp();
        std::fs::create_dir_all(&dir).unwrap();
        let held = record(&dir).lock().unwrap();
        // The lock is let go by the writer's own pause: the writer has seen it taken and is about to wait, so it must wait.
        let mut held = Some(held);
        let mut pauses = 0;
        write_marker_with(&dir, 7, || {
            pauses += 1;
            drop(held.take());
        })
        .unwrap();
        assert!(pauses >= 1, "the writer saw the lock taken and waited");
        assert_eq!(peek_marker(&dir), Some(7));
    }

    #[test]
    fn the_marker_is_peeked_at_and_removed_only_when_asked() {
        let dir = paddock_testkit::canonical_tempdir();
        assert_eq!(peek_marker(&dir), None);
        write_marker(&dir, 1234).unwrap();
        assert_eq!(peek_marker(&dir), Some(1234));
        assert_eq!(peek_marker(&dir), Some(1234), "peeking removes nothing");
        clear_marker(&dir);
        assert_eq!(peek_marker(&dir), None);
    }

    #[test]
    fn a_stop_is_confirmed_only_when_the_process_is_proven_gone() {
        use paddock_proc::Presence::{Gone, Running, Unknown};
        assert!(confirmed_gone(Gone));
        assert!(!confirmed_gone(Running));
        assert!(
            !confirmed_gone(Unknown),
            "an unreadable process table is not a confirmed stop (ER-33)"
        );
    }

    struct Direct {
        there: bool,
        leaves: bool,
        asked: u32,
        polls: u32,
    }

    impl DirectAgent for Direct {
        fn ask_to_exit(&mut self) -> Result<bool, String> {
            self.asked += 1;
            Ok(self.there)
        }
        fn gone(&mut self) -> Result<bool, String> {
            self.polls += 1;
            Ok(self.leaves)
        }
    }

    fn launchd_that(drops: bool) -> (FakeSystem, StopMechanism) {
        let sys = FakeSystem::new();
        let up = std::sync::Arc::new(std::sync::Mutex::new(true));
        let (a, b) = (up.clone(), up);
        sys.on("/bin/launchctl print", move |_, _| {
            Ok(if *a.lock().unwrap() {
                Output::ok("state = running\n")
            } else {
                Output::code(113)
            })
        });
        sys.on("/bin/launchctl bootout", move |_, _| {
            *b.lock().unwrap() = !drops;
            Ok(Output::code(0))
        });
        (
            sys,
            StopMechanism::Launchd {
                target: "gui/501/net.decryptology.paddock.dyno.agent".into(),
            },
        )
    }

    #[test]
    fn macos_stops_the_job_through_launchd_and_waits_for_the_agent_to_leave() {
        let (sys, m) = launchd_that(true);
        let mut direct = Direct {
            there: true,
            leaves: true,
            asked: 0,
            polls: 0,
        };
        let r = stop_measuring(&mut sys.clone(), Ok(Some(m)), &mut direct, FAST).unwrap();
        assert_eq!(
            r,
            StopReport {
                service: Some(Stopped::Stopped),
                asked: true
            }
        );
        assert!(sys
            .commands()
            .contains(&"/bin/launchctl bootout gui/501/net.decryptology.paddock.dyno.agent".to_string()));
    }

    #[test]
    fn linux_stops_the_user_unit_and_never_disables_it() {
        let sys = FakeSystem::new();
        let up = std::sync::Arc::new(std::sync::Mutex::new(true));
        let (a, b) = (up.clone(), up);
        sys.on("systemctl --user is-active", move |_, _| {
            Ok(Output::ok(if *a.lock().unwrap() { "active\n" } else { "inactive\n" }))
        });
        sys.on("systemctl --user stop", move |_, _| {
            *b.lock().unwrap() = false;
            Ok(Output::code(0))
        });
        let m = StopMechanism::SystemdUser {
            unit: "paddock-dyno-agent.service".into(),
        };
        let mut direct = Direct {
            there: false,
            leaves: true,
            asked: 0,
            polls: 0,
        };
        let r = stop_measuring(&mut sys.clone(), Ok(Some(m)), &mut direct, FAST).unwrap();
        assert_eq!(r.service, Some(Stopped::Stopped));
        assert!(sys.commands().iter().all(|c| !c.contains("disable")));
    }

    #[test]
    fn windows_has_no_service_job_so_the_agent_itself_is_asked_and_read_back() {
        let mut direct = Direct {
            there: true,
            leaves: true,
            asked: 0,
            polls: 0,
        };
        let r = stop_measuring(&mut FakeSystem::new(), Ok(None), &mut direct, FAST).unwrap();
        assert_eq!(
            r,
            StopReport {
                service: None,
                asked: true
            }
        );
        assert_eq!((direct.asked, direct.polls), (1, 1));
    }

    #[test]
    fn a_service_that_could_not_be_asked_about_is_never_a_finished_stop() {
        let mut direct = Direct {
            there: true,
            leaves: true,
            asked: 0,
            polls: 0,
        };
        let not_known = "It could not be found out whether the agent runs (systemctl did not finish in time). Run it.";
        let e = stop_measuring(&mut FakeSystem::new(), Err(not_known.into()), &mut direct, FAST).unwrap_err();
        assert_eq!(e, not_known);
        assert_eq!(direct.asked, 1, "the agent is asked to exit all the same");
    }

    #[test]
    fn a_failed_read_back_is_an_error_with_the_next_step_not_a_success() {
        // the service job stays after bootout
        let (sys, m) = launchd_that(false);
        let e = stop_measuring(
            &mut sys.clone(),
            Ok(Some(m)),
            &mut Direct {
                there: false,
                leaves: true,
                asked: 0,
                polls: 0,
            },
            FAST,
        )
        .unwrap_err();
        assert!(e.contains("still reports the agent") && e.contains("launchctl bootout"), "{e}");
        // the agent answers after it was asked to exit
        let e = stop_measuring(
            &mut FakeSystem::new(),
            Ok(None),
            &mut Direct {
                there: true,
                leaves: false,
                asked: 0,
                polls: 0,
            },
            FAST,
        )
        .unwrap_err();
        assert!(e.contains("still answers") && e.contains("Activity Monitor"), "{e}");
    }

    #[test]
    fn nothing_running_is_a_quiet_success_and_an_unreachable_agent_is_reported() {
        let r = stop_measuring(
            &mut FakeSystem::new(),
            Ok(None),
            &mut Direct {
                there: false,
                leaves: false,
                asked: 0,
                polls: 0,
            },
            FAST,
        )
        .unwrap();
        assert_eq!(
            r,
            StopReport {
                service: None,
                asked: false
            }
        );
        struct Broken;
        impl DirectAgent for Broken {
            fn ask_to_exit(&mut self) -> Result<bool, String> {
                Err("The agent did not answer.".into())
            }
            fn gone(&mut self) -> Result<bool, String> {
                Ok(true)
            }
        }
        assert!(stop_measuring(&mut FakeSystem::new(), Ok(None), &mut Broken, FAST).is_err());
    }

    /// A fake service that records what the start asks of it.
    #[derive(Default)]
    struct Svc {
        resumed: u32,
        fail: bool,
    }

    impl paddock_service::login::LoginService for Svc {
        fn install(&mut self) -> Result<(), String> {
            Ok(())
        }
        fn uninstall(&mut self) -> Result<(), String> {
            Ok(())
        }
    }

    impl crate::login::AgentService for Svc {
        fn repair(&mut self, _: crate::login::AnswerFn) -> Result<bool, String> {
            Ok(false)
        }
        fn resume(&mut self) -> Result<bool, String> {
            self.resumed += 1;
            if self.fail {
                Err("launchd refused".into())
            } else {
                Ok(true)
            }
        }
    }

    fn temp() -> paddock_testkit::CanonicalTempDir {
        paddock_testkit::canonical_tempdir()
    }

    #[test]
    fn opening_dyno_after_a_stop_on_request_starts_the_service_again_once() {
        let dir = temp();
        write_marker(&dir, 5).unwrap();
        let mut svc = Svc::default();
        assert_eq!(
            resume_at_start(&dir, &|| Ok(STOPPED_SERVICE), Ok(()), &mut svc),
            StartOutcome::Resumed(Ok(true))
        );
        assert_eq!(svc.resumed, 1);
        assert_eq!(
            resume_at_start(&dir, &|| Ok(STOPPED_SERVICE), Ok(()), &mut svc),
            StartOutcome::NoMarker,
            "the marker is read once"
        );
        assert_eq!(svc.resumed, 1);
    }

    #[test]
    fn a_stop_that_could_not_be_confirmed_keeps_the_marker_and_the_next_start_brings_the_service_back() {
        let dir = temp();
        // The agent is gone; only the service could not be asked.
        let mut gone = Direct {
            there: true,
            leaves: true,
            asked: 0,
            polls: 0,
        };
        note_the_stop(&dir, 5);
        let stopped = stop_measuring(
            &mut FakeSystem::new(),
            Err("systemctl did not finish in time".into()),
            &mut gone,
            FAST,
        );
        let message = after_the_stop(stopped, Duration::ZERO).unwrap_err();
        assert_eq!(peek_marker(&dir), Some(5));
        assert!(
            message.contains("could not confirm") && message.contains("did not finish in time"),
            "{message}"
        );
        // Nobody can say at the next start either: nothing is decided and the marker stays.
        let mut svc = Svc::default();
        let not_known = || Err("systemctl did not finish in time".to_string());
        assert_eq!(
            resume_at_start(&dir, &not_known, Ok(()), &mut svc),
            StartOutcome::Resumed(Err("systemctl did not finish in time".into()))
        );
        assert_eq!((svc.resumed, peek_marker(&dir)), (0, Some(5)));
        assert_eq!(
            resume_at_start(&dir, &|| Ok(STOPPED_SERVICE), Ok(()), &mut svc),
            StartOutcome::Resumed(Ok(true))
        );
        // An agent that ran on: its service is seen at work, and the marker goes.
        write_marker(&dir, 6).unwrap();
        resume_at_start(&dir, &|| Ok(SUPERVISED), Ok(()), &mut svc);
        assert_eq!((svc.resumed, peek_marker(&dir)), (1, None));
    }

    #[test]
    fn a_refused_location_starts_nothing_and_keeps_the_stop_marker_for_the_right_place() {
        let dir = temp();
        write_marker(&dir, 5).unwrap();
        let mut svc = Svc::default();
        let from_a_disk_image = || Err("move Dyno to Applications".to_string());
        assert_eq!(
            resume_at_start(&dir, &|| Ok(STOPPED_SERVICE), from_a_disk_image(), &mut svc),
            StartOutcome::Resumed(Err("move Dyno to Applications".into()))
        );
        assert_eq!(svc.resumed, 0);
        assert_eq!(
            resume_at_start(&dir, &|| Ok(STOPPED_SERVICE), Ok(()), &mut svc),
            StartOutcome::Resumed(Ok(true)),
            "the next start from a good place still resumes"
        );
    }

    #[test]
    fn a_refused_location_keeps_the_marker_whatever_the_service_looks_like() {
        // From a disk image macOS has no record of the item, so nothing looks installed (`NONE`): the marker was lost here
        // when it was taken before the location was looked at.
        for state in [NONE, STOPPED_SERVICE, SUPERVISED] {
            let dir = temp();
            write_marker(&dir, 5).unwrap();
            let mut svc = Svc::default();
            let out = resume_at_start(&dir, &|| Ok(state), Err("move Dyno to Applications".to_string()), &mut svc);
            assert_eq!(out, StartOutcome::Resumed(Err("move Dyno to Applications".into())));
            assert_eq!(peek_marker(&dir), Some(5), "{state:?}");
            assert_eq!(svc.resumed, 0);
        }
    }

    #[test]
    fn a_resume_that_failed_keeps_the_marker_and_one_that_was_done_clears_it() {
        let dir = temp();
        write_marker(&dir, 5).unwrap();
        let mut failing = Svc {
            fail: true,
            ..Svc::default()
        };
        resume_at_start(&dir, &|| Ok(STOPPED_SERVICE), Ok(()), &mut failing);
        assert_eq!(peek_marker(&dir), Some(5), "tried again at the next start");
        let mut svc = Svc::default();
        resume_at_start(&dir, &|| Ok(STOPPED_SERVICE), Ok(()), &mut svc);
        assert_eq!(peek_marker(&dir), None);
    }

    #[test]
    fn a_service_that_cannot_start_is_reported_and_the_app_starts_its_own_agent_as_before() {
        let dir = temp();
        write_marker(&dir, 5).unwrap();
        let mut svc = Svc {
            fail: true,
            ..Svc::default()
        };
        assert_eq!(
            resume_at_start(&dir, &|| Ok(STOPPED_SERVICE), Ok(()), &mut svc),
            StartOutcome::Resumed(Err("launchd refused".into()))
        );
    }

    #[test]
    fn no_second_agent_is_started_beside_a_supervising_service_or_without_a_marker() {
        let dir = temp();
        write_marker(&dir, 5).unwrap();
        let mut svc = Svc::default();
        assert_eq!(
            resume_at_start(&dir, &|| Ok(SUPERVISED), Ok(()), &mut svc),
            StartOutcome::StoppedOnRequest
        );
        assert_eq!(
            resume_at_start(&dir, &|| Ok(STOPPED_SERVICE), Ok(()), &mut svc),
            StartOutcome::NoMarker
        );
        write_marker(&dir, 6).unwrap();
        assert_eq!(
            resume_at_start(&dir, &|| Ok(NONE), Ok(()), &mut svc),
            StartOutcome::StoppedOnRequest
        );
        assert_eq!(svc.resumed, 0, "the service was never started in these three");
    }

    #[test]
    fn the_live_agent_is_nothing_to_stop_when_no_discovery_file_exists() {
        let dir = temp();
        let mut live = LiveAgent::new(dyno_agent::paths::Dirs::at(dir.path()));
        assert_eq!(live.ask_to_exit(), Ok(false));
        assert_eq!(live.gone(), Ok(true));
    }

    fn write_discovery(dirs: &dyno_agent::paths::Dirs, pid: u32, started: i64) {
        let d = dyno_agent::discovery::Discovery {
            endpoint: "dyno-test-none".into(),
            token: "00".repeat(32),
            pid,
            started,
            version: "0".into(),
            protocol: 0,
            build: String::new(),
        };
        std::fs::create_dir_all(dirs.root()).unwrap();
        d.write(&dirs.discovery()).unwrap();
    }

    #[test]
    fn a_live_agent_that_does_not_answer_is_an_error_not_gone_and_a_stale_file_is_nothing_to_stop() {
        let dir = temp();
        let dirs = dyno_agent::paths::Dirs::at(dir.path());
        // this very process, written now (so it started before): alive, but nothing listens on the endpoint
        // clock: data — the time a file names
        let now = i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis(),
        )
        .unwrap();
        write_discovery(&dirs, std::process::id(), now);
        let mut live = LiveAgent::new(dirs.clone());
        let e = live.ask_to_exit().unwrap_err();
        assert!(e.contains("is running but does not answer"), "{e}");
        // a file written long before its holder started (a handed-on pid) is stale
        write_discovery(&dirs, std::process::id(), 1_000);
        assert_eq!(LiveAgent::new(dirs).ask_to_exit(), Ok(false));
    }

    /// A process that stands for the agent. It outlives every test, and it ends with the value.
    fn long_process() -> paddock_testkit::process::TestChild {
        #[cfg(unix)]
        let (program, args) = ("sleep", &["1200"][..]);
        #[cfg(windows)]
        let (program, args) = ("ping", &["-n", "1200", "127.0.0.1"][..]);
        paddock_testkit::TestCommand::new(program)
            .args(args)
            .spawn()
            .expect("a test process")
    }

    #[test]
    fn gone_is_the_process_by_identity_not_the_discovery_file() {
        let dir = temp();
        let dirs = dyno_agent::paths::Dirs::at(dir.path());
        let mut child = long_process();
        // clock: data — the time a file names
        let now = i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis(),
        )
        .unwrap();
        // the file stays in place for the whole test, as a crashed or slow agent leaves it
        write_discovery(&dirs, child.id(), now);
        let mut live = LiveAgent::new(dirs.clone());
        live.target = paddock_proc::ProcessId::of(child.id());
        assert!(live.target.is_some());
        assert_eq!(live.gone(), Ok(false), "the process runs, whatever the file says");
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(dirs.discovery().exists());
        assert_eq!(live.gone(), Ok(true), "the process ended although the file is still there");
    }

    #[test]
    fn a_held_lock_with_no_usable_discovery_file_is_an_error_and_a_free_lock_is_none_found() {
        let dir = temp();
        let dirs = dyno_agent::paths::Dirs::at(dir.path());
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(
            LiveAgent::new(dirs.clone()).with_wait(paddock_testkit::HANG_GUARD).ask_to_exit(),
            Ok(false),
            "nothing holds the lock: none found"
        );
        let _agent = dyno_agent::instance::InstanceLock::acquire(&dirs).expect("the test takes the lock like an agent");
        let e = LiveAgent::new(dirs.clone())
            // clock: expires — nobody lets go of the data folder
            .with_wait(Duration::from_millis(100))
            .ask_to_exit()
            .unwrap_err();
        assert!(e.contains("holds this data folder") && e.contains("Activity Monitor"), "{e}");
        std::fs::write(dirs.discovery(), "not json").unwrap();
        assert!(
            LiveAgent::new(dirs.clone())
                // clock: expires — nobody lets go of the data folder
                .with_wait(Duration::from_millis(100))
                .ask_to_exit()
                .is_err(),
            "an unreadable file is no reason to call it gone"
        );
        let mut live = LiveAgent::new(dirs);
        assert_eq!(live.gone(), Ok(false), "without a target the held lock says it runs");
        drop(_agent);
        assert_eq!(live.gone(), Ok(true));
    }

    #[test]
    fn an_agent_that_is_already_exiting_is_waited_for_before_the_hidden_agent_error() {
        let dir = temp();
        let dirs = dyno_agent::paths::Dirs::at(dir.path());
        std::fs::create_dir_all(&dir).unwrap();
        // the agent removed its discovery file and still holds the lock for a moment (the lock is released in the app's pause)
        let held = dyno_agent::instance::InstanceLock::acquire(&dirs).unwrap();
        // the agent lets go in the app's own pause: the app has seen the lock held and is waiting for it
        let pauses = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (counted, held) = (pauses.clone(), std::sync::Mutex::new(Some(held)));
        let mut live = LiveAgent::new(dirs.clone())
            .with_wait(paddock_testkit::HANG_GUARD)
            .with_pause(move || {
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                drop(held.lock().unwrap().take());
            });
        assert_eq!(live.ask_to_exit(), Ok(false), "it left while waited for: none found");
        assert!(
            pauses.load(std::sync::atomic::Ordering::SeqCst) >= 1,
            "the held lock was waited on before the answer"
        );
        // one that stays is the error
        let _stays = dyno_agent::instance::InstanceLock::acquire(&dirs).unwrap();
        let e = LiveAgent::new(dirs.clone())
            // clock: expires — nobody lets go of the data folder
            .with_wait(Duration::from_millis(300))
            .ask_to_exit()
            .unwrap_err();
        assert!(e.contains("holds this data folder"), "{e}");
    }

    #[test]
    fn a_lock_that_cannot_be_looked_at_is_not_taken_for_free() {
        let dir = temp();
        std::fs::create_dir_all(&dir).unwrap();
        let blocker = dir.join("data");
        std::fs::write(&blocker, "a file where the data folder should be").unwrap();
        let e = LiveAgent::new(dyno_agent::paths::Dirs::at(&blocker)).ask_to_exit().unwrap_err();
        assert!(e.contains("could not be looked at"), "{e}");
        let e = LeftAgent(LiveAgent::new(dyno_agent::paths::Dirs::at(&blocker))).gone().unwrap_err();
        assert!(e.contains("could not be looked at"), "{e}");
    }

    /// Steps that write down what was asked of them, and whether the marker was there by then.
    struct Scripted {
        root: std::path::PathBuf,
        did: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        ends_in_time: bool,
        answer: Result<StopReport, String>,
    }

    impl Scripted {
        fn note(&self, what: &str) {
            let marker = if peek_marker(&self.root).is_some() { "marker" } else { "no marker" };
            self.did.lock().unwrap().push(format!("{what} ({marker})"));
        }
    }

    impl StopSteps for Scripted {
        fn root(&self) -> std::path::PathBuf {
            self.root.clone()
        }
        fn mechanism(&mut self) -> Result<Option<StopMechanism>, String> {
            self.note("how the service stops");
            Err("asked".into())
        }
        fn end_service_work(&mut self) -> bool {
            self.note("end service work");
            self.ends_in_time
        }
        fn quit_link(&mut self) {
            self.note("quit link");
        }
        fn stop_agent(&mut self, service: Result<Option<StopMechanism>, String>) -> Result<StopReport, String> {
            self.note(&format!("stop agent, service {service:?}"));
            self.answer.clone()
        }
    }

    /// One whole stop over [`Scripted`]; the answer is everything that happened, in order, the message among it.
    fn whole_stop(ends_in_time: bool, answer: Result<StopReport, String>) -> Vec<String> {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let did = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut steps = Scripted {
            root: tmp.path().join("data"),
            did: did.clone(),
            ends_in_time,
            answer,
        };
        let ended = stop_all(&mut steps);
        let mut did = did.lock().unwrap().clone();
        did.extend(ended.err().map(|m| format!("tell {m}")));
        did
    }

    const STOPPED: StopReport = StopReport {
        service: None,
        asked: true,
    };

    const IN_ORDER: [&str; 4] = [
        "end service work (no marker)",
        "how the service stops (no marker)",
        "quit link (marker)",
        "stop agent, service Err(\"asked\") (marker)",
    ];

    #[test]
    fn the_whole_stop_ends_what_could_start_an_agent_then_writes_the_marker_and_then_stops() {
        assert_eq!(whole_stop(true, Ok(STOPPED)), IN_ORDER, "and there is nothing to tell");
    }

    #[test]
    fn a_stop_that_is_not_confirmed_says_why_and_a_repair_that_goes_on_holds_nothing_up() {
        let not_confirmed = whole_stop(true, Err("End paddock-dyno-agent yourself.".into()));
        assert_eq!(not_confirmed[..4], IN_ORDER);
        assert_eq!(
            not_confirmed[4],
            "tell Dyno could not confirm that the agent stopped. End paddock-dyno-agent yourself."
        );
        assert_eq!(
            whole_stop(false, Ok(STOPPED)),
            IN_ORDER,
            "a repair that does not end holds nothing up"
        );
        let proof = |ended| paddock_desktop::windows::Ended::from(what_is_left(ended, STOPPED));
        assert_eq!(proof(true), paddock_desktop::windows::Ended::Everything);
        assert_eq!(
            proof(false),
            paddock_desktop::windows::Ended::SomethingRunsOn,
            "but it may start an agent again, so no update is installed"
        );
    }

    /// The real steps: Quit refuses new service work and waits for what runs, and the link ends the agent that this app started.
    #[test]
    fn the_real_steps_end_the_service_work_the_link_and_the_agent() {
        let rig = crate::testrig::connected();
        let ops = std::sync::Arc::new(crate::service_ops::ServiceOps::default());
        let mut steps = ThisDyno {
            link: rig.link.clone(),
            ops: ops.clone(),
            login: std::sync::Arc::new(crate::testrig::FakeLogin::new(rig.dir())),
        };
        assert_eq!(steps.root(), rig.link.dirs.root());
        assert_eq!(steps.mechanism(), Ok(None), "the fake's service has no job");
        let running = ops.begin().unwrap();
        let cancel = running.cancel();
        let works = std::thread::spawn(move || {
            paddock_testkit::wait::wait_until("the work is cancelled", || cancel.is_cancelled());
            drop(running);
        });
        assert!(steps.end_service_work());
        works.join().unwrap();
        assert!(ops.begin().is_none(), "no new work begins");
        steps.quit_link();
        assert!(!rig.link.connected() && !rig.agent_runs());
        let nobody = StopReport {
            service: None,
            asked: false,
        };
        assert_eq!(steps.stop_agent(Ok(None)), Ok(nobody));
        assert_eq!(
            steps.stop_agent(Err("not known".into())),
            Err("not known".into()),
            "the service's answer counts"
        );
    }

    /// An agent in the folder of `rig` that the app didn't start: one that a crash of the app left behind.
    fn with_a_left_agent(login: &crate::testrig::FakeLogin, dir: &Path) -> (std::sync::Arc<crate::link::AgentLink>, dyno_agent::Running) {
        let link = crate::testrig::idle_link(dir);
        let fake = dyno_platform::fake::Fake::new();
        let left = dyno_agent::Running::start(link.dirs.clone(), fake.platform(), Box::new(fake.clone()), Box::new(|_| Ok(()))).unwrap();
        link.set_service_probe(crate::login::LoginSystem::probe(login));
        link.spawn().unwrap();
        paddock_testkit::wait::wait_until("the link is connected", || link.connected());
        assert!(!link.started_by_this_app());
        (link, left)
    }

    fn steps(link: std::sync::Arc<crate::link::AgentLink>, login: crate::testrig::FakeLogin) -> ThisDyno {
        ThisDyno {
            link,
            ops: std::sync::Arc::default(),
            login: std::sync::Arc::new(login),
        }
    }

    /// Else the service is registered behind the person's back, and its agent measures on.
    #[test]
    fn a_plain_quit_ends_a_registration_that_runs_and_lets_no_new_one_begin() {
        let rig = crate::testrig::connected();
        let mut login = crate::testrig::FakeLogin::new(rig.dir());
        let over = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        login.step = Some(over.clone());
        let (log, mut steps) = (login.log.clone(), steps(rig.link.clone(), login.clone()));
        let ops = steps.ops.clone();
        // The way of the program's start.
        crate::testrig::at_login(rig.link.dirs.root());
        let (link, its) = (rig.link.clone(), ops.clone());
        let registers = std::thread::spawn(move || crate::agent_start::before_the_first_agent(&its, &link, &login));
        paddock_testkit::wait::wait_until("the service is being registered", || {
            crate::testrig::noted(&log).iter().any(|l| l == "first-run service install")
        });
        let quits = std::thread::spawn(move || quit_plainly(&mut steps, StopTimings::default()));
        paddock_testkit::wait::wait_until("Quit waits for it, and the agent is there", || {
            (ops.known() == 0 && rig.link.connected()) || quits.is_finished()
        });
        assert!(!quits.is_finished(), "Quit went on while the system registers the service");
        assert!(ops.begin().is_none());
        over.store(true, std::sync::atomic::Ordering::SeqCst);
        registers.join().unwrap();
        assert_eq!(quits.join().unwrap(), Ok(Left::Nothing(AllGone(()))));
        assert!(!rig.agent_runs());
    }

    #[test]
    fn an_agent_left_by_a_crash_ends_with_the_next_quit() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let login = crate::testrig::FakeLogin::new(tmp.path());
        let (link, left) = with_a_left_agent(&login, tmp.path());
        // As the agent's program does it: asked to exit, it ends and frees the folder.
        let ends = std::thread::spawn(move || {
            paddock_testkit::wait::wait_until("the agent is asked to exit", || left.stopped());
            left.stop();
        });
        assert_eq!(
            quit_plainly(&mut steps(link, login), StopTimings::default()),
            Ok(Left::Nothing(AllGone(())))
        );
        ends.join().unwrap();
    }

    #[test]
    fn an_agent_of_the_service_or_of_somebody_not_known_stays_after_quit() {
        for known in [true, false] {
            let tmp = paddock_testkit::private_tempdir().unwrap();
            let login = crate::testrig::FakeLogin::new(tmp.path()).with_state(true, true);
            if !known {
                *login.state.lock().unwrap() = Err("launchd does not answer".into());
            }
            let (link, left) = with_a_left_agent(&login, tmp.path());
            let said = quit_plainly(&mut steps(link, login), StopTimings::default());
            assert_eq!(said.is_ok(), known, "{said:?}");
            assert_eq!(said.ok(), known.then_some(Left::TheService));
            assert!(!left.stopped());
            left.stop();
        }
    }

    /// Starts a benchmark that ends only when somebody cancels it.
    fn measures(link: &crate::link::AgentLink) {
        use dyno_core::protocol::{Reply, Request};
        let start = Request::StartBenchmark {
            kinds: vec![dyno_core::bench::BenchKind::Cpu],
            label: "Made-up".into(),
            group: None,
            phase: None,
            disk_mib: None,
            allow_battery: true,
            disk_volumes: Vec::new(),
            allow_network_drives: false,
            disk_folders: Vec::new(),
            gpu_adapter: None,
            sustained_minutes: None,
            sustained_write_gib: None,
        };
        link.call(start).unwrap();
        paddock_testkit::wait::wait_until(
            "it measures",
            || matches!(link.call(Request::Benchmarks), Ok(Reply::Benchmarks(o)) if o.running.is_some()),
        );
    }

    /// The agent of a service stays after Quit, and its benchmark must not.
    #[test]
    fn a_quit_ends_a_benchmark_that_the_service_would_go_on_with() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let login = crate::testrig::FakeLogin::new(tmp.path()).with_state(true, true);
        let (link, left) = with_a_left_agent(&login, tmp.path());
        left.shared.bench.measure_with(crate::testrig::Measures::until_stopped());
        measures(&link);
        assert_eq!(quit_plainly(&mut steps(link, login), StopTimings::default()), Ok(Left::TheService));
        assert!(!left.stopped());
        paddock_testkit::wait::wait_until("the benchmark has ended", || left.shared.bench.overview().running.is_none());
        left.stop();
    }

    #[test]
    fn a_quit_ends_a_benchmark_with_its_agent() {
        let rig = crate::testrig::connected();
        rig.agent.bench_with(crate::testrig::Measures::until_stopped());
        measures(&rig.link);
        let login = crate::testrig::FakeLogin::new(rig.dir());
        let quits = quit_plainly(&mut steps(rig.link.clone(), login), StopTimings::default());
        assert_eq!(quits, Ok(Left::Nothing(AllGone(()))));
        assert!(!rig.agent_runs());
    }
}
