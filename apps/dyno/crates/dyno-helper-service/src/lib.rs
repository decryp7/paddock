//! Dyno's helper as a system service (ADR 0027 §1 and §4, WP-2). Two sides use it:
//!
//! - The **agent** (unprivileged) turns the helper on, updates it and turns it off: [`install_for`], [`turn_off`] run the
//!   bundled helper's own `install` and `uninstall` verbs through the OS's one prompt ([`prompt_notice`] says first what
//!   the prompt will look like), and [`assess`] decides from the helper's answer whether to offer anything (D5: only a
//!   protocol or minimum-version change asks).
//! - The **helper** (elevated by that prompt) runs [`install_in_place`] and [`uninstall_in_place`]: the protected copy,
//!   the registration and their checks, all in `paddock-service`.
//!
//! The agent reaches the running helper through [`client::connect`] (the trust check of `paddock-ipc`'s system endpoint).
//!
//! Registration goes through `paddock-service` (rule 55): this crate only says what Dyno's helper is ([`spec`]) and
//! where Dyno keeps it ([`windows_roots`], [`install_roots`]).

use dyno_core::helper_paths::WindowsRoots;
use dyno_core::helper_wire::{HelperAction, HelperUser, HELPER_API};
use dyno_core::names::HELPER;
use paddock_env::Os;
use paddock_service::hardening::{Hardening, Sandbox};
use paddock_service::privileged::trust::TrustPort;
use paddock_service::privileged::{
    assess as assess_installed, backend_for, layout, run_elevated, start_kind, Assessment, BundledHelper, Cause, ElevationError,
    InstallError, InstalledHelper, Installer, KnownFolders, Layout, Prepare, ProgramFolders, ProgramHash, ProtectedFiles, Report, Roots,
    MAX_PROGRAM,
};
use paddock_service::spec::{Kind, Restart, ServiceSpec, WindowsStart};
use paddock_service::{Elevator, ServiceError, Start, Switch, System};
use std::path::{Path, PathBuf};

/// The oldest installed helper this Dyno accepts (ADR 0027 §4: raised only when a helper fix must reach users). WP-3
/// moves it next to `HELPER_API` in `dyno_core::helper_wire`.
pub const MIN_HELPER_VERSION: &str = "1.1.0";
/// The verbs of the helper program that this crate runs elevated.
pub const INSTALL_VERB: &str = "install";
/// The flag that carries the owner to `install`.
pub const OWNER_FLAG: &str = "--for";
/// The flags of `install` that say what becomes of the person's switch: on with "Turn on", as it is with an update or a repair.
pub const TURN_ON_FLAG: &str = "--turn-on";
/// See [`TURN_ON_FLAG`].
pub const LEAVE_FLAG: &str = "--leave";
/// The flag of `install` for the SHA-256 of the one helper that may be installed. macOS needs it ([`the_released_helper`]).
pub const SHA256_FLAG: &str = "--sha256";
/// See [`INSTALL_VERB`].
pub const UNINSTALL_VERB: &str = "uninstall";

