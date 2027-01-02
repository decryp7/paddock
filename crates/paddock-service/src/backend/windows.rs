//! Windows: the per-user `Run` value ([`WindowsRun`], decision D4's default: the agent runs in the user's session, never
//! session 0) and a Service Control Manager service ([`WindowsService`] inside the elevated `<program> install`,
//! [`ElevatedWindowsService`] from the app through Windows' own prompt). `reg.exe` and `sc.exe` exit with the Win32
//! error and print state numbers that do not depend on the display language, so they are read by number.
#![cfg_attr(
    not(test),
    deny(
        clippy::let_underscore_must_use,
        clippy::let_underscore_future,
        clippy::let_underscore_untyped
    )
)]

use super::scm_setup::{self, Differs, SetUp};
use super::{
    Answer, Backend, Capabilities, Held, Inspection, Job, LastExit, Mechanism, NotUpdated,
    Registration, Rights, Start, Switch, Target, UnitFile, UnitFileState, UnitOrigin,
    UnregisterError, Updated, answered_by, as_started, as_written, identified, no_answer,
    with_failure,
};
use crate::hardening::SDDL_DURING_UPDATE;
use crate::parse::{
    SC_DEMAND_START, SC_DISABLED, SC_RUNNING, SC_SERVICE_SPECIFIC, SC_STOPPED, has_last_exit,
    run_value_program, sc_config, sc_exit, sc_exit_codes, sc_privileges, sc_state,
    startup_switched_off,
};
use crate::paths::{REG, SC, WINDOWS_RUN_KEY, WINDOWS_STARTUP_APPROVED_KEY};
use crate::port::{Elevator, Output, RegisterError, RunError, System};
use crate::render::{
    ScmConfig, event_source_commands, event_source_remove_command, sc_commands, scm_config,
    windows_command_line,
};
use crate::spec::ServiceSpec;
use crate::verbs::Verb;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The backstop for an elevated `install`/`uninstall` (it stops and waits for the old service): the elevated program is
/// waited for, and said to be still working in the log, until it ends or this ceiling comes; a program still running then
/// is reported as such, not as failed (ER-19).
pub const ELEVATED_CEILING: Duration = Duration::from_secs(15 * 60);

/// What `reg query <key> /v <name>` prints, or `None` when the value is not there: exit 1. reg.exe documents 1 only as "failure", so a
/// refusal that it reports with 1 looks the same here; every other exit code, and a reg.exe that did not answer, is an error.
pub(crate) fn reg_query(
    sys: &mut dyn System,
    key: &str,
    name: &str,
) -> Result<Option<String>, String> {
    match sys.run(REG, &["query", key, "/v", name]) {
        Ok(o) if o.success() => Ok(Some(o.stdout)),
        Ok(o) if o.code == Some(1) => Ok(None),
        Ok(o) => Err(format!("reg query: {}", o.reason())),
        Err(e) => Err(format!("reg.exe {e}")),
    }
}

/// Whether the user switched the entry off in Task Manager > Startup apps or in Settings (`StartupApproved\Run`). An answer that could
/// not be read is an error: the entry may be switched off.
pub(crate) fn switched_off_by_user(sys: &mut dyn System, name: &str) -> Result<bool, String> {
    let entry = reg_query(sys, WINDOWS_STARTUP_APPROVED_KEY, name).map_err(|why| {
        format!("It could not be read whether {name} is switched off in Task Manager > Startup apps ({why}). Try again.")
    })?;
    Ok(entry.is_some_and(|text| startup_switched_off(&text, name)))
}

/// The per-user `Run` value: Windows starts the agent at log-in in the user's session.
pub struct WindowsRun {
    spec: ServiceSpec,
    target: Target,
    sys: Box<dyn System>,
}

impl WindowsRun {
    /// The `Run` value named after the app, starting `target` with the spec's arguments.
    pub fn new(spec: ServiceSpec, target: Target, sys: Box<dyn System>) -> Self {
        Self { spec, target, sys }
    }

    /// The value this copy registers.
    pub fn definition(&self) -> String {
        windows_command_line(&self.target.exe_text(), self.spec.args())
    }

    fn registered_program(&mut self) -> Result<Option<(String, String)>, String> {
        let name = self.spec.name().to_string();
        let found = reg_query(self.sys.as_mut(), WINDOWS_RUN_KEY, &name)?;
        Ok(found.and_then(|text| {
            crate::parse::reg_value(&text, &name)
                .map(|(_, data)| (run_value_program(&text, &name).unwrap_or_default(), data))
        }))
    }
}

