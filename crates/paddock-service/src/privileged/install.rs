//! The install, update and removal of a privileged service as a pure plan ([`plan_install`], [`plan_uninstall`]) and the
//! [`Installer`] that runs it over [`ProtectedFiles`], a [`Backend`] and the OS ([`System`], for `icacls`). The install is
//! idempotent: run again it takes over an older registration (a 0.x helper under the same label, the previous version)
//! and is therefore also the update. The registration of an earlier version of this very program stays all the time:
//! whenever an update is cut off, the OS starts the old or the new program with the computer, both checked and in the
//! protected folder. What it does with a service in every case stands in [`next`](super::stand::next). Every phase is logged with its duration and ends in the [`Report`] (ER-27).

use super::files::{FileKind, HeldSource, ProtectedFiles, Violation, hash_bytes, verify_protected};
use super::layout::{CopyTarget, Layout};
use super::stand::{
    Act, AtBoot, End, Event, Fault, Found, ProvenBad, ReadBack, Stand, Ticket, next, read_back,
};
use super::trust::{self, Style, TrustPort, Untrusted};
use super::windows_acl::{ICACLS, acl_command, acl_shape_ok};
use crate::backend::{
    Answer, Backend, Held, Inspection, Job, NotUpdated, Registration, Rights, Start, Switch,
    Updated, answered,
};
use crate::port::{Output, RegisterError, System};
use paddock_env::Os;
use paddock_health::{Clock, SystemClock};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The largest program the installer copies (it is read whole through one handle, so what is checked is what is written).
pub const MAX_PROGRAM: u64 = 256 * 1024 * 1024;
/// The largest signature file read.
pub const MAX_SIGNATURE: u64 = 16 * 1024;

/// Checks the bytes of the program that is about to be copied against a signature (macOS: a minisign signature of the family
/// update key, because the bundle is user-owned and no ownership check can vouch for it).
pub trait SourceVerifier: Send + Sync {
    /// `Ok` with a short verdict for the log, or the reason in words (with the next step) the program is not accepted.
    ///
    /// # Errors
    /// Why the bytes are not accepted.
    fn verify(&self, program: &[u8], signature: &[u8]) -> Result<String, String>;
}

/// The signature check of an install: the verifier and where the signature file may be (the first that exists is read).
pub struct SignatureCheck<'a> {
    /// What judges the bytes.
    pub verifier: &'a dyn SourceVerifier,
    /// The places of the signature file, in order.
    pub locations: Vec<std::path::PathBuf>,
}

/// One thing the installer does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Stop and unregister what is registered, and wait until the OS has dropped the job.
    StopExisting,
    /// The folder of the protected copy exists and is protected (created when missing).
    EnsureFolder,
    /// Windows: replace the folder's ACL.
    ApplyAcl,
    /// Copy the program into the protected folder and hash it.
    CopyProgram,
    /// The copy (or the packaged program) is root's, not writable by others, and has the hash that was written.
    VerifyProgram,
    /// Register and start.
    Register,
    /// The OS reports the registration, pointing at the protected program, running.
    Confirm,
    /// Remove the protected program.
    RemoveProgram,
    /// Remove the protected folder when it is the install's own and empty.
    RemoveFolder,
    /// The OS holds neither a registration nor a job.
    ConfirmGone,
}

/// The phase names of the log and the progress.
pub type Phase = Step;

/// The install of `layout`; `existing` when the OS holds a registration or job already.
pub fn plan_install(layout: &Layout, existing: bool) -> Vec<Step> {
    let mut steps = Vec::new();
    if existing {
        steps.push(Step::StopExisting);
    }
    if layout.copy.is_some() {
        steps.push(Step::EnsureFolder);
        if layout.os == Os::Windows {
            steps.push(Step::ApplyAcl);
        }
        steps.push(Step::CopyProgram);
    }
    steps.extend([Step::VerifyProgram, Step::Register, Step::Confirm]);
    steps
}

/// The removal of `layout`. A packaged program (Linux) is dpkg's and stays.
pub fn plan_uninstall(layout: &Layout) -> Vec<Step> {
    let mut steps = vec![Step::StopExisting];
    if layout.copy.is_some() {
        steps.extend([Step::RemoveProgram, Step::RemoveFolder]);
    }
    steps.push(Step::ConfirmGone);
    steps
}

/// The removal of the service by the service itself (its own `Uninstall` request): the files go first, the stop and the
/// unregistering last, because stopping the job ends the process that is running these steps. If this process is still
/// alive afterwards, [`Step::ConfirmGone`] says whether the OS really dropped the registration (ADR 0054 RC-2).
pub fn plan_uninstall_self(layout: &Layout) -> Vec<Step> {
    let mut steps = Vec::new();
    if layout.copy.is_some() {
        steps.extend([Step::RemoveProgram, Step::RemoveFolder]);
    }
    steps.extend([Step::StopExisting, Step::ConfirmGone]);
    steps
}

/// The bounded waits of an install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Waits {
    /// How long the OS gets to drop the old job.
    pub gone: Duration,
    /// How long a registered service gets to run.
    pub start: Duration,
    /// How often the OS is asked while waiting.
    pub poll: Duration,
    /// When an update, counted from its start, has to have the answers that it begins with. Whoever started it may end it (Dyno's
    /// installer after 120 s), and the service would stay stopped until the computer starts again.
    pub begin: Duration,
}

/// A wait: the pauses, or the time that passed when the questions between them took longer.
struct Waited {
    began: Duration,
    paused: Duration,
}

impl Default for Waits {
    fn default() -> Self {
        Self {
            gone: Duration::from_secs(20),
            start: Duration::from_secs(30),
            poll: Duration::from_secs(1),
            // An update whose commands take 10 s each still starts the new service before about 105 s. Nothing holds for a command that
            // hangs later.
            begin: Duration::from_secs(15),
        }
    }
}

/// One finished phase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhaseRecord {
    /// Which.
    pub phase: Phase,
    /// How long it took.
    pub ms: u64,
    /// What it found or did, without secrets or user content.
    pub detail: String,
}

/// What an install or removal did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Report {
    /// The phases that finished, in order.
    pub phases: Vec<PhaseRecord>,
    /// The SHA-256 of the protected copy that was written (for the audit log).
    pub sha256: Option<String>,
    /// The signature verdict on the source program, when a signature check ran.
    pub signature: Option<String>,
    /// An older registration was replaced.
    pub replaced_existing: bool,
    /// The update is done, and the service is still switched off, as the person left it.
    pub stays_off: bool,
}

/// Why an install or removal stopped, and what is there now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallError {
    /// Why it stopped.
    pub cause: Cause,
    /// What an install left; `None`: it had not begun with the service, or this was a removal.
    pub end: Option<End>,
    /// The same in words, with the next step.
    now: String,
}

