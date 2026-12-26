//! Installing the agent as a per-user background service (ADR 0010): a launch agent on macOS, a systemd user unit on
//! Linux, a logon `Run` entry on Windows (a real SCM service runs in session 0, where the user's idle time, foreground
//! window, per-user startup items and data folder are out of reach). The app drives these through `dyno-agent service`.
//!
//! Linux is the shared service manager's (`paddock_service::Manager` over its systemd backend, ADR 0056): see [`linux`];
//! [`Service`] is what macOS (outside a bundle) and Windows still use. The text of the launchd and `Run` entries is built by
//! pure functions in [`spec`], so it is tested on every OS; the OS commands run behind [`Runner`] so tests never touch the
//! real launchd or registry.
#![cfg_attr(
    not(test),
    deny(clippy::let_underscore_must_use, clippy::let_underscore_future, clippy::let_underscore_untyped)
)]

pub mod linux;
pub mod spec;

use dyno_platform::process::{command, run_with_timeout};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// launchd label, systemd unit and Run value name.
pub const LABEL: &str = "net.decryptology.dyno.agent";

/// What the OS says about the service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// Not registered.
    NotInstalled,
    /// The OS gave no whole answer, and why: nothing is started, stopped or registered because of it.
    NotKnown(String),
    /// Registered; `running` says whether the OS has it up, `current` whether it points at this executable.
    Installed {
        /// The OS has the job running (or loaded).
        running: bool,
        /// The registration names the executable that is asking.
        current: bool,
    },
}

/// Runs an OS command and returns (success, stdout). Injectable.
pub trait Runner: Send {
    /// Runs `program args…` with a timeout.
    fn run(&mut self, program: &str, args: &[&str]) -> Result<(bool, String), String>;
}

/// The real thing.
pub struct SystemRunner;

impl Runner for SystemRunner {
    fn run(&mut self, program: &str, args: &[&str]) -> Result<(bool, String), String> {
        let mut cmd = command(program);
        cmd.args(args);
        let out = run_with_timeout(cmd, Duration::from_secs(20)).map_err(|e| e.to_string())?;
        Ok((out.status.success(), out.stdout().map_err(|e| e.to_string())?))
    }
}

/// How long launchd gets to drop a booted-out job before it is bootstrapped again, and how often it is asked.
pub const GONE_WAIT: Duration = Duration::from_secs(20);
/// See [`GONE_WAIT`].
pub const GONE_POLL: Duration = Duration::from_secs(1);

/// What [`Service`] says on Linux, where the unit belongs to [`linux`] and nothing here may write it.
const LINUX_IS_THE_MANAGERS: &str = "the systemd unit is registered by the shared service manager (service::linux), not by Service";

/// A per-user service manager for macOS (outside a bundle) and Windows.
pub struct Service {
    exe: PathBuf,
    home: PathBuf,
    uid: u32,
    runner: Box<dyn Runner>,
    os: Os,
    pause: Box<dyn FnMut(Duration) + Send>,
}

/// Which flavour of service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    /// launchd.
    Mac,
    /// systemd user.
    Linux,
    /// HKCU Run.
    Windows,
}

impl Os {
    /// The OS this build runs on.
    pub fn current() -> Os {
        if cfg!(windows) {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::Mac
        } else {
            Os::Linux
        }
    }
}

