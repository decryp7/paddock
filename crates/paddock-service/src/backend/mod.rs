//! One [`Backend`] per registration mechanism, all over the [`System`](crate::port::System) port, so the repair
//! sequence and the plan are the same everywhere and every backend is tested with the fake:
//!
//! | Mechanism | Backend | Used for |
//! |---|---|---|
//! | `SMAppService` agent from the bundle | [`LaunchdBundled`] | the macOS app (Pitwall, Pitcrew, Dyno) |
//! | plist file + `launchctl bootstrap` | [`LaunchdFile`] | development builds, launch daemons (Debrief's agent) |
//! | systemd user or system unit | [`Systemd`] | Linux |
//! | `HKCU\…\Run` value | [`WindowsRun`] | per-user agents on Windows (Dyno) |
//! | Service Control Manager | [`WindowsService`] | inside the elevated `<program> install` |
//! | the same through Windows' prompt | [`ElevatedWindowsService`] | the app's Install and Repair buttons |
#![cfg_attr(
    not(test),
    deny(
        clippy::let_underscore_must_use,
        clippy::let_underscore_future,
        clippy::let_underscore_untyped
    )
)]

mod launchd;
pub(crate) mod scm_setup;
mod systemd;
pub(crate) mod windows;

pub use launchd::{LaunchdBundled, LaunchdFile};
pub use systemd::Systemd;
pub use windows::{ElevatedWindowsService, WindowsRun, WindowsService};

use crate::error::ServiceError;
use crate::paths::{is_appimage_path, launchd_plist_path, systemd_unit_path};
use crate::port::{AppServiceStatus, Output, RegisterError, RunError, System};
use crate::spec::{Kind, ServiceSpec};
use paddock_env::{Os, Vars};
use paddock_proc::RunState;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How the background process is registered.
#[cfg_attr(test, derive(ts_rs::TS))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mechanism {
    /// A launch agent or daemon inside the app bundle, registered through `SMAppService`.
    LaunchdBundled,
    /// A launchd plist file loaded with `launchctl bootstrap`.
    LaunchdFile,
    /// A systemd user unit.
    SystemdUser,
    /// A systemd system unit.
    SystemdSystem,
    /// The per-user `Run` value.
    WindowsRun,
    /// A Windows service.
    WindowsService,
}

impl Mechanism {
    /// Words for messages.
    pub fn describe(self) -> &'static str {
        match self {
            Mechanism::LaunchdBundled | Mechanism::LaunchdFile => "launch agent",
            Mechanism::SystemdUser => "systemd user service",
            Mechanism::SystemdSystem => "systemd service",
            Mechanism::WindowsRun => "start-up entry",
            Mechanism::WindowsService => "Windows service",
        }
    }
}

/// What the OS holds as the registration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Registration {
    /// Nothing is registered.
    Absent,
    /// Registered and allowed.
    Registered,
    /// Registered, waiting for the user's approval (macOS Login Items).
    NeedsApproval,
    /// The user switched it off (Login Items, Task Manager > Startup, Services, `systemctl disable`).
    SwitchedOff,
    /// It cannot be registered from here; the text says why and what to do.
    Unavailable(String),
}

/// What the OS says about the running job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Job {
    /// The OS has no job.
    Absent,
    /// It runs.
    Running,
    /// Known but not running.
    NotRunning,
    /// The OS refuses to start what is registered (macOS: EX_CONFIG, a stale launch constraint).
    Refused,
    /// The OS does not say (a `Run` entry; a helper that did not answer).
    Unknown,
    /// Stopped with an error: the OS keeps how the last process ended (ADR 0054 section 1.1).
    Failed(LastExit),
}

impl Job {
    /// What the OS said, in words for a failure message (what it said, never a guessed reason).
    pub fn describe(self) -> String {
        match self {
            Job::Absent => "the OS does not know the job".into(),
            Job::Running => "running".into(),
            Job::NotRunning => "not running".into(),
            Job::Refused => "not running, the OS refuses to start it (spawn failed, exit code 78 or a stale launch constraint)".into(),
            Job::Unknown => "the OS did not say".into(),
            Job::Failed(exit) => format!("not running, it stopped with {exit}"),
        }
    }
}

/// How the job's last process ended, as the OS reports it (typed, never free text).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LastExit {
    /// An exit status (systemd `ExecMainStatus`, launchd `last exit code`).
    Code(i32),
    /// A signal ended it (launchd `last terminating signal`, systemd `ExecMainStatus` with a signal code).
    Signal(i32),
    /// A Win32 error code (`SERVICE_STATUS_PROCESS.dwWin32ExitCode`).
    Win32(u32),
    /// The service's own code (`dwServiceSpecificExitCode`, reported with Win32 error 1066).
    ServiceSpecific(u32),
}

impl LastExit {
    /// Whether the process did not end normally (a non-zero code, a signal other than the ones that ask a service to stop).
    pub fn is_failure(self) -> bool {
        match self {
            LastExit::Code(c) => c != 0,
            // The signals a service is asked to stop with (SIGHUP, SIGINT, SIGPIPE, SIGTERM) are a clean stop.
            LastExit::Signal(s) => !matches!(s, 1 | 2 | 13 | 15),
            LastExit::Win32(c) | LastExit::ServiceSpecific(c) => c != 0,
        }
    }
}

