//! Linux: a systemd user unit (`~/.config/systemd/user`, no administrator rights) or a system unit
//! (`/etc/systemd/system`). Every `systemctl` call has the port's timeout; an unreachable user manager says what to do.
#![cfg_attr(
    not(test),
    deny(
        clippy::let_underscore_must_use,
        clippy::let_underscore_future,
        clippy::let_underscore_untyped
    )
)]

use super::{
    ANSWER_PAUSE, ANSWER_TRIES, Answer, Backend, Capabilities, Inspection, Job, LastExit,
    Mechanism, NotUpdated, Registration, Start, Switch, Target, UnitFile, UnitFileState,
    UnitOrigin, UnregisterError, Updated, answered_by, as_started, identified, no_answer,
    not_written, with_failure,
};
use crate::parse::{
    UnitActivity, UnitShow, explain_systemctl, is_switched_off, parse_is_active,
    parse_systemctl_show, systemd_unreachable, unit_program,
};
use crate::paths::{SYSTEMCTL, systemctl_scope};
use crate::port::{Output, RegisterError, RunError, System};
use crate::render::systemd_unit;
use crate::spec::{Kind, ServiceSpec};
use crate::stop::{StopError, StopMechanism, not_known};
use paddock_env::{There, there};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The properties `inspect` reads besides the unit file and `is-active`.
const SHOW_PROPERTIES: &str =
    "FragmentPath,UnitFileState,Result,NRestarts,ExecMainStatus,ExecMainCode";

/// How the unit's main process ended: an exit status, or the signal (`ExecMainCode` 2 killed, 3 dumped); `None` while
/// it never ended (code 0).
fn last_exit_of(show: &UnitShow) -> Option<LastExit> {
    let status = show.exec_main_status?;
    match show.exec_main_code? {
        1 => Some(LastExit::Code(status)),
        2 | 3 => Some(LastExit::Signal(status)),
        _ => None,
    }
}

fn unit_file_of(show: &UnitShow) -> Option<UnitFile> {
    let path = PathBuf::from(show.fragment.as_deref()?);
    let enabled = match show.unit_file_state.as_deref() {
        Some("enabled" | "enabled-runtime") => UnitFileState::Enabled,
        Some("disabled") => UnitFileState::Disabled,
        Some("static" | "indirect" | "generated" | "transient") => UnitFileState::Manual,
        Some("masked" | "masked-runtime") => UnitFileState::Masked,
        _ => UnitFileState::Other,
    };
    Some(UnitFile {
        origin: UnitOrigin::of_systemd_path(&path),
        path,
        enabled,
    })
}

/// A systemd unit file.
pub struct Systemd {
    spec: ServiceSpec,
    unit_path: PathBuf,
    target: Target,
    sys: Box<dyn System>,
    packaged: bool,
}

impl Systemd {
    /// The unit `unit_path` (`paths::systemd_unit_path`) starting `target`.
    pub fn new(
        spec: ServiceSpec,
        unit_path: PathBuf,
        target: Target,
        sys: Box<dyn System>,
    ) -> Self {
        Self {
            spec,
            unit_path,
            target,
            sys,
            packaged: false,
        }
    }

    /// The unit is shipped by a package (a `.deb` puts it in `/usr/lib/systemd/system`, disabled): registering only
    /// enables and starts it, unregistering only disables and stops it, and the file is never written or removed
    /// (dpkg owns it).
    #[must_use]
    pub fn packaged(mut self) -> Self {
        self.packaged = true;
        self
    }