impl Backend for WindowsRun {
    fn mechanism(&self) -> Mechanism {
        Mechanism::WindowsRun
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            automatic: true,
            pinned_identity: false,
            login_items: false,
        }
    }

    fn inspect(&mut self) -> Inspection {
        let not_known = |why| Inspection {
            registration: Registration::Unavailable(why),
            job: Job::Unknown,
            ..Inspection::absent()
        };
        let (program, data) = match self.registered_program() {
            Ok(Some(found)) => found,
            Ok(None) => return Inspection::absent(),
            Err(why) => return not_known(why),
        };
        let name = self.spec.name().to_string();
        let off = match switched_off_by_user(self.sys.as_mut(), &name) {
            Ok(off) => off,
            Err(why) => return not_known(why),
        };
        let program = (!program.is_empty()).then_some(program);
        let program_exists = program
            .as_ref()
            .and_then(|p| self.sys.is_program(Path::new(p)));
        Inspection {
            registration: if off {
                Registration::SwitchedOff
            } else {
                Registration::Registered
            },
            job: Job::Unknown,
            points_here: program
                .as_ref()
                .map(|p| p.eq_ignore_ascii_case(&self.target.exe_text())),
            program,
            program_exists,
            definition_current: Some(data == self.definition()),
            last_exit: None,
            restarts: None,
            unit: None,
            login_item: None,
        }
    }

    fn register(&mut self) -> Result<Inspection, RegisterError> {
        let name = self.spec.name().to_string();
        let value = self.definition();
        // The agent the old value started (if any): it is stopped once the new value is written, so the new one replaces it.
        let old_program = match self.registered_program() {
            Ok(Some((p, _))) if !p.is_empty() => Some(PathBuf::from(p)),
            Ok(_) => None,
            Err(why) => {
                log::warn!(error:% = why; "windows: which agent was registered before is not known, so an older one may go on running until the next log-in");
                None
            }
        };
        match self.sys.run(
            REG,
            &[
                "add",
                WINDOWS_RUN_KEY,
                "/v",
                &name,
                "/t",
                "REG_SZ",
                "/d",
                &value,
                "/f",
            ],
        ) {
            Ok(o) if o.success() => {}
            Ok(o) => return Err(RegisterError::Refused(format!("reg add: {}", o.reason()))),
            Err(e) => return Err(no_answer(REG, &e)),
        }
        if let Some(old) = old_program.filter(|p| self.sys.is_program(p) != Some(false))
            && let Err(e) = self.sys.run(&old.to_string_lossy(), &[Verb::Stop.word()])
        {
            log::warn!(error:% = e, program = old.display().to_string().as_str(); "windows: the old agent could not be asked to stop");
        }
        // Windows starts it at the next log-in; start it now too.
        let exe = self.target.exe.clone();
        let args = self.spec.args().to_vec();
        self.sys
            .spawn(&exe, &args)
            .map_err(RegisterError::Refused)?;
        let after = self.inspect();
        log::info!(registration:? = after.registration; "windows: Run value written, read back");
        as_written(after, true)
    }

    fn unregister(&mut self) -> Result<Inspection, UnregisterError> {
        let name = self.spec.name().to_string();
        match self
            .sys
            .run(REG, &["delete", WINDOWS_RUN_KEY, "/v", &name, "/f"])
        {
            // Exit 1: the value is not there, which is the goal.
            Ok(o) if o.success() || o.code == Some(1) => Ok(self.inspect()),
            Ok(o) => Err(UnregisterError::Failed(format!(
                "reg delete: {}",
                o.reason()
            ))),
            Err(e) => Err(UnregisterError::Failed(format!("reg.exe {e}"))),
        }
    }

    fn evict(&mut self) -> Result<(), String> {
        // The running agent is asked to stop; the registered program may be another copy's.
        let program = match self.registered_program() {
            Ok(Some((p, _))) if !p.is_empty() => PathBuf::from(p),
            Ok(_) => self.target.exe.clone(),
            Err(why) => {
                return Err(format!("which agent to stop is not known ({why})"));
            }
        };
        // Not known: the stop is tried, and its error says that the agent may still run.
        if self.sys.is_program(&program) == Some(false) {
            return Ok(());
        }
        let exe = program.to_string_lossy().into_owned();
        match self.sys.run(&exe, &[Verb::Stop.word()]) {
            Ok(o) if o.success() => Ok(()),
            Ok(o) => Err(format!("{} stop: {}", program.display(), o.reason())),
            Err(e) => Err(format!("{} stop {e}", program.display())),
        }
    }

    fn job_gone(&mut self) -> bool {
        true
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
}

/// A Service Control Manager service (LocalSystem, delayed automatic start, restart on failure), used inside the
/// elevated `<program> install` and `uninstall` (and, unelevated, to read the state).
pub struct WindowsService {
    spec: ServiceSpec,
    target: Target,
    sys: Box<dyn System>,
    /// Whether `inspect` looks on disk for the registered program ([`System::is_program`]); the elevated step does not.
    look_at_program: bool,
}