/// Why an install or removal stopped. It doesn't say what became of the service: that is [`InstallError::end`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cause {
    /// The install would not be safe (a source that is a link or sits inside the target, a folder anyone can change).
    Refused(String),
    /// Administrator rights are missing: run the elevated install.
    NeedsElevation,
    /// The user declined an OS approval.
    Declined,
    /// A phase failed.
    Failed {
        /// The phase.
        phase: Phase,
        /// What happened.
        why: String,
    },
}

impl From<Cause> for InstallError {
    fn from(cause: Cause) -> Self {
        Self {
            cause,
            end: None,
            now: String::new(),
        }
    }
}

impl std::fmt::Display for Cause {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Cause::Refused(why) => write!(f, "The install was refused: {}.", why.trim_end_matches('.')),
            Cause::NeedsElevation => f.write_str("The install needs administrator rights; run it through the system's permission prompt."),
            Cause::Declined => f.write_str("The permission prompt was declined."),
            Cause::Failed { phase, why } => write!(f, "The {phase:?} step failed: {}.", why.trim_end_matches('.')),
        }
    }
}

impl std::fmt::Display for InstallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.cause.fmt(f)?;
        if !self.now.is_empty() {
            write!(f, " {}", self.now)?;
        }
        Ok(())
    }
}

impl std::error::Error for InstallError {}

fn failed(phase: Phase, why: impl std::fmt::Display) -> Cause {
    Cause::Failed {
        phase,
        why: why.to_string(),
    }
}

/// Why a step stopped, and what that means for the service.
#[derive(Debug)]
struct Stop {
    cause: Cause,
    event: Event,
}

impl From<Cause> for Stop {
    fn from(cause: Cause) -> Self {
        Self {
            cause,
            event: Event::Failed(Fault::NotKnown),
        }
    }
}

fn violation(what: &str, path: &Path, v: &Violation) -> Stop {
    Stop {
        event: Event::Failed(ProvenBad::open(v).into()),
        cause: Cause::Refused(format!("{what} {} is not protected: {v}", path.display())),
    }
}

/// The reason without the words around it.
fn why(cause: &Cause) -> String {
    match cause {
        Cause::Refused(why) | Cause::Failed { why, .. } => why.trim_end_matches('.').to_string(),
        Cause::NeedsElevation | Cause::Declined => {
            cause.to_string().trim_end_matches('.').to_string()
        }
    }
}

/// What is wrong with a service that was just registered.
fn said(look: &Inspection) -> String {
    match (&look.registration, look.job) {
        (Registration::NeedsApproval, _) => {
            "macOS needs your approval in System Settings > General > Login Items".into()
        }
        (Registration::SwitchedOff, _) => {
            "the service is switched off in the system settings".into()
        }
        (Registration::Absent, _) => "the OS holds no registration after registering".into(),
        (Registration::Unavailable(why), _) => {
            format!("the service was registered, and whether it runs is not known: {why}")
        }
        (Registration::Registered, _) if look.points_here == Some(false) => {
            "the registration points at another program".into()
        }
        (Registration::Registered, _) if look.definition_current == Some(false) => {
            "the registration is not the one that was written".into()
        }
        (Registration::Registered, Job::Refused) => {
            "the OS refuses to start the registered program".into()
        }
        (Registration::Registered, Job::Failed(exit)) => {
            format!("it was registered but stopped with {exit}")
        }
        (Registration::Registered, Job::Unknown) => {
            "the service was registered, and the system does not say whether it runs".into()
        }
        (Registration::Registered, Job::Absent | Job::NotRunning | Job::Running) => {
            "it was registered but did not start in time".into()
        }
    }
}

/// `\\?\C:\x` as `C:\x` (what `canonicalize` returns on Windows is the verbatim form, which neither the trust rule's path
/// splitting nor a comparison with the layout's plain paths understands). `\\?\UNC\` paths are left as they are.
pub fn without_verbatim_prefix(path: &str) -> &str {
    match path.strip_prefix("\\\\?\\") {
        Some(rest) if !rest.starts_with("UNC\\") => rest,
        _ => path,
    }
}

/// A Windows path that failed the trust rule, in words with the next step.
fn untrusted(what: &str, e: &Untrusted) -> Stop {
    log::error!(what = what, path = e.path.as_str(), reason:% = e.reason; "install: not a protected place");
    Stop {
        event: Event::Failed(ProvenBad::untrusted(e).into()),
        cause: Cause::Refused(format!("{what}: {}", e.describe())),
    }
}

/// See [`Installer::with_preparation`]. An error is the reason, for people.
pub type Prepare<'a> = &'a mut dyn FnMut() -> Result<(), String>;

/// Runs the plans.
pub struct Installer<'a> {
    layout: &'a Layout,
    files: &'a mut dyn ProtectedFiles,
    backend: &'a mut dyn Backend,
    sys: &'a mut dyn System,
    trust: Option<&'a mut dyn TrustPort>,
    signature: Option<SignatureCheck<'a>>,
    prepare: Option<Prepare<'a>>,
    held: Option<HeldSource>,
    waits: Waits,
    clock: Arc<dyn Clock>,
    report: Report,
    running_here: bool,
    /// What it knows about the service. Only [`on`](Self::on) changes it.
    stand: Stand,
    /// What the caller wants of the person's switch.
    switch: Switch,
    /// What the person chose, as it was read last. A service that is deleted and made anew gets it back.
    start: Start,
    /// When this began.
    began: Duration,
}

impl<'a> Installer<'a> {
    /// An installer for `layout` over the OS.
    pub fn new(
        layout: &'a Layout,
        files: &'a mut dyn ProtectedFiles,
        backend: &'a mut dyn Backend,
        sys: &'a mut dyn System,
    ) -> Self {
        Self {
            began: Duration::ZERO,
            layout,
            files,
            backend,
            sys,
            trust: None,
            signature: None,
            prepare: None,
            held: None,
            waits: Waits::default(),
            clock: Arc::new(SystemClock),
            report: Report::default(),
            running_here: false,
            stand: Stand::NotLooked,
            switch: Switch::Leave,
            start: Start::On,
        }
    }

    /// The trust rule of the machine (Windows: who may change Program Files and the folder the program is copied into, and the
    /// source of the copy). A Windows install without it is refused: nothing else can say that the copy is protected.
    #[must_use]
    pub fn with_trust(mut self, trust: &'a mut dyn TrustPort) -> Self {
        self.trust = Some(trust);
        self
    }

    /// Requires the program to carry a valid signature (see [`SignatureCheck`]); without one the install is refused.
    #[must_use]
    pub fn with_signature(mut self, check: SignatureCheck<'a>) -> Self {
        self.signature = Some(check);
        self
    }