/// What the helper is: a system service that starts with the OS, restarts after a failure, runs with the privileges the
/// ADR measured (Windows: `SeChangeNotifyPrivilege` only, and interactive users may start it) and the systemd sandbox of
/// ADR 0027 §1 (no network, only `/proc`, root-only files, SMART pass-through and `nft`).
///
/// # Panics
/// Never: the names in [`dyno_core::names`] are valid (a test builds it).
pub fn spec() -> ServiceSpec {
    let hardening = Hardening::new()
        .windows_privileges(["SeChangeNotifyPrivilege"])
        .users_may_start()
        .sandbox(
            Sandbox::new()
                .capabilities([
                    "CAP_SYS_PTRACE",
                    "CAP_DAC_READ_SEARCH",
                    "CAP_SYS_RAWIO",
                    "CAP_SYS_ADMIN",
                    "CAP_NET_ADMIN",
                ])
                .address_families(["AF_UNIX", "AF_NETLINK"])
                .state_dir(HELPER.program)
                .runtime_dir(HELPER.program)
                .logs_dir(HELPER.program),
        );
    ServiceSpec::builder(HELPER.label, HELPER.service, HELPER.program)
        .unit(HELPER.program)
        .display_name(HELPER.display)
        .description(DESCRIPTION)
        .args(["serve"])
        .kind(Kind::SystemService)
        .restart(Restart::OnFailure)
        .docs_url("https://dev.decryptology.net/decryp7/dyno")
        .hardening(hardening)
        // Not delayed: a delayed start leaves the helper down for a minute or two after every boot (the card said Repair).
        .windows_start(WindowsStart::Auto)
        .build()
        .unwrap_or_else(|e| unreachable!("the helper's constant spec is valid: {e}"))
}

/// What the helper does, per system: Windows installs the pinned disk-health tool when asked (no other system has a pinned download);
/// macOS and Linux set Dyno's own scheduled wakes (on Windows the agent's timer does).
#[cfg(windows)]
const DESCRIPTION: &str = "Answers Dyno's questions that need administrator rights, such as reading system details, and installs the disk-health tool when you ask.";
#[cfg(not(windows))]
const DESCRIPTION: &str =
    "Answers Dyno's questions that need administrator rights, such as reading system details, and sets Dyno's own scheduled wakes.";

/// The folders Windows names for the helper's places: Program Files, ProgramData and the Windows folder, as the OS reports
/// them (`SHGetKnownFolderPath`, `GetSystemDirectoryW`), never from the environment: the elevated install may inherit a
/// user-writable `HKCU\Environment` (the `windir` UAC bypass). Where the OS gives no answer the usual folder is used and the
/// failure is logged; the install itself uses [`install_roots`], which refuses instead.
pub fn windows_roots(folders: &dyn KnownFolders) -> WindowsRoots {
    let or_default = |what: &str, found: std::io::Result<PathBuf>, default: &str| {
        found.unwrap_or_else(|e| {
            log::warn!(folder = what, error:% = e; "the OS did not name the folder, using the usual one");
            PathBuf::from(default)
        })
    };
    let system = or_default("system directory", folders.system_directory(), r"C:\Windows\System32");
    WindowsRoots {
        program_files: or_default("Program Files", folders.program_files(), r"C:\Program Files"),
        program_data: or_default("ProgramData", folders.program_data(), r"C:\ProgramData"),
        // Split as text: a Windows path is not split by a Unix host's separators.
        system_root: system
            .to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .rsplit_once(['\\', '/'])
            .map_or_else(|| PathBuf::from(r"C:\Windows"), |(root, _)| PathBuf::from(root)),
    }
}

/// The roots the protected install builds its folder under.
///
/// # Errors
/// [`ServiceError::Unavailable`] when the OS does not name Program Files.
pub fn install_roots(folders: &dyn KnownFolders) -> Result<Roots, ServiceError> {
    Roots::from_known(folders)
}

/// Where Dyno's helper lives on `os`.
///
/// # Errors
/// Never for the constant spec; the error type is the layout's.
pub fn helper_layout(os: Os, roots: &Roots) -> Result<Layout, ServiceError> {
    let folders = ProgramFolders {
        windows: HELPER.program_folder,
        linux: dyno_core::names::LINUX_FOLDER,
    };
    layout(os, &spec(), folders, roots)
}

/// What to tell the user before the OS prompt (ADR 0027 R1: the prompt does not always name Dyno).
pub fn prompt_notice(os: Os) -> String {
    match os {
        Os::MacOs => "macOS will ask for your password for osascript, on behalf of Dyno. It installs Dyno's helper once.".into(),
        Os::Windows => format!(
            "Windows will ask you to allow {}.exe (publisher: Unknown) to make changes. It installs Dyno's helper once.",
            HELPER.program
        ),
        Os::Linux => format!(
            "Your desktop will ask you to authenticate to run {}. It starts Dyno's helper once.",
            HELPER.linux_program().display()
        ),
    }
}