/// On macOS the app's bundle registers the agent itself (`SMAppService`, the plist inside the bundle) under the same
/// launchd label as [`Service`] writes: the CLI's `install` would add a second plist, `uninstall` would boot out the real
/// agent and `status` would report "not installed". A `dyno-agent` running from inside a `.app` therefore refuses every
/// `service` subcommand with the way to manage it instead. Other OSes and a `dyno-agent` outside a bundle are not affected.
pub fn refuse_inside_app_bundle(os: Os, exe: &Path) -> Result<(), String> {
    if os != Os::Mac {
        return Ok(());
    }
    // `<name>.app/Contents/MacOS/<program>`: the program inside a bundle, not any folder that happens to end in `.app`.
    let parts: Vec<&str> = exe.components().filter_map(|c| c.as_os_str().to_str()).collect();
    let in_bundle = parts
        .windows(4)
        .any(|w| w[0].len() > 4 && w[0].ends_with(".app") && w[1] == "Contents" && w[2] == "MacOS" && !w[3].is_empty());
    if in_bundle {
        return Err(
            "this dyno-agent is part of the Dyno app, which registers it with macOS itself under the same label \
             (System Settings > General > Login Items, or Dyno's Settings > Launch at login); `service` commands would \
             conflict with that registration, so they are not available here"
                .into(),
        );
    }
    Ok(())
}

impl Service {
    /// The service for the current user and OS, pointing at `exe`.
    pub fn for_current_user(exe: PathBuf) -> Result<Service, String> {
        let home = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
            .ok_or("Dyno could not find your home folder.")?;
        let uid = current_uid();
        Ok(Service::with(exe, home, uid, Box::new(SystemRunner), Os::current()))
    }

    /// Explicit parts (tests).
    pub fn with(exe: PathBuf, home: PathBuf, uid: u32, runner: Box<dyn Runner>, os: Os) -> Service {
        Service {
            exe,
            home,
            uid,
            runner,
            os,
            pause: Box::new(std::thread::sleep),
        }
    }

    /// The same service waiting with `pause` instead of sleeping (tests).
    #[must_use]
    pub fn with_pause(mut self, pause: impl FnMut(Duration) + Send + 'static) -> Service {
        self.pause = Box::new(pause);
        self
    }

    fn plist_path(&self) -> PathBuf {
        self.home.join("Library").join("LaunchAgents").join(format!("{LABEL}.plist"))
    }

    fn domain(&self) -> String {
        format!("gui/{}", self.uid)
    }

    /// Registers and starts the service. Registering again replaces an older registration.
    pub fn install(&mut self) -> Result<(), String> {
        match self.os {
            Os::Mac => {
                let log = self.home.join("Library").join("Logs").join("Dyno");
                std::fs::create_dir_all(&log).map_err(|e| format!("Could not create {}: {e}", log.display()))?;
                write(&self.plist_path(), &spec::launch_agent_plist(&self.exe, &log))?;
                // Re-register from scratch: after an app update launchd may hold the old definition, or fail to
                // spawn the new binary until it is bootstrapped again. Bootstrapping over a job launchd still holds
                // does nothing, so wait (bounded) until it has dropped it (Paddock rule 24).
                let target = format!("{}/{LABEL}", self.domain());
                self.tolerated("/bin/launchctl", &["bootout", &target]);
                let mut waited = Duration::ZERO;
                while self.job_loaded(&target) && waited < GONE_WAIT {
                    (self.pause)(GONE_POLL);
                    waited += GONE_POLL;
                }
                let path = self.plist_path();
                self.check("/bin/launchctl", &["bootstrap", &self.domain(), &path.to_string_lossy()])
            }
            Os::Linux => Err(LINUX_IS_THE_MANAGERS.into()),
            Os::Windows => self.check(
                "reg",
                &[
                    "add",
                    spec::WINDOWS_RUN_KEY,
                    "/v",
                    spec::WINDOWS_AGENT_VALUE,
                    "/t",
                    "REG_SZ",
                    "/d",
                    &spec::windows_run_value(&self.exe),
                    "/f",
                ],
            ),
        }
    }

    /// Runs a tool whose failure is tolerated (removing what is not there is the goal); a failure is logged with the tool's
    /// own words so an uninstall that leaves something behind can be explained.
    fn tolerated(&mut self, program: &str, args: &[&str]) {
        match self.runner.run(program, args) {
            Ok((true, _)) => {}
            Ok((false, words)) => log::debug!(program = program, words = words.trim(); "service: a tolerated tool call did not succeed"),
            Err(e) => log::debug!(program = program, error = e.as_str(); "service: a tolerated tool call could not run"),
        }
    }