    /// What the caller writes for the service, such as its settings. It runs after everything that can refuse the install and before anything of
    /// the service is touched, so a refused install leaves no trace.
    #[must_use]
    pub fn with_preparation(mut self, prepare: Prepare<'a>) -> Self {
        self.prepare = Some(prepare);
        self
    }

    /// Other waits (tests).
    #[must_use]
    pub fn with_waits(mut self, waits: Waits) -> Self {
        self.waits = waits;
        self
    }

    /// Another clock (tests).
    #[must_use]
    pub fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    /// Installs or updates: copies `source` (the running program) into the protected place and registers it. With [`Switch::Leave`] a service that
    /// the person switched off stays off ([`Report::stays_off`]), and where nothing is registered nothing is installed: after a cut between the
    /// delete and the new registration nobody knows whether it was on, so only "turn on" brings it back.
    ///
    /// # Errors
    /// An [`InstallError`]; its [`end`](InstallError::end) says what became of the service. A new registration that is shown to be bad is removed
    /// again. One nobody can say anything about stays, and so does one that was there before, unless it starts a wrong program or one that others
    /// can change.
    pub fn install(mut self, source: &Path, switch: Switch) -> Result<Report, InstallError> {
        self.switch = switch;
        self.began = self.clock.monotonic();
        let found = match self.look_first() {
            Ok(found) => found,
            Err(why) => {
                let event = Event::NotSaid;
                return Err(self.ended(Step::StopExisting, Stop { cause: why, event }));
            }
        };
        if found == Found::Nothing && switch == Switch::Leave {
            return Err(self.ended(
                Step::StopExisting,
                Stop {
                    cause: failed(Step::StopExisting, "nothing is registered"),
                    event: Event::Saw(found, switch),
                },
            ));
        }
        self.go_on(Step::StopExisting, Event::Saw(found, switch))
            .map_err(|stop| stop.cause)?;
        let existing = self.stand != Stand::Nothing;
        self.report.replaced_existing = existing;
        if let Err(cause) = self.check_source(source).and_then(|()| self.prepared()) {
            log::error!(error:% = cause; "install: refused before anything of the service was touched");
            return Err(self.ended(Step::StopExisting, cause.into()));
        }
        let plan = plan_install(self.layout, existing);
        log::info!(os:? = self.layout.os, found:? = found, switch:? = switch, start:? = self.start, steps = plan.len(); "install starts");
        for step in plan {
            if let Err(stop) = self.run_step(step, Some(source)) {
                log::error!(step:? = step, error:% = stop.cause; "install failed");
                return Err(self.ended(step, stop));
            }
        }
        Ok(self.report)
    }

    fn prepared(&mut self) -> Result<(), Cause> {
        match &mut self.prepare {
            Some(prepare) => prepare().map_err(Cause::Refused),
            None => Ok(()),
        }
    }

    /// Tells [`next`] what happened. What it answers is done by whoever asked.
    fn on(&mut self, event: Event) -> Act {
        let stand = std::mem::replace(&mut self.stand, Stand::NotLooked);
        let told = format!("{event:?}");
        let (stand, act) = next(stand, event);
        log::debug!(event = told.as_str(), stand:? = stand, act:? = act; "install: what is known of the service");
        self.stand = stand;
        act
    }

    /// [`on`](Self::on) for a step that went well.
    fn go_on(&mut self, step: Step, event: Event) -> Result<(), Stop> {
        match self.on(event) {
            Act::GoOn | Act::Done => Ok(()),
            act @ (Act::LookAtProtection | Act::Remove(_) | Act::End(_)) => Err(failed(
                step,
                format!("the install came to a point it doesn't know ({act:?})"),
            )
            .into()),
        }
    }

    /// After a step that stopped: does with the service what [`next`] says, and says what is there now.
    fn ended(&mut self, step: Step, Stop { mut cause, event }: Stop) -> InstallError {
        let mut act = self.on(event);
        let mut after = None;
        // Each answer leads nearer to the end: a look, then a removal, then the end.
        let end = loop {
            act = match act {
                Act::End(end) => break end,
                Act::GoOn | Act::Done => break End::NotKnown(super::stand::Was::New),
                Act::Remove(ticket) => {
                    let (event, look) = self.remove_registration(step, ticket);
                    after = look;
                    self.on(event)
                }
                Act::LookAtProtection => {
                    log::info!(step:? = step, stand:? = self.stand, looked_at:% = self.layout.program.display(); "install: can others change the program of this install, or what is registered?");
                    let (bad, found) = match self.closed_to_others() {
                        Ok(()) => (None, None),
                        Err(Stop {
                            cause: found,
                            event: Event::Failed(Fault::Proven(bad)),
                        }) => {
                            log::error!(step:? = step, error:% = found; "install: the service that was there doesn't stay, because others can change it or what it starts");
                            (Some(bad), Some(found))
                        }
                        Err(stop) => {
                            log::warn!(step:? = step, error:% = stop.cause; "install: nothing shows that others can change the service or its program, so it stays");
                            (None, Some(stop.cause))
                        }
                    };
                    // The person needs both reasons, unless the step failed for the same one.
                    if let Some(found) = found.map(|f| why(&f)).filter(|f| *f != why(&cause)) {
                        let both = format!("{}; {found}", why(&cause));
                        cause = match cause {
                            Cause::Refused(_) => Cause::Refused(both),
                            Cause::NeedsElevation if bad.is_none() => Cause::NeedsElevation,
                            Cause::NeedsElevation | Cause::Declined | Cause::Failed { .. } => {
                                failed(step, both)
                            }
                        };
                    }
                    self.on(Event::Protection(bad))
                }
            };
        };
        let (at_boot, job) = match end {
            End::Unchanged | End::OthersStay => {
                let off = self.start == Start::Off;
                (
                    if off { AtBoot::Off } else { AtBoot::NotKnown },
                    Job::Absent,
                )
            }
            End::MaybeDeleted | End::AnotherWasFaster { .. } | End::NotRemoved(_) => {
                (AtBoot::NotKnown, Job::Absent)
            }
            End::NothingMade { .. }
            | End::NothingThere
            | End::OldDeleted
            | End::OldJobStays
            | End::Removed
            | End::NotInstalled
            | End::Kept { .. }
            | End::NotKnown(_) => {
                let look = after.unwrap_or_else(|| self.backend.inspect());
                (AtBoot::of(&look), look.job)
            }
        };
        let now = end.words(at_boot, self.switch, job, self.layout.os);
        log::warn!(step:? = step, end:? = end, at_boot:? = at_boot, job:? = job; "install: what is there now");
        InstallError {
            cause,
            end: Some(end),
            now,
        }
    }

