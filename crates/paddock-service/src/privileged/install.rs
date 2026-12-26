//! The install, update and removal of a privileged service as a pure plan ([`plan_install`], [`plan_uninstall`]) and the
//! [`Installer`] that runs it over [`ProtectedFiles`], a [`Backend`] and the OS ([`System`], for `icacls`). The install is
//! idempotent: run again it takes over an older registration (a 0.x helper under the same label, the previous version)
//! and is therefore also the update. The registration of an earlier version of this very program stays all the time:
//! whenever an update is cut off, the OS starts the old or the new program with the computer, both checked and in the
//! protected folder ([`Before::Own`]). Every phase is logged with its duration and ends in the [`Report`] (ER-27).

use super::files::{FileKind, HeldSource, ProtectedFiles, Violation, hash_bytes, verify_protected};
use super::layout::{CopyTarget, Layout};
use super::trust::{self, Reason, Style, TrustPort, Untrusted};
use super::windows_acl::{ICACLS, acl_command, acl_shape_ok};
use crate::backend::{
    ANSWER_PAUSE, Backend, Held, Inspection, Job, OLD_IS_GONE, ONLY_ADMINISTRATORS, Registration,
    ask_again,
};
use crate::port::{Output, RegisterError, RunError, System};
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
}

/// Why an install or removal stopped. A registration that is shown to be bad is removed, so nothing is left that would fail again at every
/// start. One the OS says nothing about stays, and the text says so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallError {
    /// The install would not be safe (a source that is a link or sits inside the target, a folder anyone can change).
    Refused(String),
    /// Administrator rights are missing: run the elevated install.
    NeedsElevation,
    /// The user declined an OS approval.
    Declined,
    /// A phase failed; the text says why and what to do.
    Failed {
        /// The phase.
        phase: Phase,
        /// What happened.
        why: String,
    },
}

impl InstallError {
    /// The same error with one more sentence for the user.
    fn and(self, sentence: &str) -> Self {
        let after = |why: String| format!("{}. {sentence}", why.trim_end_matches('.'));
        match self {
            Self::Refused(why) => Self::Refused(after(why)),
            Self::Failed { phase, why } => Self::Failed {
                phase,
                why: after(why),
            },
            Self::NeedsElevation | Self::Declined => self,
        }
    }
}

impl std::fmt::Display for InstallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            InstallError::Refused(why) => write!(f, "The install was refused: {}.", why.trim_end_matches('.')),
            InstallError::NeedsElevation => f.write_str("The install needs administrator rights; run it through the system's permission prompt."),
            InstallError::Declined => f.write_str("The permission prompt was declined, so nothing was changed."),
            InstallError::Failed { phase, why } => write!(f, "The {phase:?} step failed: {}. The helper's log has the details.", why.trim_end_matches('.')),
        }
    }
}

impl std::error::Error for InstallError {}

fn failed(phase: Phase, why: impl std::fmt::Display) -> InstallError {
    InstallError::Failed {
        phase,
        why: why.to_string(),
    }
}

/// What the OS holds before an install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Before {
    /// Nothing.
    Nothing,
    /// A registration of the program that is installed here. It is stopped, stays, and is set up again.
    Own,
    /// A registration of another program (a 0.x helper), or only a job. It is removed first.
    Others,
}

/// Proof that a registration is of no use. The installer removes one only with it, and only what the OS answered makes one:
/// a question it did not answer removes nothing. A service that was there before an update goes only for what was read about it
/// ([`ProvenBad::removes`]). One removal stands before it, in the Windows backend: a service that was never started and
/// that is not what was written, or that nobody could check, is deleted there (`WindowsService::take_back`).
mod proof {
    use super::{Before, Reason, Untrusted, Violation};
    use crate::backend::{Inspection, Job, Registration};
    use crate::port::RegisterError;

    #[derive(Debug)]
    pub(super) struct ProvenBad(Shown);

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Shown {
        /// It starts another program, or one that others could change, or the registration or the program is not what was written.
        WrongProgram,
        /// The OS didn't take it, doesn't start it, wants an approval or has it switched off. The program is right.
        NotInUse,
    }

    const WRONG: ProvenBad = ProvenBad(Shown::WrongProgram);