/// So much of an access list is said in a log line or a message.
const MAX_RIGHTS: usize = 500;

fn sc_failure(what: &str, o: &crate::port::Output) -> RegisterError {
    match o.code {
        Some(sc_exit::ACCESS_DENIED) => RegisterError::NeedsElevation,
        Some(sc_exit::MARKED_FOR_DELETE) => RegisterError::Refused(format!(
            "{what}: the old service is marked for deletion; close the Services window and try again"
        )),
        _ => RegisterError::Refused(format!("{what}: {}", o.reason())),
    }
}

/// A delete that was refused because the service isn't there, or goes when its last handle is closed.
fn gone_or_going(o: &Output) -> bool {
    matches!(
        o.code,
        Some(sc_exit::DOES_NOT_EXIST | sc_exit::MARKED_FOR_DELETE)
    )
}

/// Why a step gave no answer, with its name.
fn unanswered(program: &str, args: &[&str], why: &RunError) -> String {
    format!("{program} {}: {why}", args[0])
}

impl WindowsService {
    /// The service named after the app, starting `target --service`.
    pub fn new(spec: ServiceSpec, target: Target, sys: Box<dyn System>) -> Self {
        Self {
            spec,
            target,
            sys,
            look_at_program: true,
        }
    }

    /// Never looks on disk for the registered program: [`Inspection::program_exists`] stays unknown. For the elevated step
    /// ([`crate::elevated`]): the registered program can be another copy in a folder the user controls, and a process with an
    /// administrator's token reads nothing there, not even its metadata.
    #[must_use]
    pub fn without_program_check(mut self) -> Self {
        self.look_at_program = false;
        self
    }

    /// `sc query`: the state number and, for a stopped service, how it ended (`None`: the SCM does not know the service).
    fn status(&mut self) -> Result<Option<(u32, Option<LastExit>)>, String> {
        let name = self.spec.name().to_string();
        match self.sys.run(SC, &["query", &name]) {
            Ok(o) if o.code == Some(sc_exit::DOES_NOT_EXIST) => Ok(None),
            Ok(o) if o.success() => {
                let state = sc_state(&o.stdout).unwrap_or(0);
                let exit = (state == SC_STOPPED)
                    .then(|| sc_exit_codes(&o.stdout))
                    .flatten()
                    // Never started since boot: no process has ended, so there is no last exit.
                    .filter(|(win32, _)| has_last_exit(*win32))
                    .map(|(win32, specific)| {
                        if win32 == SC_SERVICE_SPECIFIC {
                            LastExit::ServiceSpecific(specific)
                        } else {
                            LastExit::Win32(win32)
                        }
                    });
                Ok(Some((state, exit)))
            }
            Ok(o) => Err(format!("sc query: {}", o.reason())),
            Err(e) => Err(format!("sc.exe {e}")),
        }
    }

    /// Registers the Event Log source the service writes its start-up failures to (`os_log::EventLog`). A failure is logged
    /// and does not stop the service from being registered: the entries then show with Windows' "description cannot be
    /// found" wrapper around the same text.
    fn register_event_source(&mut self) {
        for call in event_source_commands(&self.spec) {
            let args: Vec<&str> = call.iter().map(String::as_str).collect();
            match self.sys.run(REG, &args) {
                Ok(o) if o.success() => {
                    log::info!(service = self.spec.name(), value = args.get(3).copied().unwrap_or(""); "windows: Event Log source registered");
                }
                Ok(o) => {
                    log::warn!(service = self.spec.name(), why = o.reason().as_str(); "windows: the Event Log source could not be registered");
                }
                Err(e) => {
                    log::warn!(service = self.spec.name(), why = e.to_string().as_str(); "windows: the Event Log source could not be registered");
                }
            }
        }
    }

    /// Removes the Event Log source (best effort: it is a courtesy to the person reading the log).
    fn remove_event_source(&mut self) {
        let call = event_source_remove_command(&self.spec);
        let args: Vec<&str> = call.iter().map(String::as_str).collect();
        match self.sys.run(REG, &args) {
            Ok(o) if o.success() || o.code == Some(1) => {}
            Ok(o) => {
                log::warn!(service = self.spec.name(), why = o.reason().as_str(); "windows: the Event Log source could not be removed");
            }
            Err(e) => {
                log::warn!(service = self.spec.name(), why = e.to_string().as_str(); "windows: the Event Log source could not be removed");
            }
        }
    }

    fn state(&mut self) -> Result<Option<u32>, String> {
        self.status().map(|s| s.map(|(state, _)| state))
    }
}

/// Why nothing can be done with a service whose setup Windows does not tell, and the way out.
fn no_setup(why: &str) -> String {
    format!(
        "Windows did not say how the background service is set up ({why}). Try again in a moment. If that goes on, remove the background service and install it again."
    )
}