    /// What is there before anything is changed. It is asked until the OS says it, for as long as an update may take to begin.
    fn look_first(&mut self) -> Result<Found, Cause> {
        let mut wait = self.wait();
        let ours = &self.layout.program;
        let others = |look: &Inspection, why: &str| {
            log::warn!(program:? = look.program, ours:% = ours.display(), why = why; "install: what is registered doesn't stay; it is removed first");
            Ok(Found::Others)
        };
        loop {
            let look = self.backend.inspect();
            if let Some(start) = Start::of(&look) {
                self.start = start;
            }
            let why = match (&look.registration, look.points_here) {
                (Registration::Absent, _) if !look.present() || self.switch == Switch::Leave => {
                    return Ok(Found::Nothing);
                }
                (Registration::Absent, _) => return others(&look, "a job without a registration"),
                (Registration::Unavailable(why), _) => why.clone(),
                (
                    Registration::Registered
                    | Registration::NeedsApproval
                    | Registration::SwitchedOff,
                    here,
                ) => match here {
                    Some(true) => return Ok(Found::Ours),
                    Some(false) => return others(&look, "it starts another program"),
                    // The plist or the unit was read, and it names no program: damaged. A file that can't be read is `Unavailable`.
                    None if self.layout.os != Os::Windows => {
                        return others(&look, "it names no program");
                    }
                    None => "the system does not say which program the service starts".into(),
                },
            };
            let passed = self.passed(&wait);
            if passed >= self.waits.begin {
                return Err(failed(
                    Step::StopExisting,
                    format!(
                        "whether a service is there, and whose, could not be found out for {} s ({why})",
                        passed.as_secs()
                    ),
                ));
            }
            log::debug!(why = why.as_str(); "install: what is there is not known yet");
            self.pause(&mut wait);
        }
    }

    /// Never leaves a registration that does not work: the next start would fail again and again.
    fn remove_registration(&mut self, step: Step, _ticket: Ticket) -> (Event, Option<Inspection>) {
        if let Err(why) = self.backend.evict() {
            log::warn!(step:? = step, error:% = why; "install clean-up: the job could not be stopped");
        }
        match self.backend.unregister() {
            Ok(after) => (Event::Removed, Some(after)),
            Err(why) => {
                log::warn!(step:? = step, error:% = why; "install clean-up: the registration could not be removed");
                (Event::NotRemoved(why.to_string()), None)
            }
        }
    }

    /// Stops and removes the service and its protected copy.
    ///
    /// # Errors
    /// An [`InstallError`].
    pub fn uninstall(mut self) -> Result<Report, InstallError> {
        let plan = plan_uninstall(self.layout);
        log::info!(os:? = self.layout.os, steps = plan.len(); "uninstall starts");
        for step in plan {
            self.run_step(step, None)
                .map_err(|stop| stop.cause)
                .inspect_err(|e| log::error!(step:? = step, error:% = e; "uninstall failed"))?;
        }
        Ok(self.report)
    }

    /// Removes the service from inside the service (see [`plan_uninstall_self`]). A program file the OS will not let go of
    /// while it runs (Windows) is left in place and said so; the registration is removed all the same.
    ///
    /// # Errors
    /// An [`InstallError`].
    pub fn uninstall_self(mut self) -> Result<Report, InstallError> {
        self.running_here = true;
        let plan = plan_uninstall_self(self.layout);
        log::info!(os:? = self.layout.os, steps = plan.len(); "self-uninstall starts");
        for step in plan {
            self.run_step(step, None)
                .map_err(|stop| stop.cause)
                .inspect_err(
                    |e| log::error!(step:? = step, error:% = e; "self-uninstall failed"),
                )?;
        }
        Ok(self.report)
    }

    /// The trust port of a Windows install; its absence refuses the install.
    fn trust_port(&mut self) -> Result<&mut (dyn TrustPort + 'a), Cause> {
        self.trust.as_deref_mut().ok_or_else(|| {
            Cause::Refused("no trust check is configured for this install, so nothing can say the copy is protected".into())
        })
    }

    /// Opens the source once, checks it through that handle and keeps its bytes: what is checked here is what is written.
    fn check_source(&mut self, source: &Path) -> Result<(), Cause> {
        let Some(copy) = &self.layout.copy else {
            return Ok(());
        };
        let copy = copy.clone();
        if self.layout.os == Os::Windows {
            // The chain to the source must be one only administrators can change: a per-user copy is refused (a user could
            // swap it between this check and the copy), the per-machine one in Program Files passes.
            let text = without_verbatim_prefix(&source.to_string_lossy()).to_string();
            let port = self.trust_port()?;
            trust::verify_chain(port, &text, FileKind::File, None, false).map_err(|e| {
                log::error!(source = "checked", verdict = "refused"; "install: the program to copy is not in a protected place");
                Cause::Refused(format!(
                    "the program to copy is not in a place only administrators can change ({}); reinstall Dyno for all users (per-machine) and turn the helper on again",
                    e.describe()
                ))
            })?;
        }
        let held = self.files.open_source(source, MAX_PROGRAM).map_err(|e| {
            failed(
                Step::CopyProgram,
                format!("{} cannot be read: {e}", source.display()),
            )
        })?;
        let Some(held) = held else {
            return Err(Cause::Refused(format!(
                "the program {} is not there",
                source.display()
            )));
        };
        if held.facts.kind != FileKind::File {
            return Err(Cause::Refused(format!(
                "the program {} is a {:?}, not a file",
                source.display(),
                held.facts.kind
            )));
        }
        let inside = if self.layout.os == Os::Windows {
            // Windows paths are compared as text with Windows rules, whatever the host.
            let plain = without_verbatim_prefix(&source.to_string_lossy()).to_string();
            let (file, folder) = (copy.file.to_string_lossy(), copy.folder.to_string_lossy());
            trust::is_within(&plain, &file, Style::Windows)
                || (trust::is_within(&plain, &folder, Style::Windows) && !copy.folder_is_system)
        } else {
            source == copy.file || source.starts_with(&copy.folder) && !copy.folder_is_system
        };
        if inside {
            return Err(Cause::Refused(
                "the program to copy is already inside the protected folder".into(),
            ));
        }
        let sha = hash_bytes(&held.bytes);
        let verdict = self.check_signature(&held.bytes)?;
        log::info!(
            sha256 = sha.as_str(),
            bytes = held.bytes.len(),
            signature = verdict.as_deref().unwrap_or("not required");
            "install: the source program was read through one handle and checked"
        );
        self.report.signature = verdict;
        self.held = Some(held);
        Ok(())
    }

