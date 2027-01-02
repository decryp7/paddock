//! Debrief's services in the shared health: what reports into each, and what Debrief itself has to remember about them.

use crate::engine::store_failure::StoreFailure;
use crate::sync::lock;
use paddock_health::{Cause, RepairAction, RepairRefused, ServiceSpec, ServiceState, Sink, Snapshot};
use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex, RwLock};

pub const STORE: &str = "store";
pub const AI: &str = "ai";
pub const PLUGINS: &str = "plugins";
pub const BROWSER: &str = "browser";
pub const DOWNLOADS: &str = "downloads";

/// Every service and what the user calls it, in the order the status bar lists them.
pub const CATALOG: [(&str, &str); 5] = [
    (STORE, "the log store"),
    (AI, "the AI assistant"),
    (PLUGINS, "plugins"),
    (BROWSER, "the research browser"),
    (DOWNLOADS, "downloads"),
];

#[derive(Default)]
struct Extra {
    store_failure: Option<StoreFailure>,
    /// Quarantined plugins: id, then what happened.
    plugins: BTreeMap<String, String>,
    /// Download jobs that are not "downloads" (the browser install reports as the browser).
    other_jobs: HashSet<u64>,
    failed_download: Option<u64>,
    /// Services whose process a memory cap stopped, with the cause (and "Raise the cap…" advice) to keep until it is repaired.
    cap_stops: BTreeMap<&'static str, Cause>,
    /// Plugins a memory cap stopped: id, then the advice.
    plugin_caps: BTreeMap<String, u32>,
    /// No browser was found at the last start: its outage offers Install, not Settings.
    browser_missing: bool,
}

impl Extra {
    /// `service` was repaired, so what was known of its outage is over.
    fn repaired(&mut self, service: &str) {
        match service {
            STORE => {
                self.store_failure = None;
                self.cap_stops.remove(STORE);
            }
            PLUGINS => {
                self.plugins.clear();
                self.plugin_caps.clear();
            }
            DOWNLOADS => self.failed_download = None,
            _ => {}
        }
    }
}

/// The Settings section of the research browser (`browser::SECTION`).
pub const BROWSER_SETTINGS: &str = "browser";

/// What the research browsers' life cycles mean for health, kept apart from the browser module's types.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserService {
    /// None running, running, or ended (by the user or Debrief): nothing is wrong.
    Idle,
    /// A browser is being started.
    Starting,
    /// The last start of a window's browser failed.
    LaunchFailed,
}

/// What the AI assistant's state means for health, kept apart from the AI module's DTO so this stays testable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiHealth {
    /// Pitwall serves a model, or nothing was asked of it: nothing is wrong.
    Fine,
    /// Pitwall is not usable or went away mid-session; `reason` says why (ADR 0059, ADR 0070).
    EngineLost,
}

pub struct Health {
    /// As the status bar shows them.
    pub(crate) parts: Arc<paddock_health::Health>,
    extra: Arc<Mutex<Extra>>,
}

static CURRENT: RwLock<Option<Arc<Health>>> = RwLock::new(None);

#[cfg(test)]
thread_local! {
    static TEST: std::cell::RefCell<Option<Arc<Health>>> = const { std::cell::RefCell::new(None) };
}

/// The app's health, for code that has no app handle (the engine's error mapping, the renderer). Tests set their own
/// for the calling thread with [`use_in_this_thread`].
pub fn current() -> Option<Arc<Health>> {
    #[cfg(test)]
    if let Some(h) = TEST.with(|t| t.borrow().clone()) {
        return Some(h);
    }
    CURRENT.read().unwrap_or_else(|p| p.into_inner()).clone()
}

/// Makes `h` the app's health (call once from `setup`).
pub fn install(h: Arc<Health>) {
    *CURRENT.write().unwrap_or_else(|p| p.into_inner()) = Some(h);
}

#[cfg(test)]
pub fn use_in_this_thread(h: Arc<Health>) {
    TEST.with(|t| *t.borrow_mut() = Some(h));
}

impl Health {
    pub fn new(sink: Sink) -> Arc<Health> {
        let services = CATALOG.iter().map(|(id, label)| ServiceSpec::new(*id, *label)).collect();
        Arc::new(Health {
            parts: paddock_health::Health::new(services, sink).expect("the catalog's ids are valid and differ"),
            extra: Arc::default(),
        })
    }

    pub fn snapshot(&self) -> Snapshot {
        self.parts.snapshot()
    }

    pub fn state(&self, service: &str) -> Option<ServiceState> {
        self.parts.state(service)
    }

    /// What repairs `service` (the shell's own code: it never asks the service).
    pub fn set_repair(&self, service: &'static str, repair: impl Fn() -> Result<(), Cause> + Send + Sync + 'static) {
        let extra = self.extra.clone();
        let known = self.parts.set_repair(service, move || {
            repair()?;
            lock(&extra).repaired(service);
            Ok(())
        });
        debug_assert!(known, "{service} is not in the catalog");
    }

    // ---- the log store ----