    /// Stops and removes the service. Removing what is not installed succeeds.
    pub fn uninstall(&mut self) -> Result<(), String> {
        match self.os {
            Os::Mac => {
                let target = format!("{}/{LABEL}", self.domain());
                self.tolerated("/bin/launchctl", &["bootout", &target]);
                remove(&self.plist_path())
            }
            Os::Linux => Err(LINUX_IS_THE_MANAGERS.into()),
            Os::Windows => {
                self.tolerated("reg", &["delete", spec::WINDOWS_RUN_KEY, "/v", spec::WINDOWS_AGENT_VALUE, "/f"]);
                self.clear_stale_run_entry().map(|_| ())
            }
        }
    }

    /// What is registered and whether it runs.
    pub fn status(&mut self) -> Status {
        match self.os {
            Os::Mac => {
                let Ok(text) = std::fs::read_to_string(self.plist_path()) else {
                    return Status::NotInstalled;
                };
                let current = text.contains(&*self.exe.to_string_lossy());
                let asked = self.runner.run("/bin/launchctl", &["print", &format!("{}/{LABEL}", self.domain())]);
                match asked {
                    Ok((ok, out)) => Status::Installed {
                        running: ok && out.contains("state = running"),
                        current,
                    },
                    Err(why) => Status::NotKnown(why),
                }
            }
            Os::Linux => Status::NotInstalled,
            Os::Windows => match self
                .runner
                .run("reg", &["query", spec::WINDOWS_RUN_KEY, "/v", spec::WINDOWS_AGENT_VALUE])
            {
                Ok((true, out)) => Status::Installed {
                    running: true,
                    current: out.contains(&*self.exe.to_string_lossy()),
                },
                Ok((false, _)) => Status::NotInstalled,
                Err(why) => Status::NotKnown(why),
            },
        }
    }

    /// Whether the app (not this service) is what starts at logon, and starts the agent itself: on Windows the app's own `Run`
    /// value does, hidden in the tray; an entry that started only the agent would leave no tray icon and no window.
    pub fn app_is_logon_entry(&self) -> bool {
        self.os == Os::Windows
    }

    /// Windows: removes the 1.0.0 entry (`Dyno` = `dyno-agent.exe run`) that replaced the app's own `Dyno` value, and says
    /// whether it was there (the caller then registers the app again). Nothing else is touched; other systems return false.
    pub fn clear_stale_run_entry(&mut self) -> Result<bool, String> {
        if self.os != Os::Windows {
            return Ok(false);
        }
        match self
            .runner
            .run("reg", &["query", spec::WINDOWS_RUN_KEY, "/v", spec::WINDOWS_APP_VALUE])
        {
            Ok((true, out)) if spec::is_agent_run_value(&out) => {
                self.check("reg", &["delete", spec::WINDOWS_RUN_KEY, "/v", spec::WINDOWS_APP_VALUE, "/f"])?;
                Ok(true)
            }
            Ok(_) => Ok(false),
            Err(why) => Err(format!(
                "Whether an older Dyno left its start entry is not known, so none was removed: {why}. Try again."
            )),
        }
    }

    /// Whether the OS service manager starts the agent now and restarts it when it exits, so nobody else may run one
    /// beside it: a bootstrapped launch agent (`KeepAlive`). A Windows `Run` entry starts it only at the next logon: never.
    /// (systemd's unit is [`linux`]'s: `Manager::supervises`.)
    pub fn supervised(&mut self) -> bool {
        match self.os {
            Os::Mac => self.plist_path().exists(),
            Os::Linux => false,
            Os::Windows => false,
        }
    }

