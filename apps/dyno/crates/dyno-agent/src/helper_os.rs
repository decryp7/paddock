//! The helper on this machine (ADR 0027 WP-11): where it lives, who owns it, and the OS adapters for the prompt. Everything that
//! decides something is a pure function with its test; the adapters only run fixed programs (ER-14: tests never run them).

use crate::helper_centre::{HelperCentre, HelperInstaller};
use crate::helper_link::{HelperLink, HelperTransport};
use crate::helper_peer::PeerTransport;
use dyno_core::helper::HelperHost;
use dyno_core::helper_paths::{HelperPaths, WindowsRoots};
use dyno_core::helper_wire::{HelperAction, HelperUser};
use dyno_core::names::{self, HELPER};
use dyno_helper_service::{HelperProgram, StepError};
use dyno_platform::runner::{tool, SystemRunner, ToolRunner};
use paddock_env::Os;
use paddock_jobs::time::SystemClock;
use paddock_service::privileged::{RealFiles, Roots};
use paddock_service::{Elevator, RealSystem, Start, System};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// The system this build runs on: the one place the agent asks the build OS for its host. The composition (`agent.rs`) never
/// calls it: it is given the host it composes for, so a test can compose every system's agent on one machine (clippy.toml bans it).
#[allow(
    clippy::disallowed_methods,
    reason = "the one real host detection of the agent crate (clippy.toml bans every other caller)"
)]
pub fn host() -> HelperHost {
    dyno_platform::hardware::this_host()
}

fn os_of(host: HelperHost) -> Os {
    match host {
        HelperHost::Windows => Os::Windows,
        HelperHost::Macos => Os::MacOs,
        HelperHost::Linux => Os::Linux,
    }
}

/// `"HOST\user","S-1-5-21-…"` (the CSV of `whoami /user /fo csv /nh`) to the account's SID.
pub fn owner_from_whoami(csv: &str) -> Option<HelperUser> {
    let sid = csv
        .lines()
        .find(|l| !l.trim().is_empty())?
        .rsplit(',')
        .next()?
        .trim()
        .trim_matches('"');
    HelperUser::parse(&format!("sid:{sid}")).ok()
}

/// `id -u`'s output to the account.
pub fn owner_from_id(text: &str) -> Option<HelperUser> {
    HelperUser::parse(&format!("uid:{}", text.trim())).ok()
}

/// The account that turns the helper on (the owner, ADR 0027 section 2), read from the OS.
pub fn current_owner(host: HelperHost, runner: &dyn ToolRunner) -> Result<HelperUser, String> {
    let out = match host {
        HelperHost::Windows => runner.run_tool(&tool("whoami", &["/user", "/fo", "csv", "/nh"]), Duration::from_secs(10)),
        _ => runner.run_tool(&tool("/usr/bin/id", &["-u"]), Duration::from_secs(10)),
    }
    .map_err(|e| e.to_string())?;
    let owner = if host == HelperHost::Windows {
        owner_from_whoami(&out.stdout)
    } else {
        owner_from_id(&out.stdout)
    };
    owner.ok_or_else(|| "Dyno could not tell which account you are, so it cannot set up the helper for you.".to_string())
}

/// Why the helper cannot exist here, if so: no bundled program next to the agent, or an AppImage.
pub fn unsupported(host: HelperHost, bundled: &Path, bundled_exists: bool, appimage: bool) -> Result<(), String> {
    if host == HelperHost::Linux && appimage {
        return Err("This AppImage has no helper. Install Dyno's .deb package to use administrator readings.".into());
    }
    if !bundled_exists {
        return Err(format!(
            "This build of Dyno has no helper next to it ({} is missing). Reinstall Dyno.",
            bundled.display()
        ));
    }
    Ok(())
}

/// Whether the helper has been turned on: its protected program is there, its service is registered and nobody switched it off. The program
/// alone says little: on Linux the package brings it, and elsewhere it stays when an update is cut off or the person switches the service off.
/// Where the system doesn't say it, the helper counts as turned on: "Not running" with a repair is true in any case, "Off" may not be.
/// It is only asked when the helper doesn't answer.
pub fn is_installed(host: HelperHost, program: &Path, roots: &Roots, sys: Box<dyn System>) -> bool {
    if !program.exists() {
        return false;
    }
    match dyno_helper_service::registered_start(os_of(host), roots, sys) {
        Ok(Some(Start::On | Start::Manual)) => true,
        Ok(start @ (Some(Start::Off) | None)) => {
            log::debug!(start:? = start; "the helper's service is switched off or not registered");
            false
        }
        Err(why) => {
            log::warn!(why = why.as_str(); "whether the helper's service is switched on is not known");
            true
        }
    }
}