impl std::fmt::Display for LastExit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LastExit::Code(c) => write!(f, "exit code {c}"),
            LastExit::Signal(s) => write!(f, "signal {s}"),
            LastExit::Win32(c) => write!(f, "Win32 error {c}"),
            LastExit::ServiceSpecific(c) => write!(f, "service-specific exit code {c}"),
        }
    }
}

/// Where the definition in force comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnitOrigin {
    /// The package (`/usr/lib/systemd/system`).
    Packaged,
    /// The administrator or the user (`/etc/systemd/system`, `~/.config/systemd/user`, `~/Library/LaunchAgents`).
    Admin,
    /// Transient (`/run/systemd`).
    Runtime,
    /// The app bundle.
    Bundle,
    /// The Service Control Manager.
    ServiceManager,
}

/// Whether the OS starts the unit by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnitFileState {
    /// Started at boot or log-in.
    Enabled,
    /// Present, not started by itself.
    Disabled,
    /// Cannot be enabled; started by something else (systemd `static`, `indirect`), or by hand (SCM demand start).
    Manual,
    /// Switched off so that nothing can start it.
    Masked,
    /// The OS said something this crate does not model.
    Other,
}

/// Which definition is in force.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitFile {
    /// The file (systemd `FragmentPath`, the plist) or the program the SCM entry starts.
    pub path: PathBuf,
    /// Where it comes from.
    pub origin: UnitOrigin,
    /// Whether the OS starts it by itself.
    pub enabled: UnitFileState,
}

impl UnitOrigin {
    /// The origin of a systemd unit file by its folder.
    pub fn of_systemd_path(path: &Path) -> UnitOrigin {
        let text = path.to_string_lossy();
        if text.starts_with("/usr/lib/") || text.starts_with("/lib/") {
            UnitOrigin::Packaged
        } else if text.starts_with("/run/") {
            UnitOrigin::Runtime
        } else {
            UnitOrigin::Admin
        }
    }
}

/// How the system starts a service with the computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    /// By itself.
    On,
    /// It doesn't; somebody starts it (Windows' "manual").
    Manual,
    /// It doesn't, and nobody can start it: the person switched it off.
    Off,
}

impl Start {
    /// What a look says; `None`: nothing is registered, or it isn't known.
    pub fn of(look: &Inspection) -> Option<Start> {
        let by_hand = look.unit.as_ref().is_some_and(|unit| {
            unit.origin == UnitOrigin::ServiceManager && unit.enabled == UnitFileState::Manual
        });
        match &look.registration {
            Registration::Absent | Registration::Unavailable(_) => None,
            Registration::SwitchedOff | Registration::NeedsApproval => Some(Start::Off),
            Registration::Registered if by_hand => Some(Start::Manual),
            Registration::Registered => Some(Start::On),
        }
    }
}

/// What an install does with the switch that says whether the service starts with the computer. The caller has to say it: only the person's
/// "turn on" may switch on what the person switched off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Switch {
    /// An update or a repair: the switch stays as it is. Where nothing is registered, nothing is installed.
    Leave,
    /// The person asked for it: switched on and started.
    TurnOn,
}

/// What `launchctl print-disabled` said about the item. "Could not read" is not "not listed": a slow or failed look at a
/// switched-off item must not read as switched on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisabledMark {
    /// Listed as disabled (the user's switch is off).
    Disabled,
    /// Listed as enabled.
    Enabled,
    /// The list was read and the item is not in it.
    NotListed,
    /// The list could not be read (the tool failed or timed out).
    Unreadable,
}

impl DisabledMark {
    /// The view the plan takes: `None` for both "not listed" and "unreadable" (a repair after a failed look is the existing
    /// behaviour; only a resume, which would switch the item on, is stricter).
    pub fn as_option(self) -> Option<bool> {
        match self {
            DisabledMark::Disabled => Some(true),
            DisabledMark::Enabled => Some(false),
            DisabledMark::NotListed | DisabledMark::Unreadable => None,
        }
    }
}

/// The two raw readings behind a macOS `SMAppService` registration: its status and launchd's override database. Decisions
/// that must tell "switched off", "never registered" and "could not be read" apart (a resume after a stop) read these;
/// [`Registration`] is their summary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoginItemFacts {
    /// `SMAppService.status`.
    pub status: AppServiceStatus,
    /// `launchctl print-disabled`.
    pub mark: DisabledMark,
}

impl LoginItemFacts {
    /// Whether the user turned the item off in System Settings > Login Items: `RequiresApproval` is how macOS reports an
    /// item the user switched off (or never allowed); `NotRegistered` alone is also a fresh install, so it only counts when
    /// launchd has the label marked disabled; `Enabled` with launchd saying disabled is the two views disagreeing and the
    /// user's switch wins; `NotFound` is not a switch.
    pub fn switched_off(&self) -> bool {
        match self.status {
            AppServiceStatus::RequiresApproval => true,
            AppServiceStatus::NotRegistered | AppServiceStatus::Enabled => {
                self.mark.as_option() == Some(true)
            }
            AppServiceStatus::NotFound => false,
        }
    }
}

