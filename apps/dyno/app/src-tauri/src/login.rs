//! Starting at login: the one Settings switch `launchAtLogin` means "Dyno opens at login (in the tray) and the agent
//! keeps measuring while the window is closed" (ADR 0010). Two registrations back it:
//!
//! - the app itself: `SMAppService.mainApp` on macOS (one row in Login Items, nothing under `~/Library/LaunchAgents`;
//!   started at login, it hides in the tray because macOS says so, [`paddock_service::apple_event::open_event`]) and
//!   an XDG autostart file with `--hidden` on Linux and the per-user `Run` value on Windows ([`paddock_service::login::UserRunEntry`], [`paddock_service::login::XdgAutostart`]);
//! - the agent as a per-user service: `SMAppService` on macOS (the plist inside the bundle), a systemd user unit on
//!   Linux and the per-user `Run` entry on Windows (`dyno_agent::service`).
//!
//! The OS parts sit behind two small traits so the orchestration is unit-tested with fakes. On macOS the agent service is
//! `paddock_service::Manager` over `SMAppService` (registration, the re-registration after an update, stop and resume are
//! the shared crate's, tested there over fakes); this file only wires it to Dyno's names. Nothing in the tests touches a
//! real launch agent, unit or registry key.

use crate::link::ServiceState;
use dyno_core::names::{self, LOGIN};
use std::path::PathBuf;

/// Whether the agent answers now, asked from another thread.
pub type AnswerFn = std::sync::Arc<dyn Fn() -> bool + Send + Sync>;

/// The agent as a per-user background service. Registering and removing it are the shared
/// [`paddock_service::login::LoginService`].
pub trait AgentService: paddock_service::login::LoginService + Send {
    /// What the OS says about it now ([`ServiceState`]); the default is an OS where no service runs the agent.
    ///
    /// # Errors
    /// The OS could not be asked, so whether a service runs the agent is not known; the text says why.
    fn state(&mut self) -> Result<ServiceState, String> {
        Ok(ServiceState::default())
    }
    /// Registers it again when the OS cannot start what is registered, and on macOS once after every version change
    /// (an update). `agent_answers` asks whether the agent answers now. Returns whether it registered again.
    fn repair(&mut self, agent_answers: AnswerFn) -> Result<bool, String>;
    /// The service job a stop can name (launchd job, systemd user unit), when the OS supervises the agent now; `None` where
    /// there is none to stop (Windows, or nothing supervises). Quit and stop measuring stops it without removing the registration.
    ///
    /// # Errors
    /// The OS could not be asked, so whether it supervises the agent is not known; the text says why and what to do.
    fn stop_mechanism(&mut self) -> Result<Option<paddock_service::stop::StopMechanism>, String> {
        Ok(None)
    }
    /// Starts the service again after it was stopped on request (the next start). Returns whether it started something.
    fn resume(&mut self) -> Result<bool, String> {
        Ok(false)
    }

    /// The same after an update has replaced Dyno's files, asked by the Dyno of before. True only when the service runs.
    fn resume_replaced(&mut self) -> Result<bool, String> {
        self.resume()
    }
}

/// What the shared service manager says, in the link's words. A manager whose system says nothing about the job reads as "does not
/// supervise", and then Quit would end the agent of a service. So the job is asked about once more, as before a stop, where the unknown is kept.
///
/// # Errors
/// Whether a service is installed, or runs the agent, is not known, and why.
#[cfg(any(unix, test))]
fn state_of(manager: &mut paddock_service::Manager) -> Result<ServiceState, String> {
    let installed = manager.installed()?;
    let mut supervises = manager.supervises();
    if installed && !supervises {
        let job = manager.stop_mechanism().map_err(|why| {
            // Its text tells how to stop the service, and nobody wants that here.
            log::debug!(Error = why.0.as_str(); "The job of the agent service could not be asked about");
            "The system did not say whether the service runs.".to_string()
        })?;
        // It answers now. It may have been silent a moment ago. Silent, one answer and silent again still reads as "does not supervise": that
        // needs two failures around a good answer.
        supervises = job.is_some() && manager.supervises();
    }
    Ok(ServiceState {
        installed,
        supervises,
        pending: manager.pending(),
    })
}

/// Tells the link whether a service is installed now. When that is not known, the link keeps what it knew, and the log says so.
pub fn tell_link(link: &crate::link::AgentLink, service: &mut dyn AgentService) {
    match service.state() {
        Ok(state) => link.set_service_installed(state.installed),
        Err(why) => log::warn!("It is not known whether the agent service is installed ({why}); Dyno goes on with what it knew before"),
    }
}

pub use paddock_service::login::Autostart;

/// The words of the message [`apply_launch_at_login`] returns.
fn words() -> paddock_service::login::LoginWords {
    paddock_service::login::LoginWords {
        saved: "Your settings are saved".into(),
        service: "the background agent".into(),
        app: names::NAME.into(),
    }
}

/// Applies the `launchAtLogin` setting to both registrations ([`paddock_service::login::apply_launch_at_login_with`]). Each
/// is attempted even if the other fails; the message names what did not work and what to do.
///
/// Turning it on from a place that will not exist after the next login (`location`, [`current_location`]) registers neither
/// and says where to move Dyno; turning it off always runs.
pub fn apply_launch_at_login(
    on: bool,
    location: Result<(), String>,
    service: &mut dyn AgentService,
    autostart: &mut dyn Autostart,
) -> Result<(), String> {
    paddock_service::login::apply_launch_at_login_with(on, location, Some(service), autostart, &words())
}

pub use paddock_service::login::FirstRun;

/// The app's own login item on every OS ([`paddock_service::login::AppItem::for_this_os`]): the XDG file and the `Run` value
/// keep the name the plugin used (the app name), so an upgrade rewrites them instead of adding a second entry; a login start
/// passes `--hidden` (Linux and Windows; macOS says so in the open event instead).
pub const APP_ITEM: paddock_service::login::AppItem<'static> = paddock_service::login::AppItem {
    name: names::NAME,
    file_stem: names::NAME,
    run_value: LOGIN.window_value,
    args: &[paddock_window::launch::HIDDEN_FLAG],
};

/// The marker's file name inside the user's own app data folder.
pub const FIRST_RUN_MARKER: &str = "login-default-applied";

/// Where the settings say "start at login" and nothing was registered yet, the first run registers it once, without Settings being opened
/// ([`paddock_service::login::apply_first_run_with`] with Dyno's words and its agent service).
pub fn apply_first_run(
    marker: &paddock_service::login::FirstRunMarker,
    sys: &mut dyn paddock_service::System,
    wanted: bool,
    location: Result<(), String>,
    service: &mut dyn AgentService,
    autostart: &mut dyn Autostart,
) -> Result<FirstRun, String> {
    paddock_service::login::apply_first_run_with(marker, sys, wanted, location, Some(service), autostart, &words())
}

/// Whether the first run registers start at login, read from the settings file the app already has before any agent runs: a
/// missing file is a fresh install, where it is off.
pub fn first_run_wanted(settings_file: &std::path::Path) -> bool {
    let (settings, warning) = dyno_agent::files::load(settings_file, dyno_core::settings::parse);
    if let Some(w) = warning {
        // ER-27: a damaged settings file decides this by its defaults; the log says so.
        log::warn!(Warning = w.as_str(); "First run: the settings file was not read cleanly; start at login follows what could be read");
    }
    settings.unwrap_or_default().launch_at_login
}

/// One change: the job it registers, the work it does and the operation that Quit waits for.
type Change = (
    Box<dyn FnOnce() -> paddock_jobs::JobContext + Send>,
    Box<dyn FnOnce(&crate::service_ops::OpCancel) -> Result<(), String> + Send>,
    crate::service_ops::Operation,
);

/// Whoever asked how the last change ends.
type Asker = std::sync::mpsc::Sender<Result<(), String>>;

/// Applying the Start-at-login switch takes seconds (a registration can wait for the lock another registration holds, and each
/// cycle waits for the OS), so the save returns at once and one worker does it (ER-17); it reports as a job, which the shell's
/// Jobs view and notices already show (`paddock://jobs`). A change made while one runs is not dropped: it waits its turn, and a
/// newer waiting change replaces an older one (only the final state of the switch matters).
#[derive(Default)]
pub struct SwitchWorker {
    busy: std::sync::Arc<std::sync::atomic::AtomicBool>,
    cancel: std::sync::Arc<std::sync::Mutex<Option<crate::service_ops::OpCancel>>>,
    /// The change that waits for the running one. It is taken, and `busy` cleared when there is none, under this one lock, so a
    /// change made at that moment is never left waiting.
    queued: std::sync::Arc<std::sync::Mutex<Option<Change>>>,
    /// Who waits for the last change to end.
    waiting: std::sync::Arc<std::sync::Mutex<Vec<Asker>>>,
}

impl SwitchWorker {
    /// How the last change ends, told once when nothing runs or waits any more. Ask before the change is made.
    pub fn outcome(&self) -> std::sync::mpsc::Receiver<Result<(), String>> {
        let (tell, told) = std::sync::mpsc::channel();
        self.waiting.lock().unwrap_or_else(|p| p.into_inner()).push(tell);
        told
    }

    /// Whether a change runs or waits.
    pub fn busy(&self) -> bool {
        self.busy.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Asks the running change to stop at its next step (the registration, a lock wait or the wait for the service).
    pub fn cancel(&self) {
        if let Some(cancel) = self.cancel.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
            cancel.cancel();
        }
    }
}

/// One change as a job: registered, run and ended `Done`, `Failed` with the message the work returned, or `Cancelled`. The error says what
/// the work said; one that was cancelled is none.
fn run_change((register, work, operation): Change) -> Result<(), String> {
    let cancel = operation.cancel();
    if cancel.is_cancelled() {
        log::info!(target: "dyno", "a Start at login change was cancelled before it began (Quit)");
        return Ok(());
    }
    let mut said = Ok(());
    let job = register();
    let flag = cancel.clone();
    // Cancel in the Jobs view reaches the work the way a quit does: this operation's own token, which the service checks.
    let _on_cancel = job.cancel_token().on_cancel(move || flag.cancel());
    let _ = job.run(|ctx| {
        ctx.phase(paddock_jobs::Phase::discovering("service", "Setting up the background service"));
        ctx.check()?;
        let result = work(&cancel);
        said.clone_from(&result);
        // A cancel that came during the work ends the job as cancelled, whatever the work made of it (the
        // record says what was registered; the next start puts the rest right).
        if cancel.is_cancelled() {
            said = Ok(());
            return Err(paddock_jobs::JobError::Cancelled(paddock_jobs::CancelReason::User));
        }
        result.map_err(paddock_jobs::JobError::Failed)
    });
    said
}