/// Whether there is something of the helper's service to remove. When the system doesn't say it, there may be: the removal finds out.
fn registered(os: Os, roots: &Roots, sys: Box<dyn System>) -> bool {
    match dyno_helper_service::registered_start(os, roots, sys) {
        // The unit of the package is always there: switched off is all that a removal can do.
        Ok(Some(Start::Off)) => os != Os::Linux,
        Ok(start) => start.is_some(),
        Err(why) => {
            log::warn!(why = why.as_str(); "whether the helper's service is registered is not known");
            true
        }
    }
}

fn helper_roots() -> Roots {
    Roots {
        program_files: windows_roots().program_files,
    }
}

/// The program the elevated `uninstall` runs. Windows cannot delete a program that is running, so the installed copy cannot remove
/// itself (measured in the Windows 11 VM: `RemoveProgram ... Access is denied`); the bundled copy removes it. Elsewhere the
/// installed copy does (the running file can be unlinked), unless only its registration is left.
pub fn uninstall_program<'a>(host: HelperHost, bundled: HelperProgram<'a>, installed: &'a Path, is_there: bool) -> HelperProgram<'a> {
    if host == HelperHost::Windows || !is_there {
        bundled
    } else {
        HelperProgram::Installed(installed)
    }
}

/// The helper program that ships with the agent.
pub fn bundled_helper(host: HelperHost, agent_exe: &Path) -> PathBuf {
    match host {
        HelperHost::Linux if HELPER.linux_program().is_file() => HELPER.linux_program(),
        HelperHost::Windows => agent_exe.with_file_name(format!("{}.exe", HELPER.program)),
        _ => agent_exe.with_file_name(HELPER.program),
    }
}

#[cfg(windows)]
fn elevator() -> Box<dyn Elevator> {
    Box::new(paddock_service::native::RunAsElevator)
}

/// macOS and Linux elevate through `osascript` and `pkexec` run by `paddock-service`; this port is never asked there.
#[cfg(not(windows))]
fn elevator() -> Box<dyn Elevator> {
    use paddock_service::RegisterError;
    struct Unused;
    impl Elevator for Unused {
        fn run_elevated(&mut self, _: &Path, _: &[&str], _: Duration) -> Result<i32, RegisterError> {
            Err(RegisterError::Unavailable(
                "this system elevates through its own prompt program".into(),
            ))
        }
    }
    Box::new(Unused)
}

/// What a helper step that did not work says: paddock-service's words, and for a step that has not ended (turning the helper
/// on or off) where to look next. Windows gives only the exit code of a program with raised rights. For a code that the helper sets itself (1 to
/// 3, `dyno-helper`'s `cli::main`) it says where the helper has written the reason; with another one it was ended before it could.
fn helper_error_text(os: Os, e: StepError) -> String {
    let e = match e {
        StepError::NotStarted(why) => return why,
        StepError::Elevation(e) => e,
    };
    match e {
        paddock_service::privileged::ElevationError::Failed { code: Some(1..=3), .. } => {
            match paddock_service::os_log::read_it_in(os, HELPER.service) {
                Some(place) => format!("{e} The reason and the next step stand in {place}."),
                None => e.to_string(),
            }
        }
        paddock_service::privileged::ElevationError::StillRunning(_) => {
            format!("{e} Look at the helper in Settings again in a few minutes.")
        }
        other => other.to_string(),
    }
}

/// The SHA-256 of the helper that was built with this agent (`crates/paddock-bundle/src/programs.rs` puts it here for macOS; a build by hand has
/// none). It stands here and not in a crate of the helper, because the helper can't hold its own.
const RELEASED_HELPER: Option<&str> = option_env!("PADDOCK_HELPER_SHA256");

/// The real install and removal through the OS's one prompt.
struct OsInstaller {
    host: HelperHost,
    bundled: PathBuf,
    installed: PathBuf,
    owner: Result<HelperUser, String>,
}