    /// The signature verdict on `program`, or a refusal (no signature file, a bad one, none configured is no check).
    fn check_signature(&mut self, program: &[u8]) -> Result<Option<String>, Cause> {
        let Some(check) = &self.signature else {
            return Ok(None);
        };
        let mut found = None;
        for location in &check.locations {
            match self.files.open_source(location, MAX_SIGNATURE) {
                Ok(Some(h)) if h.facts.kind == FileKind::File => {
                    found = Some(h.bytes);
                    break;
                }
                Ok(_) => {}
                Err(e) => {
                    log::warn!(signature_file = "unreadable", error:% = e; "install: a signature location could not be read")
                }
            }
        }
        let Some(signature) = found else {
            log::error!(verdict = "missing"; "install: the program has no signature file");
            return Err(Cause::Refused(
                "the helper has no signature file next to it, so it cannot be told from a replaced copy; reinstall Dyno from the official download and try again".into(),
            ));
        };
        match check.verifier.verify(program, &signature) {
            Ok(verdict) => Ok(Some(verdict)),
            Err(why) => {
                log::error!(verdict = "refused", reason = why.as_str(); "install: the program's signature was refused");
                Err(Cause::Refused(why))
            }
        }
    }

    fn run_step(&mut self, step: Step, source: Option<&Path>) -> Result<(), Stop> {
        let started = Instant::now();
        let detail = match step {
            Step::StopExisting => self.stop_existing()?,
            Step::EnsureFolder => self.ensure_folder()?,
            Step::ApplyAcl => self.apply_acl()?,
            Step::CopyProgram => self.copy_program(source)?,
            Step::VerifyProgram => self.verify_program()?,
            Step::Register => self.register()?,
            Step::Confirm => self.confirm()?,
            Step::RemoveProgram => self.remove_program()?,
            Step::RemoveFolder => self.remove_folder()?,
            Step::ConfirmGone => self.confirm_gone()?,
        };
        let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        log::info!(step:? = step, ms = ms, detail = detail.as_str(); "install phase finished");
        self.report.phases.push(PhaseRecord {
            phase: step,
            ms,
            detail,
        });
        Ok(())
    }

    fn copy(&self) -> Result<&CopyTarget, Cause> {
        self.layout
            .copy
            .as_ref()
            .ok_or_else(|| Cause::Refused("this OS has no protected copy to make".into()))
    }

    fn wait(&self) -> Waited {
        Waited {
            began: self.clock.monotonic(),
            paused: Duration::ZERO,
        }
    }

    fn passed(&self, wait: &Waited) -> Duration {
        (wait.paused).max(self.clock.monotonic().saturating_sub(wait.began))
    }

    fn pause(&mut self, wait: &mut Waited) {
        self.backend.pause(self.waits.poll);
        wait.paused += self.waits.poll;
    }

    /// Whether an update has too little time left to begin.
    fn too_late(&self) -> Result<(), Cause> {
        let took = self.clock.monotonic().saturating_sub(self.began);
        if !self.report.replaced_existing || took < self.waits.begin {
            return Ok(());
        }
        Err(failed(
            Step::StopExisting,
            format!(
                "the service manager took {} s for its first answers, and the update may not have the time to finish; wait until the computer is less busy, or restart it first",
                took.as_secs()
            ),
        ))
    }

    /// The process that a stop has to wait for; `None`: the job runs none.
    fn process_to_end(&mut self) -> Result<Option<paddock_proc::ProcessId>, Cause> {
        let mut wait = self.wait();
        // An install says it at its end.
        let untouched = if self.stand == Stand::NotLooked {
            "the service was not stopped or removed; "
        } else {
            ""
        };
        loop {
            let said = self.backend.job_process();
            let passed = self.passed(&wait);
            match said {
                Ok(process) => return self.too_late().map(|()| process),
                Err(why) if passed >= self.waits.gone => {
                    return Err(failed(
                        Step::StopExisting,
                        format!(
                            "which process the service runs could not be found out for {} s ({why}); {untouched}restart the computer first; if it says the same then, the service manager itself needs repair: the command named here has to answer before the service can be removed safely",
                            passed.as_secs()
                        ),
                    ));
                }
                // It may have ended in this moment, and the OS starts it again.
                Err(why) => {
                    log::debug!(why = why.as_str(); "stop: the service's process is not known yet")
                }
            }
            self.pause(&mut wait);
        }
    }

    fn stop_existing(&mut self) -> Result<String, Stop> {
        let mut notes: Vec<String> = Vec::new();
        // Read before the stop: afterwards the OS may not name the process any more. The process that runs these steps is not waited for.
        let running = if self.running_here {
            None
        } else {
            self.process_to_end()?
        };
        if self.running_here {
            // The stop ends the process that is running these steps: take the registration away first.
            let after = self
                .backend
                .unregister()
                .map_err(|e| failed(Step::StopExisting, e))?;
            log::info!(registration:? = after.registration, job:? = after.job; "stop: unregistered, read back");
            if let Err(e) = self.backend.evict() {
                notes.push(format!("stop: {e}"));
            }
        } else {
            if self.stand == Stand::Ours {
                let not_held = |why: String| {
                    failed(
                        Step::StopExisting,
                        format!(
                            "the service could not be kept from being started during the update ({why})"
                        ),
                    )
                };
                let held = self.backend.hold().map_err(not_held)?;
                let (event, not_known) = match held {
                    Held::AsBefore => (
                        Event::HeldBack {
                            for_administrators: false,
                        },
                        None,
                    ),
                    Held::ForAdministrators => (
                        Event::HeldBack {
                            for_administrators: true,
                        },
                        None,
                    ),
                    // They may have been taken, so the end says it.
                    Held::NotKnown(why) => (
                        Event::HeldBack {
                            for_administrators: true,
                        },
                        Some(why),
                    ),
                    Held::MustGo => (Event::MustGo, None),
                };
                self.go_on(Step::StopExisting, event)?;
                if let Some(why) = not_known {
                    return Err(not_held(why).into());
                }
            }
            if let Err(e) = self.backend.evict() {
                notes.push(format!("stop: {e}"));
            }
            // Otherwise it stays: an update that is cut off, or that gets no answer, would leave the user without a service.
            if matches!(self.stand, Stand::Others | Stand::NotLooked) {
                let updates = self.stand == Stand::Others;
                // The switch goes with the registration. Without an answer the first look holds.
                if updates
                    && self.switch == Switch::Leave
                    && let Some(start) = Start::of(&self.backend.inspect())
                {
                    self.start = start;
                }
                let after = self.backend.unregister().map_err(|e| Stop {
                    cause: if updates {
                        failed(Step::StopExisting, "the old service has to go first")
                    } else {
                        failed(Step::StopExisting, &e)
                    },
                    event: Event::NotRemoved(e.to_string()),
                })?;
                log::info!(registration:? = after.registration, job:? = after.job; "stop: unregistered, read back");
                if updates {
                    self.go_on(Step::StopExisting, Event::Deleted)?;
                }
            }
        }
        let stays = matches!(self.stand, Stand::Held { .. });
        let mut wait = self.wait();
        while !self.backend.job_gone() {
            let passed = self.passed(&wait);
            if passed >= self.waits.gone {
                if stays {
                    let said = notes.first().map(|n| format!(" ({n})")).unwrap_or_default();
                    return Err(failed(
                        Step::StopExisting,
                        format!(
                            "the system did not say for {} s that the service has stopped{said}; nothing was replaced; restart the computer first",
                            passed.as_secs()
                        ),
                    )
                    .into());
                }
                notes.push("the OS still holds the job".into());
                // An uninstall has nothing to say it to.
                if matches!(self.stand, Stand::Gone { .. }) {
                    self.go_on(Step::StopExisting, Event::JobStays)?;
                }
                break;
            }
            self.pause(&mut wait);
        }
        // The entry being gone is not the process being gone: wait for that process itself, by identity, before anything
        // is removed (Windows cannot delete a program a process still runs; an ended process whose handle someone keeps does not lock it:
        // paddock-proc identity test `the_program_of_an_ended_process_whose_handle_is_kept_can_be_deleted`).
        if let Some(process) = running {
            let mut wait = self.wait();
            loop {
                let look = self.backend.process_presence(process);
                let passed = self.passed(&wait);
                if look == paddock_proc::Presence::Gone {
                    break;
                }
                if passed >= self.waits.gone {
                    let why = if look == paddock_proc::Presence::Unknown {
                        format!(
                            "the old process (pid {}) could not be checked for {} s because the OS process table cannot be read; nothing was removed; close it, or restart the computer, and try again",
                            process.pid(),
                            passed.as_secs()
                        )
                    } else {
                        format!(
                            "the old process (pid {}) is still running {} s after it was asked to stop; close it, or restart the computer, and try again",
                            process.pid(),
                            passed.as_secs()
                        )
                    };
                    return Err(failed(Step::StopExisting, why).into());
                }
                self.pause(&mut wait);
            }
        }
        if notes.is_empty() {
            let done = if stays {
                "stopped, and it stays registered"
            } else {
                "removed"
            };
            notes.push(done.into());
        }
        Ok(notes.join("; "))
    }