impl SwitchWorker {
    /// Runs `work` on a worker thread and returns at once. The worker calls `register` for the change's job (the
    /// Jobs view's Cancel stops `work` at its next step, as [`cancel`](Self::cancel) does). While a change runs, this one waits
    /// behind it and the worker runs it next (it registers its job then).
    ///
    /// # Errors
    /// A message when the app is quitting or no worker could be started.
    pub fn start(
        &self,
        ops: &crate::service_ops::ServiceOps,
        register: impl FnOnce() -> paddock_jobs::JobContext + Send + 'static,
        work: impl FnOnce(&crate::service_ops::OpCancel) -> Result<(), String> + Send + 'static,
    ) -> Result<(), String> {
        let Some(operation) = ops.begin() else {
            return Err("Dyno is quitting. Start at login is not changed.".into());
        };
        let change: Change = (Box::new(register), Box::new(work), operation);
        {
            let mut queued = self.queued.lock().unwrap_or_else(|p| p.into_inner());
            if self.busy.swap(true, std::sync::atomic::Ordering::SeqCst) {
                let replaced = queued.replace(change).is_some();
                log::info!(target: "dyno", Replaced = replaced; "a Start at login change was made while another runs; it waits its turn");
                return Ok(());
            }
        }
        let (busy, queue, slot, waiting) = (self.busy.clone(), self.queued.clone(), self.cancel.clone(), self.waiting.clone());
        let spawned = std::thread::Builder::new().name("dyno-login-switch".into()).spawn(move || {
            let mut next = Some(change);
            while let Some(change) = next.take() {
                *slot.lock().unwrap_or_else(|p| p.into_inner()) = Some(change.2.cancel());
                // A change that panics (even while registering its job) ends that change only: the worker goes on with the next one
                // and is never left busy.
                let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_change(change))).unwrap_or_else(|_| {
                    log::warn!(target: "dyno", "a Start at login change panicked; it is dropped, the next one runs");
                    Err("The change of start at login broke off. Try again.".into())
                });
                let mut queued = queue.lock().unwrap_or_else(|p| p.into_inner());
                next = queued.take();
                if next.is_none() {
                    for one in waiting.lock().unwrap_or_else(|p| p.into_inner()).drain(..) {
                        // conformance: dropped-error — whoever asked has gone meanwhile
                        let _ = one.send(ended.clone());
                    }
                    busy.store(false, std::sync::atomic::Ordering::SeqCst);
                }
            }
        });
        spawned.map(drop).map_err(|e| {
            // One that came to wait meanwhile has nobody who would run it either, and Quit would wait for it.
            let mut queued = self.queued.lock().unwrap_or_else(|p| p.into_inner());
            drop(queued.take());
            self.busy.store(false, std::sync::atomic::Ordering::SeqCst);
            format!("Start at login could not be changed: {e}")
        })
    }
}

/// An autostart whose registration is not made once the change was cancelled: a cancel that came while the agent was being
/// registered must not still add the app's own item (and be reported as on). Removing is never held back.
pub struct UnlessCancelled<'a> {
    inner: &'a mut dyn Autostart,
    cancel: &'a crate::service_ops::OpCancel,
}

impl<'a> UnlessCancelled<'a> {
    /// `inner`, guarded by `cancel`.
    pub fn new(inner: &'a mut dyn Autostart, cancel: &'a crate::service_ops::OpCancel) -> Self {
        Self { inner, cancel }
    }
}

impl Autostart for UnlessCancelled<'_> {
    fn set(&mut self, on: bool) -> Result<(), String> {
        if on && self.cancel.is_cancelled() {
            log::info!(target: "dyno", "start at login: cancelled, so the app's own item is not registered");
            return Ok(());
        }
        self.inner.set(on)
    }
}

/// What the app remembers as applied after a change that set `wanted` (it was remembered at once, before the worker started, so
/// a second save sees it): kept when the change finished, put back to `before` when it failed or was cancelled, unless a newer
/// change has set its own value meanwhile. Returns whether the change stands.
pub fn settle_applied(value: &std::sync::Mutex<Option<bool>>, wanted: bool, before: Option<bool>, ok: bool, cancelled: bool) -> bool {
    let stands = ok && !cancelled;
    let mut value = value.lock().unwrap_or_else(|e| e.into_inner());
    if !stands && *value == Some(wanted) {
        *value = before;
    }
    stands
}

/// One Start-at-login change as the worker runs it: both registrations (the app's own only while the change is not cancelled), then
/// the remembered value follows the outcome. The caller refreshes what depends on the service afterwards.
pub fn apply_switch_change(
    wanted: bool,
    location: Result<(), String>,
    service: &mut dyn AgentService,
    plain: &mut dyn Autostart,
    cancel: &crate::service_ops::OpCancel,
    value: &std::sync::Mutex<Option<bool>>,
    before: Option<bool>,
) -> Result<(), String> {
    let mut autostart = UnlessCancelled::new(plain, cancel);
    let result = apply_launch_at_login(wanted, location, service, &mut autostart);
    if settle_applied(value, wanted, before, result.is_ok(), cancel.is_cancelled()) {
        // now: a line of the log, which has its own time.
        crate::logging::info(&format!("start at login is now {}", if wanted { "on" } else { "off" }));
    }
    result
}

/// A change the worker refused to take (the app is quitting, no thread) was never applied: the remembered value goes back.
pub fn undo_if_refused(
    started: Result<(), String>,
    value: &std::sync::Mutex<Option<bool>>,
    wanted: bool,
    before: Option<bool>,
) -> Result<(), String> {
    if started.is_err() {
        settle_applied(value, wanted, before, false, false);
    }
    started
}

/// With the switch off the app's own login item is removed (an interrupted change, or an earlier build, may have left it).
pub fn remove_stale_app_item(start_at_login: bool, autostart: &mut dyn Autostart) -> Result<(), String> {
    if start_at_login {
        return Ok(());
    }
    autostart.set(false)
}

/// The user's switch as the service manager needs it (ADR 0056): the settings file's `launchAtLogin`; a missing file is a fresh
/// install (off); a file that cannot be read is `None`, so nothing is registered unattended until it can.
pub fn wanted_setting(settings_file: &std::path::Path) -> Option<bool> {
    let (settings, warning) = dyno_agent::files::load(settings_file, dyno_core::settings::parse);
    if warning.is_some() {
        return None;
    }
    Some(settings.unwrap_or_default().launch_at_login)
}

/// Where the first-run marker is (set when the first run looks at it; the service manager asks whether it is there).
static FIRST_RUN_MARKER_PATH: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Whether the first run has been done: its marker is there.
pub fn first_run_done() -> bool {
    FIRST_RUN_MARKER_PATH.get().is_some_and(|p| p.exists())
}

/// Whether the first-run registration has been tried in this process. A failed attempt is not repeated in the same run
/// (each try may open System Settings or wait on `systemctl`); the missing marker makes the next start try again.
pub struct FirstRunAttempt(std::sync::atomic::AtomicBool);

impl FirstRunAttempt {
    /// Nothing tried yet.
    pub const fn new() -> FirstRunAttempt {
        FirstRunAttempt(std::sync::atomic::AtomicBool::new(false))
    }

    /// True once, for the first caller.
    pub fn claim(&self) -> bool {
        !self.0.swap(true, std::sync::atomic::Ordering::SeqCst)
    }
}

impl Default for FirstRunAttempt {
    fn default() -> Self {
        FirstRunAttempt::new()
    }
}

/// [`apply_first_run_at_start`], at most once per `attempt`: later calls do nothing and say [`FirstRun::Skipped`].
pub fn apply_first_run_once(
    attempt: &FirstRunAttempt,
    settings_file: &std::path::Path,
    marker: &paddock_service::login::FirstRunMarker,
    sys: &mut dyn paddock_service::System,
    location: Result<(), String>,
    service: &mut dyn AgentService,
    autostart: &mut dyn Autostart,
) -> Result<FirstRun, String> {
    if !attempt.claim() {
        return Ok(FirstRun::Skipped);
    }
    apply_first_run_at_start(settings_file, marker, sys, location, service, autostart)
}

/// The first run for the installed app, the one place both callers use (the link's start, and the first sight of the settings
/// for an app that registered nothing yet): the real service, login item and marker, once per process. `handover` is true when
/// an agent of the app may already run, so the link is told to look at the service again.
pub fn run_first_run(system: &dyn LoginSystem, ops: &crate::service_ops::ServiceOps, link: &crate::link::AgentLink, handover: bool) {
    let Some(marker_file) = system.first_run_marker() else {
        crate::logging::info("first run: start at login is not applied (there is no folder for its marker)");
        return;
    };
    // Until the end of this function, so that Quit waits for all of it.
    let Some(operation) = ops.begin() else {
        crate::logging::info("first run: the app is quitting, start at login is not applied");
        return;
    };
    let mut service = system.first_run_service(operation.cancel());
    let mut autostart = system.autostart();
    let marker = paddock_service::login::FirstRunMarker::new(marker_file.clone());
    // A second call in this process names the same file.
    FIRST_RUN_MARKER_PATH.set(marker_file).ok();
    let mut sys = system.system(None);
    let began = std::time::Instant::now();
    match apply_first_run_once(
        ops.first_run_attempt(),
        &link.dirs.settings(),
        &marker,
        sys.as_mut(),
        system.location(),
        service.as_mut(),
        autostart.as_mut(),
    ) {
        Ok(FirstRun::Applied) => {
            tell_link(link, service.as_mut());
            if handover {
                link.refresh_service();
            }
            log::info!(Ms = u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX), HandOver = handover; "First run: start at login was registered");
        }
        Ok(FirstRun::Skipped) => {}
        Err(e) => {
            log::warn!(target: "dyno", Error = e.as_str(), Ms = u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX); "First run: start at login could not be registered; it is tried again at the next start, or turn it off and on in Settings.")
        }
    }
}

/// The first run, decided before the link starts any agent (bug 7538-1): registering the agent service after the app has
/// started and connected to an agent of its own ends that agent and waits for the service's (launchd's or systemd's
/// restart throttle), so a fresh install showed three agent processes in its first 20 s. Registered first, the link sees a
/// supervising service and starts none of its own.
pub fn apply_first_run_at_start(
    settings_file: &std::path::Path,
    marker: &paddock_service::login::FirstRunMarker,
    sys: &mut dyn paddock_service::System,
    location: Result<(), String>,
    service: &mut dyn AgentService,
    autostart: &mut dyn Autostart,
) -> Result<FirstRun, String> {
    apply_first_run(marker, sys, first_run_wanted(settings_file), location, service, autostart)
}

/// Whether the running executable may be registered to start at login.
pub fn current_location() -> Result<(), String> {
    match std::env::current_exe() {
        Ok(exe) => current_location_for(&exe.to_string_lossy()),
        Err(e) => Err(format!("the app's folder cannot be found: {e}")),
    }
}

/// [`current_location`] for the executable at `exe`.
fn current_location_for(exe: &str) -> Result<(), String> {
    paddock_service::launch::refuse_unstable_location(std::path::Path::new(exe), names::NAME)
}

/// The agent program next to the app (or `DYNO_AGENT_BIN` in a development build).
pub fn agent_program() -> Result<PathBuf, String> {
    let app = std::env::current_exe().map_err(|e| format!("the app's folder cannot be found: {e}"))?;
    let env = paddock_env::dev_override!("DYNO_AGENT_BIN");
    crate::link::agent_exe(&app, env.as_deref())
}

// ----------------------------------------------------------------------------------------------------------- Linux

/// The agent's systemd user unit through the shared service manager (`dyno_agent::service::linux`, ADR 0056): the Settings
/// switch, the repair at start, Quit and the resume are thin callers of `Manager`, so a `systemctl --user disable` is the user's
/// switch and nothing here writes, enables or starts a unit by itself. `make` builds the manager for the waits a call wants
/// (the real one in the app, one over the fake systemd in the tests).
#[cfg(any(target_os = "linux", test))]
pub struct LinuxService {
    make: dyno_agent::service::linux::ManagerFactory,
    cancel: crate::service_ops::OpCancel,
    /// It registers nothing then: the app's own login item opens Dyno, and Dyno starts its agent.
    in_appimage: bool,
}

#[cfg(any(target_os = "linux", test))]
impl LinuxService {
    /// The service of this user: the real `systemctl`, Dyno's data folder and the agent program next to the app.
    #[cfg(target_os = "linux")]
    pub fn real(cancel: crate::service_ops::OpCancel) -> LinuxService {
        LinuxService::with(
            Box::new(|timings| {
                let manager = dyno_agent::service::linux::real_manager(&agent_program()?, env!("CARGO_PKG_VERSION"), timings)?;
                // The app's own decisions are inputs to the plan, as on macOS (ADR 0056): the user's switch, the first run, the place
                // the app runs from.
                Ok(manager.with_app_state(
                    || wanted_setting(&dyno_agent::paths::Dirs::current().settings()),
                    first_run_done,
                    || current_location().is_ok(),
                ))
            }),
            cancel,
            paddock_desktop::login::is_appimage(),
        )
    }