/// One look at the registration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inspection {
    /// The registration.
    pub registration: Registration,
    /// The job.
    pub job: Job,
    /// The executable the registration starts, when the OS says (not for `SMAppService`).
    pub program: Option<String>,
    /// Whether that executable is still there (`None`: not known).
    pub program_exists: Option<bool>,
    /// Whether it is this copy's executable (`None`: not known).
    pub points_here: Option<bool>,
    /// Whether the registered definition equals what this copy would register (`None`: not known).
    pub definition_current: Option<bool>,
    /// How the job's last process ended (`SERVICE_STATUS_PROCESS`, systemd `ExecMainStatus`, launchd `last exit code`).
    pub last_exit: Option<LastExit>,
    /// How often the OS restarted the job after it ended (systemd `NRestarts`, launchd `runs` minus one); `None` on
    /// Windows, where the event log says (ADR 0054 section 1.3), and when the OS does not say.
    pub restarts: Option<u32>,
    /// Which definition is in force (`None`: the OS does not say).
    pub unit: Option<UnitFile>,
    /// The raw macOS readings behind `registration` (`None` for the other mechanisms).
    pub login_item: Option<LoginItemFacts>,
}

impl Inspection {
    /// The registration is gone or switched off and the OS no longer runs the job: what a removal has to leave. A packaged
    /// unit stays on disk, so "switched off" counts; a job that is still running, that the OS keeps refusing or that it says nothing about
    /// does not.
    pub fn withdrawn(&self) -> bool {
        // No `_` in either: a new state has to be judged by whoever adds it.
        let registered = match self.registration {
            Registration::Absent | Registration::SwitchedOff => false,
            Registration::Registered
            | Registration::NeedsApproval
            | Registration::Unavailable(_) => true,
        };
        let job = match self.job {
            Job::Absent | Job::NotRunning | Job::Failed(_) => false,
            Job::Running | Job::Refused | Job::Unknown => true,
        };
        !registered && !job
    }

    /// The OS didn't say what is registered, or whether the job runs.
    pub(crate) fn not_known(&self) -> bool {
        matches!(self.registration, Registration::Unavailable(_)) || self.job == Job::Unknown
    }

    /// An inspection of nothing.
    pub fn absent() -> Inspection {
        Inspection {
            registration: Registration::Absent,
            job: Job::Absent,
            program: None,
            program_exists: None,
            points_here: None,
            definition_current: None,
            last_exit: None,
            restarts: None,
            unit: None,
            login_item: None,
        }
    }

    /// Something is registered or the OS still holds a job.
    pub fn present(&self) -> bool {
        !matches!(self.registration, Registration::Absent) || !matches!(self.job, Job::Absent)
    }
}

/// Why removing a registration failed (ADR 0054 section 1.1). A removal whose read-back disagrees is never `Ok`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnregisterError {
    /// Administrator rights are needed.
    NeedsElevation,
    /// It cannot be reached from here (no systemd manager); the text says what to do.
    Unavailable(String),
    /// The tool or the file operation failed; the text is the tool's own words.
    Failed(String),
    /// The call reported success, but looking again shows the registration or the job is still there.
    StillPresent(Inspection),
}

impl std::fmt::Display for UnregisterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UnregisterError::NeedsElevation => f.write_str("administrator rights are needed"),
            UnregisterError::Unavailable(why) | UnregisterError::Failed(why) => f.write_str(why),
            UnregisterError::StillPresent(look) => write!(
                f,
                "the OS still holds the registration or the job after it was removed (registration {:?}, job {:?})",
                look.registration, look.job
            ),
        }
    }
}

impl std::error::Error for UnregisterError {}

/// What a backend sees of a starting job on one poll (see [`Backend::observe_start`]): the facts a
/// [`StartWatch`](crate::StartWatch) judges.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartFacts {
    /// The job. A job that is not running is `NotRunning` here, also when it stopped with an error: how it ended is
    /// `last_exit`.
    pub job: Job,
    /// The job's process while it runs, by identity (pid and start time, rule 53) so a restarted job is told from the last
    /// one even when the pid is handed on; `None` when it does not run or the OS did not name it.
    pub pid: Option<paddock_proc::ProcessId>,
    /// How often the OS has started the job.
    pub runs: Option<u32>,
    /// The exit code the job last ended with (`None`: never, a signal ended it, or not known).
    pub last_exit: Option<i32>,
    /// The job process's CPU time so far, when it could be read.
    pub cpu: Option<Duration>,
    /// Whether the OS has stopped the job's process ([`RunState::Stopped`]: App Tamer, a signal); `Unknown` when the OS
    /// does not say (Windows, no pid, a process of another user).
    pub run_state: RunState,
}

impl StartFacts {
    /// Nothing known: the OS did not say.
    pub fn unknown() -> StartFacts {
        StartFacts {
            job: Job::Unknown,
            pid: None,
            runs: None,
            last_exit: None,
            cpu: None,
            run_state: RunState::Unknown,
        }
    }
}

/// What a backend allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    /// Repairs may run without the user asking (no OS prompt involved).
    pub automatic: bool,
    /// The OS pins the registered build's code identity, so every update needs a fresh registration (macOS, rule 24).
    pub pinned_identity: bool,
    /// The user approves it in Login Items (macOS `SMAppService`).
    pub login_items: bool,
}