impl OsInstaller {
    fn in_the_app(&self) -> HelperProgram<'_> {
        HelperProgram::InTheApp {
            path: &self.bundled,
            released: RELEASED_HELPER,
        }
    }
}

impl HelperInstaller for OsInstaller {
    fn install(&mut self, action: HelperAction) -> Result<(), String> {
        let owner = self.owner.clone()?;
        let os = os_of(self.host);
        dyno_helper_service::install_for(
            os,
            self.in_the_app(),
            &owner,
            action,
            &mut RealFiles,
            &mut RealSystem::new(),
            elevator().as_mut(),
        )
        .map_err(|e| helper_error_text(os, e))
    }

    fn uninstall(&mut self) -> Result<(), String> {
        let os = os_of(self.host);
        let program = uninstall_program(self.host, self.in_the_app(), &self.installed, self.installed.exists());
        dyno_helper_service::turn_off(os, program, &mut RealFiles, &mut RealSystem::new(), elevator().as_mut())
            .map_err(|e| helper_error_text(os, e))
    }

    fn may_be_registered(&self) -> bool {
        registered(os_of(self.host), &helper_roots(), Box::new(RealSystem::new()))
    }
}

/// The folders Windows names, from the OS and not the environment (the one implementation, shared with the helper).
fn windows_roots() -> WindowsRoots {
    dyno_helper_service::windows_roots(&paddock_service::privileged::OsKnownFolders)
}

/// Where this machine's helper keeps its files (the lifecycle file the report reads, the binary, the endpoint).
#[allow(
    clippy::disallowed_methods,
    reason = "the helper OS glue acts on this machine's own helper, so the build OS is the host"
)]
pub fn helper_paths() -> HelperPaths {
    HelperPaths::for_host(host(), &windows_roots())
}

/// The connection to this machine's helper (also what the VM test sends requests through).
#[allow(
    clippy::disallowed_methods,
    reason = "the helper OS glue acts on this machine's own helper, so the build OS is the host"
)]
pub fn transport() -> PeerTransport {
    let host = host();
    let windows = windows_roots();
    let paths = HelperPaths::for_host(host, &windows);
    let roots = Roots {
        program_files: windows.program_files,
    };
    let program = paths.binary.clone();
    PeerTransport::new(paths.endpoint.clone(), move || {
        is_installed(host, &program, &roots, Box::new(RealSystem::new()))
    })
    .with_revive(Box::new(ServiceReviver::new(os_of(host), Arc::new(SystemClock))))
}

/// Starts the helper's stopped service through the Service Control Manager with the user's own token (no prompt: the service's
/// security descriptor lets interactive users start it). Other systems have no such start and report that.
pub struct ServiceReviver {
    os: Os,
    clock: Arc<dyn paddock_jobs::time::Clock>,
}

impl ServiceReviver {
    /// A reviver for `os` timed by `clock`.
    pub fn new(os: Os, clock: Arc<dyn paddock_jobs::time::Clock>) -> Self {
        ServiceReviver { os, clock }
    }
}

struct ClockPace {
    clock: Arc<dyn paddock_jobs::time::Clock>,
    began: Duration,
}

impl paddock_service::start::Pace for ClockPace {
    fn elapsed(&mut self) -> Duration {
        self.clock.monotonic().saturating_sub(self.began)
    }
    fn pause(&mut self, how_long: Duration) {
        self.clock.sleep(how_long);
    }
}

impl crate::helper_peer::Revive for ServiceReviver {
    fn revive(&self, budget: Duration, ready: &mut dyn FnMut() -> bool) -> paddock_service::start::Revival {
        let mut pace = ClockPace {
            clock: self.clock.clone(),
            began: self.clock.monotonic(),
        };
        paddock_service::start::revive(
            &mut RealSystem::new(),
            self.os,
            HELPER.service,
            budget,
            &mut pace,
            &dyno_core::helper_wire::start_exit_words,
            ready,
        )
    }
}

/// Why an agent on a data folder that somebody named has no helper (ER-14): it is a test's or a developer's, and this computer's helper
/// belongs to the user's own agent.
pub fn why_no_helper() -> String {
    format!(
        "This agent runs on a data folder of its own ({}, as tests and development agents do), so it does not use this computer's helper.",
        names::DATA_VARIABLE
    )
}

/// A transport that finds no helper: every call answers [`TransportError::Absent`] without leaving the process.
struct NoHelper;