    fn ensure_folder(&mut self) -> Result<String, Stop> {
        let copy = self.copy()?.clone();
        if self.layout.os == Os::Windows {
            // Program Files itself: nobody but administrators may replace what the install makes in it.
            let folder = copy.folder.to_string_lossy().into_owned();
            let parent = trust::parent_of(&folder, Style::Windows)
                .ok_or_else(|| Cause::Refused(format!("{folder} has no parent folder")))?;
            let port = self.trust_port()?;
            trust::verify_container(port, &parent)
                .map_err(|e| untrusted("the Program Files folder", &e))?;
            log::info!(root = parent.as_str(); "install: the Program Files folder passed the trust check");
        }
        let facts = self
            .files
            .facts(&copy.folder)
            .map_err(|e| failed(Step::EnsureFolder, e))?;
        let created = facts.is_none();
        if created {
            self.files
                .create_dir(&copy.folder, copy.folder_mode)
                .map_err(|e| {
                    failed(
                        Step::EnsureFolder,
                        format!("{}: {e}", copy.folder.display()),
                    )
                })?;
        }
        let facts = self
            .files
            .facts(&copy.folder)
            .map_err(|e| failed(Step::EnsureFolder, e))?;
        verify_protected(facts.as_ref(), FileKind::Dir)
            .map_err(|v| violation("the folder", &copy.folder, &v))?;
        Ok(if created {
            "created".into()
        } else {
            "checked".into()
        })
    }

    fn apply_acl(&mut self) -> Result<String, Stop> {
        let folder = self.copy()?.folder.clone();
        let args = acl_command(&folder);
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let set = self.icacls(&refs)?;
        if !set.success() {
            return Err(failed(Step::ApplyAcl, format!("icacls: {}", set.reason())).into());
        }
        let folder_text = folder.to_string_lossy().into_owned();
        let listing = self.icacls(&[&folder_text])?;
        acl_shape_ok(&listing.stdout).map_err(|why| failed(Step::ApplyAcl, why))?;
        // The listing says what was set; the trust rule reads the real security descriptor from the open folder (owner,
        // inheritance, every ancestor) and is what proves nobody else can change it.
        let text = folder.to_string_lossy().into_owned();
        let port = self.trust_port()?;
        trust::verify_chain(port, &text, FileKind::Dir, Some(&text), false)
            .map_err(|e| untrusted("the protected folder", &e))?;
        Ok("set and checked".into())
    }

    /// Runs `icacls` until it answers: both of its steps may be run twice.
    fn icacls(&mut self, args: &[&str]) -> Result<Output, Cause> {
        // Whichever try was refused, the folder's rights aren't shown to be right, and the install ends.
        match answered(self.sys, ICACLS, args) {
            Answer::Done(o) | Answer::Refused(o) | Answer::RefusedLate(o) => Ok(o),
            Answer::Silent(e) => Err(failed(Step::ApplyAcl, format!("icacls {e}"))),
        }
    }

    fn copy_program(&mut self, source: Option<&Path>) -> Result<String, Cause> {
        let copy = self.copy()?.clone();
        let source = source.ok_or_else(|| Cause::Refused("no program to copy".into()))?;
        // The bytes that were checked through the one open handle; the path is not opened again.
        let held = self.held.take().ok_or_else(|| {
            Cause::Refused(format!(
                "{} was not checked before the copy",
                source.display()
            ))
        })?;
        let hash = self
            .files
            .write_program(&held.bytes, &copy.file, copy.file_mode)
            .map_err(|e| failed(Step::CopyProgram, format!("{}: {e}", copy.file.display())))?;
        let short = hash.chars().take(12).collect::<String>();
        self.report.sha256 = Some(hash);
        Ok(format!("sha256 {short}"))
    }

    /// [`protected`](Self::protected), and for a service of this program that wasn't touched yet also who may change the service itself. Later the
    /// rights are the ones this install gave it, and those of another program's service say nothing. A proof counts more than what isn't known.
    fn closed_to_others(&mut self) -> Result<(), Stop> {
        let places = self.protected();
        let proven = |stop: &Stop| matches!(stop.event, Event::Failed(Fault::Proven(_)));
        if self.stand != Stand::Ours || places.as_ref().is_err_and(proven) {
            return places;
        }
        let rights = self.backend.rights();
        if let Some(bad) = ProvenBad::changed(&rights) {
            log::error!(rights:? = rights; "install: the rights of the service were changed");
            return Err(Stop {
                cause: Cause::Refused(
                    "the rights of the service were changed, so others may be able to change it"
                        .into(),
                ),
                event: Event::Failed(Fault::Proven(bad)),
            });
        }
        match (places, rights) {
            (places, Rights::NotKnown(unread)) => {
                let unread = format!("it isn't known who can change the service: {unread}");
                let both = match places {
                    Ok(()) => unread,
                    Err(stop) => format!("{}; {unread}", why(&stop.cause)),
                };
                Err(failed(Step::VerifyProgram, both).into())
            }
            (places, Rights::Ours | Rights::NotStated | Rights::Changed(_)) => places,
        }
    }