/// One registration mechanism. Every method makes bounded OS calls through the [`System`](crate::port::System) port
/// and returns; none panics. Failures of `unregister` and `evict` are reported and the sequence goes on (the job may
/// already be gone).
pub trait Backend: Send {
    /// Which mechanism.
    fn mechanism(&self) -> Mechanism;
    /// What it allows.
    fn capabilities(&self) -> Capabilities;
    /// Looks at the registration and the job.
    fn inspect(&mut self) -> Inspection;
    /// Registers (and starts) it and returns what the OS holds afterwards (the post-write inspection).
    ///
    /// # Errors
    /// [`RegisterError`]; a write whose read-back disagrees is [`RegisterError::NotAsWritten`], never `Ok`.
    fn register(&mut self) -> Result<Inspection, RegisterError>;
    /// [`register`](Self::register) for a service that was there before and had to be deleted: it gets the start kind that it had. One that is
    /// off is not started, and it is read back all the same.
    ///
    /// # Errors
    /// As [`register`](Self::register); a mechanism that can't do it says so and changes nothing.
    fn register_as(&mut self, start: Start) -> Result<Inspection, RegisterError> {
        match start {
            Start::On => self.register(),
            Start::Manual | Start::Off => Err(cannot_leave_the_switch()),
        }
    }
    /// Turns on the switch of a system that keeps it apart from the registration, before a "turn on". Elsewhere there is nothing to do:
    /// registering turns it on.
    ///
    /// # Errors
    /// [`RegisterError`]: it was refused, or gave no answer.
    fn switch_on(&mut self) -> Result<(), RegisterError> {
        Ok(())
    }
    /// Whose the rights on the service are: who may change, start or delete it. It only reads. Elsewhere than on Windows a service has no rights
    /// of its own; the folder that its file stands in says it.
    fn rights(&mut self) -> Rights {
        Rights::Ours
    }
    /// Before an update stops the service: from now on only an administrator can start it, until [`update`](Self::update) sets it up again, so
    /// nobody starts the old program while it is replaced.
    ///
    /// # Errors
    /// The OS didn't say, or didn't do it. The service runs on.
    fn hold(&mut self) -> Result<Held, String> {
        Ok(Held::AsBefore)
    }
    /// Sets up the registration that is there as [`register`](Self::register) would make it, and starts it. Until that is done the old one
    /// stays, so a cut at any moment leaves one that the OS starts. One that can't be made like a new one is deleted, and the caller registers
    /// the new one. With [`Switch::Leave`] no command writes the switch, and one that is off isn't started. The default is `register`, for
    /// mechanisms whose `register` writes over it.
    ///
    /// # Errors
    /// [`NotUpdated`]: why, and what became of the old one.
    fn update(&mut self, switch: Switch) -> Result<Updated, NotUpdated> {
        match switch {
            Switch::TurnOn => self.register(),
            Switch::Leave => Err(cannot_leave_the_switch()),
        }
        .map(Updated::InPlace)
        .map_err(NotUpdated::Refused)
    }
    /// Removes the registration and returns what the OS holds afterwards (the post-inspection).
    ///
    /// # Errors
    /// [`UnregisterError`]; a removal whose read-back disagrees is [`UnregisterError::StillPresent`], never `Ok`.
    fn unregister(&mut self) -> Result<Inspection, UnregisterError>;
    /// Removes the live job (`launchctl bootout`, `systemctl stop`, `sc stop`, the agent's `stop`).
    fn evict(&mut self) -> Result<(), String>;
    /// Whether the OS no longer holds the job.
    fn job_gone(&mut self) -> bool;
    /// The process of the running job (pid and start time, read now), so a stop can wait for that process to end: the OS may
    /// drop the job's entry while the process still holds its program open (Windows: the program cannot then be deleted).
    /// `None`: the job runs no process.
    ///
    /// # Errors
    /// Whether a process runs, or which one, is not known; the text says why. A stop must not go on as if none ran.
    fn job_process(&mut self) -> Result<Option<paddock_proc::ProcessId>, String> {
        Err("this kind of service does not name its process".into())
    }
    /// Whether `process` still runs (by identity, never by pid alone: rule 53). `Unknown` when the process table or the
    /// holder's start time cannot be read: a stop must not go on as if the process were gone.
    fn process_presence(&mut self, process: paddock_proc::ProcessId) -> paddock_proc::Presence {
        process.presence()
    }
    /// Waits (through the port: the fake only advances its clock).
    fn pause(&mut self, how_long: Duration);
    /// Replaces the registration in one step when the mechanism can only do it that way (one elevation prompt instead
    /// of two); `None` means "use the sequence".
    fn replace_in_one_step(&mut self) -> Option<Result<Inspection, RegisterError>> {
        None
    }
    /// Opens the OS page where the user allows or switches it; false when there is none.
    fn open_login_items(&mut self) -> bool {
        false
    }
    /// One cheap look at a service that is starting, for a [`StartWatch`](crate::StartWatch): the job's state, pid, run
    /// count, last exit and CPU time. `None` (the default) when the mechanism cannot say more than [`inspect`](Self::inspect)
    /// does (systemd, Windows): its repair then keeps the fixed wait of [`Timings::start_wait`](crate::Timings).
    fn observe_start(&mut self) -> Option<StartFacts> {
        None
    }
    /// The definition this copy registers (plist, unit, `Run` value), when the mechanism has one.
    fn definition(&self) -> Option<String> {
        None
    }
    /// Tells the backend which program this copy would register and which the record says was registered, before each look
    /// (ADR 0056 section 8: the identity of a copy). A mechanism that cannot read the registered program from the OS
    /// (`SMAppService`) compares the two itself; the others ignore it.
    fn know_copy(&mut self, _own: Option<&str>, _registered: Option<&str>) {}
    /// Whether the OS holds the job now. A job the OS could not be asked about is not found (a wait for the job must not
    /// end on a failed look). The default reads a full [`inspect`](Backend::inspect); a backend with a cheaper look overrides it.
    fn job_found(&mut self) -> bool {
        !matches!(self.inspect().job, Job::Absent | Job::Unknown)
    }
    /// The job a stop can name while the OS holds it (launchd job, systemd user unit); `None` where there is none to stop.
    /// A stop keeps the registration ([`crate::stop`]).
    ///
    /// # Errors
    /// The OS could not be asked, so whether a job runs is not known; the text says why and what to do.
    fn stop_mechanism(
        &mut self,
    ) -> Result<Option<crate::stop::StopMechanism>, crate::stop::StopError> {
        Ok(None)
    }
}