    /// The store worker did not start or stopped (`detail` is the technical chain).
    pub fn store_failed(&self, failure: StoreFailure, detail: &str) {
        {
            let mut x = lock(&self.extra);
            // A worker the memory cap stopped keeps its own cause (and its advice): the later failures are its symptoms.
            if x.cap_stops.contains_key(STORE) && matches!(failure, StoreFailure::Crashed | StoreFailure::Other) {
                return;
            }
            x.cap_stops.remove(STORE);
            x.store_failure = Some(failure);
        }
        let cause = Cause::new(failure.message()).hint(failure.hint()).detail(detail);
        let state = if failure == StoreFailure::Quarantined {
            ServiceState::Quarantined
        } else {
            ServiceState::Down
        };
        let repair = if state == ServiceState::Quarantined {
            RepairAction::Reset
        } else {
            RepairAction::Restart
        };
        self.parts.set(STORE, state, Some(cause), Some(repair));
    }

    /// The store worker runs.
    pub fn store_running(&self) {
        lock(&self.extra).repaired(STORE);
        self.parts.ok(STORE);
    }

    /// What the store probe should do now, given the supervisor's state (see [`probe_store`]).
    pub fn store_failure(&self) -> Option<StoreFailure> {
        lock(&self.extra).store_failure
    }

    // ---- the AI assistant (Pitwall) ----

    pub fn ai(&self, health: AiHealth, reason: Option<&str>) {
        let reason = reason.unwrap_or("").trim();
        match health {
            AiHealth::Fine => {
                self.parts.ok(AI);
            }
            AiHealth::EngineLost => {
                let cause = Cause::new("Pitwall is not answering Debrief.")
                    .hint("Open Pitwall and connect Debrief to it (Settings ▸ AI), then choose Try again.")
                    .detail(reason);
                self.parts.set(AI, ServiceState::Degraded, Some(cause), Some(RepairAction::Retry));
            }
        }
    }

    // ---- memory caps ----

    /// The memory watcher stopped a process over its cap. `cause` carries the "Raise the cap…" advice. The store worker is
    /// down until repaired (Try again); a plugin joins the plugins service with the advice.
    pub fn memory_stopped(&self, service: &'static str, plugin: Option<&str>, cause: Cause) {
        match (service, plugin) {
            (PLUGINS, Some(id)) => {
                let suggested = cause.raise_cap.as_ref().map_or(0, |c| c.suggested_mb);
                {
                    let mut x = lock(&self.extra);
                    x.plugin_caps.insert(id.to_string(), suggested);
                    x.plugins.insert(id.to_string(), cause.message.clone());
                }
                self.publish_plugins();
            }
            _ => {
                lock(&self.extra).cap_stops.insert(service, cause.clone());
                self.parts.set(service, ServiceState::Down, Some(cause), Some(RepairAction::Retry));
            }
        }
    }

    // ---- plugins ----

    /// Plugin `id` ("name") was switched off after repeated failures. One service for all plugins: the cause lists them.
    pub fn plugin_quarantined(&self, id: &str, name: &str, message: &str) {
        lock(&self.extra).plugins.insert(id.to_string(), format!("{name}: {message}"));
        self.publish_plugins();
    }

    /// Plugin `id` may run again.
    pub fn plugin_reset(&self, id: &str) {
        {
            let mut x = lock(&self.extra);
            x.plugins.remove(id);
            x.plugin_caps.remove(id);
        }
        self.publish_plugins();
    }

    /// The ids of the plugins switched off now.
    pub fn quarantined_plugins(&self) -> Vec<String> {
        lock(&self.extra).plugins.keys().cloned().collect()
    }

    fn publish_plugins(&self) {
        let (plugins, caps) = {
            let x = lock(&self.extra);
            (x.plugins.clone(), x.plugin_caps.clone())
        };
        if plugins.is_empty() {
            self.parts.ok(PLUGINS);
            return;
        }
        let ids: Vec<&str> = plugins.keys().map(String::as_str).collect();
        let message = match ids.len() {
            1 => format!("The plugin {} was switched off after it failed several times.", ids[0]),
            n => format!("{n} plugins were switched off after they failed several times: {}.", ids.join(", ")),
        };
        let detail = plugins.values().cloned().collect::<Vec<_>>().join("\n");
        let mut cause = Cause::new(message)
            .hint("Choose Allow again to let them run. If they stop again, update or disable the plugin in Plugins.")
            .detail(detail);
        if let Some((id, mb)) = caps.iter().next() {
            cause = cause.raise_cap(format!("plugin:{id}"), *mb);
        }
        self.parts
            .set(PLUGINS, ServiceState::Quarantined, Some(cause), Some(RepairAction::LiftQuarantine));
    }

    // ---- the research browser ----

    /// No browser could be started (`why` is the engine's message).
    pub fn browser_missing(&self, why: &str) {
        let cause = Cause::new("The research browser is not available.")
            .hint("Install the downloaded Chromium (Repair), or install Edge, Chrome or Chromium.")
            .detail(why);
        lock(&self.extra).browser_missing = true;
        self.parts.down(BROWSER, cause, Some(RepairAction::Install));
    }