impl WindowsService {
    /// Runs `program` until it answers. It names each call to the system itself: an app's audit of the elevated step reads them here.
    fn answered(&mut self, program: &str, args: &[&str]) -> Answer {
        answered_by(program, args, &mut |pause| {
            if let Some(pause) = pause {
                self.sys.pause(pause);
            }
            self.sys.run(program, args)
        })
    }

    /// Everything before the first start: the service is made, set up, and read back.
    ///
    /// # Errors
    /// What went wrong. [`RegisterError::NoAnswer`] means that nobody could check the service, also after several tries.
    fn make(&mut self, config: &ScmConfig) -> Result<(), RegisterError> {
        for call in sc_commands(config) {
            let args: Vec<&str> = call.iter().map(String::as_str).collect();
            match self.answered(SC, &args) {
                Answer::Done(_) => {}
                // The try that gave no answer has made it.
                Answer::RefusedLate(o)
                    if args[0] == "create" && o.code == Some(sc_exit::EXISTS) => {}
                Answer::Refused(o) if args[0] == "create" && o.code == Some(sc_exit::EXISTS) => {
                    return Err(RegisterError::MadeByAnother(format!(
                        "the service {} was there already when Windows was to make it",
                        config.name
                    )));
                }
                Answer::Refused(o) if args[0] == "create" => {
                    let why = sc_failure("sc create", &o);
                    return Err(RegisterError::NothingWritten(Box::new(why)));
                }
                // After a try without an answer it may have been made.
                Answer::Refused(o) | Answer::RefusedLate(o) => {
                    return Err(sc_failure(&format!("sc {}", args[0]), &o));
                }
                Answer::Silent(e) => return Err(no_answer(SC, &e)),
            }
        }
        self.check_privileges(&config.name, &config.privileges)?;
        self.verify_before_start(config)
    }

    /// Gives a service that is there the state of a new one, reads it back, and judges it.
    fn set_up_again(&mut self, config: &ScmConfig, switch: Switch) -> SetUp {
        let mut failed = Vec::new();
        for call in scm_setup::set_up_again(config, switch) {
            let args: Vec<&str> = call.iter().map(String::as_str).collect();
            match self.answered(SC, &args) {
                Answer::Done(_) => {}
                Answer::Refused(out) | Answer::RefusedLate(out) => {
                    log::warn!(service = config.name.as_str(), step = args[0], why = out.reason().as_str(); "windows: a step of the set-up failed; what the service is now is read back");
                    failed.push(format!("sc {}: {}", args[0], out.reason()));
                }
                // The other steps would take as long.
                Answer::Silent(why) => return SetUp::NotKnown(unanswered(SC, &args, &why)),
            }
        }
        let registry = self.said(REG, &["query", &scm_setup::key(&config.name)]);
        let rights = self.said(SC, &["sdshow", &config.name]);
        let read = match (&registry, &rights) {
            (Ok(registry), Ok(rights)) => Ok((registry.as_str(), rights.as_str())),
            (Err(why), _) | (_, Err(why)) => Err(why.clone()),
        };
        scm_setup::judged(&failed, read, config, switch)
    }

    /// What `program` prints, for a step that only reads; an error too when it fails.
    fn said(&mut self, program: &str, args: &[&str]) -> Result<String, String> {
        let read = self.answered(program, args).of_a_read();
        let out = read.map_err(|e| unanswered(program, args, &e))?;
        if out.success() {
            return Ok(out.stdout);
        }
        Err(format!("{program} {}: {}", args[0], out.reason()))
    }

    /// Lets the users start the service again, as planned: the last step of an update.
    fn give_back(&mut self, config: &ScmConfig) -> Result<(), NotUpdated> {
        let Some(planned) = &config.sddl else {
            return Ok(());
        };
        let name = config.name.as_str();
        let rights = match self.answered(SC, &["sdset", name, planned]) {
            Answer::Refused(o) => {
                return Err(NotUpdated::HeldBack(format!("sc sdset: {}", o.reason())));
            }
            Answer::Done(_) | Answer::RefusedLate(_) => self.said(SC, &["sdshow", name]),
            Answer::Silent(why) => Err(format!("sc.exe sdset: {why}")),
        };
        let why = match rights {
            Ok(rights) if scm_setup::same_rights(&rights, planned) => return Ok(()),
            Ok(rights) => format!("its rights are `{}`", rights.trim()),
            Err(why) => why,
        };
        Err(NotUpdated::RightsNotKnown(why))
    }