    /// The text this copy registers.
    pub fn definition(&self) -> String {
        let wd = self
            .target
            .working_dir
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned());
        systemd_unit(&self.spec, &self.target.exe_text(), wd.as_deref())
    }

    fn ctl(&mut self, args: &[&str]) -> Result<Output, RunError> {
        let mut all: Vec<&str> = systemctl_scope(self.spec.kind()).to_vec();
        all.extend_from_slice(args);
        self.sys.run(SYSTEMCTL, &all)
    }

    fn checked(&mut self, args: &[&str]) -> Result<(), RegisterError> {
        let got = match self.answered(args) {
            // Whichever try was refused: the caller stops here and says it in the same words.
            Answer::Done(o) | Answer::Refused(o) | Answer::RefusedLate(o) => Ok(o),
            Answer::Silent(e) => Err(e),
        };
        Self::judged(args, got)
    }

    /// A step that may be run twice, until it answers.
    fn answered(&mut self, args: &[&str]) -> Answer {
        answered_by(SYSTEMCTL, args, &mut |pause| {
            if let Some(pause) = pause {
                self.sys.pause(pause);
            }
            self.ctl(args)
        })
    }

    /// The step that starts the service. When it gives no answer in time, whether it worked is not known: the answer is then the reason, and
    /// the read-back and the caller's wait for the start say more.
    fn started(&mut self, args: &[&str]) -> Result<Option<RegisterError>, RegisterError> {
        match self.ctl(args) {
            Err(e) if e.was_started() => {
                log::warn!(step = args.join(" ").as_str(), error:% = e; "systemd: systemctl gave no answer; the service is looked at");
                Ok(Some(no_answer("systemctl", &e)))
            }
            answer => Self::judged(args, answer).map(|()| None),
        }
    }

    fn judged(args: &[&str], answer: Result<Output, RunError>) -> Result<(), RegisterError> {
        match answer {
            Ok(o) if o.success() => Ok(()),
            Ok(o) if systemd_unreachable(&o.stderr) => {
                Err(RegisterError::Unavailable(explain_systemctl(&o.stderr)))
            }
            Ok(o)
                if o.stderr.contains("Access denied")
                    || o.stderr.contains("Interactive authentication required") =>
            {
                Err(RegisterError::NeedsElevation)
            }
            Ok(o) => Err(RegisterError::Refused(format!(
                "systemctl {}: {}",
                args.join(" "),
                explain_systemctl(&o.stderr)
            ))),
            Err(e) if e.was_started() => Err(no_answer("systemctl", &e)),
            Err(e) => Err(RegisterError::Unavailable(format!(
                "systemctl {e} (is systemd installed and is this a systemd session?)"
            ))),
        }
    }

    /// `systemctl show` of the fields ADR 0054 section 1.1 reads; `None` when the manager does not answer (the other
    /// fields of the inspection do not depend on it).
    fn show(&mut self) -> Option<UnitShow> {
        let unit = self.spec.unit_file_name();
        match self.ctl(&["show", "-p", SHOW_PROPERTIES, &unit]) {
            Ok(o) if o.success() => Some(parse_systemctl_show(&o.stdout)),
            Ok(o) => {
                log::debug!(unit = unit.as_str(), why = o.reason().as_str(); "systemd: show did not succeed");
                None
            }
            Err(e) => {
                log::debug!(unit = unit.as_str(), error:% = e; "systemd: show could not run");
                None
            }
        }
    }

    /// Writes the unit file and tells systemd; a packaged one is dpkg's. Whether an old program may still run from the unit.
    fn write_unit(&mut self) -> Result<bool, RegisterError> {
        if self.packaged {
            return Ok(false);
        }
        let text = self.definition();
        let old_may_run = match there(self.sys.read(&self.unit_path)) {
            // Removed before, and perhaps its job never ended: only systemd can say it, and only before the new file is there.
            // That `is-active` still says "active" then follows from the manual (systemd(1): a unit stays loaded in every state but inactive;
            // systemctl(1), is-active), which doesn't name a removed file, and was not seen on a real machine.
            There::No => {
                let runs = self.activity();
                // One that isn't known counts as running: `register` starts the service anyway, so a restart is the safe answer.
                let may_run = match &runs {
                    Ok(UnitActivity::Inactive | UnitActivity::Failed) => false,
                    Ok(UnitActivity::Active | UnitActivity::Changing | UnitActivity::Unknown)
                    | Err(_) => true,
                };
                if may_run {
                    log::warn!(unit:% = self.unit_path.display(), runs:? = runs; "systemd: the unit has no file, and it runs or may run an old program");
                }
                may_run
            }
            There::Yes(old) => old != text,
            // What it said is not known, so an old program may run from it: the restart in `register` is the safe answer.
            There::NotKnown(why) => {
                log::warn!(unit:% = self.unit_path.display(), error:% = why; "systemd: the unit file that is replaced could not be read, so an old program may run from it");
                true
            }
        };
        self.sys
            .write(&self.unit_path, &text)
            .map_err(|e| not_written(self.spec.kind(), &self.unit_path, &e))?;
        self.checked(&["daemon-reload"])?;
        Ok(old_may_run)
    }

    /// An update that leaves the switch alone: never `enable`, and a unit that is off isn't started.
    fn update_as_it_is(&mut self) -> Result<Inspection, RegisterError> {
        self.write_unit()?;
        let unit = self.spec.unit_file_name();
        // Read now: the person may have changed it since the first look.
        let mut off = self.switched_off();
        for _ in 1..ANSWER_TRIES {
            if off.is_ok() {
                break;
            }
            self.sys.pause(ANSWER_PAUSE);
            off = self.switched_off();
        }
        let late = match off {
            Ok(true) => {
                log::info!(unit = unit.as_str(); "systemd: the unit stays switched off, so it isn't started");
                None
            }
            Ok(false) => self.started(&["restart", &unit])?,
            Err(why) => {
                return Err(RegisterError::NoAnswer(format!(
                    "systemd does not say whether {unit} is switched off, so it was not started: {why}"
                )));
            }
        };
        self.read_back(late, true)
    }

    /// `may_be_off`: the person's switch isn't ours, so a unit that is switched off is no fault.
    fn read_back(
        &mut self,
        late: Option<RegisterError>,
        may_be_off: bool,
    ) -> Result<Inspection, RegisterError> {
        let after = self.inspect();
        log::info!(unit = self.spec.unit_file_name().as_str(), registration:? = after.registration, job:? = after.job; "systemd: registered, read back");
        as_started(after, may_be_off, late)
    }

    fn activity(&mut self) -> Result<UnitActivity, String> {
        let unit = self.spec.unit_file_name();
        match self.ctl(&["is-active", &unit]) {
            // `is-active` exits non-zero for anything but active; its word is on standard output.
            Ok(o) if systemd_unreachable(&o.stderr) => Err(explain_systemctl(&o.stderr)),
            Ok(o) => Ok(parse_is_active(&o.stdout)),
            Err(e) => Err(format!("systemctl {e}")),
        }
    }

    /// Whether the user switched the unit off. An answer systemd did not give is an error, never "not switched off": a repair
    /// would switch the user's choice back on.
    fn switched_off(&mut self) -> Result<bool, String> {
        let unit = self.spec.unit_file_name();
        match self.ctl(&["is-enabled", &unit]) {
            // `is-enabled` exits non-zero for a disabled unit too; its word is on standard output.
            Ok(o) if !o.success() && o.stdout.trim().is_empty() => {
                Err(explain_systemctl(&o.stderr))
            }
            Ok(o) => Ok(is_switched_off(&o.stdout)),
            Err(e) => Err(format!("systemctl {e}")),
        }
    }
}