    impl ProvenBad {
        /// Whether a registration goes for this. A new one that isn't in use is taken back. One that was ours before stays: a step that failed
        /// and a switch that the person set are no fault of the service.
        pub(super) fn removes(&self, before: Before) -> bool {
            match self.0 {
                Shown::WrongProgram => true,
                Shown::NotInUse => before != Before::Own,
            }
        }

        /// From a look at a registration that did not pass: `None` when the look doesn't show what is registered or whether it runs.
        pub(super) fn seen(look: &Inspection) -> Option<Self> {
            // No `_` for a state, here and below: a new one has to be judged by whoever adds it.
            match (&look.registration, look.job) {
                (Registration::Unavailable(_), _) => None,
                (
                    Registration::Registered
                    | Registration::NeedsApproval
                    | Registration::SwitchedOff,
                    _,
                ) if look.points_here == Some(false) => Some(WRONG),
                (Registration::Registered, Job::Unknown) => None,
                (
                    Registration::Registered,
                    Job::Absent | Job::Running | Job::NotRunning | Job::Refused | Job::Failed(_),
                )
                | (
                    Registration::Absent | Registration::NeedsApproval | Registration::SwitchedOff,
                    _,
                ) => Some(Self(Shown::NotInUse)),
            }
        }

        /// The folder or the program could be changed by others, or isn't there.
        pub(super) fn unprotected(_: &Violation) -> Self {
            WRONG
        }

        /// The same by the trust rule of Windows: `None` when it could not look.
        pub(super) fn untrusted(why: &Untrusted) -> Option<Self> {
            match &why.reason {
                Reason::Unreadable(_) => None,
                Reason::Missing
                | Reason::Link
                | Reason::WrongKind(_)
                | Reason::UntrustedOwner(_)
                | Reason::NullDacl
                | Reason::Grants { .. }
                | Reason::Writable(_)
                | Reason::AclWrite
                | Reason::OutsideRoot
                | Reason::Redirected(_) => Some(WRONG),
            }
        }

        /// The program was read back, and it is not what was written.
        pub(super) fn other_bytes() -> Self {
            WRONG
        }

        /// From a registration that did not go through: only a kind that carries an answer of the OS is a proof.
        pub(super) fn not_written(error: &RegisterError) -> Option<Self> {
            match error {
                RegisterError::Refused(_)
                | RegisterError::NeedsApproval
                | RegisterError::NeedsElevation
                | RegisterError::Declined => Some(Self(Shown::NotInUse)),
                RegisterError::NotAsWritten(look) if look.definition_current == Some(false) => {
                    Some(WRONG)
                }
                RegisterError::NotAsWritten(look) => Self::seen(look),
                // The first is taken back already, the second isn't ours.
                RegisterError::UncheckedBeforeStart(_)
                | RegisterError::MadeByAnother(_)
                | RegisterError::NoAnswer(_)
                | RegisterError::StillRunning(_)
                | RegisterError::Unavailable(_) => None,
            }
        }
    }
}
use proof::ProvenBad;

/// Why a step stopped, and the proof that its registration may be removed, when there is one.
#[derive(Debug)]
struct Stop {
    error: InstallError,
    bad: Option<ProvenBad>,
}

impl From<InstallError> for Stop {
    fn from(error: InstallError) -> Self {
        Self { error, bad: None }
    }
}

/// What the user hears when an update failed and the service that was there before stays.
const KEPT: &str = "The service stays registered, but it may not run now. Install it again.";

/// What the user hears when nobody could say whether a new registration is good.
const STAYS: &str = "The registration stays. If the service doesn't work, install it again.";

fn violation(what: &str, path: &Path, v: &Violation) -> Stop {
    Stop {
        bad: Some(ProvenBad::unprotected(v)),
        error: InstallError::Refused(format!("{what} {} is not protected: {v}", path.display())),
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
        bad: ProvenBad::untrusted(e),
        error: InstallError::Refused(format!("{what}: {}", e.describe())),
    }
}