    /// The one place that deletes in an update: the service can't be made like a new one, so a new one has to be made.
    fn delete_old(&mut self, name: &str, proof: &Differs) -> Result<Updated, NotUpdated> {
        log::warn!(service = name, why = proof.why(); "windows: the service is deleted and made again, because it reads back different from a new one");
        let said = |o: &Output| format!("sc delete: {}", o.reason());
        match self.answered(SC, &["delete", name]) {
            Answer::Done(_) => Ok(Updated::Deleted(proof.start())),
            Answer::Refused(o) | Answer::RefusedLate(o)
                if o.code == Some(sc_exit::DOES_NOT_EXIST) =>
            {
                Ok(Updated::Deleted(proof.start()))
            }
            Answer::Refused(o) if o.code != Some(sc_exit::MARKED_FOR_DELETE) => {
                Err(NotUpdated::HeldBack(said(&o)))
            }
            Answer::Refused(o) | Answer::RefusedLate(o) => Err(NotUpdated::MaybeDeleted(said(&o))),
            Answer::Silent(why) => Err(NotUpdated::MaybeDeleted(format!("sc.exe delete: {why}"))),
        }
    }

    /// Looks at a service that was set up and stays switched off: nothing starts it. Its registration was
    /// read in full right before, so this look is only for the caller.
    fn left_off(&mut self) -> Inspection {
        let after = self.inspect();
        log::info!(service = self.spec.name(), registration:? = after.registration, job:? = after.job; "windows: the service stays switched off, so it isn't started; read back");
        after
    }

    /// Starts the service and looks at it.
    fn start(&mut self, name: &str) -> Result<Inspection, RegisterError> {
        let late = match self.sys.run(SC, &["start", name]) {
            // 1056: already running.
            Ok(o) if o.success() || o.code == Some(1056) => None,
            Ok(o) => return Err(sc_failure("sc start", &o)),
            // Whether it started is not known; the look below and the caller's wait for the start say it.
            Err(e) if e.was_started() => {
                log::warn!(service = name, error:% = e; "windows: sc start gave no answer; the service is looked at");
                Some(no_answer("sc start", &e))
            }
            Err(e) => return Err(no_answer(SC, &e)),
        };
        let after = self.inspect();
        log::info!(service = name, registration:? = after.registration, job:? = after.job; "windows: service registered, read back");
        as_started(after, false, late)
    }

    /// Reads the registration back before anything starts it (ADR 0054 §1.1): the service manager must hold exactly the
    /// command line that was written, the checked program with its arguments, and the start and the restarts that were written.
    fn verify_before_start(&mut self, config: &ScmConfig) -> Result<(), RegisterError> {
        let out = self
            .answered(SC, &["qc", &config.name])
            .of_a_read()
            .map_err(|e| no_answer(SC, &e))?;
        let held = out
            .success()
            .then(|| crate::parse::sc_image_path(&out.stdout))
            .flatten();
        if held
            .as_deref()
            .is_some_and(|h| h.trim().eq_ignore_ascii_case(config.command_line.trim()))
        {
            let wrong = match self.said(REG, &["query", &scm_setup::key(&config.name)]) {
                Ok(registry) => scm_setup::not_started_as_asked(&registry, config),
                Err(why) => Some(why),
            };
            if let Some(wrong) = wrong {
                let why = format!(
                    "the start and the restarts of the service {} do not read back as written: {wrong}",
                    config.name
                );
                return Err(self.take_back(&config.name, why));
            }
            log::info!(service = config.name.as_str(); "windows: the registration read back as written, before the start");
            return Ok(());
        }
        let held = held.unwrap_or_else(|| format!("nothing readable ({})", out.reason()));
        Err(self.take_back(
            &config.name,
            format!(
                "the service {} reads back as {held}, not as the command line written ({})",
                config.name, config.command_line
            ),
        ))
    }

    /// Deletes a service that was made and never started, because it is not what was written or because nobody could check it: Windows would
    /// start it with the computer, and it runs as the system, so a service nobody checked must not run once. The error says what became of it.
    fn take_back(&mut self, name: &str, why: String) -> RegisterError {
        let left = match self.answered(SC, &["delete", name]) {
            Answer::Done(_) => None,
            Answer::Refused(o) | Answer::RefusedLate(o) if gone_or_going(&o) => None,
            Answer::Refused(o) | Answer::RefusedLate(o) => Some(o.reason()),
            Answer::Silent(e) => Some(format!("sc.exe {e}")),
        };
        log::error!(service = name, why = why.as_str(), left:? = left; "windows: a new service that is not right, or that nobody could check, is deleted before its first start");
        RegisterError::TakenBack { why, left }
    }