/// A plist or a unit that could not be written. The system's writer puts the text in a file beside it (`.<name>.<pid>.<n>.tmp`) and renames it, so
/// the old file, or none, is still in place. After an error it takes its own file away, or the log names it. Only a power cut or a killed program
/// can leave one: the system reads no file with this ending.
///
/// Administrator rights are the way out only for a system service. A user's own agent lies in the user's own folder, so the text names the file.
fn not_written(kind: Kind, path: &Path, e: &std::io::Error) -> RegisterError {
    let said = format!("{} could not be written: {e}", path.display());
    let why = match (kind, e.kind()) {
        (Kind::SystemService, std::io::ErrorKind::PermissionDenied) => {
            // The answer has no room for the reason.
            log::warn!("{said}");
            RegisterError::NeedsElevation
        }
        (Kind::SystemService | Kind::UserAgent, _) => RegisterError::Refused(said),
    };
    RegisterError::NothingWritten(Box::new(why))
}

/// What [`Backend::rights`] read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rights {
    /// As planned, or as an update that was cut off left them.
    Ours,
    /// Somebody changed them, and what they are now.
    Changed(String),
    /// The app doesn't state what they should be, so nobody can compare them.
    NotStated,
    /// The system didn't say, and why.
    NotKnown(String),
}

/// What [`Backend::hold`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Held {
    /// Nothing: only an administrator can start this kind of service anyway.
    AsBefore,
    /// The users can't start it any more.
    ForAdministrators,
    /// The users may not be able to start it any more: the step gave no answer, and why.
    NotKnown(String),
    /// Nothing: this registration must not stay; the log says why.
    MustGo,
}

/// What [`Backend::update`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Updated {
    /// Set up in place, and started unless it is switched off: what the OS holds afterwards.
    InPlace(Inspection),
    /// The old one could not be made like a new one, so it is deleted. Nothing is registered now. With the start kind that was read right
    /// before, if it could be read.
    Deleted(Option<Start>),
}

/// Why [`Backend::update`] could not finish. Except where it says so, the old registration is still there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotUpdated {
    /// The set-up or the start was refused, or gave no answer; as for [`Backend::register`].
    Refused(RegisterError),
    /// It isn't set up and wasn't started, and it is still held back ([`Backend::hold`]).
    HeldBack(String),
    /// It is set up and wasn't started, and nobody knows who can start it.
    RightsNotKnown(String),
    /// Whether the old one was deleted isn't known.
    MaybeDeleted(String),
}

/// How often a step is asked for when it gives no answer, and the pause between two tries.
pub(crate) const ANSWER_TRIES: u32 = 5;
pub(crate) const ANSWER_PAUSE: Duration = Duration::from_secs(1);

/// What a step that may be run twice came to. A caller that changes something matches every kind, without `_`.
#[must_use]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Answer {
    /// It worked.
    Done(Output),
    /// Refused at the first try, so it did nothing.
    Refused(Output),
    /// Refused after a try that gave no answer. That try may have done the work: look before you say that nothing was made.
    RefusedLate(Output),
    /// No answer at the last try either, or it could not be started then. Any try before may have done the work.
    Silent(RunError),
}

impl Answer {
    /// For a step that only reads: it changes nothing, so it doesn't matter which try was refused.
    pub(crate) fn of_a_read(self) -> Result<Output, RunError> {
        match self {
            Answer::Done(out) | Answer::Refused(out) | Answer::RefusedLate(out) => Ok(out),
            Answer::Silent(why) => Err(why),
        }
    }
}

/// Runs a step that may be run twice until it answers, [`ANSWER_TRIES`] times at most: the one loop that repeats a step and counts its tries.
/// `ask` runs it once, after the pause that it is given.
pub(crate) fn answered_by(
    program: &str,
    args: &[&str],
    ask: &mut dyn FnMut(Option<Duration>) -> Result<Output, RunError>,
) -> Answer {
    let mut tries = 1;
    let mut got = ask(None);
    loop {
        match got {
            Ok(out) if out.success() => return Answer::Done(out),
            Ok(out) if tries == 1 => return Answer::Refused(out),
            Ok(out) => return Answer::RefusedLate(out),
            Err(why) if tries >= ANSWER_TRIES || !why.was_started() => {
                return Answer::Silent(why);
            }
            Err(why) => {
                log::warn!(program = program, step = args.first().copied().unwrap_or(""), error:% = why; "a step of the registration gave no answer; it is run again");
            }
        }
        tries += 1;
        got = ask(Some(ANSWER_PAUSE));
    }
}

