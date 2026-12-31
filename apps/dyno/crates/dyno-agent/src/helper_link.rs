//! The agent's side of the privileged helper (ADR 0027 WP-11): every request the agent makes of the helper goes through a
//! [`HelperTransport`] (the real one is `paddock-ipc`'s system connection, whose open flags and owner check are WP-1a's), and every
//! answer becomes the agent's own typed value. Absent, silent and foreign helpers are states, never panics, and a missing helper
//! makes a reading `Unavailable` with the reason. Logs carry the request kind, duration and outcome, never content.

use dyno_core::btm::{LoginItemsLink, LoginItemsReply};
use dyno_core::firewall::{FirewallReader, FirewallSource};
use dyno_core::helper::HelperHost;
use dyno_core::helper_counters::CounterAnswer;
use dyno_core::helper_extras::ExtrasAnswer;
use dyno_core::helper_holders::{FileHolders, SocketOwners};
use dyno_core::helper_processes::ProcessPage;
use dyno_core::helper_requests::{CounterQuery, ExtrasKind, ProcessQuery, SmartQuery, ToolKind};
use dyno_core::helper_wire::{
    assess, platform_error, HelperReply, HelperRequest, HelperState, HelperStatus, Probe, ToolStatus, HELPER_MISSING,
};
use dyno_core::inventory::MemoryLayout;
use dyno_core::network_traffic::TrafficAnswer;
use dyno_core::ports::PlatformError;
use dyno_core::read_via::ReadVia;
use dyno_core::smart::SmartReply;
use dyno_core::wake::{IfName, WolReply};
use paddock_jobs::time::Clock;
use std::sync::Arc;
use std::time::Duration;

/// How many audit entries the status asks for.
const STATUS_AUDIT: u32 = 20;

/// Why a call to the helper did not get an answer from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportError {
    /// Nothing listens on the helper's endpoint.
    Absent,
    /// The endpoint exists but nothing answered (the reason).
    Silent(String),
    /// The helper's service is starting and the endpoint is not open yet (the reason): try again in a moment.
    Starting(String),
    /// Something that is not Dyno's helper owns the endpoint (the owner's account id): never trusted.
    Foreign(String),
    /// The helper answered with an error.
    Remote {
        /// The wire code (`dyno_core::helper_wire::codes`).
        code: String,
        /// Its sentence.
        message: String,
    },
}

/// One call to the helper and its answer. Implemented over `paddock-ipc`'s system connection, and by fakes in tests.
pub trait HelperTransport: Send + Sync {
    /// Sends `request` and waits for the answer.
    fn call(&self, request: HelperRequest) -> Result<HelperReply, TransportError>;

    /// [`HelperTransport::call`] that gives up after `max` when one is given: a live reading must not wait out the long
    /// default of a request kind. The default ignores `max` (fakes that cannot hang).
    fn call_within(&self, request: HelperRequest, max: Option<Duration>) -> Result<HelperReply, TransportError> {
        let _ = max;
        self.call(request)
    }
}

/// Why a typed call failed: the agent's error, and whether the helper could not be reached at all (silent, absent, foreign) as
/// opposed to answering with a refusal. Only the first is a reason to leave a reading alone for a while.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallError {
    /// What went wrong, in words.
    pub error: PlatformError,
    /// The helper was not reached (a refusal is a answer, and is not this).
    pub unreachable: bool,
}

impl From<PlatformError> for CallError {
    fn from(error: PlatformError) -> Self {
        CallError { error, unreachable: false }
    }
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.error.fmt(f)
    }
}

/// How long a call may take: the transport's own default, or the short deadline of a live reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wait {
    /// The kind's own wait (30 s for an ordinary request, minutes for a slow one).
    Default,
    /// [`LIVE_WAIT`].
    Live,
}

/// The deadline of a live call: something a person looks at, refreshed every few seconds. A helper that does not answer in this
/// time is treated as not there for a while (the readiness backoff, [`crate::helper_first::ReadyGate`]).
pub const LIVE_WAIT: Duration = Duration::from_secs(2);

impl Wait {
    fn max(self) -> Option<Duration> {
        match self {
            Wait::Default => None,
            Wait::Live => Some(LIVE_WAIT),
        }
    }
}

/// A boxed transport is a transport: the agent's `Shared.helper` is over `Box<dyn HelperTransport>`, so real-engine tests can
/// serve a real helper dispatcher (`tests/common/helper_rig.rs`) where the real agent has the system connection.
impl HelperTransport for Box<dyn HelperTransport> {
    fn call(&self, request: HelperRequest) -> Result<HelperReply, TransportError> {
        (**self).call(request)
    }
    fn call_within(&self, request: HelperRequest, max: Option<Duration>) -> Result<HelperReply, TransportError> {
        (**self).call_within(request, max)
    }
}