    /// A service whose manager comes from `make` (tests).
    pub fn with(make: dyno_agent::service::linux::ManagerFactory, cancel: crate::service_ops::OpCancel, in_appimage: bool) -> LinuxService {
        LinuxService { make, cancel, in_appimage }
    }

    /// A manager that is only asked what it sees or told to stop or resume.
    fn quiet(&self) -> Result<paddock_service::Manager, String> {
        (self.make)(paddock_service::Timings::default())
    }
}

#[cfg(any(target_os = "linux", test))]
impl paddock_service::login::LoginService for LinuxService {
    /// Registers the unit without waiting for the agent to answer (the link waits for it and falls back to one of its own).
    fn install(&mut self) -> Result<(), String> {
        if self.in_appimage {
            log::info!("start at login: {}", dyno_agent::service::linux::NOT_FROM_AN_APPIMAGE);
            return Ok(());
        }
        let mut m = (self.make)(dyno_agent::service::linux::install_timings())?;
        dyno_agent::service::linux::install_without_waiting(&mut m, self.cancel.flag())
    }

    fn uninstall(&mut self) -> Result<(), String> {
        dyno_agent::service::linux::uninstall_without_waiting(&mut self.quiet()?)
    }
}

#[cfg(any(target_os = "linux", test))]
impl AgentService for LinuxService {
    fn state(&mut self) -> Result<ServiceState, String> {
        state_of(&mut self.quiet()?)
    }

    /// After an update (or a moved program) the unit is written again once; what the user disabled is left alone and nothing is
    /// registered that the user never turned on.
    fn repair(&mut self, agent_answers: AnswerFn) -> Result<bool, String> {
        if self.in_appimage {
            return Ok(false);
        }
        // The app's own agent keeps a refused unit from being replaced while the app measures; it never settles anything.
        let mut manager = self.quiet()?.with_cover(move || agent_answers());
        dyno_agent::service::linux::ensure(&mut manager, true, self.cancel.flag())
    }

    /// The user unit, while systemd runs it (the registration is not touched by the stop).
    fn stop_mechanism(&mut self) -> Result<Option<paddock_service::stop::StopMechanism>, String> {
        self.quiet()?.stop_mechanism().map_err(|e| e.0)
    }

    /// After a stop on request: the shared resume starts the unit again unless the user switched it off meanwhile.
    fn resume(&mut self) -> Result<bool, String> {
        self.quiet()?
            .resume(self.cancel.flag(), &mut |step| {
                crate::logging::info(&format!("agent service: {step}"))
            })
            .map_err(|e| dyno_agent::service::linux::words(&e))
    }
}

// ---------------------------------------------------------------------------------------------------------- Windows

/// On Windows the app's own `Run` value is the logon entry and the app starts the agent hidden: the agent is not registered
/// separately (an entry that started only the agent opened a console and left no tray icon, Dyno 1.0.0), so `install` and `repair` have
/// nothing to do.
#[cfg(windows)]
pub struct CliService;

#[cfg(windows)]
impl CliService {
    fn service(&self) -> Result<dyno_agent::service::Service, String> {
        dyno_agent::service::Service::for_current_user(agent_program()?)
    }
}

#[cfg(windows)]
impl paddock_service::login::LoginService for CliService {
    fn install(&mut self) -> Result<(), String> {
        Ok(())
    }

    fn uninstall(&mut self) -> Result<(), String> {
        self.service()?.uninstall()
    }
}

#[cfg(windows)]
impl AgentService for CliService {
    fn repair(&mut self, _agent_answers: AnswerFn) -> Result<bool, String> {
        Ok(false)
    }
}

/// Windows, at every start: when start at login is on, the app's own `Run` value is written again (idempotent), so a switch
/// that says on while nothing is registered (an entry written to the wrong hive, deleted by a cleaner, or never written) heals
/// itself. With the switch off the app's own item is removed (on every platform, at the first sight of the settings), so one that
/// outlived the switch does not start Dyno at login. Returns whether it wrote.
pub fn ensure_app_entry(start_at_login: bool, autostart: &mut dyn Autostart) -> Result<bool, String> {
    if !start_at_login {
        // The app's own item is not left behind a switch that is off (a change that was cut short, or an older build's).
        remove_stale_app_item(false, autostart)?;
        return Ok(false);
    }
    autostart.set(true)?;
    Ok(true)
}

// ------------------------------------------------------------------------------- the macOS service's decisions (pure)

/// What a failed registration tells the user. `opened`: System Settings was opened for them.
#[cfg(any(target_os = "macos", test))]
fn registration_words(e: &paddock_service::ServiceError, opened: bool) -> String {
    use paddock_service::ServiceError;
    let shown = if opened { " (opened for you)" } else { "" };
    match e {
        ServiceError::NeedsApproval => {
            format!("macOS needs your approval: allow Dyno in System Settings > General > Login Items{shown}")
        }
        ServiceError::SwitchedOff => {
            format!("Dyno is switched off in System Settings > General > Login Items{shown}: switch it on there")
        }
        ServiceError::Busy => "Another change is still running; try again in a moment.".to_string(),
        other => other.to_string(),
    }
}

/// Whether a registration is made without opening System Settings: the first run (nobody asked), once Login Items has been
/// opened for it before.
#[cfg(any(target_os = "macos", test))]
fn install_is_quiet(first_run: bool) -> bool {
    first_run
}

/// The waits of the Settings switch's registration: it returns at once (the link waits for the agent and falls back to one of
/// its own), so it does not wait for the service to answer.
#[cfg(any(target_os = "macos", test))]
fn install_timings() -> paddock_service::Timings {
    paddock_service::Timings::default().without_start_wait()
}

/// What the repair at start tells the caller: `Ok(true)` the registration was replaced and the service runs, `Ok(false)` nothing
/// was needed, an error when it was registered but never answered, another repair kept the lock, or it failed.
#[cfg(any(target_os = "macos", test))]
fn repair_result(started: paddock_service::manager::Started) -> Result<bool, String> {
    use paddock_service::manager::Started;
    use paddock_service::{RepairOutcome, ServiceError};
    match started {
        Started::Repaired(_, outcome) => match outcome {
            RepairOutcome::Recovered => Ok(true),
            RepairOutcome::Registered => {
                Err("the agent service was registered again but did not answer; it is tried again at the next start".into())
            }
            RepairOutcome::Cancelled => Ok(false),
            RepairOutcome::NeedsApproval => Err(registration_words(&ServiceError::NeedsApproval, false)),
            RepairOutcome::Failed(why) | RepairOutcome::Unavailable(why) => Err(why),
            RepairOutcome::NeedsElevation | RepairOutcome::Declined => Err("the agent service could not be registered again".into()),
        },
        Started::Busy => Err("another registration or repair kept running; it is tried again at the next start".into()),
        Started::Left(_) | Started::Marked | Started::Offered(_) | Started::Removed => Ok(false),
    }
}

// ---------------------------------------------------------------------------------------------------------- macOS

#[cfg(target_os = "macos")]
pub use mac::SmService;

#[cfg(target_os = "macos")]
mod mac {
    //! The bundled launch agent through the shared service manager: `Contents/Library/LaunchAgents/net.decryptology.paddock.dyno.agent.plist`
    //! in the bundle (the bundler puts it there) with `BundleProgram` pointing at the bundled agent, registered
    //! with `SMAppService` by `paddock_service::backend::LaunchdBundled`. Registration, the re-registration after an update,
    //! stop and resume are `paddock_service::Manager`'s; this file names Dyno's service and maps the results to Dyno's messages.

    use super::*;
    use paddock_service::login::LoginService;
    use paddock_service::manager::Started;
    use paddock_service::repair::Timings;
    use paddock_service::{Manager, ServiceSpec};

    /// The bundled launch agent. `first_run` is the unasked registration at the first sight of the settings: it opens System
    /// Settings (Login Items) for an approval or a switch at most once, where the Settings switch always does.
    pub struct SmService {
        first_run: bool,
        cancel: crate::service_ops::OpCancel,
    }

    impl SmService {
        /// The service for what the user asks (Settings switch, repair at start, resume, stop).
        pub fn asked(cancel: crate::service_ops::OpCancel) -> SmService {
            SmService { first_run: false, cancel }
        }

        /// The service for the first run (no one asked): Login Items is opened at most once.
        pub fn first_run(cancel: crate::service_ops::OpCancel) -> SmService {
            SmService { first_run: true, cancel }
        }
    }

    /// The service of the agent: its spec, the real `SMAppService` and `launchctl` (5 s per call), Dyno's data folder.
    /// `agent_answers` says whether the agent answers; `timings` are the waits of a repair.
    fn manager(agent_answers: AnswerFn, timings: Timings) -> Result<Manager, String> {
        dyno_core::places::installed_only()?;
        let spec = ServiceSpec::builder(LOGIN.service, names::SHORT, names::AGENT)
            .build()
            .map_err(|e| format!("the agent's service definition is wrong: {e}"))?;
        let uid = paddock_service::native::current_uid();
        let target = paddock_service::paths::launchd_target(&spec, uid);
        let system = || paddock_service::system::RealSystem::new().with_timeout(std::time::Duration::from_secs(5));
        let backend = paddock_service::backend::LaunchdBundled::new(
            spec.clone(),
            uid,
            Box::new(paddock_service::native::SmAppService::new(&spec)),
            Box::new(system()),
        );
        let dirs = dyno_agent::paths::Dirs::current();
        let manager = Manager::new(
            names::NAME,
            Box::new(backend),
            dirs.root(),
            LOGIN.service,
            env!("CARGO_PKG_VERSION"),
            // The service's own signal only: launchd running the job. The app's own agent, which the link may have started
            // meanwhile, is `cover`: it keeps a refused job from being replaced, but never settles a registration.
            move || paddock_service::launchctl::job_running(&mut system(), &target),
        )
        .with_cover(move || agent_answers())
        .with_app_state(
            || super::wanted_setting(&dyno_agent::paths::Dirs::current().settings()),
            super::first_run_done,
            || super::current_location().is_ok(),
        )
        .with_timings(timings);
        // This copy's identity (ADR 0056 section 8): the record keeps the program that registered, so another installed copy
        // can tell whose registration it sees.
        Ok(match std::env::current_exe() {
            Ok(exe) => manager.with_program(&exe.to_string_lossy()),
            Err(_) => manager,
        })
    }

    /// A manager that is only asked what it sees or told to stop or resume: nothing waits for an agent.
    fn quiet_manager() -> Result<Manager, String> {
        manager(std::sync::Arc::new(|| false), Timings::default())
    }

    impl LoginService for SmService {
        /// Registers the agent without waiting for it to answer (`install_timings`): the link waits for it and falls back to an
        /// agent of its own. A change that finds another one running answers Busy after the lock's own look (about 0.4 s); the
        /// registration itself runs on the switch's worker, off the save.
        fn install(&mut self) -> Result<(), String> {
            let mut m = manager(std::sync::Arc::new(|| false), install_timings())?;
            let quiet = install_is_quiet(self.first_run);
            // A first run that lost the lock to another registration waits for it instead of leaving nothing registered.
            // The Settings switch never waits for another change (it answers Busy at once, after the lock's own short look); the
            // first run waits for one, so a first run that lost the lock does not end with nothing registered.
            let (tries, pause) = if self.first_run { (6, 5) } else { (0, 0) };
            let result = m.install_patient(self.cancel.flag(), quiet, tries, std::time::Duration::from_secs(pause));
            result.map(drop).map_err(|e| registration_words(&e, !quiet))
        }

        fn uninstall(&mut self) -> Result<(), String> {
            // Another change that holds the lock is answered with Busy (the switch does not wait for it).
            quiet_manager()?.uninstall().map_err(|e| registration_words(&e, false))
        }
    }

    impl AgentService for SmService {
        /// It supervises when it is enabled, not switched off in Login Items and loaded in launchd (`RunAtLoad`, `KeepAlive`).
        /// Waiting for approval, switched off or dropped by launchd, it runs nothing.
        fn state(&mut self) -> Result<super::ServiceState, String> {
            super::state_of(&mut quiet_manager()?)
        }