/// [`answered_by`] for a program that is run as it is.
pub(crate) fn answered(sys: &mut dyn System, program: &str, args: &[&str]) -> Answer {
    answered_by(program, args, &mut |pause| {
        if let Some(pause) = pause {
            sys.pause(pause);
        }
        sys.run(program, args)
    })
}

/// The process that the OS names as the job's, by identity. The backend asks for it itself and hands the answer on: Pitwall's audit of the
/// elevated registration reads in its text what it asks the system.
fn identified(
    process: Option<paddock_proc::ProcessId>,
    pid: u32,
) -> Result<paddock_proc::ProcessId, String> {
    process.ok_or_else(|| {
        format!("the service's process {pid} could not be looked at, or has just ended")
    })
}

fn cannot_leave_the_switch() -> RegisterError {
    RegisterError::Unavailable(
        "this kind of service can't be registered without switching it on; nothing was changed"
            .into(),
    )
}

pub(crate) fn no_answer(program: &str, why: &RunError) -> RegisterError {
    RegisterError::NoAnswer(format!("{program} {why}"))
}

/// [`as_written`] after the step that starts the service. `late`: that step gave no answer. A service that runs all the same is fine; of any
/// other it is not known whether it is about to start.
fn as_started(
    after: Inspection,
    restarts: bool,
    late: Option<RegisterError>,
) -> Result<Inspection, RegisterError> {
    match late {
        Some(late) if after.job != Job::Running => Err(late),
        _ => as_written(after, restarts),
    }
}

/// Judges what the OS holds after a registration was written (ADR 0054 section 1.1): the post-write inspection is returned
/// when it shows the registration as written, [`RegisterError::NotAsWritten`] when it shows something else. One that shows nothing
/// ([`Registration::Unavailable`]) is returned too: whoever needs to know asks again. `user_switch_is_not_ours` is true
/// for mechanisms where the user's own switch (Task Manager > Startup, Login Items) legitimately reads back "switched off".
pub(crate) fn as_written(
    after: Inspection,
    user_switch_is_not_ours: bool,
) -> Result<Inspection, RegisterError> {
    match &after.registration {
        // The write went through and the OS doesn't say what it holds now. That is no proof of a fault: the caller asks again.
        Registration::Unavailable(why) => {
            log::warn!(
                "The registration was written, and what the system holds now is not known: {why}"
            );
            return Ok(after);
        }
        Registration::NeedsApproval => return Err(RegisterError::NeedsApproval),
        Registration::Absent => {
            return Err(RegisterError::NotAsWritten(after));
        }
        Registration::SwitchedOff if !user_switch_is_not_ours => {
            return Err(RegisterError::NotAsWritten(after));
        }
        Registration::Registered | Registration::SwitchedOff => {}
    }
    if after.definition_current == Some(false) || after.points_here == Some(false) {
        return Err(RegisterError::NotAsWritten(after));
    }
    Ok(after)
}

/// The job as the OS reports it: stopped with a failing last exit is [`Job::Failed`], anything else keeps `job`.
pub(crate) fn with_failure(job: Job, last_exit: Option<LastExit>) -> Job {
    match (job, last_exit) {
        (Job::NotRunning, Some(exit)) if exit.is_failure() => Job::Failed(exit),
        _ => job,
    }
}

/// The program a file-based registration points at: this copy's executable (after any AppImage stable copy), its
/// working folder and where the OS writes start-up output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// The executable.
    pub exe: PathBuf,
    /// The working folder.
    pub working_dir: Option<PathBuf>,
    /// The launchd output file.
    pub log: Option<PathBuf>,
}

impl Target {
    /// Just the executable.
    pub fn exe(exe: impl Into<PathBuf>) -> Target {
        Target {
            exe: exe.into(),
            working_dir: None,
            log: None,
        }
    }

    /// With a working folder.
    #[must_use]
    pub fn working_dir(mut self, dir: impl Into<PathBuf>) -> Target {
        self.working_dir = Some(dir.into());
        self
    }

    /// With a launchd output file.
    #[must_use]
    pub fn log(mut self, file: impl Into<PathBuf>) -> Target {
        self.log = Some(file.into());
        self
    }

    pub(crate) fn exe_text(&self) -> String {
        self.exe.to_string_lossy().into_owned()
    }
}

/// Who registers: the app (its Install and Repair buttons) or the background program itself (its `install` verb, run by
/// an installer or an administrator, already elevated where that is needed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// The app.
    App,
    /// The background program.
    Program,
}

/// Which backend to build for a target OS, and with what (pure; `native::host_backend` builds it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    /// [`LaunchdBundled`] (the program is inside an app bundle).
    Bundled,
    /// [`LaunchdFile`].
    LaunchdFile {
        /// The plist file.
        plist: PathBuf,
        /// What it starts.
        target: Target,
    },
    /// [`Systemd`].
    Systemd {
        /// The unit file.
        unit: PathBuf,
        /// What it starts.
        target: Target,
        /// Copy this AppImage program to the data folder first and start the copy.
        copy_from: Option<PathBuf>,
    },
    /// [`WindowsRun`].
    WindowsRun {
        /// What it starts.
        target: Target,
    },
    /// [`WindowsService`], or [`ElevatedWindowsService`] when `elevated`.
    WindowsService {
        /// Changed through Windows' prompt (the app's side).
        elevated: bool,
        /// What it starts.
        target: Target,
    },
}