impl HelperTransport for NoHelper {
    fn call(
        &self,
        _: dyno_core::helper_wire::HelperRequest,
    ) -> Result<dyno_core::helper_wire::HelperReply, crate::helper_link::TransportError> {
        Err(crate::helper_link::TransportError::Absent)
    }
}

/// An installer that refuses, and says why: such an agent never installs or removes this computer's helper.
struct NoInstaller(String);

impl HelperInstaller for NoInstaller {
    fn install(&mut self, _: HelperAction) -> Result<(), String> {
        Err(self.0.clone())
    }

    fn uninstall(&mut self) -> Result<(), String> {
        Err(self.0.clone())
    }

    fn may_be_registered(&self) -> bool {
        false
    }
}

/// The helper centre of an agent without a helper: it never reaches this computer's helper (no call, no prompt, no
/// owner lookup), and its status is "not included" with [`why_no_helper`] as the reason.
pub fn off_centre() -> HelperCentre<Box<dyn HelperTransport>> {
    centre_without_helper(why_no_helper())
}

/// A centre with no helper behind it, and why.
#[allow(
    clippy::disallowed_methods,
    reason = "the helper OS glue acts on this machine's own helper, so the build OS is the host"
)]
fn centre_without_helper(why: String) -> HelperCentre<Box<dyn HelperTransport>> {
    HelperCentre::new(
        HelperLink::new(Box::new(NoHelper) as Box<dyn HelperTransport>, Arc::new(SystemClock)),
        host(),
        Err(why.clone()),
        env!("CARGO_PKG_VERSION"),
        Box::new(NoInstaller(why)),
    )
}

/// The helper centre of an agent on the user's own folder. A development build leaves this computer's helper alone.
pub fn centre() -> HelperCentre<Box<dyn HelperTransport>> {
    match dyno_core::places::installed_only() {
        Ok(()) => centre_of_this_computer(),
        Err(why) => centre_without_helper(why),
    }
}