        /// After an update launchd refuses the registered agent (its stored launch constraint is the previous build's
        /// cdhash) or keeps the old job: replace the registration when launchd reports it stale while the agent does
        /// not answer, and once after every version change. What the user switched off in Login Items is left alone, and
        /// nothing is registered that the user never turned on.
        fn repair(&mut self, agent_answers: AnswerFn) -> Result<bool, String> {
            // From a disk image or a translocated path the bundle cannot register the agent: replacing would remove a job
            // that runs and fail to put it back.
            super::current_location()?;
            let mut m = manager(agent_answers, Timings::default())?;
            // Another registration or repair (the first run, a second copy) may hold the lock: wait for it a while.
            let started = m.on_start_patient(self.cancel.flag(), 6, std::time::Duration::from_secs(5));
            if let Started::Repaired(reason, outcome) = &started {
                crate::logging::info(&format!("agent service: replaced the registration ({reason:?}): {outcome:?}"));
            }
            repair_result(started)
        }

        /// The launchd job `gui/<uid>/net.decryptology.paddock.dyno.agent`, while launchd holds it. The `SMAppService` registration is
        /// not touched: `launchctl bootout` takes the job out of launchd (so `KeepAlive` cannot restart it) and the registration
        /// loads it again at the next login.
        fn stop_mechanism(&mut self) -> Result<Option<paddock_service::stop::StopMechanism>, String> {
            quiet_manager()?.stop_mechanism().map_err(|e| e.0)
        }

        /// After a stop on request launchd holds no job and `RunAtLoad` fires only when a job is loaded: the shared resume decides and
        /// runs it (an item switched off or a list that cannot be read is left alone; a version change goes through the full repair;
        /// an enabled item of this version is registered again without removal, which macOS would announce as a new item).
        /// Returns whether launchd holds the job afterwards (found, not necessarily running yet).
        ///
        /// This runs before the link's first look, so nothing else is shown while it works: it does not wait for the agent to
        /// answer (`install_timings`). A registration that was made and has not answered yet is `pending`, which the link
        /// waits for in a labelled phase ("Waiting for the background service") instead of a silent wait of up to 120 s here.
        fn resume(&mut self) -> Result<bool, String> {
            let mut m = manager(std::sync::Arc::new(|| false), install_timings())?;
            match m.resume(self.cancel.flag(), &mut |step| {
                crate::logging::info(&format!("agent service: {step}"))
            }) {
                Ok(held) => Ok(held),
                Err(_) if m.pending() => {
                    crate::logging::info("agent service: registered again; the link waits for it to answer");
                    Ok(true)
                }
                Err(e) => Err(registration_words(&e, false)),
            }
        }

        /// Nothing is shown any more while this waits, so it waits for the job itself. launchd holds a job that it refuses to start, too.
        fn resume_replaced(&mut self) -> Result<bool, String> {
            let timings = Timings {
                start_wait: std::time::Duration::from_secs(20),
                ..Timings::default()
            };
            manager(std::sync::Arc::new(|| false), timings)?
                .resume_replaced(self.cancel.flag(), &mut |step| {
                    crate::logging::info(&format!("agent service: {step}"))
                })
                .map_err(|e| registration_words(&e, false))
        }
    }
}

/// The platform's agent service; `cancel` is the cancel of the operation that uses it.
#[cfg(target_os = "macos")]
pub fn platform_service(cancel: crate::service_ops::OpCancel) -> Box<dyn AgentService> {
    Box::new(SmService::asked(cancel))
}

/// The agent service for the first run, which nobody asked for: System Settings is opened at most once.
#[cfg(target_os = "macos")]
pub fn first_run_service(cancel: crate::service_ops::OpCancel) -> Box<dyn AgentService> {
    Box::new(SmService::first_run(cancel))
}

/// The agent service for the first run (the same as [`platform_service`] off macOS).
#[cfg(not(target_os = "macos"))]
pub fn first_run_service(cancel: crate::service_ops::OpCancel) -> Box<dyn AgentService> {
    platform_service(cancel)
}

/// The platform's agent service.
#[cfg(target_os = "linux")]
pub fn platform_service(cancel: crate::service_ops::OpCancel) -> Box<dyn AgentService> {
    Box::new(LinuxService::real(cancel))
}

/// The platform's agent service (Windows has nothing to wait for or cancel).
#[cfg(windows)]
pub fn platform_service(_cancel: crate::service_ops::OpCancel) -> Box<dyn AgentService> {
    Box::new(CliService)
}

/// What the OS says about the agent service now.
///
/// # Errors
/// The OS could not be asked, and why.
pub fn service_state() -> Result<ServiceState, String> {
    platform_service(crate::service_ops::OpCancel::only_to_look()).state()
}

/// The probe the agent link asks before it starts an agent of its own (see [`ServiceState`]). A service that cannot be asked about is not
/// known; the log says why, once per cause.
pub fn service_probe() -> crate::link::ServiceProbe {
    probe_of(service_state)
}

fn probe_of(state: impl Fn() -> Result<ServiceState, String> + Send + Sync + 'static) -> crate::link::ServiceProbe {
    let failure = std::sync::Mutex::new(paddock_env::RepeatedFailure::default());
    std::sync::Arc::new(move || known_or_said(state(), &mut failure.lock().unwrap_or_else(|e| e.into_inner())))
}

fn known_or_said(
    state: Result<ServiceState, String>,
    failure: &mut paddock_env::RepeatedFailure,
) -> Result<ServiceState, crate::link::ServiceNotKnown> {
    match state {
        Ok(state) => {
            failure.over();
            Ok(state)
        }
        Err(why) => {
            if failure.note(&why) {
                log::warn!(
                    "It is not known whether a service runs the agent ({why}); Dyno goes on with what it knew before and asks again"
                );
            }
            Err(crate::link::ServiceNotKnown)
        }
    }
}

/// The file that is still there at the next login: the AppImage itself for a program inside a mounted one.
fn lasting_file(exe: PathBuf, env: &dyn Fn(&str) -> Option<std::ffi::OsString>) -> PathBuf {
    paddock_env::appimage::runs_from(&exe, env).unwrap_or(exe)
}

/// The app's own login item ([`APP_ITEM`]): `SMAppService.mainApp` on macOS, the per-user `Run` value on Windows (never
/// written while elevated) and an XDG autostart file on Linux, each starting the app hidden in the tray.
pub fn platform_autostart() -> Box<dyn Autostart> {
    autostart_of(
        std::env::current_exe(),
        &|key| std::env::var_os(key),
        Box::new(paddock_service::RealSystem::new()),
    )
}

fn autostart_of(
    exe: std::io::Result<PathBuf>,
    env: &dyn Fn(&str) -> Option<std::ffi::OsString>,
    sys: Box<dyn paddock_service::System>,
) -> Box<dyn Autostart> {
    APP_ITEM.for_this_os(exe.map(|exe| lasting_file(exe, env)), env, sys)
}

/// Start at login as the system does it: the agent's service, the app's own login item, and what decides whether they may be registered.
/// [`ThisSystem`] is the real one; a test has its own, which touches nothing.
pub trait LoginSystem: Send + Sync {
    /// The agent's service, for one operation that `cancel` stops.
    fn service(&self, cancel: crate::service_ops::OpCancel) -> Box<dyn AgentService>;
    /// The agent's service for the first run, which nobody asked for.
    fn first_run_service(&self, cancel: crate::service_ops::OpCancel) -> Box<dyn AgentService>;
    /// The app's own login item.
    fn autostart(&self) -> Box<dyn Autostart>;
    /// Whether the app may be registered from where it is.
    ///
    /// # Errors
    /// It may not, with what to do.
    fn location(&self) -> Result<(), String>;
    /// Whether Dyno runs from an AppImage, which the person can move or replace by one of another name.
    fn in_appimage(&self) -> bool;
    /// What the system says about the app's own login item, for the switch in the settings. It is never changed through this one.
    fn app_item(&self) -> Box<dyn paddock_desktop::login::Item>;
    /// The file that says that the first run was done; `None` when there is no folder for it.
    fn first_run_marker(&self) -> Option<PathBuf>;
    /// The files and commands that the first run's marker and a stop work through. With a `limit` each command ends after it.
    fn system(&self, limit: Option<std::time::Duration>) -> Box<dyn paddock_service::System>;
    /// Whether a service runs the agent, asked by the link before it starts one.
    fn probe(&self) -> crate::link::ServiceProbe;
}

/// The real [`LoginSystem`] of the computer that Dyno runs on.
pub struct ThisSystem;

impl LoginSystem for ThisSystem {
    fn service(&self, cancel: crate::service_ops::OpCancel) -> Box<dyn AgentService> {
        platform_service(cancel)
    }
    fn first_run_service(&self, cancel: crate::service_ops::OpCancel) -> Box<dyn AgentService> {
        first_run_service(cancel)
    }
    fn autostart(&self) -> Box<dyn Autostart> {
        platform_autostart()
    }
    fn location(&self) -> Result<(), String> {
        current_location()
    }
    fn in_appimage(&self) -> bool {
        paddock_desktop::login::is_appimage()
    }
    fn app_item(&self) -> Box<dyn paddock_desktop::login::Item> {
        Box::new(paddock_desktop::login::Native::of(APP_ITEM))
    }
    fn first_run_marker(&self) -> Option<PathBuf> {
        crate::window_data_dir().map(|d| d.join(FIRST_RUN_MARKER))
    }
    fn system(&self, limit: Option<std::time::Duration>) -> Box<dyn paddock_service::System> {
        let system = paddock_service::RealSystem::new();
        Box::new(match limit {
            Some(limit) => system.with_timeout(limit),
            None => system,
        })
    }
    fn probe(&self) -> crate::link::ServiceProbe {
        service_probe()
    }
}

#[cfg(test)]
mod tests {
    use crate::service_ops::ServiceOps;

    #[test]
    fn a_service_that_cannot_be_asked_about_is_not_known_and_an_answer_comes_through() {
        let runs = ServiceState {
            supervises: true,
            ..ServiceState::default()
        };
        let answers = Mutex::new(vec![Ok(runs), Err("no answer".to_string()), Ok(runs)]);
        let probe = probe_of(move || answers.lock().unwrap().pop().unwrap());
        assert_eq!(probe(), Ok(runs));
        assert_eq!(probe(), Err(crate::link::ServiceNotKnown));
        assert_eq!(probe(), Ok(runs), "a failure is not remembered");
    }

    /// The app's job registry with a sink that keeps every snapshot, as the Jobs view would see them.
    fn jobs_rig() -> (Arc<paddock_jobs::JobRegistry>, std::sync::mpsc::Receiver<paddock_jobs::JobSnapshot>) {
        struct Sink(Mutex<std::sync::mpsc::Sender<paddock_jobs::JobSnapshot>>);
        impl paddock_jobs::EventSink for Sink {
            fn emit(&self, snapshot: &paddock_jobs::JobSnapshot) {
                let _ = self.0.lock().unwrap().send(snapshot.clone());
            }
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let registry = paddock_jobs::JobRegistry::with_clock(Arc::new(Sink(Mutex::new(tx))), Arc::new(paddock_jobs::SystemClock), 0);
        (Arc::new(registry), rx)
    }

    /// Waits for the first snapshot in `state`'s kind of state, as the window would.
    fn next_state(
        rx: &std::sync::mpsc::Receiver<paddock_jobs::JobSnapshot>,
        want: impl Fn(&paddock_jobs::JobState) -> bool,
    ) -> paddock_jobs::JobSnapshot {
        loop {
            let s = paddock_testkit::wait::recv("the job's state", rx);
            if want(&s.state) {
                return s;
            }
        }
    }

    fn register_switch(registry: &Arc<paddock_jobs::JobRegistry>) -> impl FnOnce() -> paddock_jobs::JobContext + Send + 'static {
        let registry = registry.clone();
        move || registry.register("start-at-login", "Start Dyno at login", None)
    }