    /// Nobody but an administrator can change the folder of this install or the program in it. A violation that was read counts more than a
    /// place that could not be looked at. The packaged program of Linux lies in a folder of the system, which is the package's.
    fn protected(&mut self) -> Result<(), Stop> {
        let folder = self.layout.copy.as_ref().map(|copy| copy.folder.clone());
        let places = [
            folder
                .clone()
                .map(|f| ("the folder", "the protected folder", f, FileKind::Dir)),
            Some((
                "the program",
                "the installed program",
                self.layout.program.clone(),
                FileKind::File,
            )),
        ];
        let mut not_known = None;
        for (what, installed, path, kind) in places.into_iter().flatten() {
            let mut found = match self.files.facts(&path) {
                Ok(None) => Err(self.empty_place(what, &path)?),
                Ok(facts) => {
                    verify_protected(facts.as_ref(), kind).map_err(|v| violation(what, &path, &v))
                }
                Err(e) => Err(failed(
                    Step::VerifyProgram,
                    format!("{what} {} could not be looked at: {e}", path.display()),
                )
                .into()),
            };
            if self.layout.os == Os::Windows && found.is_ok() {
                // Windows reports no owner or mode on a file, so the look above only proved its kind: the trust rule reads the
                // descriptor of the place and of every folder above it.
                let root = folder.as_ref().map(|f| f.to_string_lossy().into_owned());
                found = trust::verify_chain(
                    self.trust_port()?,
                    &path.to_string_lossy(),
                    kind,
                    root.as_deref(),
                    false,
                )
                .map_err(|e| untrusted(installed, &e));
            }
            match found {
                Ok(()) => {}
                Err(stop) if matches!(stop.event, Event::Failed(Fault::Proven(_))) => {
                    return Err(stop);
                }
                Err(stop) => not_known = not_known.or(Some(stop)),
            }
        }
        not_known.map_or(Ok(()), Err)
    }

    /// A folder or a program that isn't there. It is a fault of the registration when others could put a program there: that one would start
    /// with the rights of the system. The nearest folder above that exists says it.
    fn empty_place(&mut self, what: &str, path: &Path) -> Result<Stop, Cause> {
        let not_there = format!("{what} {} is not there", path.display());
        let open = |bad: Option<ProvenBad>, why: String| Stop {
            cause: if bad.is_some() {
                Cause::Refused(format!("{not_there}, and others can put one there: {why}"))
            } else {
                failed(
                    Step::VerifyProgram,
                    format!(
                        "{not_there}, and it isn't known whether others can put one there: {why}"
                    ),
                )
            },
            event: Event::Failed(bad.into()),
        };
        let protected = || failed(Step::VerifyProgram, &not_there).into();
        if self.layout.os == Os::Windows {
            let mut at = path.to_string_lossy().into_owned();
            while let Some(above) = trust::parent_of(&at, Style::Windows) {
                // The strict rule: who may add something to the folder counts too.
                let seen = trust::verify_chain(
                    self.trust_port()?,
                    &above,
                    FileKind::Dir,
                    Some(&above),
                    false,
                );
                match seen {
                    Ok(()) => return Ok(protected()),
                    // It names the highest folder that is missing.
                    Err(e) if e.reason == trust::Reason::Missing => at = e.path,
                    Err(e) => return Ok(open(ProvenBad::untrusted(&e), e.describe())),
                }
            }
            return Ok(protected());
        }
        // Only the nearest folder that is there is judged, not the ones above it: a known limit on macOS.
        for above in path.ancestors().skip(1) {
            match self.files.facts(above) {
                Ok(None) => {}
                Ok(facts) => {
                    return Ok(match verify_protected(facts.as_ref(), FileKind::Dir) {
                        Ok(()) => protected(),
                        Err(v) => open(ProvenBad::open(&v), format!("{}: {v}", above.display())),
                    });
                }
                Err(e) => return Ok(open(None, format!("{}: {e}", above.display()))),
            }
        }
        Ok(protected())
    }

    fn verify_program(&mut self) -> Result<String, Stop> {
        self.protected()?;
        let program = self.layout.program.clone();
        if let Some(written) = self.report.sha256.clone() {
            let now = self
                .files
                .sha256(&program)
                .map_err(|e| failed(Step::VerifyProgram, e))?;
            // No proof against the service. The copy was written as a new file and put in its place by a rename, so nobody has it open from
            // before, and others can't change the folder or the program: that was read above and is read again after this failure. So an
            // administrator did it, as an install of another version does.
            if now != written {
                return Err(failed(
                    Step::VerifyProgram,
                    "the program is not the one that this install wrote; only an administrator can change it, so another version was probably installed meanwhile",
                )
                .into());
            }
        }
        Ok("owner, mode and hash checked".into())
    }

    /// The program was replaced and checked. Whatever starts from here on is the new one, so an old one that somebody started in between has
    /// to stop now: seen stopped once, "running" at the end means the new program.
    fn old_one_is_stopped(&mut self) -> Result<(), Cause> {
        if self.backend.job_gone() {
            return Ok(());
        }
        log::warn!(
            "install: the service is not known to be stopped after its program was replaced; it is stopped once more"
        );
        let said = match self.backend.evict() {
            Ok(()) => String::new(),
            Err(e) => format!(" ({e})"),
        };
        let mut wait = self.wait();
        while !self.backend.job_gone() {
            let passed = self.passed(&wait);
            if passed >= self.waits.gone {
                return Err(failed(
                    Step::Register,
                    format!(
                        "the program was replaced, but the old one was started again meanwhile, and the system did not say for {} s that it has stopped{said}; restart the computer and install again",
                        passed.as_secs()
                    ),
                ));
            }
            self.pause(&mut wait);
        }
        Ok(())
    }