/// The helper centre for this machine, whatever build asks: for [`centre`], and for the tests in a virtual machine.
#[allow(
    clippy::disallowed_methods,
    reason = "the helper OS glue acts on this machine's own helper, so the build OS is the host"
)]
pub fn centre_of_this_computer() -> HelperCentre<Box<dyn HelperTransport>> {
    let host = host();
    let paths = HelperPaths::for_host(host, &windows_roots());
    let agent_exe = std::env::current_exe().unwrap_or_default();
    let bundled = bundled_helper(host, &agent_exe);
    // Not the variable alone: a program that was started from another AppImage inherits it.
    let appimage = paddock_env::appimage::runs_from(&agent_exe, &|name| std::env::var_os(name)).is_some();
    let supported = unsupported(host, &bundled, bundled.is_file(), appimage);
    let installed_path = paths.binary.clone();
    // The bundled helper's build, hashed once (the agent restarts when its app is replaced, so it cannot go stale).
    let bundled_for_build = bundled.clone();
    let bundled_build: crate::helper_link::BundledBuild = Arc::new({
        let cache = std::sync::OnceLock::new();
        move || cache.get_or_init(|| crate::build_id::file_build_id(&bundled_for_build)).clone()
    });
    let transport = transport();
    let owner = current_owner(host, &SystemRunner);
    let installer = OsInstaller {
        host,
        bundled,
        installed: installed_path,
        owner,
    };
    HelperCentre::new(
        HelperLink::new(Box::new(transport) as Box<dyn HelperTransport>, Arc::new(SystemClock)).with_bundled_build(bundled_build),
        host,
        supported,
        env!("CARGO_PKG_VERSION"),
        Box::new(installer),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_platform::runner::{Tool, ToolOutput};
    use paddock_service::privileged::ElevationError;

    /// Also an agent on the user's own folder, when it is a development build, as this test is.
    #[test]
    fn a_development_build_never_asks_this_computers_helper() {
        let status = centre().status();
        assert!(status.message.contains("development build"), "{}", status.message);
    }

    /// An agent on a folder that somebody named changes nothing about this computer's helper, and says why.
    #[test]
    fn an_agent_on_a_named_folder_can_neither_install_nor_remove_a_helper() {
        let why = why_no_helper();
        assert!(why.contains(names::DATA_VARIABLE), "{why}");
        let mut installer = NoInstaller(why.clone());
        assert_eq!(installer.install(HelperAction::TurnOn), Err(why.clone()));
        assert_eq!(installer.uninstall(), Err(why));
        assert!(!installer.may_be_registered());
    }

    /// An elevated step that has not ended keeps paddock-service's neutral words and gets Dyno's next step, for turning the
    /// helper on and off alike (review of the Pitwall 1.1 merge).
    #[test]
    fn a_helper_step_still_running_says_where_to_look_next() {
        let shown = helper_error_text(
            Os::Windows,
            ElevationError::StillRunning("C:\\x\\dyno-helper.exe was still running after 10 minutes".into()).into(),
        );
        assert!(
            shown.starts_with("The elevated step is still running and was not stopped; it may still finish.")
                && shown.ends_with("Look at the helper in Settings again in a few minutes.")
                && shown.matches("may still finish").count() == 1,
            "{shown}"
        );
        let declined = helper_error_text(Os::Windows, ElevationError::Declined.into());
        assert_eq!(declined, ElevationError::Declined.to_string());
    }

    #[test]
    fn a_failed_helper_step_says_where_windows_keeps_the_reason() {
        let failed = |code| ElevationError::Failed {
            code,
            reason: "the elevated program reported an error".into(),
        };
        let place = "Event Viewer > Windows Logs > Application, source DynoHelper";
        for code in 1..=3 {
            assert!(helper_error_text(Os::Windows, failed(Some(code)).into()).contains(place));
        }
        // Another program or Windows ended it, so the helper has written nothing.
        for code in [None, Some(0), Some(4), Some(1603), Some(-1_073_741_515)] {
            assert_eq!(helper_error_text(Os::Windows, failed(code).into()), failed(code).to_string());
        }
        for os in [Os::MacOs, Os::Linux] {
            assert_eq!(helper_error_text(os, failed(Some(1)).into()), failed(Some(1)).to_string());
        }
    }

    #[test]
    fn the_owner_is_read_from_whoami_and_id() {
        assert_eq!(
            owner_from_whoami("\"PC\\alex\",\"S-1-5-21-1-2-3-1001\"\r\n"),
            Some(HelperUser::Sid("S-1-5-21-1-2-3-1001".into()))
        );
        assert_eq!(owner_from_whoami("garbage"), None);
        assert_eq!(owner_from_whoami(""), None);
        assert_eq!(owner_from_id("501\n"), Some(HelperUser::Uid(501)));
        assert_eq!(owner_from_id("root"), None);
    }

    struct Says(String);
    impl ToolRunner for Says {
        fn run_tool(&self, t: &Tool, _: Duration) -> Result<ToolOutput, dyno_core::ports::PlatformError> {
            assert!(
                ["whoami", "/usr/bin/id"].contains(&t.program.as_str()),
                "only fixed programs: {}",
                t.program
            );
            Ok(ToolOutput {
                ok: true,
                stdout: self.0.clone(),
                error: String::new(),
            })
        }
    }

    #[test]
    fn the_current_owner_uses_the_tool_of_the_system() {
        assert_eq!(current_owner(HelperHost::Macos, &Says("501".into())), Ok(HelperUser::Uid(501)));
        assert!(current_owner(HelperHost::Windows, &Says("\"a\",\"S-1-5-21-9\"".into())).is_ok());
        assert!(current_owner(HelperHost::Linux, &Says("nope".into()))
            .unwrap_err()
            .contains("which account"));
    }

    /// Measured on Ubuntu (Orb): with the program in the package's folder and the service not enabled the card said "Not running" instead of "Off". The
    /// same goes for a helper that is switched off, or that an update that was cut off left without a service. Without an answer it isn't "Off".
    #[test]
    fn the_helper_is_turned_on_only_when_its_service_is_registered_and_switched_on() {
        use paddock_service::testing::FakeSystem;
        use paddock_service::Output;
        let dir = paddock_testkit::private_tempdir().unwrap();
        let program = dir.path().join("dyno-helper");
        std::fs::write(&program, b"x").unwrap();
        let roots = Roots {
            program_files: PathBuf::from("C:\\Program Files"),
        };
        let turned_on = |host, program: &Path, says: &[(&str, Output)]| {
            let sys = FakeSystem::new();
            sys.put_file(
                "/usr/lib/systemd/system/dyno-helper.service",
                "[Service]\nExecStart=\"/usr/lib/dyno/dyno-helper\" \"serve\"\n",
            );
            for (question, answer) in says {
                sys.answer(question, answer.clone());
            }
            is_installed(host, program, &roots, Box::new(sys))
        };
        let start = |number| {
            Output::ok(&format!(
                "\r\nHKEY_LOCAL_MACHINE\\SYSTEM\\CurrentControlSet\\Services\\DynoHelper\r\n    Start    REG_DWORD    {number}\r\n"
            ))
        };
        let stopped = Output::ok("        STATE              : 1  STOPPED\r\n");
        for (number, on) in [("0x2", true), ("0x3", true), ("0x4", false), ("0x9", true)] {
            let says = [("sc query", stopped.clone()), ("reg query", start(number))];
            assert_eq!(turned_on(HelperHost::Windows, &program, &says), on, "{number}");
            assert!(!turned_on(HelperHost::Windows, &dir.path().join("no-program"), &says));
        }
        let query = |code| {
            turned_on(
                HelperHost::Windows,
                &program,
                &[("sc query", Output::code(code)), ("reg query", start("0x4"))],
            )
        };
        assert!(!query(1060), "not registered");
        assert!(query(5), "not known");
        // macOS: no plist.
        assert!(!turned_on(HelperHost::Macos, &program, &[]));
        // The unit's path is a key of the fake system, and on Windows a path is spelled another way.
        if cfg!(unix) {
            for (word, code, on) in [("enabled", 0, true), ("disabled", 1, false), ("masked", 1, false), ("", 1, true)] {
                let answer = Output {
                    stdout: format!("{word}\n"),
                    ..Output::code(code)
                };
                let active = ("systemctl is-active", Output::ok("inactive\n"));
                let says = [active, ("systemctl is-enabled", answer)];
                assert_eq!(turned_on(HelperHost::Linux, &program, &says), on, "{word}");
            }
        }
    }

    /// A service that is switched off can still be removed, and so can one that nobody could look at.
    #[test]
    fn a_registered_helper_can_be_removed_also_when_it_is_off_or_not_known() {
        use paddock_service::testing::FakeSystem;
        use paddock_service::Output;
        let roots = Roots {
            program_files: PathBuf::from("C:\\Program Files"),
        };
        for (code, there) in [(0, true), (5, true), (1060, false)] {
            let sys = FakeSystem::new();
            sys.answer("sc query", Output::code(code));
            sys.answer(
                "reg query",
                Output::ok("\r\nHKEY_LOCAL_MACHINE\\SYSTEM\\CurrentControlSet\\Services\\DynoHelper\r\n    Start    REG_DWORD    0x4\r\n"),
            );
            assert_eq!(registered(Os::Windows, &roots, Box::new(sys)), there, "{code}");
        }
        assert!(!registered(Os::MacOs, &roots, Box::new(FakeSystem::new())), "no plist");
    }

    #[test]
    fn windows_removes_the_installed_helper_with_the_bundled_one() {
        // conformance: abs-path — a path of another system as text; nothing here asks this system about it
        let (b, i) = (Path::new("/app/dyno-helper"), Path::new("/lib/dyno-helper"));
        // The one in the app keeps its number, so it is compared before it is started.
        let b = HelperProgram::InTheApp {
            path: b,
            released: Some("the number"),
        };
        assert_eq!(uninstall_program(HelperHost::Windows, b, i, true), b);
        assert_eq!(uninstall_program(HelperHost::Macos, b, i, true), HelperProgram::Installed(i));
        assert_eq!(uninstall_program(HelperHost::Macos, b, i, false), b);
        assert_eq!(uninstall_program(HelperHost::Linux, b, i, true), HelperProgram::Installed(i));
    }

    #[test]
    fn unsupported_systems_say_why() {
        // conformance: abs-path — a path of another system as text; nothing here asks this system about it
        let p = Path::new("/x/dyno-helper");
        assert!(unsupported(HelperHost::Linux, p, true, true).unwrap_err().contains("AppImage"));
        assert!(unsupported(HelperHost::Macos, p, false, false).unwrap_err().contains("Reinstall"));
        assert!(unsupported(HelperHost::Windows, p, true, false).is_ok());
        assert_eq!(
            bundled_helper(HelperHost::Windows, Path::new(r"C:\a\dyno-agent.exe"))
                .file_name()
                .unwrap(),
            "dyno-helper.exe"
        );
    }
}