    /// Starts a switch change that waits for its cancel and returns once its work has begun.
    fn start_a_waiting_change(
        worker: &SwitchWorker,
        ops: &ServiceOps,
        registry: &Arc<paddock_jobs::JobRegistry>,
        begun: std::sync::mpsc::Sender<()>,
    ) {
        // The work waits for its cancel (as a registration waits for the service) and gives up when it comes.
        worker
            .start(ops, register_switch(registry), move |cancel| {
                begun.send(()).unwrap();
                paddock_testkit::wait_until("the cancel", || cancel.is_cancelled());
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn a_cancelled_switch_change_leaves_no_cancel_for_the_next_one() {
        let (ops, worker) = (ServiceOps::default(), SwitchWorker::default());
        let (registry, _rx) = jobs_rig();
        let (begun, wake) = std::sync::mpsc::channel::<()>();
        start_a_waiting_change(&worker, &ops, &registry, begun);
        wake.recv_timeout(paddock_testkit::HANG_GUARD).unwrap();
        worker.cancel();
        paddock_testkit::wait_until("the cancelled change to end", || {
            !worker.busy.load(std::sync::atomic::Ordering::SeqCst)
        });
        let (done, seen) = std::sync::mpsc::channel();
        worker
            .start(&ops, register_switch(&registry), move |cancel| {
                done.send(cancel.is_cancelled()).map_err(|e| e.to_string())
            })
            .unwrap();
        assert!(
            !seen.recv_timeout(paddock_testkit::HANG_GUARD).unwrap(),
            "the next change starts cancelled"
        );
    }

    #[test]
    fn quit_stops_the_running_change_and_refuses_the_next() {
        use paddock_jobs::{CancelReason, JobState};
        let (ops, worker) = (ServiceOps::default(), SwitchWorker::default());
        let (registry, rx) = jobs_rig();
        let (begun, wake) = std::sync::mpsc::channel::<()>();
        start_a_waiting_change(&worker, &ops, &registry, begun);
        wake.recv_timeout(paddock_testkit::HANG_GUARD).unwrap();
        ops.quit();
        let end = next_state(&rx, JobState::is_terminal);
        assert_eq!(
            end.state,
            JobState::Cancelled {
                reason: CancelReason::User
            }
        );
        while worker.busy.load(std::sync::atomic::Ordering::SeqCst) {
            std::thread::yield_now();
        }
        assert!(
            worker.start(&ops, register_switch(&registry), |_| Ok(())).is_err(),
            "nothing starts after Quit"
        );
    }

    #[test]
    fn a_cancel_from_the_jobs_view_stops_the_switch_change_and_it_ends_as_a_cancelled_job() {
        use paddock_jobs::{CancelReason, JobState};
        let (ops, worker) = (ServiceOps::default(), SwitchWorker::default());
        let (registry, rx) = jobs_rig();
        let (begun, wake) = std::sync::mpsc::channel::<()>();
        start_a_waiting_change(&worker, &ops, &registry, begun);
        wake.recv_timeout(paddock_testkit::HANG_GUARD).unwrap();
        let running = next_state(&rx, |s| matches!(s, JobState::Running { .. }));
        assert!(running.cancellable, "the Jobs view offers Cancel on the switch job");
        // What the Jobs view's Cancel button does (`job_cancel`).
        assert!(registry.cancel(running.id));
        let end = next_state(&rx, JobState::is_terminal);
        assert_eq!(
            end.state,
            JobState::Cancelled {
                reason: CancelReason::User
            }
        );
        assert_eq!(end.id, running.id);
        while worker.busy.load(std::sync::atomic::Ordering::SeqCst) {
            std::thread::yield_now();
        }
    }

    #[test]
    fn a_cancel_stops_the_switch_change_and_it_ends_as_a_cancelled_job() {
        use paddock_jobs::{CancelReason, JobState};
        let (ops, worker) = (ServiceOps::default(), SwitchWorker::default());
        let (registry, rx) = jobs_rig();
        let (begun, wake) = std::sync::mpsc::channel::<()>();
        start_a_waiting_change(&worker, &ops, &registry, begun);
        wake.recv_timeout(paddock_testkit::HANG_GUARD).unwrap();
        worker.cancel();
        let end = next_state(&rx, JobState::is_terminal);
        assert_eq!(
            end.state,
            JobState::Cancelled {
                reason: CancelReason::User
            }
        );
    }

    #[test]
    fn quit_waits_for_the_start_repair_up_to_its_bound() {
        let ops = ServiceOps::default();
        let repair = ops.begin().unwrap();
        // The repair ends when the test says so. Quit waits on its own thread: once it has taken the tracked operation over it must
        // still be waiting, because the repair is blocked until `finish`; a Quit that did not wait would already have answered.
        let (finish, finished_rx) = std::sync::mpsc::channel::<()>();
        let slow = std::thread::spawn(move || {
            finished_rx.recv().unwrap();
            drop(repair);
        });
        std::thread::scope(|s| {
            let joiner = s.spawn(|| ops.wait(paddock_testkit::HANG_GUARD));
            paddock_testkit::wait_until("quit to begin waiting", || ops.known() == 0);
            assert!(!joiner.is_finished(), "quit is waiting for the repair that has not ended");
            finish.send(()).unwrap();
            assert!(joiner.join().unwrap(), "it ended within the bound");
        });
        slow.join().unwrap();
        // A repair that does not end within the bound is given up on, and nothing registered is nothing to wait for.
        let _kept = ops.begin().unwrap();
        // clock: expires — the repair that is kept
        assert!(!ops.wait(std::time::Duration::from_millis(50)));
        assert!(ops.wait(paddock_testkit::HANG_GUARD), "taken once: nothing left to wait for");
    }

    #[test]
    fn the_switch_returns_at_once_while_the_os_step_is_blocked_and_reports_as_a_job() {
        use paddock_jobs::JobState;
        let (ops, worker) = (ServiceOps::default(), SwitchWorker::default());
        let (registry, rx) = jobs_rig();
        let (release, blocked) = std::sync::mpsc::channel::<()>();
        // The OS step (a registration waiting for a lock) blocks until the test lets it go, and fails if it never does: a start that waited
        // for it would come back to a failed job.
        worker
            .start(&ops, register_switch(&registry), move |_| {
                blocked.recv_timeout(paddock_testkit::HANG_GUARD).map_err(|e| e.to_string())
            })
            .unwrap();
        next_state(&rx, |s| matches!(s, JobState::Running { .. }));
        worker
            .start(&ops, register_switch(&registry), |_| Ok(()))
            .expect("a second change waits for the first");
        assert_eq!(
            registry.snapshots().len(),
            1,
            "a waiting change registers its job when it runs, not before"
        );
        release.send(()).unwrap();
        assert_eq!(next_state(&rx, JobState::is_terminal).state, JobState::Done);
        // Free again; a failure carries its message.
        while worker.busy.load(std::sync::atomic::Ordering::SeqCst) {
            std::thread::yield_now();
        }
        worker
            .start(&ops, register_switch(&registry), |_| Err("needs approval".into()))
            .unwrap();
        let failed = next_state(&rx, |s| matches!(s, JobState::Failed { .. }));
        assert_eq!(
            failed.state,
            JobState::Failed {
                message: "needs approval".into(),
                limit: None
            }
        );
    }

    #[test]
    fn the_switch_as_the_service_manager_reads_it_missing_is_off_damaged_is_unknown() {
        let dir = paddock_testkit::canonical_tempdir();
        let file = dir.join("settings.json");
        assert_eq!(wanted_setting(&file), Some(false), "a fresh install: the default");
        std::fs::write(&file, "{ not json").unwrap();
        assert_eq!(wanted_setting(&file), None, "unreadable: nothing is registered unattended");
    }

    #[test]
    fn the_first_run_is_always_quiet_and_removes_nothing_and_the_settings_switch_never_is() {
        assert!(
            install_is_quiet(true),
            "nobody asked: no System Settings, no removal of a healthy registration"
        );
        assert!(
            !install_is_quiet(false),
            "the Settings switch opens Login Items for what the user has to do"
        );
    }

    #[test]
    fn the_settings_switch_registers_without_waiting_for_the_service_to_answer() {
        assert_eq!(install_timings().start_wait, std::time::Duration::ZERO);
        assert!(
            install_timings().gone_wait > std::time::Duration::ZERO,
            "the removal is still waited for"
        );
    }

    #[test]
    fn the_repair_at_start_reports_what_happened_to_the_caller() {
        use paddock_service::manager::Started;
        use paddock_service::{Hold, Reason, RepairOutcome};
        let repaired = |o| repair_result(Started::Repaired(Reason::VersionChanged, o));
        assert_eq!(repaired(RepairOutcome::Recovered), Ok(true));
        assert!(repaired(RepairOutcome::Registered).unwrap_err().contains("did not answer"));
        assert!(repaired(RepairOutcome::NeedsApproval).unwrap_err().contains("Login Items"));
        assert_eq!(repaired(RepairOutcome::Failed("why".into())), Err("why".into()));
        assert_eq!(repaired(RepairOutcome::Cancelled), Ok(false));
        assert!(repair_result(Started::Busy).unwrap_err().contains("next start"));
        assert_eq!(repair_result(Started::Left(Hold::Healthy)), Ok(false));
        assert_eq!(repair_result(Started::Marked), Ok(false));
    }

    #[test]
    fn a_failed_registration_names_the_login_items_page_and_says_whether_it_was_opened() {
        use paddock_service::ServiceError;
        assert!(registration_words(&ServiceError::NeedsApproval, true).ends_with("(opened for you)"));
        assert!(!registration_words(&ServiceError::SwitchedOff, false).contains("opened for you"));
        assert_eq!(
            registration_words(&ServiceError::Busy, false),
            "Another change is still running; try again in a moment."
        );
    }

    /// The wiring of the app's Linux service (`LinuxService`) over the shared simulator: what the transition decides is tested in
    /// `paddock-service` (its model and `model_linux`); here the Settings switch, the repair at start, Quit and the resume reach
    /// it with Dyno's unit, its paths and its words.
    mod linux_wiring {
        use super::super::*;
        use crate::service_ops::{OpCancel, ServiceOps};
        use dyno_agent::service::linux;
        use paddock_env::MapVars;
        use paddock_service::fake_systemd::{Active, FakeSystemd};
        use paddock_service::login::LoginService;
        use paddock_service::testing::FakeSystem;
        use paddock_service::Timings;

        const EXE: &str = "/opt/dyno/paddock-dyno-agent";

        struct Rig {
            sys: FakeSystem,
            ctl: FakeSystemd,
            unit: PathBuf,
            data: paddock_testkit::PrivateTemp,
        }

        impl Rig {
            fn new() -> Rig {
                let vars = MapVars::new().with("HOME", "/home/ana");
                let unit = linux::unit_path(&vars).unwrap();
                let sys = FakeSystem::new();
                sys.put_program(EXE);
                let ctl = FakeSystemd::new(&sys, "paddock-dyno-agent.service", &unit);
                Rig {
                    sys,
                    ctl,
                    unit,
                    data: paddock_testkit::private_tempdir().unwrap(),
                }
            }

            fn service(&self) -> LinuxService {
                self.service_with(OpCancel::only_to_look())
            }

            fn service_with(&self, cancel: OpCancel) -> LinuxService {
                self.service_from(cancel, false)
            }

            fn service_from(&self, cancel: OpCancel, in_appimage: bool) -> LinuxService {
                let (sys, data) = (self.sys.clone(), self.data.path().to_path_buf());
                LinuxService::with(
                    Box::new(move |timings: Timings| {
                        let sys = sys.clone();
                        let factory: linux::SystemFactory = Box::new(move || Box::new(sys.clone()));
                        linux::manager(
                            std::path::Path::new(EXE),
                            &MapVars::new().with("HOME", "/home/ana"),
                            &data,
                            "1.1.0",
                            &factory,
                            timings,
                        )
                    }),
                    cancel,
                    in_appimage,
                )
            }
        }

        #[test]
        fn a_change_after_a_cancelled_one_succeeds() {
            let (rig, ops) = (Rig::new(), ServiceOps::default());
            ops.begin().unwrap().cancel().cancel();
            rig.service_with(ops.begin().unwrap().cancel()).install().unwrap();
            assert!(rig.sys.file(&rig.unit).is_some());
        }

        #[test]
        fn the_settings_switch_registers_and_removes_the_unit() {
            let rig = Rig::new();
            let mut s = rig.service();
            assert_eq!(s.state(), Ok(ServiceState::default()));
            s.install().unwrap();
            assert!(rig.sys.file(&rig.unit).is_some() && rig.ctl.enabled());
            assert_eq!(rig.ctl.active(), Active::Active);
            let on = s.state().unwrap();
            assert!(on.installed && on.supervises);
            s.uninstall().unwrap();
            assert!(rig.sys.file(&rig.unit).is_none() && !rig.ctl.enabled());
            assert_eq!(s.state(), Ok(ServiceState::default()));
        }

        /// An AppImage is mounted only while it runs. A unit that the package set up is still seen and can be removed, but not written anew.
        #[test]
        fn from_an_appimage_no_unit_is_written() {
            let rig = Rig::new();
            let mut image = rig.service_from(OpCancel::only_to_look(), true);
            image.install().unwrap();
            assert!(rig.sys.file(&rig.unit).is_none() && rig.sys.commands().is_empty());
            assert_eq!(image.state(), Ok(ServiceState::default()), "so Dyno starts its own agent");
            rig.service().install().unwrap();
            let theirs = "[Service]\nExecStart=/old/paddock-dyno-agent run\n";
            rig.sys.put_file(&rig.unit, theirs);
            assert_eq!(image.repair(std::sync::Arc::new(|| true)), Ok(false));
            assert_eq!(rig.sys.file(&rig.unit).as_deref(), Some(theirs));
            assert!(image.state().unwrap().installed);
            image.uninstall().unwrap();
            assert!(rig.sys.file(&rig.unit).is_none());
        }

        #[test]
        fn the_login_item_names_the_appimage_and_not_the_folder_it_is_mounted_in() {
            let env = |name: &str| match name {
                "APPDIR" => Some("/tmp/.mount_x".into()),
                "APPIMAGE" => Some("/home/ana/Dyno.AppImage".into()),
                _ => None,
            };
            for (program, file) in [
                ("/tmp/.mount_x/usr/bin/paddock-dyno", "/home/ana/Dyno.AppImage"),
                // Started by another AppImage, whose variables it has.
                ("/usr/bin/paddock-dyno", "/usr/bin/paddock-dyno"),
            ] {
                assert_eq!(lasting_file(PathBuf::from(program), &env), PathBuf::from(file));
            }
        }

        /// The whole way to the file that the desktop reads at login.
        #[cfg(target_os = "linux")]
        #[test]
        fn the_file_that_the_desktop_reads_starts_the_appimage() {
            let sys = FakeSystem::new();
            let env = |name: &str| match name {
                "HOME" => Some("/home/ana".into()),
                "APPDIR" => Some("/tmp/.mount_x".into()),
                "APPIMAGE" => Some("/home/ana/Dyno.AppImage".into()),
                _ => None,
            };
            let program = Ok("/tmp/.mount_x/usr/bin/paddock-dyno".into());
            autostart_of(program, &env, Box::new(sys.clone())).set(true).unwrap();
            let file = format!("/home/ana/.config/autostart/{}.desktop", APP_ITEM.file_stem);
            let text = sys.file(std::path::Path::new(&file)).unwrap();
            assert!(text.contains("Exec=\"/home/ana/Dyno.AppImage\""), "{text}");
        }

        /// The unit of the installed Dyno stands in the same folder, and neither switching on nor off says a word about it.
        #[test]
        fn the_unit_of_the_installed_dyno_is_never_touched() {
            let rig = Rig::new();
            let theirs = rig.unit.with_file_name("dyno-agent.service");
            rig.sys.put_file(&theirs, "the installed Dyno's");
            let mut s = rig.service();
            s.install().unwrap();
            s.uninstall().unwrap();
            assert_eq!(rig.sys.file(&theirs).as_deref(), Some("the installed Dyno's"));
            let commands = rig.sys.commands();
            assert!(commands.iter().any(|c| c.contains("paddock-dyno-agent.service")), "{commands:?}");
            for command in commands {
                assert!(!command.replace("paddock-dyno-agent", "").contains("dyno-agent"), "{command}");
            }
        }

        #[test]
        fn a_manager_that_cannot_be_made_or_asked_is_not_known_and_never_no_service() {
            let mut unmade = LinuxService::with(Box::new(|_| Err("no agent program".into())), OpCancel::only_to_look(), false);
            assert_eq!(unmade.state(), Err("no agent program".into()));
            let rig = Rig::new();
            let mut s = rig.service();
            s.install().unwrap();
            rig.sys.fail_reads(Some(std::io::ErrorKind::PermissionDenied));
            assert!(s.state().unwrap_err().contains("cannot be read"));
        }

        #[test]
        fn a_registration_that_is_awaited_is_pending_for_the_link_and_one_that_is_up_or_used_up_is_not() {
            use paddock_service::record::{Phase, RecordFile, Recorded, State};
            let rig = Rig::new();
            let mut s = rig.service();
            s.install().unwrap();
            assert!(!s.state().unwrap().pending, "the unit is up: nothing to wait for");
            rig.ctl.user_stops();
            let record = RecordFile::new(rig.data.path(), dyno_core::names::LOGIN.service);
            let awaiting = |attempts| Recorded {
                state: State::Attempting {
                    version: "1.1.0".into(),
                    attempts,
                    phase: Phase::Awaiting,
                },
                ..Recorded::default()
            };
            record.store(&awaiting(1)).unwrap();
            assert!(
                s.state().unwrap().pending,
                "registered and not up yet: the link neither starts nor retires an agent"
            );
            record.store(&awaiting(paddock_service::plan::MAX_ATTEMPTS)).unwrap();
            assert!(
                !s.state().unwrap().pending,
                "the attempts are used up: nothing is coming, so the app starts its own agent"
            );
        }

        #[test]
        fn the_repair_at_start_replaces_a_stale_unit_and_leaves_a_missing_or_disabled_one_alone() {
            let rig = Rig::new();
            let mut s = rig.service();
            let answers: AnswerFn = std::sync::Arc::new(|| true);
            assert_eq!(s.repair(answers.clone()), Ok(false), "never installed unasked");
            assert!(rig.sys.file(&rig.unit).is_none());
            s.install().unwrap();
            rig.sys.put_file(&rig.unit, "[Service]\nExecStart=/old/paddock-dyno-agent run\n");
            assert_eq!(s.repair(answers.clone()), Ok(true));
            assert!(rig.sys.file(&rig.unit).unwrap().contains(EXE));
            rig.ctl.user_disables();
            rig.sys.put_file(&rig.unit, "[Service]\nExecStart=/old/paddock-dyno-agent run\n");
            assert_eq!(s.repair(answers), Ok(false), "the user's disable is theirs");
            assert!(
                !s.state().unwrap().supervises,
                "a disabled unit supervises nothing: the app starts its own agent"
            );
        }

        /// A Quit reads "does not supervise" as leave to end the agent, and the menu says then that it stops measuring.
        #[test]
        fn a_launchctl_that_gives_no_answer_is_not_a_service_that_runs_nothing() {
            use paddock_service::port::{AppServiceStatus, Output};
            const RUNS: &str = "\tstate = running\n\tpid = 42\n";
            let supervises = |answers: Vec<Output>| {
                let (sys, data) = (FakeSystem::new(), paddock_testkit::private_tempdir().unwrap());
                let mut asked = 0;
                sys.on(&format!("{} print gui/501/", paddock_service::paths::LAUNCHCTL), move |_, _| {
                    asked += 1;
                    Ok(answers[(asked - 1).min(answers.len() - 1)].clone())
                });
                let app = paddock_service::testing::FakeAppService::new(&sys);
                app.set_status(AppServiceStatus::Enabled);
                let spec = paddock_service::ServiceSpec::builder(LOGIN.service, names::SHORT, names::AGENT);
                let backend = paddock_service::backend::LaunchdBundled::new(spec.build().unwrap(), 501, Box::new(app), Box::new(sys));
                let mut manager =
                    paddock_service::Manager::new(names::NAME, Box::new(backend), data.path(), LOGIN.service, "1.2.0", || true);
                state_of(&mut manager).map(|state| state.installed && state.supervises)
            };
            let (no_answer, runs) = (Output::code(5), Output::ok(RUNS));
            assert_eq!(supervises(vec![runs.clone()]), Ok(true));
            assert_eq!(supervises(vec![Output::code(113)]), Ok(false), "launchd knows no such job");
            let refused = Output::ok("\tstate = spawn scheduled\n\tlast exit code = 78: EX_CONFIG\n");
            assert_eq!(supervises(vec![refused]), Ok(false), "launchd can't start it");
            let not_known = Err("The system did not say whether the service runs.".to_string());
            assert_eq!(supervises(vec![no_answer.clone()]), not_known);
            assert_eq!(
                supervises(vec![no_answer.clone(), no_answer, runs]),
                Ok(true),
                "it was silent for a moment"
            );
        }

        #[test]
        fn a_systemctl_that_gives_no_answer_is_not_a_service_that_runs_nothing() {
            use paddock_service::port::Output;
            let rig = Rig::new();
            let mut s = rig.service();
            s.install().unwrap();
            assert!(s.state().unwrap().supervises);
            rig.sys.answer("systemctl --user is-active", Output::ok("what?\n"));
            assert_eq!(s.state(), Err("The system did not say whether the service runs.".into()));
        }

        #[test]
        fn quit_and_stop_names_the_unit_and_the_next_start_resumes_it_unless_the_user_disabled_it() {
            let rig = Rig::new();
            let mut s = rig.service();
            assert_eq!(s.stop_mechanism(), Ok(None), "nothing runs, nothing to stop");
            s.install().unwrap();
            let how = s.stop_mechanism().unwrap().expect("the running unit");
            assert_eq!(
                how,
                paddock_service::stop::StopMechanism::SystemdUser {
                    unit: "paddock-dyno-agent.service".into()
                }
            );
            let mut sys = rig.sys.clone();
            paddock_service::stop::stop(&mut sys, &how, paddock_service::stop::StopTimings::default()).unwrap();
            assert_eq!(rig.ctl.active(), Active::Inactive);
            assert_eq!(s.resume(), Ok(true));
            assert_eq!(rig.ctl.active(), Active::Active);
            // Stopped, then disabled by the user: the resume leaves it.
            let mut sys = rig.sys.clone();
            paddock_service::stop::stop(&mut sys, &how, paddock_service::stop::StopTimings::default()).unwrap();
            rig.ctl.user_disables();
            assert_eq!(s.resume(), Ok(false));
            assert_eq!(rig.ctl.active(), Active::Inactive);
        }
    }

    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Calls(Arc<Mutex<Vec<String>>>);

    struct FakeService {
        calls: Arc<Mutex<Vec<String>>>,
        fail: bool,
    }

    impl paddock_service::login::LoginService for FakeService {
        fn install(&mut self) -> Result<(), String> {
            self.calls.lock().unwrap().push("service install".into());
            if self.fail {
                Err("no".into())
            } else {
                Ok(())
            }
        }
        fn uninstall(&mut self) -> Result<(), String> {
            self.calls.lock().unwrap().push("service uninstall".into());
            Ok(())
        }
    }

    impl AgentService for FakeService {
        fn repair(&mut self, _: AnswerFn) -> Result<bool, String> {
            Ok(false)
        }
    }

    #[test]
    fn a_service_that_does_not_say_otherwise_waits_for_nothing() {
        let mut s = FakeService {
            calls: Calls::default().0,
            fail: false,
        };
        assert_eq!(s.state(), Ok(ServiceState::default()), "the default: the link starts its own agent");
    }

    struct FakeAutostart {
        calls: Arc<Mutex<Vec<String>>>,
        fail: bool,
    }

    impl Autostart for FakeAutostart {
        fn set(&mut self, on: bool) -> Result<(), String> {
            self.calls.lock().unwrap().push(format!("autostart {on}"));
            if self.fail {
                Err("denied".into())
            } else {
                Ok(())
            }
        }
    }

    fn apply(on: bool, service_fails: bool, autostart_fails: bool) -> (Result<(), String>, Vec<String>) {
        let calls = Calls::default();
        let mut s = FakeService {
            calls: calls.0.clone(),
            fail: service_fails,
        };
        let mut a = FakeAutostart {
            calls: calls.0.clone(),
            fail: autostart_fails,
        };
        let r = apply_launch_at_login(on, Ok(()), &mut s, &mut a);
        let log = calls.0.lock().unwrap().clone();
        (r, log)
    }

    fn first_run(
        marker: &paddock_service::login::FirstRunMarker,
        sys: &paddock_service::testing::FakeSystem,
        wanted: bool,
        autostart_fails: bool,
    ) -> (Result<FirstRun, String>, Vec<String>) {
        let calls = Calls::default();
        let mut s = FakeService {
            calls: calls.0.clone(),
            fail: false,
        };
        let mut a = FakeAutostart {
            calls: calls.0.clone(),
            fail: autostart_fails,
        };
        let r = apply_first_run(marker, &mut sys.clone(), wanted, Ok(()), &mut s, &mut a);
        let log = calls.0.lock().unwrap().clone();
        (r, log)
    }

    fn marker() -> paddock_service::login::FirstRunMarker {
        paddock_service::login::FirstRunMarker::new(format!("/data/{FIRST_RUN_MARKER}"))
    }

    #[test]
    fn a_first_run_with_the_default_registers_once_and_never_again() {
        let sys = paddock_service::testing::FakeSystem::new();
        let m = marker();
        let (r, log) = first_run(&m, &sys, true, false);
        assert_eq!(r, Ok(FirstRun::Applied));
        assert_eq!(log, vec!["service install".to_string(), "autostart true".to_string()]);
        // The user turns it off; the next start sees the marker and leaves it off.
        let (r, log) = first_run(&m, &sys, true, false);
        assert_eq!(r, Ok(FirstRun::Skipped));
        assert!(log.is_empty());
    }

    fn at_start(settings_text: Option<&str>) -> (Result<FirstRun, String>, Vec<String>, bool) {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let file = dir.path().join("settings.json");
        if let Some(t) = settings_text {
            std::fs::write(&file, t).unwrap();
        }
        let sys = paddock_service::testing::FakeSystem::new();
        let m = marker();
        let calls = Calls::default();
        let mut s = FakeService {
            calls: calls.0.clone(),
            fail: false,
        };
        let mut a = FakeAutostart {
            calls: calls.0.clone(),
            fail: false,
        };
        let r = apply_first_run_at_start(&file, &m, &mut sys.clone(), Ok(()), &mut s, &mut a);
        let log = calls.0.lock().unwrap().clone();
        (r, log, m.is_set(&mut sys.clone()))
    }

    /// Bug 7538-1: the registration runs before the link starts an agent, from the settings file (no agent to ask yet).
    #[test]
    fn the_first_run_before_any_agent_registers_what_the_settings_ask_for() {
        let (r, log, set) = at_start(Some(r#"{"launchAtLogin":true}"#));
        assert_eq!(r, Ok(FirstRun::Applied));
        assert_eq!(log, vec!["service install".to_string(), "autostart true".to_string()]);
        assert!(set);
    }

    #[test]
    fn the_first_run_before_any_agent_keeps_an_explicit_off_from_an_upgrade() {
        let (r, log, set) = at_start(Some(r#"{"launchAtLogin":false}"#));
        assert_eq!(r, Ok(FirstRun::Skipped));
        assert!(log.is_empty(), "nothing registered: {log:?}");
        assert!(set, "recorded, so the later first sight of the settings is not a first run");
    }

    /// Two Dynos that start at login would both measure, so a new one waits until somebody turns it on.
    #[test]
    fn a_fresh_install_registers_nothing() {
        let (r, log, set) = at_start(None);
        assert_eq!(r, Ok(FirstRun::Skipped));
        assert!(log.is_empty(), "{log:?}");
        assert!(set);
    }

    /// A failed start-time attempt is not repeated by the first sight of the settings in the same run (bug 7538-1, review P2-2):
    /// each repeat opens Login Items on macOS, and a later success would hand the running agent over again.
    #[test]
    fn a_failed_first_run_is_not_tried_again_in_the_same_run() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let file = dir.path().join("settings.json");
        std::fs::write(&file, r#"{"launchAtLogin":true}"#).unwrap();
        let sys = paddock_service::testing::FakeSystem::new();
        let m = marker();
        let attempt = FirstRunAttempt::new();
        let calls = Calls::default();
        let try_once = |autostart_fails: bool| {
            let mut s = FakeService {
                calls: calls.0.clone(),
                fail: false,
            };
            let mut a = FakeAutostart {
                calls: calls.0.clone(),
                fail: autostart_fails,
            };
            apply_first_run_once(&attempt, &file, &m, &mut sys.clone(), Ok(()), &mut s, &mut a)
        };
        assert!(try_once(true).is_err(), "the start-time attempt fails");
        let before = calls.0.lock().unwrap().len();
        assert_eq!(try_once(false), Ok(FirstRun::Skipped), "the second caller of this run does nothing");
        assert_eq!(calls.0.lock().unwrap().len(), before, "no second registration in the same run");
        assert!(!m.is_set(&mut sys.clone()), "no marker, so the next start tries again");
        assert!(FirstRunAttempt::new().claim(), "a new process (attempt) tries");
    }

    #[test]
    fn an_explicit_off_is_not_overridden() {
        let sys = paddock_service::testing::FakeSystem::new();
        let m = marker();
        let (r, log) = first_run(&m, &sys, false, false);
        assert_eq!(r, Ok(FirstRun::Skipped));
        assert!(log.is_empty(), "nothing registered: {log:?}");
        assert!(
            m.is_set(&mut sys.clone()),
            "recorded, so a later change is not taken for a first run"
        );
    }

    #[test]
    fn a_failed_first_run_is_tried_again_at_the_next_start() {
        let sys = paddock_service::testing::FakeSystem::new();
        let m = marker();
        assert!(first_run(&m, &sys, true, true).0.is_err());
        assert!(!m.is_set(&mut sys.clone()));
    }

    #[test]
    fn the_switch_registers_or_removes_both() {
        assert_eq!(
            apply(true, false, false),
            (Ok(()), vec!["service install".into(), "autostart true".into()])
        );
        assert_eq!(
            apply(false, false, false),
            (Ok(()), vec!["service uninstall".into(), "autostart false".into()])
        );
    }

    /// The logic (both attempted, one message, the location refusal) is `paddock_service::login`'s and tested there; this
    /// pins Dyno's words and that a refused location registers nothing through Dyno's wiring.
    #[test]
    fn the_wiring_speaks_dynos_words_and_a_refused_location_registers_nothing() {
        let (r, log) = apply(true, true, true);
        assert_eq!(log.len(), 2, "autostart is still attempted");
        let m = r.unwrap_err();
        assert!(
            m.starts_with("Your settings are saved, but the background agent could not be registered: no; and Paddock Dyno could not be added to the login items: denied"),
            "{m}"
        );
        let calls = Calls::default();
        let mut s = FakeService {
            calls: calls.0.clone(),
            fail: false,
        };
        let mut a = FakeAutostart {
            calls: calls.0.clone(),
            fail: false,
        };
        let m = apply_launch_at_login(true, Err("move Dyno to Applications".into()), &mut s, &mut a).unwrap_err();
        assert!(
            m.contains("move Dyno to Applications") && m.starts_with("Your settings are saved"),
            "{m}"
        );
        assert!(calls.0.lock().unwrap().is_empty(), "nothing was registered");
        assert_eq!(apply_launch_at_login(false, Err("x".into()), &mut s, &mut a), Ok(()));
        assert_eq!(calls.0.lock().unwrap().len(), 2, "turning off always runs");
    }

    #[test]
    fn the_location_check_names_dyno() {
        let m = current_location_for("/Volumes/Dyno/Dyno.app/Contents/MacOS/paddock-dyno").unwrap_err();
        assert!(m.starts_with("Paddock Dyno is running from a temporary location"), "{m}");
        assert!(current_location_for("/Applications/Dyno.app/Contents/MacOS/paddock-dyno").is_ok());
    }

    /// Pins the app's own login item: a name change would leave the old entry behind.
    #[test]
    fn the_apps_own_login_item_keeps_its_names_and_starts_hidden() {
        let sys = paddock_service::testing::FakeSystem::new();
        let xdg = APP_ITEM
            .xdg(
                Some("/home/u/.config".into()),
                Ok("/opt/dyno/paddock-dyno".into()),
                Box::new(sys.clone()),
            )
            .unwrap();
        assert_eq!(
            xdg.definition(),
            "[Desktop Entry]\nType=Application\nName=Paddock Dyno\nExec=\"/opt/dyno/paddock-dyno\" \"--hidden\"\nTerminal=false\n\
             X-GNOME-Autostart-enabled=true\n"
        );
        let mut xdg = xdg;
        xdg.set(true).unwrap();
        assert!(sys
            // conformance: abs-path — a path of another system as text; nothing here asks this system about it
            .file(std::path::Path::new("/home/u/.config/autostart/Paddock Dyno.desktop"))
            .is_some());

        let run = APP_ITEM
            .windows_run(
                Ok(r"C:\Program Files\Paddock Dyno\paddock-dyno.exe".into()),
                Box::new(sys.clone()),
                Box::new(paddock_service::login::ProcessElevation),
            )
            .unwrap();
        assert_eq!(run.command(), r#""C:\Program Files\Paddock Dyno\paddock-dyno.exe" --hidden"#);
        assert_eq!(APP_ITEM.run_value, "Paddock Dyno");
        assert_eq!(
            APP_ITEM
                .xdg(None, Ok("/opt/dyno/paddock-dyno".into()), Box::new(sys))
                .err()
                .as_deref(),
            Some("the home folder or the app's folder cannot be found")
        );
    }

    /// The entries of the installed Dyno, as it writes them: neither read as ours nor changed.
    #[test]
    fn the_installed_dynos_login_item_is_never_read_as_ours_or_changed() {
        use paddock_service::port::System as _;
        assert_eq!(
            (APP_ITEM.name, APP_ITEM.file_stem, APP_ITEM.run_value),
            (names::NAME, names::NAME, LOGIN.window_value)
        );
        const RUN: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
        const INSTALLED: &str = r#""C:\Program Files\Dyno\dyno-app.exe" --hidden"#;
        let sys = paddock_service::testing::FakeSystem::new();
        sys.emulate_run_registry();
        let installed = |sys: &paddock_service::testing::FakeSystem| {
            let found = sys.clone().run("reg", &["query", RUN, "/v", "Dyno"]).unwrap();
            found.stdout.contains(INSTALLED)
        };
        sys.clone()
            .run("reg", &["add", RUN, "/v", "Dyno", "/t", "REG_SZ", "/d", INSTALLED, "/f"])
            .unwrap();
        assert!(installed(&sys), "the stand-in keeps it");
        let mut run = APP_ITEM
            .windows_run(
                Ok(r"C:\Program Files\Paddock Dyno\paddock-dyno.exe".into()),
                Box::new(sys.clone()),
                Box::new(NotElevated),
            )
            .unwrap();
        // conformance: abs-path — a path of another system as text; nothing here asks this system about it
        let file = std::path::Path::new("/home/u/.config/autostart/Dyno.desktop");
        let text = "[Desktop Entry]\nType=Application\nName=Dyno\nExec=\"/usr/bin/dyno-app\" \"--hidden\"\n";
        sys.put_file(file, text);
        let mut xdg = APP_ITEM
            .xdg(
                Some("/home/u/.config".into()),
                Ok("/opt/dyno/paddock-dyno".into()),
                Box::new(sys.clone()),
            )
            .unwrap();
        assert_eq!((run.is_on(), xdg.is_on()), (Ok(false), Ok(false)), "it is the other one's");
        for on in [true, false] {
            run.set(on).unwrap();
            xdg.set(on).unwrap();
            assert_eq!((run.is_on(), xdg.is_on()), (Ok(on), Ok(on)));
            assert!(installed(&sys), "changed when set to {on}");
            assert_eq!(sys.file(file).as_deref(), Some(text));
        }
    }

    struct NotElevated;
    impl paddock_service::login::Elevation for NotElevated {
        fn is_full(&mut self) -> bool {
            false
        }
    }

    // ---- the Settings switch while a change runs, a cancel in the middle of one, and a stale app item

    fn switch_change(
        on: bool,
        calls: &Calls,
        gate: Option<std::sync::mpsc::Receiver<()>>,
    ) -> impl FnOnce(&crate::service_ops::OpCancel) -> Result<(), String> + Send + 'static {
        let log = calls.0.clone();
        move |_| {
            if let Some(gate) = gate {
                gate.recv_timeout(paddock_testkit::HANG_GUARD).map_err(|e| e.to_string())?;
            }
            let mut s = FakeService {
                calls: log.clone(),
                fail: false,
            };
            let mut a = FakeAutostart { calls: log, fail: false };
            apply_launch_at_login(on, Ok(()), &mut s, &mut a)
        }
    }

    fn idle(worker: &SwitchWorker) {
        while worker.busy.load(std::sync::atomic::Ordering::SeqCst) {
            std::thread::yield_now();
        }
    }

    #[test]
    fn a_change_made_while_another_runs_is_queued_and_on_then_off_ends_off_with_no_app_item() {
        let (ops, worker) = (ServiceOps::default(), SwitchWorker::default());
        let (registry, _rx) = jobs_rig();
        let calls = Calls::default();
        let (release, gate) = std::sync::mpsc::channel::<()>();
        worker
            .start(&ops, register_switch(&registry), switch_change(true, &calls, Some(gate)))
            .unwrap();
        worker
            .start(&ops, register_switch(&registry), switch_change(false, &calls, None))
            .expect("a change while one runs waits its turn; it is not dropped");
        release.send(()).unwrap();
        idle(&worker);
        assert_eq!(
            *calls.0.lock().unwrap(),
            ["service install", "autostart true", "service uninstall", "autostart false"],
            "the last change decides"
        );
    }

    #[test]
    fn of_several_changes_made_while_one_runs_only_the_last_runs() {
        let (ops, worker) = (ServiceOps::default(), SwitchWorker::default());
        let (registry, _rx) = jobs_rig();
        let calls = Calls::default();
        let (release, gate) = std::sync::mpsc::channel::<()>();
        worker
            .start(&ops, register_switch(&registry), switch_change(true, &calls, Some(gate)))
            .unwrap();
        worker
            .start(&ops, register_switch(&registry), switch_change(false, &calls, None))
            .unwrap();
        worker
            .start(&ops, register_switch(&registry), switch_change(true, &calls, None))
            .unwrap();
        release.send(()).unwrap();
        idle(&worker);
        let log = calls.0.lock().unwrap().clone();
        assert!(!log.contains(&"service uninstall".to_string()), "a superseded change ran: {log:?}");
        assert_eq!(log.last().map(String::as_str), Some("autostart true"));
    }

    #[test]
    fn the_applied_value_follows_the_change_and_goes_back_when_it_did_not_finish() {
        let value = Mutex::new(Some(true));
        // Remembered at once, before the worker starts (a second save sees it).
        *value.lock().unwrap() = Some(false);
        assert!(settle_applied(&value, false, Some(true), true, false));
        assert_eq!(*value.lock().unwrap(), Some(false), "applied");
        assert!(!settle_applied(&value, false, Some(true), false, false));
        assert_eq!(*value.lock().unwrap(), Some(true), "a failed change is not remembered as applied");
        *value.lock().unwrap() = Some(false);
        assert!(!settle_applied(&value, false, Some(true), true, true));
        assert_eq!(
            *value.lock().unwrap(),
            Some(true),
            "a cancelled change is not remembered as applied"
        );
        // A newer change has set its own value meanwhile: this one leaves it alone.
        *value.lock().unwrap() = Some(true);
        settle_applied(&value, false, Some(true), false, false);
        assert_eq!(*value.lock().unwrap(), Some(true));
        *value.lock().unwrap() = Some(false);
        settle_applied(&value, true, Some(false), false, false);
        assert_eq!(*value.lock().unwrap(), Some(false), "not this change's value");
    }

    struct CancelsAfterInstall {
        inner: FakeService,
        cancel: crate::service_ops::OpCancel,
    }

    impl paddock_service::login::LoginService for CancelsAfterInstall {
        fn install(&mut self) -> Result<(), String> {
            let r = self.inner.install();
            self.cancel.cancel();
            r
        }
        fn uninstall(&mut self) -> Result<(), String> {
            self.inner.uninstall()
        }
    }

    impl AgentService for CancelsAfterInstall {
        fn repair(&mut self, _: AnswerFn) -> Result<bool, String> {
            Ok(false)
        }
    }

    #[test]
    fn a_cancel_after_the_agent_install_registers_no_app_item_but_a_removal_still_runs() {
        let calls = Calls::default();
        let cancel = crate::service_ops::OpCancel::only_to_look();
        let mut service = CancelsAfterInstall {
            inner: FakeService {
                calls: calls.0.clone(),
                fail: false,
            },
            cancel: cancel.clone(),
        };
        let mut plain = FakeAutostart {
            calls: calls.0.clone(),
            fail: false,
        };
        let mut guarded = UnlessCancelled::new(&mut plain, &cancel);
        apply_launch_at_login(true, Ok(()), &mut service, &mut guarded).unwrap();
        assert_eq!(
            *calls.0.lock().unwrap(),
            ["service install"],
            "the cancelled change still registered the app"
        );
        // Off is never held back by a cancel: the item must not stay behind.
        guarded.set(false).unwrap();
        assert_eq!(calls.0.lock().unwrap().last().map(String::as_str), Some("autostart false"));
    }

    #[test]
    fn at_start_with_the_switch_off_the_apps_own_login_item_is_removed_and_with_it_on_it_is_written() {
        let calls = Calls::default();
        let mut a = FakeAutostart {
            calls: calls.0.clone(),
            fail: false,
        };
        assert_eq!(ensure_app_entry(false, &mut a), Ok(false));
        assert_eq!(
            *calls.0.lock().unwrap(),
            ["autostart false"],
            "a stale item stays behind a switch that is off"
        );
        assert_eq!(ensure_app_entry(true, &mut a), Ok(true));
        assert_eq!(calls.0.lock().unwrap().last().map(String::as_str), Some("autostart true"));
    }

    #[test]
    fn the_first_run_attempt_belongs_to_the_service_operations_not_to_the_process() {
        let (first, second) = (ServiceOps::default(), ServiceOps::default());
        assert!(first.first_run_attempt().claim());
        assert!(!first.first_run_attempt().claim(), "once per app");
        assert!(second.first_run_attempt().claim(), "another app state starts clean");
    }

    #[test]
    fn a_change_cancelled_after_the_agent_install_ends_with_no_app_item_and_the_old_value() {
        let calls = Calls::default();
        let cancel = crate::service_ops::OpCancel::only_to_look();
        let value = Mutex::new(Some(true));
        let mut service = CancelsAfterInstall {
            inner: FakeService {
                calls: calls.0.clone(),
                fail: false,
            },
            cancel: cancel.clone(),
        };
        let mut plain = FakeAutostart {
            calls: calls.0.clone(),
            fail: false,
        };
        let r = apply_switch_change(true, Ok(()), &mut service, &mut plain, &cancel, &value, Some(false));
        assert_eq!(r, Ok(()));
        assert_eq!(
            *calls.0.lock().unwrap(),
            ["service install"],
            "the cancelled change registered the app"
        );
        assert_eq!(*value.lock().unwrap(), Some(false), "a cancelled change was remembered as on");
        // Not cancelled: both registrations, remembered.
        let calls = Calls::default();
        let value = Mutex::new(Some(true));
        let mut service = FakeService {
            calls: calls.0.clone(),
            fail: false,
        };
        let mut plain = FakeAutostart {
            calls: calls.0.clone(),
            fail: false,
        };
        apply_switch_change(
            true,
            Ok(()),
            &mut service,
            &mut plain,
            &crate::service_ops::OpCancel::only_to_look(),
            &value,
            Some(false),
        )
        .unwrap();
        assert_eq!(*calls.0.lock().unwrap(), ["service install", "autostart true"]);
        assert_eq!(*value.lock().unwrap(), Some(true));
    }

    #[test]
    fn a_change_the_worker_refused_puts_the_remembered_value_back_and_a_started_one_leaves_it() {
        let value = Mutex::new(Some(true));
        assert!(undo_if_refused(Err("quitting".into()), &value, true, Some(false)).is_err());
        assert_eq!(*value.lock().unwrap(), Some(false));
        *value.lock().unwrap() = Some(true);
        assert!(undo_if_refused(Ok(()), &value, true, Some(false)).is_ok());
        assert_eq!(*value.lock().unwrap(), Some(true));
    }

    #[test]
    fn only_a_switch_that_is_off_removes_the_app_item() {
        let calls = Calls::default();
        let mut a = FakeAutostart {
            calls: calls.0.clone(),
            fail: false,
        };
        remove_stale_app_item(true, &mut a).unwrap();
        assert!(
            calls.0.lock().unwrap().is_empty(),
            "an item behind a switch that is on is left alone"
        );
        remove_stale_app_item(false, &mut a).unwrap();
        assert_eq!(*calls.0.lock().unwrap(), ["autostart false"]);
        let mut failing = FakeAutostart {
            calls: calls.0.clone(),
            fail: true,
        };
        assert!(
            remove_stale_app_item(false, &mut failing).is_err(),
            "a failed removal is said, not hidden"
        );
    }

    #[test]
    fn a_worker_that_panics_is_free_for_the_next_change() {
        let (ops, worker) = (ServiceOps::default(), SwitchWorker::default());
        let (registry, _rx) = jobs_rig();
        worker
            .start(&ops, register_switch(&registry), |_| -> Result<(), String> {
                panic!("a test panic")
            })
            .unwrap();
        idle(&worker);
        let (done, seen) = std::sync::mpsc::channel();
        worker
            .start(&ops, register_switch(&registry), move |_| done.send(()).map_err(|e| e.to_string()))
            .unwrap();
        seen.recv_timeout(paddock_testkit::HANG_GUARD).expect("the next change did not run");
    }

    #[test]
    fn a_change_that_panics_before_its_job_exists_is_dropped_and_the_next_one_runs() {
        let (ops, worker) = (ServiceOps::default(), SwitchWorker::default());
        let (registry, _rx) = jobs_rig();
        worker
            .start(
                &ops,
                || -> paddock_jobs::JobContext { panic!("a test panic while registering") },
                |_| Ok(()),
            )
            .unwrap();
        let (done, seen) = std::sync::mpsc::channel();
        worker
            .start(&ops, register_switch(&registry), move |_| done.send(()).map_err(|e| e.to_string()))
            .unwrap();
        seen.recv_timeout(paddock_testkit::HANG_GUARD)
            .expect("the change after the panic did not run");
        idle(&worker);
    }
}