    /// Reads the privileges the SCM now keeps (`sc qprivs`) and refuses to start a service that holds any other than the
    /// declared ones (ADR 0027: `SeChangeNotifyPrivilege` only); nothing is checked when the spec declares none.
    fn check_privileges(&mut self, name: &str, declared: &[String]) -> Result<(), RegisterError> {
        if declared.is_empty() {
            return Ok(());
        }
        let out = self
            .answered(SC, &["qprivs", name])
            .of_a_read()
            .map_err(|e| no_answer(SC, &e))?;
        if !out.success() {
            return Err(sc_failure("sc qprivs", &out));
        }
        let mut want = declared.to_vec();
        want.sort();
        want.dedup();
        let held = sc_privileges(&out.stdout);
        if held == want {
            return Ok(());
        }
        Err(RegisterError::Refused(format!(
            "the service {name} holds the privileges [{}] and must hold exactly [{}]; it was not started (remove it and install again)",
            held.join(", "),
            want.join(", ")
        )))
    }
}

/// The first few frames of the call stack that led here, for the log line before a service is deleted.
fn caller_frames() -> String {
    let text = std::backtrace::Backtrace::force_capture().to_string();
    let frames: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| {
            l.contains("::")
                && !l.starts_with("at ")
                && !l.contains("caller_frames")
                && !l.contains("std::backtrace")
        })
        .take(8)
        .collect();
    frames.join(" < ")
}