/// The helper as the agent uses it.
pub struct HelperLink<T: HelperTransport> {
    transport: T,
    clock: Arc<dyn Clock>,
    /// How many calls found the helper unreachable (absent, silent or foreign). The readiness cache drops its answer when
    /// this moves ([`crate::helper_first::ReadyGate`]).
    faults: std::sync::atomic::AtomicU64,
    /// The state last logged at info, so a poll that finds the same state logs at debug (one line per change, not per poll).
    last_state: std::sync::Mutex<Option<HelperState>>,
    /// The build id of the helper program that ships with this Dyno, when it can be read. Without it builds are not compared.
    bundled_build: Option<BundledBuild>,
}

/// Reads the bundled helper's build id (the caller caches it: it hashes a file).
pub type BundledBuild = Arc<dyn Fn() -> Option<String> + Send + Sync>;

fn to_platform(e: TransportError) -> PlatformError {
    match e {
        TransportError::Absent => PlatformError::AccessDenied(HELPER_MISSING.into()),
        TransportError::Silent(why) => PlatformError::Failed(format!("The helper did not answer ({why}). Start it from Settings.")),
        TransportError::Starting(why) => PlatformError::Failed(format!("The helper is still starting ({why}). Try again in a moment.")),
        TransportError::Foreign(_) => PlatformError::AccessDenied(
            "Something other than Dyno's helper answered on its endpoint, so Dyno did not trust it. Repair the helper from Settings."
                .into(),
        ),
        TransportError::Remote { code, message } => platform_error(&code, message),
    }
}

fn unexpected(what: &str) -> PlatformError {
    PlatformError::Failed(format!(
        "The helper answered {what} with the wrong kind of reply. Update the helper from Settings."
    ))
}

impl<T: HelperTransport> HelperLink<T> {
    /// A link over `transport`; `clock` times the calls for the log.
    pub fn new(transport: T, clock: Arc<dyn Clock>) -> Self {
        HelperLink {
            transport,
            clock,
            faults: std::sync::atomic::AtomicU64::new(0),
            last_state: std::sync::Mutex::new(None),
            bundled_build: None,
        }
    }

    /// Compares the installed helper's build with the bundled one: a helper of another build of the same version, or one that
    /// cannot answer the build request, is reported as outdated.
    pub fn with_bundled_build(mut self, bundled: BundledBuild) -> Self {
        self.bundled_build = Some(bundled);
        self
    }

    /// The build id the helper reports, or `None` when it cannot answer (a helper older than the request). Not counted as a fault:
    /// an old helper answering this one request with an error is not unreachable.
    fn installed_build(&self, wait: Wait) -> Option<String> {
        let out = match wait.max() {
            None => self.transport.call(HelperRequest::Build),
            max => self.transport.call_within(HelperRequest::Build, max),
        };
        match out {
            Ok(HelperReply::Build(id)) => Some(id),
            other => {
                log::info!(Why = format!("{other:?}").chars().take(200).collect::<String>().as_str(); "Helper does not report a build");
                None
            }
        }
    }

    fn call(&self, kind: &str, request: HelperRequest) -> Result<HelperReply, TransportError> {
        self.call_in(Wait::Default, kind, request)
    }

    /// [`HelperLink::call_in`] with the failure typed.
    fn ask(&self, wait: Wait, kind: &str, request: HelperRequest) -> Result<HelperReply, CallError> {
        self.call_in(wait, kind, request).map_err(|e| CallError {
            unreachable: !matches!(e, TransportError::Remote { .. }),
            error: to_platform(e),
        })
    }

    fn call_in(&self, wait: Wait, kind: &str, request: HelperRequest) -> Result<HelperReply, TransportError> {
        let started = self.clock.monotonic();
        let out = match wait.max() {
            None => self.transport.call(request),
            max => self.transport.call_within(request, max),
        };
        let ms = self.clock.monotonic().saturating_sub(started).as_millis() as u64;
        match &out {
            Ok(_) => log::debug!(Request = kind, Ms = ms; "Helper call answered"),
            Err(TransportError::Remote { code, .. }) => log::warn!(Request = kind, Ms = ms, Code = code.as_str(); "Helper call refused"),
            Err(e) => {
                self.faults.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                log::warn!(
                    Request = kind, Ms = ms, State = format!("{e:?}").split(['(', ' ']).next().unwrap_or(""),
                    Why = format!("{e:?}").chars().take(300).collect::<String>().as_str();
                    "Helper not reachable"
                )
            }
        }
        out
    }