/// The dialog text of the macOS password prompt itself (turn on).
pub const MACOS_PROMPT: &str = "Dyno wants to install its helper, which shows the readings that need administrator rights.";

/// The dialog text of the macOS password prompt for `action`: it says what this change does, so a repair does not look like an install.
pub fn macos_prompt(action: HelperAction) -> &'static str {
    use HelperAction as A;
    match action {
        A::TurnOn => MACOS_PROMPT,
        A::Repair => "Dyno wants to repair its helper, which shows the readings that need administrator rights.",
        A::Update => "Dyno wants to update its helper, which shows the readings that need administrator rights.",
        A::TurnOff => "Dyno wants to remove its helper from this computer.",
    }
}

/// What `action` does with the person's switch: only "Turn on" switches the helper on.
pub fn switch_for(action: HelperAction) -> Switch {
    match action {
        HelperAction::TurnOn => Switch::TurnOn,
        HelperAction::Repair | HelperAction::Update | HelperAction::TurnOff => Switch::Leave,
    }
}

/// Which helper of the app may be started, asked before the person types a password. On macOS the app belongs to its user, so no rule about its folder can
/// vouch for the helper in it: Dyno's build puts the SHA-256 of the helper into the agent (`number`), and the one at `bundled` has to be that one.
/// The helper compares itself with the number once more, on the bytes that it copies ([`install_in_place`]). Whoever can replace the agent as
/// well gets past both; that is the risk that ADR 0027 accepts. `None`: elsewhere the system's installer has put the helper into a folder that
/// only administrators can change.
///
/// # Errors
/// Why it may not be installed, with the next step.
pub fn the_released_helper(
    os: Os,
    number: Option<&str>,
    bundled: &Path,
    files: &mut dyn ProtectedFiles,
) -> Result<Option<ProgramHash>, String> {
    if os != Os::MacOs {
        return Ok(None);
    }
    let Some(number) = number else {
        return Err(
            "This build of Dyno doesn't know which helper belongs to it, so it installs none. Install Dyno from the official download."
                .into(),
        );
    };
    let released: ProgramHash = number
        .parse()
        .map_err(|why| format!("What this build of Dyno knows about its helper {why}. Install Dyno from the official download."))?;
    let held = files
        .open_source(bundled, MAX_PROGRAM)
        .map_err(|e| format!("Dyno's helper can't be read: {e}. Install Dyno from the official download."))?
        .ok_or("Dyno's helper is missing. Install Dyno from the official download.")?;
    if ProgramHash::of(&held.bytes) != released {
        return Err("The helper in the app is not the one that came with this Dyno, so somebody may have replaced it. Install Dyno from the official download, then turn the helper on.".into());
    }
    Ok(Some(released))
}

/// A helper program that is to be started with administrator rights.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelperProgram<'a> {
    /// The one that came with the agent. It is started only when [`the_released_helper`] knows it.
    InTheApp {
        /// Where it lies (Linux: the package's own, `HELPER.linux_program()`).
        path: &'a Path,
        /// The SHA-256 that Dyno's build put into the agent.
        released: Option<&'a str>,
    },
    /// The installed one, in a folder that only administrators can change.
    Installed(&'a Path),
}

/// Why a step with administrator rights did not work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepError {
    /// The helper in the app is not the one that Dyno was built with, or that is not known. Nothing was started and nobody was asked for a password.
    NotStarted(String),
    /// What the user did at the prompt or what went wrong behind it.
    Elevation(ElevationError),
}

impl From<ElevationError> for StepError {
    fn from(e: ElevationError) -> Self {
        StepError::Elevation(e)
    }
}