impl Backend for Systemd {
    fn mechanism(&self) -> Mechanism {
        match self.spec.kind() {
            Kind::UserAgent => Mechanism::SystemdUser,
            Kind::SystemService => Mechanism::SystemdSystem,
        }
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            automatic: self.spec.kind() == Kind::UserAgent,
            pinned_identity: false,
            login_items: false,
        }
    }

    fn inspect(&mut self) -> Inspection {
        let text = match self.sys.read(&self.unit_path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Inspection::absent(),
            Err(e) => {
                return Inspection {
                    registration: Registration::Unavailable(format!(
                        "{} cannot be read: {e}",
                        self.unit_path.display()
                    )),
                    job: Job::Unknown,
                    ..Inspection::absent()
                };
            }
        };
        let job = match self.activity() {
            Err(why) => {
                return Inspection {
                    registration: Registration::Unavailable(why),
                    job: Job::Unknown,
                    ..Inspection::absent()
                };
            }
            Ok(UnitActivity::Active) => Job::Running,
            Ok(UnitActivity::Unknown) => Job::Unknown,
            Ok(_) => Job::NotRunning,
        };
        let off = match self.switched_off() {
            Ok(off) => off,
            Err(why) => {
                return Inspection {
                    registration: Registration::Unavailable(why),
                    job,
                    ..Inspection::absent()
                };
            }
        };
        let program = unit_program(&text);
        let program_exists = program
            .as_ref()
            .and_then(|p| self.sys.is_program(Path::new(p)));
        let show = self.show();
        let last_exit = show.as_ref().and_then(last_exit_of);
        // systemd's own `Result` judges: a stop by SIGTERM, or an exit status the unit accepts, is `success`.
        let failure = match show.as_ref().and_then(|s| s.result.as_deref()) {
            Some("success") => None,
            _ => last_exit,
        };
        let job = with_failure(job, failure);
        Inspection {
            registration: if off {
                Registration::SwitchedOff
            } else {
                Registration::Registered
            },
            job,
            points_here: program.as_ref().map(|p| *p == self.target.exe_text()),
            program,
            program_exists,
            definition_current: (!self.packaged).then(|| text == self.definition()),
            last_exit,
            restarts: show.as_ref().and_then(|s| s.restarts),
            unit: show.as_ref().and_then(unit_file_of),
            login_item: None,
        }
    }

    fn register(&mut self) -> Result<Inspection, RegisterError> {
        let old_may_run = self.write_unit()?;
        let unit = self.spec.unit_file_name();
        let mut late = self.started(&["enable", "--now", &unit])?;
        // A unit that runs keeps its old program after `enable --now`: restart it, so the new version runs (registering over a running
        // service is the one step that replaces it).
        if old_may_run {
            log::info!(unit = unit.as_str(); "systemd: the service is restarted, because an old program may still run from the unit");
            late = self.started(&["restart", &unit])?.or(late);
        }
        self.read_back(late, false)
    }

    fn register_as(&mut self, start: Start) -> Result<Inspection, RegisterError> {
        match start {
            Start::On | Start::Manual => self.register(),
            Start::Off => {
                self.write_unit()?;
                self.read_back(None, true)
            }
        }
    }

    fn update(&mut self, switch: Switch) -> Result<Updated, NotUpdated> {
        match switch {
            Switch::TurnOn => self.register(),
            Switch::Leave => self.update_as_it_is(),
        }
        .map(Updated::InPlace)
        .map_err(NotUpdated::Refused)
    }

    fn unregister(&mut self) -> Result<Inspection, UnregisterError> {
        let unit = self.spec.unit_file_name();
        // `disable --now` is checked (ADR 0054 RC-2): a unit that is already stopped, disabled or unknown is fine, anything
        // else is remembered and judged against what systemd says afterwards.
        let tool_failure = match self.answered(&["disable", "--now", &unit]) {
            Answer::Done(_) => None,
            // Whichever try was refused: the read-back below says what is there.
            Answer::Refused(o) | Answer::RefusedLate(o) if unit_unknown(&o.stderr) => None,
            Answer::Refused(o) | Answer::RefusedLate(o) if systemd_unreachable(&o.stderr) => {
                return Err(UnregisterError::Unavailable(explain_systemctl(&o.stderr)));
            }
            Answer::Refused(o) | Answer::RefusedLate(o) => Some(format!(
                "systemctl disable --now {unit}: {}",
                explain_systemctl(&o.stderr)
            )),
            Answer::Silent(e) => Some(format!("systemctl disable --now {unit} {e}")),
        };
        if let Some(why) = &tool_failure {
            log::warn!(unit = unit.as_str(), why = why.as_str(), packaged = self.packaged; "systemd: disable --now failed");
        }
        if !self.packaged {
            match self.sys.remove(&self.unit_path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    return Err(UnregisterError::Failed(format!(
                        "{} could not be removed: {e}",
                        self.unit_path.display()
                    )));
                }
            }
            self.checked(&["daemon-reload"])
                .map_err(|e| UnregisterError::Failed(e.to_string()))?;
        }
        // The read-back decides: a packaged unit stays on disk but must read as disabled and not running.
        let mut after = self.inspect();
        for _ in 1..ANSWER_TRIES {
            if !after.not_known() {
                break;
            }
            self.sys.pause(ANSWER_PAUSE);
            after = self.inspect();
        }
        log::info!(unit = unit.as_str(), registration:? = after.registration, job:? = after.job; "systemd: unregistered, read back");
        match (after.withdrawn(), tool_failure) {
            (true, _) => Ok(after),
            (false, Some(why)) => Err(UnregisterError::Failed(why)),
            (false, None) => Err(UnregisterError::StillPresent(after)),
        }
    }

    fn evict(&mut self) -> Result<(), String> {
        let unit = self.spec.unit_file_name();
        match self.ctl(&["stop", &unit]) {
            Ok(o) if o.success() || o.stderr.contains("not loaded") => Ok(()),
            Ok(o) => Err(format!("systemctl stop: {}", explain_systemctl(&o.stderr))),
            Err(e) => Err(format!("systemctl stop {e}")),
        }
    }

    fn job_process(&mut self) -> Result<Option<paddock_proc::ProcessId>, String> {
        let unit = self.spec.unit_file_name();
        match self.ctl(&["show", "-p", "MainPID", &unit]) {
            Ok(o) if o.success() => crate::parse::parse_main_pid(&o.stdout)
                .ok_or("systemctl show does not say which process the service has")?
                .map(|pid| identified(self.sys.process(pid), pid))
                .transpose(),
            Ok(o) => Err(format!(
                "`systemctl show {unit}`: {}",
                explain_systemctl(&o.stderr)
            )),
            Err(e) => Err(format!("`systemctl show {unit}` {e}")),
        }
    }

    fn job_gone(&mut self) -> bool {
        // conformance: dropped-error — a job that cannot be asked about is not gone: the caller goes on waiting
        matches!(
            self.activity(),
            Ok(UnitActivity::Inactive | UnitActivity::Failed)
        )
    }

    fn process_presence(&mut self, process: paddock_proc::ProcessId) -> paddock_proc::Presence {
        self.sys.presence(process)
    }

    fn pause(&mut self, how_long: Duration) {
        self.sys.pause(how_long);
    }

    fn definition(&self) -> Option<String> {
        Some(Self::definition(self))
    }

    /// The user unit while systemd runs it or is about to restart it (`active`, `activating`): "Quit and stop measuring" stops
    /// it by name and keeps its registration. A unit that runs nothing, or whose file was never written (a desktop without systemd
    /// too), has nothing to stop; a system unit is stopped by an administrator, not by the app.
    fn stop_mechanism(&mut self) -> Result<Option<StopMechanism>, StopError> {
        if self.spec.kind() != Kind::UserAgent {
            return Ok(None);
        }
        let how = StopMechanism::SystemdUser {
            unit: self.spec.unit_file_name(),
        };
        let why = match self.activity() {
            Ok(UnitActivity::Active | UnitActivity::Changing) => return Ok(Some(how)),
            Ok(UnitActivity::Inactive | UnitActivity::Failed) => return Ok(None),
            Ok(UnitActivity::Unknown) => "systemctl gave no state that is known".to_string(),
            Err(why) => why,
        };
        if !self.packaged && matches!(there(self.sys.read(&self.unit_path)), There::No) {
            return Ok(None);
        }
        Err(not_known(&how, &why))
    }
}

/// Whether `systemctl`'s refusal only says the unit is not known (nothing to disable, which is the goal).
fn unit_unknown(stderr: &str) -> bool {
    ["does not exist", "not loaded", "No such file", "not found"]
        .iter()
        .any(|w| stderr.contains(w))
}