    /// Re-registers when the service is installed but stale (another executable, or launchd cannot spawn it).
    /// Returns whether it did. Not installed stays not installed: Dyno never installs itself unasked. When the OS doesn't say what is
    /// there, nothing is changed: registering again would end an agent that runs.
    pub fn ensure(&mut self) -> Result<bool, String> {
        match self.status() {
            Status::Installed { running, current } if !current || (!running && self.os == Os::Mac) => {
                self.install()?;
                Ok(true)
            }
            Status::NotKnown(why) => Err(format!(
                "Dyno's background service was left as it is, because its state is not known: {why}. Try again. If that does not help, \
                 `dyno-agent service install` registers it again."
            )),
            _ => Ok(false),
        }
    }

    /// Whether launchd still knows the job `target` (`launchctl print` succeeds and reports a state).
    fn job_loaded(&mut self, target: &str) -> bool {
        self.runner
            .run("/bin/launchctl", &["print", target])
            .is_ok_and(|(ok, out)| ok && out.contains("state = "))
    }

    fn check(&mut self, program: &str, args: &[&str]) -> Result<(), String> {
        match self.runner.run(program, args) {
            Ok((true, _)) => Ok(()),
            Ok((false, _)) => Err(format!("`{program} {}` failed.", args.first().copied().unwrap_or(""))),
            Err(e) => Err(e),
        }
    }
}

/// What the `service` verbs ask of a registration: the same words and exit codes on every OS.
pub trait Verbs {
    /// Registers and starts it.
    fn install(&mut self) -> Result<(), String>;
    /// Stops and removes it.
    fn uninstall(&mut self) -> Result<(), String>;
    /// Registers it again when stale; whether it did.
    fn ensure(&mut self) -> Result<bool, String>;
    /// One line: what is registered and whether it runs.
    fn status(&mut self) -> String;
}

/// Runs one `dyno-agent service <cmd>`; the line it returns is what the verb prints.
pub fn run_verb(cmd: &str, verbs: &mut dyn Verbs) -> Result<String, String> {
    match cmd {
        "install" => verbs.install().map(|()| "installed and started".into()),
        "uninstall" => verbs.uninstall().map(|()| "removed".into()),
        "ensure" => verbs
            .ensure()
            .map(|changed| (if changed { "registered again" } else { "nothing to do" }).into()),
        "status" => Ok(verbs.status()),
        _ => Err("service takes install, uninstall, status or ensure".into()),
    }
}

impl Verbs for Service {
    fn install(&mut self) -> Result<(), String> {
        Service::install(self)
    }

    fn uninstall(&mut self) -> Result<(), String> {
        Service::uninstall(self)
    }

    fn ensure(&mut self) -> Result<bool, String> {
        Service::ensure(self)
    }

    fn status(&mut self) -> String {
        match Service::status(self) {
            Status::NotInstalled => "not installed".to_string(),
            Status::NotKnown(why) => format!("not known: {why}"),
            Status::Installed { running, current } => format!(
                "installed, {}{}",
                if running { "running" } else { "not running" },
                if current { "" } else { ", registered for another executable" }
            ),
        }
    }
}

/// The verbs of the current OS for the program at `exe`: the shared manager's systemd unit on Linux, [`Service`] elsewhere.
pub fn verbs_for_current_user(exe: PathBuf) -> Result<Box<dyn Verbs>, String> {
    if Os::current() == Os::Linux {
        return Ok(Box::new(linux::Unit::for_current_user(&exe)?));
    }
    Ok(Box::new(Service::for_current_user(exe)?))
}

#[cfg(unix)]
#[allow(unsafe_code)]
fn current_uid() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

#[cfg(not(unix))]
fn current_uid() -> u32 {
    0
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    }
    std::fs::write(path, text).map_err(|e| format!("Could not write {}: {e}", path.display()))
}

fn remove(path: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("Could not remove {}: {e}", path.display())),
    }
}

#[cfg(test)]
mod tests;