impl Backend for WindowsService {
    fn mechanism(&self) -> Mechanism {
        Mechanism::WindowsService
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            automatic: true,
            pinned_identity: false,
            login_items: false,
        }
    }

    fn inspect(&mut self) -> Inspection {
        let without_setup = |why, job, last_exit| Inspection {
            registration: Registration::Unavailable(why),
            job,
            last_exit,
            ..Inspection::absent()
        };
        let (state, last_exit) = match self.status() {
            Ok(None) => return Inspection::absent(),
            Ok(Some(s)) => s,
            Err(why) => return without_setup(why, Job::Unknown, None),
        };
        let job = match state {
            SC_RUNNING => Job::Running,
            0 => Job::Unknown,
            _ => with_failure(Job::NotRunning, last_exit),
        };
        // Two questions: whether it runs is answered now, whatever becomes of how it is set up.
        let not_known = |why| without_setup(why, job, last_exit);
        let name = self.spec.name().to_string();
        let (program, start) = match self.sys.run(SC, &["qc", &name]) {
            Ok(o) if o.success() => sc_config(&o.stdout),
            // It went away since `sc query`.
            Ok(o) if o.code == Some(sc_exit::DOES_NOT_EXIST) => return Inspection::absent(),
            // Whose program it starts, and whether it is switched off, is not known: nothing may be decided from that.
            Ok(o) => return not_known(no_setup(&format!("sc qc: {}", o.reason()))),
            Err(e) => return not_known(no_setup(&format!("sc.exe {e}"))),
        };
        let Some(start) = start else {
            return not_known(no_setup("sc qc names no start type"));
        };
        let program_exists = if self.look_at_program {
            program
                .as_ref()
                .and_then(|p| self.sys.is_program(Path::new(p)))
        } else {
            None
        };
        let points_here = program
            .as_ref()
            .map(|p| p.eq_ignore_ascii_case(&self.target.exe_text()));
        Inspection {
            registration: if start == SC_DISABLED {
                Registration::SwitchedOff
            } else {
                Registration::Registered
            },
            job,
            unit: program.as_ref().map(|p| UnitFile {
                path: PathBuf::from(p),
                origin: UnitOrigin::ServiceManager,
                enabled: match start {
                    SC_DISABLED => UnitFileState::Disabled,
                    SC_DEMAND_START => UnitFileState::Manual,
                    _ => UnitFileState::Enabled,
                },
            }),
            program,
            program_exists,
            points_here,
            definition_current: points_here,
            last_exit,
            restarts: None,
            login_item: None,
        }
    }

    fn register(&mut self) -> Result<Inspection, RegisterError> {
        self.register_as(Start::On)
    }

    fn register_as(&mut self, start: Start) -> Result<Inspection, RegisterError> {
        let config = ScmConfig {
            switch: start,
            ..scm_config(&self.spec, &self.target.exe_text())
        };
        self.register_event_source();
        if let Err(e) = self.make(&config) {
            let RegisterError::NoAnswer(why) = e else {
                return Err(e);
            };
            return Err(self.take_back(
                &config.name,
                format!(
                    "Windows did not answer while the service {} was set up ({why}), so nobody knows whether it is right",
                    config.name
                ),
            ));
        }
        match start {
            Start::On | Start::Manual => self.start(&config.name),
            Start::Off => Ok(self.left_off()),
        }
    }

    fn rights(&mut self) -> Rights {
        let config = scm_config(&self.spec, &self.target.exe_text());
        let Some(planned) = &config.sddl else {
            return Rights::NotStated;
        };
        let rights = match self.answered(SC, &["sdshow", &config.name]).of_a_read() {
            Ok(rights) if rights.success() => rights.stdout,
            Ok(refused) => {
                return Rights::NotKnown(format!("sc sdshow: {}", refused.reason()));
            }
            Err(e) => return Rights::NotKnown(format!("sc sdshow: {e}")),
        };
        let said = crate::os_log::cut(rights.trim(), MAX_RIGHTS);
        if scm_setup::aces(&rights).is_none() {
            Rights::NotKnown(format!("sc sdshow: its answer is no access list: `{said}`"))
        } else if scm_setup::rights_are_ours(&rights, planned) {
            Rights::Ours
        } else {
            Rights::Changed(said)
        }
    }

    /// Reads the access list first: rights that are not ours show that somebody changed the service, and a handle that was opened with them
    /// stays open when they are set back. Such a service doesn't stay.
    fn hold(&mut self) -> Result<Held, String> {
        let name = self.spec.name().to_string();
        let name = name.as_str();
        match self.rights() {
            Rights::Ours => {}
            Rights::NotStated => {
                log::warn!(service = name; "windows: the service is deleted and made again, because this app doesn't state its rights, so they can't be checked");
                return Ok(Held::MustGo);
            }
            Rights::Changed(now) => {
                log::warn!(service = name, rights = now.as_str(); "windows: the service is deleted and made again, because its rights were changed");
                return Ok(Held::MustGo);
            }
            Rights::NotKnown(why) => return Err(why),
        }
        let not_known = match self.answered(SC, &["sdset", name, SDDL_DURING_UPDATE]) {
            Answer::Done(_) => None,
            Answer::Refused(o) => return Err(format!("sc sdset: {}", o.reason())),
            Answer::RefusedLate(o) => Some(o.reason()),
            Answer::Silent(e) => Some(e.to_string()),
        };
        if let Some(why) = not_known {
            return Ok(Held::NotKnown(format!(
                "sc sdset: {why}. It isn't known whether the users can still start it"
            )));
        }
        log::info!(service = name; "windows: until the update is done, only an administrator can start the service");
        Ok(Held::ForAdministrators)
    }

    /// The service was there before, and stays there: it is set up again in place, so that whenever this is cut off Windows still has a
    /// service that it starts with the computer. Only one that can't be made like a new one ([`Differs`]) is deleted, and the caller makes a new one. While that
    /// isn't known, nothing is deleted and nothing is started.
    fn update(&mut self, switch: Switch) -> Result<Updated, NotUpdated> {
        let config = scm_config(&self.spec, &self.target.exe_text());
        self.register_event_source();
        let start = match self.set_up_again(&config, switch) {
            SetUp::AsNew(start) => start,
            SetUp::Differs(proof) => return self.delete_old(&config.name, &proof),
            SetUp::NotKnown(why) => return Err(NotUpdated::HeldBack(why)),
        };
        self.give_back(&config)?;
        log::info!(service = config.name.as_str(); "windows: the service was set up again in place and reads back like a new one");
        match start {
            Start::On | Start::Manual => self.start(&config.name),
            Start::Off => Ok(self.left_off()),
        }
        .map(Updated::InPlace)
        .map_err(NotUpdated::Refused)
    }

    fn unregister(&mut self) -> Result<Inspection, UnregisterError> {
        let name = self.spec.name().to_string();
        // A deleted service cannot be started again, and one deleted while a handle is open only goes at the next restart: say
        // who asked, before it happens (ER-27).
        log::warn!(service = name.as_str(), caller = caller_frames().as_str(); "deleting the Windows service (sc stop, sc delete)");
        // The stop is best effort here; the delete below and the read-back after it judge the outcome.
        match self.sys.run(SC, &["stop", &name]) {
            Ok(o) if !o.success() => {
                log::debug!(service = name.as_str(), why = o.reason().as_str(); "sc stop before delete did not succeed")
            }
            Err(e) => {
                log::debug!(service = name.as_str(), error:% = e; "sc stop before delete could not run")
            }
            Ok(_) => {}
        }
        let failed = match self.answered(SC, &["delete", &name]) {
            Answer::Done(_) => None,
            // Whichever try was refused: the read-back below says what is there.
            Answer::Refused(o) | Answer::RefusedLate(o) if gone_or_going(&o) => None,
            Answer::Refused(o) | Answer::RefusedLate(o) => {
                Some(sc_failure("sc delete", &o).to_string())
            }
            Answer::Silent(e) => Some(format!("sc.exe {e}")),
        };
        let after = self.inspect();
        let gone = after.registration == Registration::Absent;
        // A service marked for deletion still runs and still writes to its log: the source goes only when the SCM no longer knows the service.
        if gone {
            self.remove_event_source();
        }
        match failed {
            // A try that gave no answer may have deleted it.
            Some(why) if !gone => Err(UnregisterError::Failed(why)),
            _ => Ok(after),
        }
    }

    fn evict(&mut self) -> Result<(), String> {
        let name = self.spec.name().to_string();
        match self.sys.run(SC, &["stop", &name]) {
            Ok(o)
                if o.success()
                    || o.code == Some(sc_exit::NOT_ACTIVE)
                    || o.code == Some(sc_exit::DOES_NOT_EXIST) =>
            {
                Ok(())
            }
            Ok(o) => Err(format!("sc stop: {}", o.reason())),
            Err(e) => Err(format!("sc.exe {e}")),
        }
    }

    fn job_gone(&mut self) -> bool {
        // conformance: dropped-error — a job that cannot be asked about is not gone: the caller goes on waiting
        matches!(self.state(), Ok(None | Some(SC_STOPPED)))
    }

    fn job_process(&mut self) -> Result<Option<paddock_proc::ProcessId>, String> {
        let name = self.spec.name().to_string();
        match self.sys.run(SC, &["queryex", &name]) {
            Ok(o) if o.success() => crate::parse::sc_pid(&o.stdout)
                .ok_or("sc queryex does not say which process the service has")?
                .map(|pid| identified(self.sys.process(pid), pid))
                .transpose(),
            Ok(o) if o.code == Some(sc_exit::DOES_NOT_EXIST) => Ok(None),
            Ok(o) => Err(format!("`sc queryex {name}`: {}", o.reason())),
            Err(e) => Err(format!("`sc queryex {name}` {e}")),
        }
    }

    fn process_presence(&mut self, process: paddock_proc::ProcessId) -> paddock_proc::Presence {
        self.sys.presence(process)
    }

    fn pause(&mut self, how_long: Duration) {
        self.sys.pause(how_long);
    }
}