/// Runs the plans.
pub struct Installer<'a> {
    layout: &'a Layout,
    files: &'a mut dyn ProtectedFiles,
    backend: &'a mut dyn Backend,
    sys: &'a mut dyn System,
    trust: Option<&'a mut dyn TrustPort>,
    signature: Option<SignatureCheck<'a>>,
    held: Option<HeldSource>,
    waits: Waits,
    clock: Arc<dyn Clock>,
    report: Report,
    running_here: bool,
    before: Before,
    /// The users can't start the service, and the update that would let them again isn't done.
    kept_back: bool,
    /// What the OS held before was removed for this install.
    old_is_gone: bool,
    /// When this began.
    began: Duration,
    /// What the OS held right after `register` (ADR 0054 section 1.1): `Confirm` judges it before asking again.
    registered: Option<Inspection>,
    /// Why a step of the registration gave no answer. Then nothing is removed any more.
    unanswered: Option<String>,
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
            held: None,
            waits: Waits::default(),
            clock: Arc::new(SystemClock),
            report: Report::default(),
            running_here: false,
            before: Before::Nothing,
            kept_back: false,
            old_is_gone: false,
            registered: None,
            unanswered: None,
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

    /// Installs or updates: copies `source` (the running program) into the protected place and registers it.
    ///
    /// A known limit: an update of a service that the person switched off switches it on again on Windows and Linux. The caller doesn't say
    /// whether the person asked for "turn on" or for an update, and on Linux a removed service looks like one that is switched off. On macOS
    /// launchd keeps the switch.
    ///
    /// # Errors
    /// An [`InstallError`]; a new registration that is shown to be bad is removed again. One nobody can say anything about stays, and so does
    /// one that was there before, unless it starts a wrong program or one that others can change.
    pub fn install(mut self, source: &Path) -> Result<Report, InstallError> {
        self.began = self.clock.monotonic();
        self.before = self.look_first()?;
        let existing = self.before != Before::Nothing;
        self.report.replaced_existing = existing;
        self.check_source(source)?;
        let plan = plan_install(self.layout, existing);
        log::info!(os:? = self.layout.os, before:? = self.before, steps = plan.len(); "install starts");
        for step in plan {
            if let Err(Stop { mut error, mut bad }) = self.run_step(step, Some(source)) {
                log::error!(step:? = step, error:% = error; "install failed");
                let ours = self.before == Before::Own;
                // The step may have failed before the update came to the folder and the program, and the service starts with the computer.
                if ours
                    && !bad.as_ref().is_some_and(|bad| bad.removes(self.before))
                    && let Err(found) = self.protected()
                {
                    if found.bad.is_some() {
                        error = error.and(&found.error.to_string());
                        bad = found.bad;
                    } else {
                        log::warn!(step:? = step, error:% = found.error; "install: whether others can change the program is not known, so the service stays");
                    }
                }
                let mut registered = ours || matches!(step, Step::Register | Step::Confirm);
                match bad.filter(|_| registered) {
                    Some(bad) if bad.removes(self.before) => {
                        self.kept_back = false;
                        registered = false;
                        let done = self.remove_registration(step, bad);
                        if ours {
                            error = error.and(&done);
                        }
                    }
                    Some(_) => {
                        log::warn!(step:? = step; "install: the service was there before and stays, because it starts the right program");
                        error = error.and(self.kept());
                    }
                    None if registered => {
                        log::warn!(step:? = step; "install: no registration is removed, because nothing shows that it is bad");
                    }
                    None => {}
                }
                if self.old_is_gone && !registered {
                    error = error.and(OLD_IS_GONE);
                }
                return Err(if self.kept_back {
                    error.and(ONLY_ADMINISTRATORS)
                } else {
                    error
                });
            }
        }
        Ok(self.report)
    }

    /// What is there before anything is changed. It is asked until the OS says it, for as long as an update may take to begin.
    fn look_first(&mut self) -> Result<Before, InstallError> {
        let mut wait = self.wait();
        let others = |look: &Inspection, why: &str| {
            log::warn!(program:? = look.program, why = why; "install: what is registered doesn't stay; it is removed first");
            Ok(Before::Others)
        };
        loop {
            let look = self.backend.inspect();
            let why = match (&look.registration, look.points_here) {
                (Registration::Absent, _) if !look.present() => return Ok(Before::Nothing),
                (Registration::Absent, _) => return others(&look, "a job without a registration"),
                (Registration::Unavailable(why), _) => why.clone(),
                (
                    Registration::Registered
                    | Registration::NeedsApproval
                    | Registration::SwitchedOff,
                    here,
                ) => match here {
                    Some(true) => return Ok(Before::Own),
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
                        "whether a service is there, and whose, could not be found out for {} s ({why}); nothing was changed; try again; if it says the same then, remove the service and install it again",
                        passed.as_secs()
                    ),
                ));
            }
            log::debug!(why = why.as_str(); "install: what is there is not known yet");
            self.pause(&mut wait);
        }
    }

    /// Never leaves a registration that does not work: the next start would fail again and again.
    fn remove_registration(&mut self, step: Step, _bad: ProvenBad) -> String {
        if let Err(why) = self.backend.evict() {
            log::warn!(step:? = step, error:% = why; "install clean-up: the job could not be stopped");
        }
        match self.backend.unregister() {
            Ok(_) => "The service was removed. Install it again".into(),
            Err(why) => {
                log::warn!(step:? = step, error:% = why; "install clean-up: the registration could not be removed");
                format!(
                    "The service could not be removed ({why}). Remove it, then install it again"
                )
            }
        }
    }

    /// What the user hears about a service that was there before and that this update doesn't remove.
    fn kept(&mut self) -> &'static str {
        match self.backend.inspect().registration {
            Registration::Absent => "The service is no longer registered. Install it again.",
            Registration::NeedsApproval | Registration::SwitchedOff
                if self.layout.os == Os::MacOs =>
            {
                "The service stays registered. Switch it on in System Settings > General > Login Items."
            }
            Registration::NeedsApproval
            | Registration::SwitchedOff
            | Registration::Registered
            | Registration::Unavailable(_) => KEPT,
        }
    }

    /// Checks the program that would be installed (its place, its signature) and nothing else: no folder is made, nothing is
    /// written or registered. The caller runs it before it prepares anything of its own, so a refused source leaves no trace.
    ///
    /// # Errors
    /// An [`InstallError`] when the source would be refused by [`install`](Self::install).
    pub fn preflight(mut self, source: &Path) -> Result<Report, InstallError> {
        self.check_source(source)?;
        Ok(self.report)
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
                .map_err(|stop| stop.error)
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
                .map_err(|stop| stop.error)
                .inspect_err(
                    |e| log::error!(step:? = step, error:% = e; "self-uninstall failed"),
                )?;
        }
        Ok(self.report)
    }

    /// The trust port of a Windows install; its absence refuses the install.
    fn trust_port(&mut self) -> Result<&mut (dyn TrustPort + 'a), InstallError> {
        self.trust.as_deref_mut().ok_or_else(|| {
            InstallError::Refused("no trust check is configured for this install, so nothing can say the copy is protected".into())
        })
    }

    /// Opens the source once, checks it through that handle and keeps its bytes: what is checked here is what is written.
    fn check_source(&mut self, source: &Path) -> Result<(), InstallError> {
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
                InstallError::Refused(format!(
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
            return Err(InstallError::Refused(format!(
                "the program {} is not there",
                source.display()
            )));
        };
        if held.facts.kind != FileKind::File {
            return Err(InstallError::Refused(format!(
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
            return Err(InstallError::Refused(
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
    fn check_signature(&mut self, program: &[u8]) -> Result<Option<String>, InstallError> {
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
            return Err(InstallError::Refused(
                "the helper has no signature file next to it, so it cannot be told from a replaced copy; reinstall Dyno from the official download and try again".into(),
            ));
        };
        match check.verifier.verify(program, &signature) {
            Ok(verdict) => Ok(Some(verdict)),
            Err(why) => {
                log::error!(verdict = "refused", reason = why.as_str(); "install: the program's signature was refused");
                Err(InstallError::Refused(why))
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

    fn copy(&self) -> Result<&CopyTarget, InstallError> {
        self.layout
            .copy
            .as_ref()
            .ok_or_else(|| InstallError::Refused("this OS has no protected copy to make".into()))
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
    fn too_late(&self) -> Result<(), InstallError> {
        let took = self.clock.monotonic().saturating_sub(self.began);
        if !self.report.replaced_existing || took < self.waits.begin {
            return Ok(());
        }
        Err(failed(
            Step::StopExisting,
            format!(
                "the service manager took {} s for its first answers, and the update may not have the time to finish; the service was not stopped or removed; try again when the computer is less busy, or restart it first",
                took.as_secs()
            ),
        ))
    }

    /// The process that a stop has to wait for; `None`: the job runs none.
    fn process_to_end(&mut self) -> Result<Option<paddock_proc::ProcessId>, InstallError> {
        let mut wait = self.wait();
        loop {
            let said = self.backend.job_process();
            let passed = self.passed(&wait);
            match said {
                Ok(process) => return self.too_late().map(|()| process),
                Err(why) if passed >= self.waits.gone => {
                    return Err(failed(
                        Step::StopExisting,
                        format!(
                            "which process the service runs could not be found out for {} s ({why}); the service was not stopped or removed; restart the computer and try again; if it says the same then, the service manager itself needs repair: the command named here has to answer before the service can be removed safely",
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

    fn stop_existing(&mut self) -> Result<String, InstallError> {
        let mut notes: Vec<String> = Vec::new();
        // Otherwise an update that is cut off, or that gets no answer, would leave the user without a service.
        let mut stays = self.before == Before::Own;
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
            if stays {
                let held = self.backend.hold().map_err(|why| {
                    failed(
                        Step::StopExisting,
                        format!(
                            "the service could not be kept from being started during the update ({why}); it was not stopped, and nothing was replaced; try again; if it says the same then, remove the service and install it again"
                        ),
                    )
                })?;
                self.kept_back = held == Held::ForAdministrators;
                if held == Held::MustGo {
                    stays = false;
                    self.before = Before::Others;
                }
            }
            if let Err(e) = self.backend.evict() {
                notes.push(format!("stop: {e}"));
            }
            if !stays {
                let after = self
                    .backend
                    .unregister()
                    .map_err(|e| failed(Step::StopExisting, e))?;
                self.old_is_gone = true;
                log::info!(registration:? = after.registration, job:? = after.job; "stop: unregistered, read back");
            }
        }
        let mut wait = self.wait();
        while !self.backend.job_gone() {
            let passed = self.passed(&wait);
            if passed >= self.waits.gone {
                if stays {
                    let said = notes.first().map(|n| format!(" ({n})")).unwrap_or_default();
                    return Err(failed(
                        Step::StopExisting,
                        format!(
                            "the system did not say for {} s that the service has stopped{said}; nothing was replaced; restart the computer and try again",
                            passed.as_secs()
                        ),
                    ));
                }
                notes.push("the OS still holds the job".into());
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
                    return Err(failed(Step::StopExisting, why));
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
                .ok_or_else(|| InstallError::Refused(format!("{folder} has no parent folder")))?;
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
    fn icacls(&mut self, args: &[&str]) -> Result<Output, InstallError> {
        let mut tries = 1;
        loop {
            let got: Result<Output, RunError> = self.sys.run(ICACLS, args);
            if !ask_again(ICACLS, args, &got, tries) {
                return got.map_err(|e| failed(Step::ApplyAcl, format!("icacls {e}")));
            }
            tries += 1;
            self.sys.pause(ANSWER_PAUSE);
        }
    }

    fn copy_program(&mut self, source: Option<&Path>) -> Result<String, InstallError> {
        let copy = self.copy()?.clone();
        let source = source.ok_or_else(|| InstallError::Refused("no program to copy".into()))?;
        // The bytes that were checked through the one open handle; the path is not opened again.
        let held = self.held.take().ok_or_else(|| {
            InstallError::Refused(format!(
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
                Ok(facts) => {
                    verify_protected(facts.as_ref(), kind).map_err(|v| violation(what, &path, &v))
                }
                Err(e) => Err(failed(Step::VerifyProgram, e).into()),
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
                Err(stop) if stop.bad.is_some() => return Err(stop),
                Err(stop) => not_known = not_known.or(Some(stop)),
            }
        }
        not_known.map_or(Ok(()), Err)
    }

    fn verify_program(&mut self) -> Result<String, Stop> {
        self.protected()?;
        let program = self.layout.program.clone();
        if let Some(written) = self.report.sha256.clone() {
            let now = self
                .files
                .sha256(&program)
                .map_err(|e| failed(Step::VerifyProgram, e))?;
            if now != written {
                return Err(Stop {
                    bad: Some(ProvenBad::other_bytes()),
                    error: failed(
                        Step::VerifyProgram,
                        "the copy differs from what was written",
                    ),
                });
            }
        }
        Ok("owner, mode and hash checked".into())
    }

    /// The program was replaced and checked. Whatever starts from here on is the new one, so an old one that somebody started in between has
    /// to stop now: seen stopped once, "running" at the end means the new program.
    fn old_one_is_stopped(&mut self) -> Result<(), InstallError> {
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
        let done = if self.before == Before::Own {
            self.old_one_is_stopped()?;
            // From here on the backend knows whether the users can start it.
            self.kept_back = false;
            self.backend.update()
        } else {
            self.backend.register()
        };
        match done {
            Ok(after) => {
                log::info!(registration:? = after.registration, job:? = after.job; "install: registered, read back");
                self.registered = Some(after);
                Ok("registered".into())
            }
            // Whether it is registered is not known: `confirm` asks until the wait for the start ends.
            Err(RegisterError::NoAnswer(why)) => {
                log::warn!(error = why.as_str(); "install: a step of the registration failed or gave no answer; the service is looked at");
                self.unanswered = Some(why);
                Ok("not known yet".into())
            }
            Err(e) => Err(Stop {
                bad: ProvenBad::not_written(&e),
                error: match e {
                    RegisterError::NeedsElevation => InstallError::NeedsElevation,
                    RegisterError::Declined => InstallError::Declined,
                    e @ RegisterError::MadeByAnother(_) if self.old_is_gone => {
                        failed(Step::Register, format!("The old service was deleted. {e}"))
                    }
                    e => failed(Step::Register, e),
                },
            }),
        }
    }

    fn confirm(&mut self) -> Result<String, Stop> {
        let mut wait = self.wait();
        // The read-back `register` returned is the first look; the OS is asked again only to wait for the start.
        let mut first = self.registered.take();
        loop {
            let look = first.take().unwrap_or_else(|| self.backend.inspect());
            let late = self.passed(&wait) >= self.waits.start;
            if self.unanswered.is_some() && !late && look.job != Job::Running {
                self.pause(&mut wait);
                continue;
            }
            let why: String = match (&look.registration, look.job) {
                (Registration::NeedsApproval, _) => {
                    "macOS needs your approval in System Settings > General > Login Items".into()
                }
                (Registration::SwitchedOff, _) => {
                    "the service is switched off in the system settings".into()
                }
                (Registration::Absent, _) => {
                    "the OS holds no registration after registering".into()
                }
                // Asked again until the wait ends: one question that failed says nothing about the service.
                (Registration::Unavailable(why), _) if late => format!(
                    "the service was registered, and whether it runs is not known: {why}. {STAYS}"
                ),
                (Registration::Registered, _) if look.points_here == Some(false) => {
                    "the registration points at another program".into()
                }
                (Registration::Registered, Job::Running) => return Ok("running".into()),
                (Registration::Registered, Job::Refused) => {
                    "the OS refuses to start the registered program".into()
                }
                (Registration::Registered, Job::Failed(exit)) if late => {
                    format!("it was registered but stopped with {exit}")
                }
                (Registration::Registered, Job::Unknown) if late => format!(
                    "the service was registered, and the system does not say whether it runs. {STAYS}"
                ),
                (Registration::Registered, _) if late => {
                    "it was registered but did not start in time".into()
                }
                (Registration::Unavailable(_) | Registration::Registered, _) => {
                    self.pause(&mut wait);
                    continue;
                }
            };
            return Err(match self.unanswered.take() {
                Some(step) => Stop {
                    bad: None,
                    error: failed(
                        Step::Confirm,
                        format!(
                            "{why}; before that, a step failed or gave no answer: {step}. {STAYS}"
                        ),
                    ),
                },
                None => Stop {
                    bad: ProvenBad::seen(&look),
                    error: failed(Step::Confirm, why),
                },
            });
        }
    }

    fn remove_program(&mut self) -> Result<String, InstallError> {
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

    fn remove_folder(&mut self) -> Result<String, InstallError> {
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

    fn confirm_gone(&mut self) -> Result<String, InstallError> {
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