/// A program that may be started with administrator rights. Only [`HelperProgram::asked`] makes one, so no start can leave the question out.
struct MayStart<'a> {
    path: &'a Path,
    only: Option<ProgramHash>,
}

impl<'a> HelperProgram<'a> {
    fn asked(self, os: Os, files: &mut dyn ProtectedFiles) -> Result<MayStart<'a>, StepError> {
        let (path, only) = match self {
            HelperProgram::Installed(path) => (path, None),
            HelperProgram::InTheApp { path, released } => {
                let only = the_released_helper(os, released, path, files).map_err(|why| {
                    log::warn!(why = why.as_str(); "the helper in the app was not started");
                    StepError::NotStarted(why)
                })?;
                (path, only)
            }
        };
        Ok(MayStart { path, only })
    }
}

impl MayStart<'_> {
    fn start(&self, os: Os, args: &[&str], prompt: &str, sys: &mut dyn System, elevator: &mut dyn Elevator) -> Result<(), StepError> {
        Ok(run_elevated(os, sys, elevator, self.path, args, prompt)?)
    }
}

/// Turns the helper on, repairs it or updates it: runs `<helper> install` through the OS's one prompt and waits. `program` is the helper in the
/// app (macOS and Windows: the program that is copied).
///
/// # Errors
/// What the user did or what went wrong.
pub fn install_for(
    os: Os,
    program: HelperProgram<'_>,
    owner: &HelperUser,
    action: HelperAction,
    files: &mut dyn ProtectedFiles,
    sys: &mut dyn System,
    elevator: &mut dyn Elevator,
) -> Result<(), StepError> {
    let flag = match switch_for(action) {
        Switch::TurnOn => TURN_ON_FLAG,
        Switch::Leave => LEAVE_FLAG,
    };
    log::info!(os:? = os, action:? = action, switch = flag; "installing the helper");
    let program = program.asked(os, files)?;
    let owner = owner.to_arg();
    let only = program.only.as_ref().map(ToString::to_string);
    let mut args = vec![INSTALL_VERB, OWNER_FLAG, &owner, flag];
    args.extend(only.iter().flat_map(|sha256| [SHA256_FLAG, sha256.as_str()]));
    program.start(os, &args, macos_prompt(action), sys, elevator)
}

/// How the helper's service starts, read with the rights of any user; `None`: it isn't registered.
///
/// # Errors
/// Why the system doesn't say it.
pub fn registered_start(os: Os, roots: &Roots, sys: Box<dyn System>) -> Result<Option<Start>, String> {
    start_kind(&helper_layout(os, roots).map_err(|e| e.to_string())?, &spec(), sys)
}

/// Turns the helper off when it does not answer the authenticated `Uninstall` request: runs the `uninstall` of `program` through the one prompt.
///
/// # Errors
/// What the user did or what went wrong.
pub fn turn_off(
    os: Os,
    program: HelperProgram<'_>,
    files: &mut dyn ProtectedFiles,
    sys: &mut dyn System,
    elevator: &mut dyn Elevator,
) -> Result<(), StepError> {
    log::info!(os:? = os; "turning the helper off");
    let _not_asked = files;
    let (HelperProgram::Installed(path) | HelperProgram::InTheApp { path, .. }) = program;
    let program = MayStart { path, only: None };
    program.start(os, &[UNINSTALL_VERB], macos_prompt(HelperAction::TurnOff), sys, elevator)
}

/// What the agent does about the helper that answered `answer` (`(version, protocol)`), or about none.
pub fn assess(answer: Option<(&str, u32)>) -> Assessment {
    let installed = answer.map(|(version, protocol)| InstalledHelper {
        version: version.to_string(),
        protocol,
    });
    let assessment = assess_installed(
        installed.as_ref(),
        &BundledHelper {
            version: env!("CARGO_PKG_VERSION").to_string(),
            protocol: HELPER_API,
            min_version: MIN_HELPER_VERSION.to_string(),
        },
    );
    log::info!(assessment:? = assessment; "the helper was assessed");
    assessment
}