/// Whether `program` is inside a macOS app bundle (`X.app/Contents/MacOS/program`).
pub fn in_app_bundle(program: &Path) -> bool {
    let parts: Vec<String> = program
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    parts
        .windows(3)
        .any(|w| w[0].ends_with(".app") && w[1] == "Contents" && w[2] == "MacOS")
}

/// Chooses the mechanism for `spec` on `os`: the bundled agent when the program is in an app bundle (a plist file
/// otherwise, for development builds and daemons), a systemd unit (an AppImage's program copied first), the `Run`
/// value for a per-user agent on Windows, a service otherwise (through Windows' prompt from the app).
pub fn choose(
    os: Os,
    spec: &ServiceSpec,
    program: &Path,
    side: Side,
    appimage: Option<&str>,
    vars: &dyn Vars,
) -> Result<Choice, ServiceError> {
    let target = Target::exe(program);
    Ok(match os {
        Os::MacOs if in_app_bundle(program) && side == Side::App => Choice::Bundled,
        Os::MacOs => Choice::LaunchdFile {
            plist: launchd_plist_path(spec, vars)?,
            target,
        },
        Os::Linux => Choice::Systemd {
            unit: systemd_unit_path(spec, vars)?,
            copy_from: is_appimage_path(program, appimage).then(|| program.to_path_buf()),
            target,
        },
        Os::Windows => match spec.kind() {
            Kind::UserAgent => Choice::WindowsRun { target },
            Kind::SystemService => Choice::WindowsService {
                elevated: side == Side::App,
                target,
            },
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mechanisms_have_words_and_an_inspection_knows_presence() {
        for m in [
            Mechanism::LaunchdBundled,
            Mechanism::LaunchdFile,
            Mechanism::SystemdUser,
            Mechanism::SystemdSystem,
            Mechanism::WindowsRun,
            Mechanism::WindowsService,
        ] {
            assert!(!m.describe().is_empty());
        }
        let mut i = Inspection::absent();
        assert!(!i.present());
        i.job = Job::Refused;
        assert!(i.present(), "a job launchd still holds counts");
        let mut i = Inspection::absent();
        i.registration = Registration::SwitchedOff;
        assert!(i.present());
        let t = Target::exe("/a").working_dir("/w").log("/l");
        assert_eq!(
            (t.exe_text(), t.working_dir.unwrap(), t.log.unwrap()),
            ("/a".into(), "/w".into(), "/l".into())
        );
    }

    #[test]
    fn the_mechanism_follows_the_os_the_kind_and_where_the_program_is() {
        use paddock_env::MapVars;
        let agent = ServiceSpec::builder("net.decryptology.dyno.agent", "Dyno", "dyno-agent")
            .build()
            .unwrap();
        let svc = ServiceSpec::builder(
            "net.decryptology.pitwall.service",
            "Pitwall",
            "pitwall-server",
        )
        .kind(Kind::SystemService)
        .build()
        .unwrap();
        let vars = MapVars::new().with("HOME", "/home/ana");
        let bundled = Path::new("/Applications/Dyno.app/Contents/MacOS/dyno-agent");
        assert!(in_app_bundle(bundled) && !in_app_bundle(Path::new("/usr/local/bin/dyno-agent")));
        assert_eq!(
            choose(Os::MacOs, &agent, bundled, Side::App, None, &vars).unwrap(),
            Choice::Bundled
        );
        let Choice::LaunchdFile { plist, target } = choose(
            Os::MacOs,
            &agent,
            Path::new("/dev/target/dyno-agent"),
            Side::App,
            None,
            &vars,
        )
        .unwrap() else {
            panic!()
        };
        assert_eq!(
            plist,
            PathBuf::from("/home/ana/Library/LaunchAgents/net.decryptology.dyno.agent.plist")
        );
        assert_eq!(target.exe, PathBuf::from("/dev/target/dyno-agent"));
        assert!(matches!(
            choose(Os::MacOs, &agent, bundled, Side::Program, None, &vars).unwrap(),
            Choice::LaunchdFile { .. }
        ));
        let Choice::Systemd {
            unit, copy_from, ..
        } = choose(
            Os::Linux,
            &agent,
            Path::new("/tmp/.mount_Dyno/usr/bin/dyno-agent"),
            Side::App,
            None,
            &vars,
        )
        .unwrap()
        else {
            panic!()
        };
        assert_eq!(
            unit,
            PathBuf::from("/home/ana/.config/systemd/user/dyno.service")
        );
        assert!(copy_from.is_some());
        assert!(matches!(
            choose(
                Os::Linux,
                &agent,
                Path::new("/usr/bin/dyno-agent"),
                Side::App,
                None,
                &vars
            )
            .unwrap(),
            Choice::Systemd {
                copy_from: None,
                ..
            }
        ));
        assert!(matches!(
            choose(
                Os::Windows,
                &agent,
                Path::new("C:\\D\\dyno-agent.exe"),
                Side::App,
                None,
                &vars
            )
            .unwrap(),
            Choice::WindowsRun { .. }
        ));
        assert!(matches!(
            choose(
                Os::Windows,
                &svc,
                Path::new("C:\\P\\pitwall-server.exe"),
                Side::App,
                None,
                &vars
            )
            .unwrap(),
            Choice::WindowsService { elevated: true, .. }
        ));
        assert!(matches!(
            choose(
                Os::Windows,
                &svc,
                Path::new("C:\\P\\pitwall-server.exe"),
                Side::Program,
                None,
                &vars
            )
            .unwrap(),
            Choice::WindowsService {
                elevated: false,
                ..
            }
        ));
        assert!(
            choose(
                Os::Linux,
                &agent,
                Path::new("/x"),
                Side::App,
                None,
                &MapVars::new()
            )
            .is_err()
        );
    }

    #[test]
    fn every_job_state_is_described_in_the_oss_words() {
        let all = [
            (Job::Absent, "does not know the job"),
            (Job::Running, "running"),
            (Job::NotRunning, "not running"),
            (Job::Refused, "refuses to start it"),
            (Job::Unknown, "did not say"),
            (Job::Failed(LastExit::Code(78)), "stopped with exit code 78"),
            (Job::Failed(LastExit::Signal(9)), "stopped with signal 9"),
            (
                Job::Failed(LastExit::Win32(1053)),
                "stopped with Win32 error 1053",
            ),
            (
                Job::Failed(LastExit::ServiceSpecific(7)),
                "stopped with service-specific exit code 7",
            ),
        ];
        for (job, words) in all {
            let text = job.describe();
            assert!(text.contains(words), "{job:?}: {text}");
        }
    }

    /// Each way a step can go, try by try. A refusal counts as "it did nothing" only when no try before it went without an answer.
    #[test]
    fn a_repeated_step_says_which_try_was_refused() {
        use crate::testing::{Call, FakeSystem};
        let silent = || Err(RunError::TimedOut("sc".into()));
        let lost = || Err(RunError::NoReply("sc".into()));
        let not_started = || RunError::NotStarted("gone".into());
        let (done, refused) = (|| Output::ok("x"), || Output::code(5));
        let cases = [
            ("done", vec![Ok(done())], Answer::Done(done())),
            ("refused", vec![Ok(refused())], Answer::Refused(refused())),
            (
                "silent, done",
                vec![silent(), Ok(done())],
                Answer::Done(done()),
            ),
            (
                "silent, refused",
                vec![silent(), Ok(refused())],
                Answer::RefusedLate(refused()),
            ),
            (
                "silent four times, refused",
                vec![lost(), silent(), lost(), silent(), Ok(refused())],
                Answer::RefusedLate(refused()),
            ),
            (
                "silent five times",
                vec![silent(), silent(), silent(), silent(), lost()],
                Answer::Silent(RunError::NoReply("sc".into())),
            ),
            (
                "not started",
                vec![Err(not_started())],
                Answer::Silent(not_started()),
            ),
            (
                "silent, not started",
                vec![silent(), Err(not_started())],
                Answer::Silent(not_started()),
            ),
        ];
        for (case, says, planned) in cases {
            let sys = FakeSystem::new();
            let mut tries = says.clone().into_iter();
            sys.on("sc create", move |_, _| {
                tries.next().expect("one try too many")
            });
            let got = answered(&mut sys.clone(), "sc", &["create", "DynoHelper"]);
            assert_eq!(got, planned, "{case}");
            // A pause before every try but the first, and none at the end.
            let mut steps = vec![Call::Run("sc create DynoHelper".into())];
            for _ in 1..says.len() {
                steps.push(Call::Pause(ANSWER_PAUSE));
                steps.push(Call::Run("sc create DynoHelper".into()));
            }
            assert_eq!(sys.calls(), steps, "{case}");
        }
    }

    /// What helps against missing rights depends on whose file it is, and every other reason is told as it is.
    #[test]
    fn a_file_that_was_not_written_says_what_helps() {
        use std::io::{Error, ErrorKind};
        let path = Path::new("x.plist");
        let refused =
            |e: &Error| RegisterError::Refused(format!("x.plist could not be written: {e}"));
        for (kind, error, administrators) in [
            (Kind::SystemService, ErrorKind::PermissionDenied, true),
            (Kind::SystemService, ErrorKind::StorageFull, false),
            (Kind::SystemService, ErrorKind::Other, false),
            (Kind::UserAgent, ErrorKind::PermissionDenied, false),
            (Kind::UserAgent, ErrorKind::StorageFull, false),
        ] {
            let e = Error::new(error, "the reason");
            let why = if administrators {
                RegisterError::NeedsElevation
            } else {
                refused(&e)
            };
            let planned = RegisterError::NothingWritten(Box::new(why));
            assert_eq!(not_written(kind, path, &e), planned, "{kind:?}, {error:?}");
        }
    }

    #[test]
    fn a_step_that_only_reads_takes_a_refusal_of_any_try() {
        let out = || Output::code(5);
        for answer in [
            Answer::Done(out()),
            Answer::Refused(out()),
            Answer::RefusedLate(out()),
        ] {
            assert_eq!(answer.of_a_read(), Ok(out()));
        }
        let why = || RunError::NoReply("sc".into());
        assert_eq!(Answer::Silent(why()).of_a_read(), Err(why()));
    }
}