    fn register(&mut self) -> Result<String, Stop> {
        let not_set_up = |why: String| {
            failed(
                Step::Register,
                format!(
                    "the service could not be set up for the new version ({why}), so it was not started"
                ),
            )
        };
        if self.switch == Switch::TurnOn
            && let Err(e) = self.backend.switch_on()
        {
            // Nothing is written yet, so whatever the reason is, it says nothing about the registration.
            return Err(match e {
                RegisterError::NeedsElevation => Cause::NeedsElevation,
                e => failed(Step::Register, e),
            }
            .into());
        }
        if matches!(self.stand, Stand::Held { .. }) {
            self.old_one_is_stopped()?;
            match self.backend.update(self.switch) {
                Ok(Updated::InPlace(after)) => return self.written(after),
                Ok(Updated::Deleted(start)) => {
                    self.start = start.unwrap_or(self.start);
                    self.go_on(Step::Register, Event::Deleted)?;
                }
                Err(NotUpdated::Refused(e)) => return self.not_written(e),
                Err(NotUpdated::HeldBack(why)) => return Err(not_set_up(why).into()),
                Err(NotUpdated::RightsNotKnown(why)) => {
                    return Err(Stop {
                        cause: not_set_up(format!("it isn't known who can start it: {why}")),
                        event: Event::NotWritten(Fault::NotKnown),
                    });
                }
                Err(NotUpdated::MaybeDeleted(why)) => {
                    return Err(Stop {
                        cause: not_set_up(why),
                        event: Event::MaybeDeleted,
                    });
                }
            }
        }
        let start = match self.switch {
            Switch::TurnOn => Start::On,
            Switch::Leave => self.start,
        };
        match self.backend.register_as(start) {
            Ok(after) => self.written(after),
            Err(e) => self.not_written(e),
        }
    }

    fn written(&mut self, after: Inspection) -> Result<String, Stop> {
        log::info!(registration:? = after.registration, job:? = after.job; "install: registered, read back");
        self.go_on(Step::Register, Event::Written(Box::new(after)))?;
        Ok("registered".into())
    }

    fn not_written(&mut self, e: RegisterError) -> Result<String, Stop> {
        let fault = Fault::not_written(&e);
        let event = match &e {
            // Whether it is registered is not known: `confirm` asks until the wait for the start ends.
            RegisterError::NoAnswer(why) => {
                log::warn!(error = why.as_str(); "install: a step of the registration failed or gave no answer; the service is looked at");
                self.go_on(Step::Register, Event::NoAnswer(why.clone()))?;
                return Ok("not known yet".into());
            }
            RegisterError::MadeByAnother(_) => Event::MadeByAnother,
            RegisterError::NothingWritten(_) => Event::Failed(fault),
            RegisterError::TakenBack { left: None, .. } => Event::TakenBack,
            RegisterError::TakenBack { left: Some(_), .. }
            | RegisterError::Refused(_)
            | RegisterError::NeedsApproval
            | RegisterError::NeedsElevation
            | RegisterError::Declined
            | RegisterError::NotAsWritten(_)
            | RegisterError::StillRunning(_)
            | RegisterError::Unavailable(_) => Event::NotWritten(fault),
        };
        let e = match e {
            RegisterError::NothingWritten(why) => *why,
            e => e,
        };
        let cause = match e {
            RegisterError::NeedsElevation => Cause::NeedsElevation,
            RegisterError::MadeByAnother(what)
                if self.stand == (Stand::Gone { job_stays: true }) =>
            {
                failed(
                    Step::Register,
                    format!("the old service never ended: {what}"),
                )
            }
            RegisterError::Declined => Cause::Declined,
            RegisterError::MadeByAnother(what) => failed(
                Step::Register,
                format!("another install was faster: {what}"),
            ),
            RegisterError::TakenBack { why, .. } => {
                failed(Step::Register, format!("{why}; it was not started"))
            }
            e => failed(Step::Register, e),
        };
        Err(Stop { cause, event })
    }

    fn confirm(&mut self) -> Result<String, Stop> {
        let mut wait = self.wait();
        // The read-back `register` returned is the first look; the OS is asked again only to wait for the start.
        let (mut first, unanswered) = match &self.stand {
            Stand::Written(_, look) => (Some(look.as_ref().clone()), None),
            Stand::Unclear(_, why) => (None, Some(why.clone())),
            _ => (None, None),
        };
        loop {
            let look = first.take().unwrap_or_else(|| self.backend.inspect());
            let late = self.passed(&wait) >= self.waits.start;
            let event = match read_back(&look, self.switch, unanswered.is_some(), late) {
                ReadBack::Wait => {
                    self.pause(&mut wait);
                    continue;
                }
                ReadBack::Says(Event::Runs) => {
                    self.go_on(Step::Confirm, Event::Runs)?;
                    return Ok("running".into());
                }
                ReadBack::Says(Event::StaysOff) => {
                    self.go_on(Step::Confirm, Event::StaysOff)?;
                    self.report.stays_off = true;
                    return Ok("right, and still switched off".into());
                }
                ReadBack::Says(event) => event,
            };
            let mut why = said(&look);
            if let Some(step) = &unanswered {
                why = format!("{why}; before that, a step failed or gave no answer: {step}");
            }
            return Err(Stop {
                cause: failed(Step::Confirm, why),
                event,
            });
        }
    }

    fn remove_program(&mut self) -> Result<String, Cause> {
        let file = self.copy()?.file.clone();
        match self.files.remove_file(&file) {
            Ok(()) => Ok("removed".into()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok("was not there".into()),
            Err(e) if self.running_here => Ok(format!("left in place while it runs: {e}")),
            Err(e) => Err(failed(
                Step::RemoveProgram,
                format!("{}: {e}", file.display()),
            )),
        }
    }

    fn remove_folder(&mut self) -> Result<String, Cause> {
        let copy = self.copy()?.clone();
        if copy.folder_is_system {
            return Ok("the OS's folder stays".into());
        }
        match self.files.remove_dir(&copy.folder) {
            Ok(()) => Ok("removed".into()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok("was not there".into()),
            // Something else lives there (the data folder of an older layout): not ours to delete.
            Err(e) => Ok(format!("left in place: {e}")),
        }
    }

    fn confirm_gone(&mut self) -> Result<String, Cause> {
        let mut wait = self.wait();
        // One question that failed says nothing: it is asked again until the wait ends.
        let look = loop {
            let look = self.backend.inspect();
            if !look.not_known() || self.running_here || self.passed(&wait) >= self.waits.gone {
                break look;
            }
            self.pause(&mut wait);
        };
        log::info!(registration:? = look.registration, job:? = look.job; "confirm gone: read back");
        // A packaged unit stays on disk, switched off; anything registered or running is not gone. A service removing
        // itself is still the job, whose stop is in flight: only its registration is judged.
        let gone = if self.running_here {
            matches!(
                look.registration,
                Registration::Absent | Registration::SwitchedOff
            )
        } else {
            look.withdrawn()
        };
        if !gone && look.not_known() {
            return Err(failed(
                Step::ConfirmGone,
                "the system does not say whether the service is gone; remove it again",
            ));
        }
        if !gone {
            return Err(failed(
                Step::ConfirmGone,
                format!(
                    "the OS still holds the registration or the job (registration {:?}, job {:?})",
                    look.registration, look.job
                ),
            ));
        }
        Ok("gone".into())
    }
}

#[cfg(test)]
#[path = "install_tests.rs"]
mod tests;