    /// How many calls so far found the helper unreachable.
    pub fn faults(&self) -> u64 {
        self.faults.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The clock that times the calls (the readiness cache uses the same one).
    pub fn clock(&self) -> Arc<dyn Clock> {
        self.clock.clone()
    }

    /// What Settings shows: `Info`, then the audit entries when it answered. `supported` is `Err(reason)` where the helper
    /// cannot exist (an AppImage, no polkit).
    pub fn status(&self, host: HelperHost, supported: Result<(), String>, our_version: &str) -> HelperStatus {
        self.status_in(Wait::Default, host, supported, our_version)
    }

    /// [`HelperLink::status`] whose calls wait as `wait` says (the readiness probe of the readers is live).
    pub fn status_in(&self, wait: Wait, host: HelperHost, supported: Result<(), String>, our_version: &str) -> HelperStatus {
        let probe = match self.call_in(wait, "info", HelperRequest::Info) {
            Ok(HelperReply::About(info, _)) => {
                // The audit log is for the owner and administrators; a refusal just means an empty list.
                let recent = match self.call_in(wait, "audit", HelperRequest::Audit(STATUS_AUDIT)) {
                    Ok(HelperReply::Entries(e)) => e,
                    _ => Vec::new(),
                };
                self.judge(wait, our_version, info, recent)
            }
            Ok(_) => Probe::Silent("it answered with the wrong kind of reply".into()),
            Err(TransportError::Absent) => Probe::Absent,
            Err(TransportError::Foreign(owner)) => Probe::Foreign(owner),
            Err(TransportError::Silent(why)) => Probe::Silent(why),
            Err(TransportError::Starting(why)) => Probe::Starting(why),
            Err(TransportError::Remote { code, message }) => Probe::Silent(format!("{code}: {message}")),
        };
        let status = assess(host, supported, probe, our_version);
        let mut last = self.last_state.lock().unwrap_or_else(|p| p.into_inner());
        if *last == Some(status.state) {
            log::debug!(State = format!("{:?}", status.state).as_str(); "Helper state unchanged");
        } else {
            log::info!(
                State = format!("{:?}", status.state).as_str(), Why = status.message.as_str(),
                Detail = status.detail.as_deref().unwrap_or(""), Error = status.error.as_deref().unwrap_or("");
                "Helper state"
            );
            *last = Some(status.state);
        }
        status
    }

    /// `Answered`; `AnsweredOlder` when the helper is of this API, still accepted and older than this Dyno, and a newer one ships
    /// (offered, never forced: it is not asked for its build, the version says it); `AnsweredOtherBuild` when it is of this Dyno's
    /// own version but another build than the one it ships. A newer helper is left as it is (a downgrade is never offered), and a
    /// helper of another API is never asked anything more: `Build` is only known to this API.
    fn judge(
        &self,
        wait: Wait,
        our_version: &str,
        info: dyno_core::helper_wire::HelperInfo,
        recent: Vec<dyno_core::helper_wire::AuditEntry>,
    ) -> Probe {
        use std::cmp::Ordering;
        let order = (info.api == dyno_core::helper_wire::HELPER_API)
            .then(|| dyno_core::helper_wire::compare_versions(&info.version, our_version))
            .flatten();
        if order == Some(Ordering::Greater) {
            // Every status poll gets here, so the verdict is only logged at debug level; the state change is logged once.
            log::debug!(Installed = info.version.as_str(), Dyno = our_version; "Helper is newer than this Dyno: left as it is, a downgrade is never offered");
        }
        let Some(bundled_of) = self
            .bundled_build
            .as_ref()
            .filter(|_| matches!(order, Some(Ordering::Less | Ordering::Equal)))
        else {
            return Probe::Answered(info, recent);
        };
        let bundled = bundled_of();
        if order == Some(Ordering::Less) {
            // One below the minimum is outdated by itself (assess says so); anything else older is only offered the update.
            let offer = bundled.as_deref().is_some_and(|b| !b.is_empty())
                && dyno_core::helper_wire::version_at_least(&info.version, dyno_core::helper_wire::MIN_HELPER_VERSION);
            log::debug!(Installed = info.version.as_str(), Dyno = our_version, Offered = offer; "Helper is older than this Dyno");
            return if offer {
                Probe::AnsweredOlder(info, recent)
            } else {
                Probe::Answered(info, recent)
            };
        }
        let installed = self.installed_build(wait);
        let verdict = dyno_core::helper_wire::judge_build(installed.as_deref(), bundled.as_deref());
        let (installed_text, bundled_text) = (installed.as_deref().unwrap_or("none"), bundled.as_deref().unwrap_or("unreadable"));
        if verdict == dyno_core::helper_wire::BuildVerdict::Same {
            log::debug!(Installed = installed_text, Bundled = bundled_text; "Helper build checked: same");
        } else {
            log::info!(
                Installed = installed_text, Bundled = bundled_text, Version = info.version.as_str(),
                Verdict = format!("{verdict:?}").as_str();
                "Helper build checked"
            );
        }
        match (verdict, bundled) {
            (dyno_core::helper_wire::BuildVerdict::Other, Some(bundled)) => Probe::AnsweredOtherBuild {
                info,
                recent,
                installed,
                bundled,
            },
            _ => Probe::Answered(info, recent),
        }
    }

    /// Sets the wake `tag` at `at_utc` (seconds since 1970): the helper's own caps and refusals come back as the error.
    pub fn schedule_wake(&self, tag: &dyno_core::wake::WakeTag, at_utc: i64) -> Result<(), PlatformError> {
        match self
            .call("schedule-wake", HelperRequest::ScheduleWake { tag: tag.clone(), at_utc })
            .map_err(to_platform)?
        {
            HelperReply::Wakes(_) => Ok(()),
            _ => Err(unexpected("ScheduleWake")),
        }
    }

    /// Cancels the wake `tag`; whether there was one.
    pub fn cancel_wake(&self, tag: &dyno_core::wake::WakeTag) -> Result<bool, PlatformError> {
        match self
            .call("cancel-wake", HelperRequest::CancelWake { tag: tag.clone() })
            .map_err(to_platform)?
        {
            HelperReply::WakeCancelled(b) => Ok(b),
            _ => Err(unexpected("CancelWake")),
        }
    }

    /// Dyno's pending wakes, soonest first.
    pub fn list_wakes(&self) -> Result<Vec<dyno_core::wake::WakeEntry>, PlatformError> {
        match self.call("list-wakes", HelperRequest::ListWakes).map_err(to_platform)? {
            HelperReply::Wakes(w) => Ok(w),
            _ => Err(unexpected("ListWakes")),
        }
    }

    /// The tools the helper holds for this account (from its `Info` answer); empty when it does not answer.
    pub fn tools(&self) -> Vec<ToolStatus> {
        match self.call("info", HelperRequest::Info) {
            Ok(HelperReply::About(_, view)) => view.tools,
            _ => Vec::new(),
        }
    }

    /// The firewall as the helper reads it (`pf` or `nft`), reduced to what this account may have.
    pub fn firewall(&self) -> Result<FirewallSource, PlatformError> {
        self.firewall_in(Wait::Default).map_err(|e| e.error)
    }

    /// [`HelperLink::firewall`] that waits as `wait` says and says whether the helper was reached.
    pub fn firewall_in(&self, wait: Wait) -> Result<FirewallSource, CallError> {
        match self.ask(wait, "firewall", HelperRequest::Firewall)? {
            // The helper wrote `via` too (it is part of its wire type); the agent decides who read it.
            HelperReply::Firewall(f) => Ok(f.with_via(ReadVia::Helper)),
            _ => Err(unexpected("Firewall").into()),
        }
    }

    /// One page of the process list, scoped to the caller by the helper.
    pub fn processes(&self, query: ProcessQuery) -> Result<ProcessPage, PlatformError> {
        self.processes_in(query, Wait::Default).map_err(|e| e.error)
    }

    /// [`HelperLink::processes`] that waits as `wait` says.
    pub fn processes_in(&self, query: ProcessQuery, wait: Wait) -> Result<ProcessPage, CallError> {
        match self.ask(wait, "processes", HelperRequest::Processes(query))? {
            HelperReply::Processes(p) => Ok(p),
            _ => Err(unexpected("Processes").into()),
        }
    }

    /// Per-program traffic counters (Windows), scoped to the caller.
    pub fn traffic(&self) -> Result<TrafficAnswer, PlatformError> {
        self.traffic_in(Wait::Default).map_err(|e| e.error)
    }

    /// [`HelperLink::traffic`] that waits as `wait` says.
    pub fn traffic_in(&self, wait: Wait) -> Result<TrafficAnswer, CallError> {
        match self.ask(wait, "traffic", HelperRequest::Traffic)? {
            HelperReply::Traffic(a) => Ok(a),
            _ => Err(unexpected("Traffic").into()),
        }
    }

    /// Socket inode to owning program (Linux), scoped to the caller.
    pub fn socket_owners(&self) -> Result<SocketOwners, PlatformError> {
        self.socket_owners_in(Wait::Default).map_err(|e| e.error)
    }

    /// [`HelperLink::socket_owners`] that waits as `wait` says.
    pub fn socket_owners_in(&self, wait: Wait) -> Result<SocketOwners, CallError> {
        match self.ask(wait, "socketOwners", HelperRequest::SocketOwners)? {
            HelperReply::SocketOwners(o) => Ok(o),
            _ => Err(unexpected("SocketOwners").into()),
        }
    }

    /// The programs holding the file with this device and inode (Linux). The helper never opens the file.
    pub fn file_holders(&self, dev: u64, ino: u64) -> Result<FileHolders, PlatformError> {
        self.file_holders_in(dev, ino, Wait::Default).map_err(|e| e.error)
    }

    /// [`HelperLink::file_holders`] that waits as `wait` says.
    pub fn file_holders_in(&self, dev: u64, ino: u64, wait: Wait) -> Result<FileHolders, CallError> {
        match self.ask(wait, "fileHolders", HelperRequest::FileHolders { dev, ino })? {
            HelperReply::FileHolders(h) => Ok(h),
            _ => Err(unexpected("FileHolders").into()),
        }
    }

    /// Thermal, energy and fan readings.
    pub fn counters(&self, query: CounterQuery) -> Result<Vec<CounterAnswer>, PlatformError> {
        self.counters_in(query, Wait::Default).map_err(|e| e.error)
    }

    /// [`HelperLink::counters`] that waits as `wait` says.
    pub fn counters_in(&self, query: CounterQuery, wait: Wait) -> Result<Vec<CounterAnswer>, CallError> {
        match self.ask(wait, "counters", HelperRequest::Counters(query))? {
            HelperReply::CounterValues(v) => Ok(v),
            _ => Err(unexpected("Counters").into()),
        }
    }

    /// Memory modules from the DMI table (Linux).
    pub fn memory(&self) -> Result<MemoryLayout, PlatformError> {
        self.memory_in(Wait::Default).map_err(|e| e.error)
    }

    /// [`HelperLink::memory`] that waits as `wait` says.
    pub fn memory_in(&self, wait: Wait) -> Result<MemoryLayout, CallError> {
        match self.ask(wait, "memory", HelperRequest::MemoryModules)? {
            HelperReply::Memory(m) => Ok(m),
            _ => Err(unexpected("MemoryModules").into()),
        }
    }

    /// Wake requests (Windows).
    pub fn extras(&self, kind: ExtrasKind) -> Result<ExtrasAnswer, PlatformError> {
        self.extras_in(kind, Wait::Default).map_err(|e| e.error)
    }

    /// [`HelperLink::extras`] that waits as `wait` says.
    pub fn extras_in(&self, kind: ExtrasKind, wait: Wait) -> Result<ExtrasAnswer, CallError> {
        match self.ask(wait, "extras", HelperRequest::Extras(kind))? {
            HelperReply::Extras(e) => Ok(e),
            _ => Err(unexpected("Extras").into()),
        }
    }

    /// The login items of the caller's account plus system-wide ones (macOS).
    pub fn login_items_now(&self) -> Result<LoginItemsReply, PlatformError> {
        self.login_items_now_in(Wait::Default).map_err(|e| e.error)
    }

    /// [`HelperLink::login_items_now`] that waits as `wait` says.
    pub fn login_items_now_in(&self, wait: Wait) -> Result<LoginItemsReply, CallError> {
        match self.ask(wait, "loginItems", HelperRequest::LoginItems)? {
            HelperReply::LoginItems(r) => Ok(r),
            _ => Err(unexpected("LoginItems").into()),
        }
    }

    /// SMART health of the disks the helper's own scan finds.
    pub fn smart(&self, query: SmartQuery) -> Result<SmartReply, PlatformError> {
        self.smart_in(query, Wait::Default).map_err(|e| e.error)
    }

    /// [`HelperLink::smart`] that waits as `wait` says.
    pub fn smart_in(&self, query: SmartQuery, wait: Wait) -> Result<SmartReply, CallError> {
        match self.ask(wait, "smart", HelperRequest::Smart(query))? {
            HelperReply::Smart(s) => Ok(s),
            _ => Err(unexpected("Smart").into()),
        }
    }

    /// Streams a downloaded tool package to the helper, which checks it against its own pinned size and SHA-256.
    pub fn install_tool(&self, tool: ToolKind, bytes: Vec<u8>) -> Result<ToolStatus, PlatformError> {
        match self
            .call("installTool", HelperRequest::InstallTool { tool, bytes })
            .map_err(to_platform)?
        {
            HelperReply::Installed(t) => Ok(t),
            _ => Err(unexpected("InstallTool")),
        }
    }

    /// Asks the helper to remove itself. The reply is `Bye`; the state is `Off` afterwards.
    pub fn uninstall(&self) -> Result<(), PlatformError> {
        match self.call("uninstall", HelperRequest::Uninstall).map_err(to_platform)? {
            HelperReply::Bye => Ok(()),
            _ => Err(unexpected("Uninstall")),
        }
    }

    /// The helper's own log lines for the diagnostics bundle.
    pub fn log_tail(&self, lines: u32) -> Result<Vec<String>, PlatformError> {
        self.log_tail_in(lines, Wait::Default).map_err(|e| e.error)
    }

    /// [`HelperLink::log_tail`] that waits as `wait` says.
    pub fn log_tail_in(&self, lines: u32, wait: Wait) -> Result<Vec<String>, CallError> {
        match self.ask(wait, "logTail", HelperRequest::LogTail(lines))? {
            HelperReply::Log(l) => Ok(l),
            _ => Err(unexpected("LogTail").into()),
        }
    }

    /// The Wake-on-LAN modes of a network interface (Linux), read by the helper; modes only.
    pub fn wol_state_in(&self, ifname: IfName, wait: Wait) -> Result<WolReply, CallError> {
        match self.ask(wait, "wolState", HelperRequest::WolState { ifname })? {
            HelperReply::Wol(w) => Ok(w),
            _ => Err(unexpected("WolState").into()),
        }
    }

    /// Whether the helper answers right now (cheap: one `Info`).
    pub fn is_ready(&self, host: HelperHost, our_version: &str) -> bool {
        self.status(host, Ok(()), our_version).state.usable()
    }
}

impl<T: HelperTransport> LoginItemsLink for HelperLink<T>
where
    T: 'static,
{
    fn login_items(&mut self) -> Result<LoginItemsReply, PlatformError> {
        self.login_items_now()
    }
}

impl<T: HelperTransport> FirewallReader for HelperLink<T> {
    fn read(&self) -> Result<FirewallSource, PlatformError> {
        self.firewall()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_core::firewall::RuleSource;
    use dyno_core::helper_policy::Visibility;
    use dyno_core::helper_wire::{codes, CallerView, HelperInfo, HELPER_API, MIN_HELPER_VERSION};
    use dyno_core::read_via::ReadVia;
    use paddock_jobs::time::FakeClock;
    use std::sync::Mutex;

    /// Answers each request kind from a script and records the order of calls.
    struct Script {
        answers: Mutex<Vec<Result<HelperReply, TransportError>>>,
        seen: Mutex<Vec<HelperRequest>>,
        waits: Mutex<Vec<Option<std::time::Duration>>>,
    }
    impl HelperTransport for Script {
        fn call(&self, request: HelperRequest) -> Result<HelperReply, TransportError> {
            self.call_within(request, None)
        }
        fn call_within(&self, request: HelperRequest, max: Option<std::time::Duration>) -> Result<HelperReply, TransportError> {
            self.seen.lock().unwrap().push(request);
            self.waits.lock().unwrap().push(max);
            self.answers.lock().unwrap().remove(0)
        }
    }

    fn link(answers: Vec<Result<HelperReply, TransportError>>) -> HelperLink<Script> {
        HelperLink::new(
            Script {
                answers: Mutex::new(answers),
                seen: Mutex::new(Vec::new()),
                waits: Mutex::new(Vec::new()),
            },
            Arc::new(FakeClock::new()),
        )
    }

    fn about(version: &str, api: u32) -> HelperReply {
        HelperReply::About(
            HelperInfo {
                version: version.into(),
                api,
                host: HelperHost::Linux,
                agent_exe: "/x".into(),
            },
            CallerView {
                scope: Visibility::Full,
                tools: vec![],
            },
        )
    }

    #[test]
    fn a_helper_of_another_build_or_one_that_cannot_name_its_build_is_outdated() {
        let w = HelperHost::Linux;
        type Answers = Vec<Result<HelperReply, TransportError>>;
        let head = || -> Answers { vec![Ok(about(MIN_HELPER_VERSION, HELPER_API)), Ok(HelperReply::Entries(vec![]))] };
        let with = |tail: Option<Result<HelperReply, TransportError>>| -> Answers {
            let mut a = head();
            a.extend(tail);
            a
        };
        let unknown_request = || TransportError::Remote {
            code: codes::UNSUPPORTED.into(),
            message: "unreadable request".into(),
        };
        // (answers, the bundled build, the state, whether the helper was asked for its build)
        let cases: Vec<(Answers, Option<&str>, HelperState, bool)> = vec![
            (
                with(Some(Ok(HelperReply::Build("aaaa".into())))),
                Some("aaaa"),
                HelperState::Ready,
                true,
            ),
            (
                with(Some(Ok(HelperReply::Build("aaaa".into())))),
                Some("bbbb"),
                HelperState::Outdated,
                true,
            ),
            (with(Some(Err(unknown_request()))), Some("bbbb"), HelperState::Outdated, true),
            (
                with(Some(Err(TransportError::Silent("closed".into())))),
                Some("bbbb"),
                HelperState::Outdated,
                true,
            ),
            (with(Some(Ok(HelperReply::Bye))), Some("bbbb"), HelperState::Outdated, true),
            // The bundled program cannot be read: nothing to compare, the helper is taken as it is.
            (with(Some(Ok(HelperReply::Build("aaaa".into())))), None, HelperState::Ready, true),
            (with(Some(Err(unknown_request()))), None, HelperState::Ready, true),
            // An old version or API is outdated by itself and is not asked for its build.
            (
                vec![Ok(about("1.0.0", HELPER_API)), Ok(HelperReply::Entries(vec![]))],
                Some("bbbb"),
                HelperState::Outdated,
                false,
            ),
        ];
        for (answers, bundled, want, asked) in cases {
            let bundled = bundled.map(str::to_string);
            let l = link(answers).with_bundled_build(Arc::new(move || bundled.clone()));
            assert_eq!(l.status(w, Ok(()), "1.1.0").state, want, "{want:?}");
            let seen = l.transport.seen.lock().unwrap().clone();
            assert_eq!(seen.contains(&HelperRequest::Build), asked, "{seen:?}");
            assert_eq!(l.faults(), 0, "a helper that cannot name its build is not an unreachable one");
        }
        // A helper of a newer version than this Dyno is never judged by build (a downgrade is not offered): Ready, not asked.
        let l = link(vec![Ok(about("1.2.0", HELPER_API)), Ok(HelperReply::Entries(vec![]))])
            .with_bundled_build(Arc::new(|| Some("bbbb".into())));
        assert_eq!(l.status(w, Ok(()), "1.1.0").state, HelperState::Ready);
        assert!(!l.transport.seen.lock().unwrap().contains(&HelperRequest::Build));
        // Without a bundled program to compare with (a test rig, a build without a helper) the build is never asked.
        let l = link(head());
        assert_eq!(l.status(w, Ok(()), "1.1.0").state, HelperState::Ready);
        assert!(!l.transport.seen.lock().unwrap().contains(&HelperRequest::Build));
    }

    #[test]
    fn an_older_helper_of_this_api_is_offered_the_newer_bundled_one_and_a_newer_one_is_left() {
        let w = HelperHost::Linux;
        let seen_build = |l: &HelperLink<Script>| l.transport.seen.lock().unwrap().contains(&HelperRequest::Build);
        let bundled = || Arc::new(|| Some("bbbb".to_string())) as BundledBuild;
        // (installed version, this Dyno's version, the build the helper reports, the state, whether it was asked for its build)
        let cases = [
            // Older and still accepted: the version alone says there is something newer to offer, whatever the build ids say,
            // and readings go on (UpdateAvailable, never Outdated). The helper is not asked for its build.
            ("1.1.0", "1.1.1", Some("bbbb"), HelperState::UpdateAvailable, false),
            ("1.1.0", "1.1.1", Some("aaaa"), HelperState::UpdateAvailable, false),
            ("1.1.0", "1.1.1", None, HelperState::UpdateAvailable, false),
            ("1.1.1-beta.2", "1.1.1", Some("aaaa"), HelperState::UpdateAvailable, false),
            // Below the minimum is outdated by itself.
            ("1.0.9", "1.1.1", Some("aaaa"), HelperState::Outdated, false),
            // Equal stays a no-op when the build is the same; a newer helper is never offered a downgrade and not asked.
            ("1.1.1", "1.1.1", Some("bbbb"), HelperState::Ready, true),
            ("1.1.1+build.7", "1.1.1", Some("bbbb"), HelperState::Ready, true),
            ("1.2.0", "1.1.1", Some("aaaa"), HelperState::Ready, false),
            ("1.1.1", "1.1.1-beta.2", Some("aaaa"), HelperState::Ready, false),
        ];
        for (installed, ours, build, want, asked) in cases {
            let tail = match build {
                Some(b) => Ok(HelperReply::Build(b.into())),
                None => Err(TransportError::Remote {
                    code: codes::UNSUPPORTED.into(),
                    message: "unreadable request".into(),
                }),
            };
            let l = link(vec![Ok(about(installed, HELPER_API)), Ok(HelperReply::Entries(vec![])), tail]).with_bundled_build(bundled());
            let s = l.status(w, Ok(()), ours);
            assert_eq!(s.state, want, "installed {installed}, Dyno {ours}, build {build:?}");
            assert_eq!(seen_build(&l), asked, "installed {installed}, Dyno {ours}");
        }
    }

    #[test]
    fn a_helper_of_another_api_is_never_asked_for_its_build() {
        // `Build` is only known to this API: another API's helper could decode it as something else, whatever its version says.
        for (installed, ours) in [("1.1.0", "1.1.0"), ("1.1.0", "1.1.1"), ("1.0.0", "1.1.1"), ("1.2.0", "1.1.1")] {
            for api in [HELPER_API + 1, HELPER_API.saturating_sub(1)] {
                let l = link(vec![Ok(about(installed, api)), Ok(HelperReply::Entries(vec![]))])
                    .with_bundled_build(Arc::new(|| Some("bbbb".to_string())));
                let s = l.status(HelperHost::Linux, Ok(()), ours);
                assert_eq!(s.state, HelperState::Outdated, "{installed} API {api} under Dyno {ours}");
                assert!(
                    !l.transport.seen.lock().unwrap().contains(&HelperRequest::Build),
                    "{installed} API {api}"
                );
            }
        }
    }

    #[test]
    fn readings_keep_working_while_a_newer_bundled_helper_is_offered() {
        // ADR 0027 section 4: the newer bundled helper is offered, never forced. An older accepted helper still answers, so the
        // readings go on through it and the status carries the offer.
        let l = link(vec![
            Ok(about("1.1.0", HELPER_API)),
            Ok(HelperReply::Entries(vec![])),
            Ok(HelperReply::Build("aaaa".into())),
        ])
        .with_bundled_build(Arc::new(|| Some("bbbb".to_string())));
        let s = l.status(HelperHost::Linux, Ok(()), "1.1.1");
        assert_eq!(
            crate::helper_first::Availability::from_status(&s),
            crate::helper_first::Availability::Ready,
            "{s:?}"
        );
        assert!(
            s.message.contains("newer helper ships with this Dyno") && s.message.contains("1.1.0") && s.message.contains("1.1.1"),
            "{}",
            s.message
        );
        assert!(s.error.is_none());
    }

    #[test]
    fn status_covers_every_helper_state() {
        let w = HelperHost::Windows;
        type Answers = Vec<Result<HelperReply, TransportError>>;
        let cases: Vec<(Answers, Result<(), String>, HelperState)> = vec![
            (vec![Err(TransportError::Absent)], Ok(()), HelperState::Off),
            (
                vec![Err(TransportError::Absent)],
                Err("no helper in this build".into()),
                HelperState::NotIncluded,
            ),
            (
                vec![Err(TransportError::Silent("timed out".into()))],
                Ok(()),
                HelperState::NotRunning,
            ),
            (
                vec![Err(TransportError::Starting("the service is StartPending".into()))],
                Ok(()),
                HelperState::Starting,
            ),
            (
                vec![Err(TransportError::Foreign("S-1-5-21-1".into()))],
                Ok(()),
                HelperState::Foreign,
            ),
            (
                vec![Ok(about("1.0.0", HELPER_API)), Ok(HelperReply::Entries(vec![]))],
                Ok(()),
                HelperState::Outdated,
            ),
            (
                vec![Ok(about(MIN_HELPER_VERSION, HELPER_API - 1)), Ok(HelperReply::Entries(vec![]))],
                Ok(()),
                HelperState::Outdated,
            ),
            (
                vec![Ok(about(MIN_HELPER_VERSION, HELPER_API)), Ok(HelperReply::Entries(vec![]))],
                Ok(()),
                HelperState::Ready,
            ),
            // A caller who may not read the audit log still sees Ready.
            (
                vec![
                    Ok(about(MIN_HELPER_VERSION, HELPER_API)),
                    Err(TransportError::Remote {
                        code: codes::REFUSED.into(),
                        message: "owner only".into(),
                    }),
                ],
                Ok(()),
                HelperState::Ready,
            ),
            (vec![Ok(HelperReply::Bye)], Ok(()), HelperState::NotRunning),
        ];
        for (answers, supported, want) in cases {
            assert_eq!(link(answers).status(w, supported, "1.1.0").state, want);
        }
    }

    #[test]
    fn readings_without_a_helper_say_so_and_remote_errors_keep_their_meaning() {
        let l = link(vec![
            Err(TransportError::Absent),
            Err(TransportError::Remote {
                code: codes::TIMEOUT.into(),
                message: "slow".into(),
            }),
        ]);
        assert!(matches!(l.firewall(), Err(PlatformError::AccessDenied(m)) if m.contains("helper")));
        assert!(matches!(l.smart(SmartQuery::default()), Err(PlatformError::Timeout(m)) if m == "slow"));
        let l = link(vec![Err(TransportError::Foreign("S-1-5-21-9".into()))]);
        assert!(matches!(l.uninstall(), Err(PlatformError::AccessDenied(m)) if m.contains("did not trust")));
        let l = link(vec![Err(TransportError::Silent("pipe busy".into()))]);
        assert!(matches!(l.log_tail(10), Err(PlatformError::Failed(m)) if m.contains("pipe busy")));
    }

    #[test]
    fn a_wrong_kind_of_reply_is_an_error_not_a_panic() {
        let l = link(vec![Ok(HelperReply::Bye), Ok(HelperReply::Bye), Ok(HelperReply::Bye)]);
        assert!(matches!(l.firewall(), Err(PlatformError::Failed(m)) if m.contains("Update the helper")));
        assert!(l.smart(SmartQuery::default()).is_err());
        assert!(l.install_tool(ToolKind::Smartmontools, vec![1]).is_err());
    }

    #[test]
    fn answers_pass_through_and_requests_carry_exactly_what_was_asked() {
        let src = FirewallSource::new(RuleSource::Pf);
        let l = link(vec![
            Ok(HelperReply::Firewall(Box::new(src.clone()))),
            Ok(HelperReply::Installed(ToolStatus {
                tool: ToolKind::Smartmontools,
                installed: Some("7.5".into()),
            })),
            Ok(HelperReply::Bye),
        ]);
        assert_eq!(l.firewall().unwrap(), src.clone().with_via(ReadVia::Helper));
        assert_eq!(
            l.install_tool(ToolKind::Smartmontools, vec![9, 9]).unwrap().installed.as_deref(),
            Some("7.5")
        );
        l.uninstall().unwrap();
        let seen = l.transport.seen.lock().unwrap();
        assert_eq!(
            *seen,
            [
                HelperRequest::Firewall,
                HelperRequest::InstallTool {
                    tool: ToolKind::Smartmontools,
                    bytes: vec![9, 9]
                },
                HelperRequest::Uninstall
            ]
        );
    }

    #[test]
    fn whatever_the_helper_wrote_in_via_the_agent_says_helper() {
        // `FirewallSource.via` travels on the helper wire (HELPER_API 5), so the helper could send anything; the agent decides.
        let lie = FirewallSource::new(RuleSource::Pf).with_via(ReadVia::unavailable("made up"));
        let l = link(vec![Ok(HelperReply::Firewall(Box::new(lie)))]);
        assert_eq!(l.firewall().unwrap().via, ReadVia::Helper);
    }

    #[test]
    fn a_wait_is_passed_to_the_transport_and_a_plain_call_has_none() {
        let l = link(vec![Ok(HelperReply::Memory(dyno_core::inventory::MemoryLayout::TotalOnly {
            total: 1,
            reason: dyno_core::inventory::Unavailable::failed("x"),
        }))]);
        l.memory_in(Wait::Live).unwrap();
        assert_eq!(*l.transport.waits.lock().unwrap(), [Some(LIVE_WAIT)]);
    }

    #[test]
    fn login_items_come_through_the_link_trait() {
        let reply = LoginItemsReply {
            items: vec![],
            truncated: 0,
            other_accounts: 4,
        };
        let mut l = link(vec![Ok(HelperReply::LoginItems(reply.clone())), Err(TransportError::Absent)]);
        assert_eq!(l.login_items().unwrap(), reply);
        assert!(matches!(l.login_items(), Err(PlatformError::AccessDenied(_))));
    }
}