    pub fn browser_available(&self) {
        lock(&self.extra).browser_missing = false;
        self.parts.ok(BROWSER);
    }

    /// The research browsers' life cycle as one service state (see `browser::lifecycle::service_of`).
    /// A failed start keeps the "no browser was found" outage (with Install) when that is why it failed.
    pub fn browser_lifecycle(&self, service: BrowserService) {
        match service {
            BrowserService::Idle => {
                self.browser_available();
            }
            BrowserService::Starting => {
                lock(&self.extra).browser_missing = false;
                self.parts.set(BROWSER, ServiceState::Starting, None, None);
            }
            BrowserService::LaunchFailed if lock(&self.extra).browser_missing => {}
            BrowserService::LaunchFailed => {
                let cause = Cause::new("The research browser could not be started.")
                    .hint("Choose another browser, or download Chromium, in Settings ▸ Web browser. The log has the details.")
                    .settings(BROWSER_SETTINGS);
                self.parts.down(BROWSER, cause, Some(RepairAction::OpenSettings));
            }
        }
    }

    // ---- downloads ----

    /// A download (model, runtime) failed; `job` is the job to run again.
    pub fn download_failed(&self, job: u64, title: &str, error: &str) {
        {
            let mut x = lock(&self.extra);
            if x.other_jobs.contains(&job) {
                return;
            }
            x.failed_download = Some(job);
        }
        let cause = Cause::new(format!("A download failed: {title}."))
            .hint("Check the connection, then choose Try again.")
            .detail(error);
        self.parts.down(DOWNLOADS, cause, Some(RepairAction::Retry));
    }

    /// A download finished.
    pub fn download_done(&self, job: u64) {
        let mut x = lock(&self.extra);
        if x.other_jobs.contains(&job) {
            return;
        }
        x.failed_download = None;
        drop(x);
        self.parts.ok(DOWNLOADS);
    }

    /// The job the download repair runs again.
    pub fn failed_download(&self) -> Option<u64> {
        lock(&self.extra).failed_download
    }

    /// A download job that reports as another service (the browser install): downloads ignores it.
    pub fn ignore_download_job(&self, job: u64) {
        lock(&self.extra).other_jobs.insert(job);
    }

    // ---- repair ----

    /// Starts the repair of `service` beside the caller and gives how all services stand then. The state is `repairing` until it ends, then
    /// `ok`, or `down` again with the new cause.
    pub fn repair(&self, service: &str) -> Result<Snapshot, RepairRefused> {
        self.parts.repair(service)
    }
}

/// What the store probe does for the supervisor's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreProbe {
    Nothing,
    /// The worker runs: the service is ok.
    Running,
    /// The supervisor stopped it for repeated crashes.
    Quarantined,
    /// It crashed and nobody asked it since: start it again (the supervisor's crash ledger bounds this).
    Restart,
}

/// Decides from the supervisor's state, the service's state now and why it failed.
pub fn probe_store(running: bool, quarantined: bool, now: ServiceState, failure: Option<StoreFailure>) -> StoreProbe {
    if quarantined {
        return if now == ServiceState::Quarantined {
            StoreProbe::Nothing
        } else {
            StoreProbe::Quarantined
        };
    }
    if running {
        return if now == ServiceState::Ok {
            StoreProbe::Nothing
        } else {
            StoreProbe::Running
        };
    }
    match (now, failure) {
        (ServiceState::Down, Some(StoreFailure::Crashed | StoreFailure::Other)) => StoreProbe::Restart,
        _ => StoreProbe::Nothing,
    }
}

#[cfg(test)]
mod tests;

// ---- reporting for code without a handle on the Health value ----

/// Whether `service` is not working now according to the app's health (false when there is none).
pub fn is_in_outage(service: &str) -> bool {
    current().and_then(|h| h.state(service)).is_some_and(|s| s.is_problem())
}

/// The memory watcher stopped `process` over its cap (`name`, `cap_mb` and `used_mb` for the message, `suggested_mb` to offer).
pub fn report_memory_stopped(stop: &crate::performance::watch::Stop) {
    if let Some(h) = current() {
        h.memory_stopped(stop.service, stop.plugin.as_deref(), stop.cause.clone());
    }
}

/// The store worker did not start or stopped.
pub fn report_store_failed(failure: StoreFailure, detail: &str) {
    if let Some(h) = current() {
        h.store_failed(failure, detail);
    }
}

/// No browser could be started.
pub fn report_browser_missing(why: &str) {
    if let Some(h) = current() {
        h.browser_missing(why);
    }
}

/// A browser can be started now.
pub fn report_browser_available() {
    if let Some(h) = current() {
        h.browser_available();
    }
}

/// Plugin `id` was switched off after repeated failures.
pub fn report_plugin_quarantined(id: &str, message: &str) {
    if let Some(h) = current() {
        h.plugin_quarantined(id, id, message);
    }
}

/// Plugin `id` may run again.
pub fn report_plugin_reset(id: &str) {
    if let Some(h) = current() {
        h.plugin_reset(id);
    }
}