/// The elevated side of "turn on" and "update": copies `source` (the running helper) into the protected place and
/// registers it. Idempotent: run again it takes over an older registration (a 0.x helper under the same label).
/// `make_system` builds the OS (one for the registration, one for `icacls`). `switch` and `prepare` are those of [`Installer`]: what becomes
/// of a helper that the person switched off, and what is written before the service is touched.
///
/// # Errors
/// An [`InstallError`] (also when the layout cannot be built).
///
/// Windows: `trust` judges Program Files, the helper's folder and the copy, and the source must sit in a folder only
/// administrators can change. macOS: `source` has to be the program `only`, and without it none is installed. Both fail closed (security
/// review F1, F2).
#[allow(clippy::too_many_arguments, reason = "each is one port or one decision of the caller")]
pub fn install_in_place(
    os: Os,
    roots: &Roots,
    source: &Path,
    switch: Switch,
    prepare: Prepare<'_>,
    files: &mut dyn ProtectedFiles,
    trust: &mut dyn TrustPort,
    only: Option<ProgramHash>,
    make_system: &dyn Fn() -> Box<dyn System>,
) -> Result<Report, InstallError> {
    let spec = spec();
    let layout = helper_layout(os, roots).map_err(|e| Cause::Refused(e.to_string()))?;
    let mut backend = backend_for(&layout, &spec, make_system()).map_err(|e| Cause::Refused(e.to_string()))?;
    let mut sys = make_system();
    let mut installer = Installer::new(&layout, files, backend.as_mut(), sys.as_mut()).with_trust(trust);
    match only {
        Some(program) => installer = installer.only(program),
        None if os == Os::MacOs => {
            let why = "nobody said which helper belongs to this Dyno, so none is installed; turn it on in Dyno's Settings, or install Dyno from the official download";
            return Err(Cause::Refused(why.into()).into());
        }
        None => {}
    }
    let report = installer.with_preparation(prepare).install(source, switch)?;
    log::info!(
        os:? = os,
        sha256 = report.sha256.as_deref().unwrap_or(""),
        replaced = report.replaced_existing,
        stays_off = report.stays_off;
        "the helper was installed"
    );
    Ok(report)
}

/// The elevated side of "turn off": stops and removes the registration and the protected copy.
///
/// # Errors
/// An [`InstallError`].
pub fn uninstall_in_place(
    os: Os,
    roots: &Roots,
    files: &mut dyn ProtectedFiles,
    make_system: &dyn Fn() -> Box<dyn System>,
) -> Result<Report, InstallError> {
    let spec = spec();
    let layout = helper_layout(os, roots).map_err(|e| Cause::Refused(e.to_string()))?;
    let mut backend = backend_for(&layout, &spec, make_system()).map_err(|e| Cause::Refused(e.to_string()))?;
    let mut sys = make_system();
    let report = Installer::new(&layout, files, backend.as_mut(), sys.as_mut()).uninstall()?;
    log::info!(os:? = os; "the helper was removed");
    Ok(report)
}

/// The service removing itself (its own `Uninstall` request): files first, the stop last (the process ends with it).
///
/// # Errors
/// An [`InstallError`].
pub fn uninstall_self_in_place(
    os: Os,
    roots: &Roots,
    files: &mut dyn ProtectedFiles,
    make_system: &dyn Fn() -> Box<dyn System>,
) -> Result<Report, InstallError> {
    let spec = spec();
    let layout = helper_layout(os, roots).map_err(|e| Cause::Refused(e.to_string()))?;
    let mut backend = backend_for(&layout, &spec, make_system()).map_err(|e| Cause::Refused(e.to_string()))?;
    let mut sys = make_system();
    Installer::new(&layout, files, backend.as_mut(), sys.as_mut()).uninstall_self()
}

pub mod client;

#[cfg(test)]
mod tests;