/// The Windows service as the app sees it: read unelevated, changed by running `<program> install` or `uninstall`
/// through Windows' own prompt (UAC). It never repairs by itself: a prompt only appears when the user asks.
pub struct ElevatedWindowsService {
    inner: WindowsService,
    program: PathBuf,
    elevator: Box<dyn Elevator>,
}

impl ElevatedWindowsService {
    /// The service of `spec` whose program is `program` (next to the app), changed through `elevator`.
    pub fn new(
        spec: ServiceSpec,
        program: PathBuf,
        sys: Box<dyn System>,
        elevator: Box<dyn Elevator>,
    ) -> Self {
        Self {
            inner: WindowsService::new(spec, Target::exe(program.clone()), sys),
            program,
            elevator,
        }
    }

    fn elevated(&mut self, verb: Verb) -> Result<Inspection, RegisterError> {
        match self
            .elevator
            .run_elevated(&self.program, &[verb.word()], ELEVATED_CEILING)?
        {
            0 => Ok(self.inner.inspect()),
            // The elevated step writes no log file; its lines are in the Application event log under the service's source.
            code => Err(RegisterError::Refused(format!(
                "{} {} failed (exit code {code}); Event Viewer > Windows Logs > Application, source {}, has the details",
                self.program.display(),
                verb.word(),
                self.inner.spec.name()
            ))),
        }
    }
}

impl Backend for ElevatedWindowsService {
    fn mechanism(&self) -> Mechanism {
        Mechanism::WindowsService
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            automatic: false,
            pinned_identity: false,
            login_items: false,
        }
    }

    fn inspect(&mut self) -> Inspection {
        self.inner.inspect()
    }

    fn register(&mut self) -> Result<Inspection, RegisterError> {
        let after = self.elevated(Verb::Install)?;
        log::info!(registration:? = after.registration, job:? = after.job; "windows: elevated install, read back");
        as_written(after, false)
    }

    fn unregister(&mut self) -> Result<Inspection, UnregisterError> {
        self.elevated(Verb::Uninstall)
            .map_err(|e| UnregisterError::Failed(e.to_string()))
    }

    fn evict(&mut self) -> Result<(), String> {
        Ok(())
    }

    fn job_gone(&mut self) -> bool {
        self.inner.job_gone()
    }

    fn process_presence(&mut self, process: paddock_proc::ProcessId) -> paddock_proc::Presence {
        self.inner.process_presence(process)
    }

    fn pause(&mut self, how_long: Duration) {
        self.inner.pause(how_long);
    }

    /// `<program> install` replaces an existing service itself (it runs the whole sequence elevated), so one prompt.
    fn replace_in_one_step(&mut self) -> Option<Result<Inspection, RegisterError>> {
        Some(
            self.elevated(Verb::Install)
                .and_then(|after| as_written(after, false)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::caller_frames;

    #[test]
    fn the_line_before_a_service_is_deleted_names_who_asked() {
        let frames = caller_frames();
        assert!(
            frames.contains("the_line_before_a_service_is_deleted_names_who_asked"),
            "{frames}"
        );
        assert!(!frames.contains("caller_frames"), "{frames}");
    }
}
