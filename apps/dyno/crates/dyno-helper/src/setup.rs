//! Installing and removing the helper, as the elevated `install` and `uninstall` commands and the daemon's own removal
//! run them. The registration, the protected copy and their checks are `paddock-service`'s (through
//! `dyno-helper-service`); this file adds what is the helper's own: the data folder and `config.json`, written before the
//! service is registered so that its first start finds them.

use crate::config::HelperConfig;
use crate::elevate::{helper_paths, this_host};
use crate::paths::HelperPaths;
use crate::serve::os_of;
use dyno_core::helper_wire::HelperUser;
use dyno_helper_service::source_check::FamilyKey;
use dyno_helper_service::{install_in_place, install_roots, preflight_in_place, uninstall_in_place, uninstall_self_in_place};
use paddock_env::Os;
use paddock_service::privileged::trust_real::RealTrust;
use paddock_service::privileged::{OsKnownFolders, ProtectedFiles, RealFiles, Report};
use paddock_service::{RealSystem, System};
use std::path::Path;

fn system() -> Box<dyn System> {
    Box::new(RealSystem::new())
}

/// Creates the data folder (root's, 0700 on Unix; on Windows the Program Files ACL: SYSTEM and Administrators full, Users
/// read) and writes `config.json` in it, replacing an older one in one step.
///
/// # Errors
/// What could not be done, in words.
pub fn write_config(paths: &HelperPaths, config: &HelperConfig, files: &mut dyn ProtectedFiles) -> Result<(), String> {
    make_lifecycle_folder_public(paths, files);
    files
        .create_dir(&paths.data_dir, 0o700)
        .map_err(|e| format!("The helper's data folder {} could not be created: {e}", paths.data_dir.display()))?;
    let temp = paths.config.with_extension("json.new");
    write_private(&temp, &config.to_text()).map_err(|e| format!("{} could not be written: {e}", temp.display()))?;
    // conformance: write-atomic — the pending `config.json.new` is a name the helper's startup checks and removes (serve.rs, ER-38): a fixed, known name in a protected folder, written by one elevated install at a time
    std::fs::rename(&temp, &paths.config).map_err(|e| format!("{} could not be replaced: {e}", paths.config.display()))
}

/// The folder above the private data folder (macOS: `/Library/Application Support/Dyno`) holds the lifecycle file a standard user's
/// report reads, so it must be readable by everyone. Creating the private folder with a recursive 0700 would make its new parents
/// private too, so the parent is made first at 0755, and an older install's private parent is repaired. Linux's parent is `/var/lib`
/// (never touched); the lifecycle file lives in the unit's logs folder there.
fn make_lifecycle_folder_public(paths: &HelperPaths, files: &mut dyn ProtectedFiles) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let Some(parent) = paths.data_dir.parent().filter(|p| p.file_name().is_some_and(|n| n == "Dyno")) else {
            return;
        };
        let made = files
            .create_dir(parent, 0o755)
            .and_then(|()| std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o755)));
        if let Err(e) = made {
            log::warn!(Error = e.to_string().as_str(); "Helper: {} could not be made readable by everyone; a standard user's report will not show the lifecycle file", parent.display());
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (paths, files);
    }
}

fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

/// The elevated install for `owner`: the configuration first, then the protected copy of this program and its
/// registration. Run again (an update, or over an older helper) it takes the old registration over.
///
/// # Errors
/// What went wrong, with the next step.
pub fn install(owner: HelperUser) -> Result<Report, String> {
    install_recorded(owner, None)
}

/// The version `config.json` names while an install runs: the one a refresh passes (what it replaces), else what is recorded
/// now (Settings' "Update the helper" over an older helper), else this program's (a first install). Only after the install
/// succeeded does the file name this program's version, so a failed install is retried by the next refresh.
fn recorded_for_install(explicit: Option<&str>, existing: Option<String>) -> String {
    explicit
        .map(String::from)
        .or(existing)
        .unwrap_or_else(|| crate::VERSION.to_string())
}

/// [`install`], recording `recorded` as the version in `config.json` until the install has succeeded (a refresh passes the
/// version it replaces, so a failed refresh is tried again at the next update; a first install passes its own).
fn install_recorded(owner: HelperUser, recorded: Option<&str>) -> Result<Report, String> {
    #[cfg(unix)]
    if !crate::sys::is_elevated() {
        return Err(
            "Installing the helper needs administrator rights; turn it on from Dyno (Settings > Dyno > Administrator readings).".into(),
        );
    }
    audit_run("install", "");
    let source = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .map_err(|e| format!("This program's own path cannot be read: {e}"))?;
    let (host, paths) = (this_host(), helper_paths());
    let mut files = RealFiles;
    // First of all: is this the helper that may be installed (its place on Windows, its signature on macOS)? A refusal leaves no
    // folder made and no configuration written. The folders come from the OS, never from the environment (an elevated process
    // may inherit a user-writable one).
    let roots = install_roots(&OsKnownFolders).map_err(|e| e.to_string())?;
    let verifier = FamilyKey::compiled_in();
    preflight_in_place(os_of(host), &roots, &source, &mut files, &mut RealTrust, &verifier, &system).map_err(|e| e.to_string())?;
    // Repair: the data root and its tools and staging folders are locked first; one a user made is removed (links are
    // removed, never followed), so nothing in it is trusted. Then the configuration is written into the locked root.
    #[cfg(windows)]
    crate::protect::TrustGuard::system(host, &paths.data_dir)
        .prepare_folders(&paths.data_dir, crate::protect::OnUntrusted::Purge)
        .map_err(|e| e.to_string())?;
    let recorded = recorded_for_install(recorded, HelperConfig::load(&paths.config).ok().map(|c| c.version));
    let recorded = recorded.as_str();
    let app = crate::orphan::app_location(&source);
    let make = |version: &str| HelperConfig::new(owner.clone(), version).with_app(app.clone());
    // The configuration goes in before the service is registered (its first start finds it).
    let files = std::cell::RefCell::new(files);
    install_sequence(
        recorded,
        &make,
        &mut |c| write_config(&paths, c, &mut *files.borrow_mut()),
        &mut || {
            install_in_place(
                os_of(host),
                &roots,
                &source,
                &mut *files.borrow_mut(),
                &mut RealTrust,
                &verifier,
                &system,
            )
            .map_err(|e| e.to_string())
        },
    )
}

/// The order of an install: the configuration naming `recorded` first, then the install, and only after it succeeded the
/// configuration naming this program's version. A failed install leaves the old version recorded, so the next refresh
/// retries instead of believing the helper is current.
fn install_sequence(
    recorded: &str,
    make: &dyn Fn(&str) -> HelperConfig,
    write: &mut dyn FnMut(&HelperConfig) -> Result<(), String>,
    do_install: &mut dyn FnMut() -> Result<Report, String>,
) -> Result<Report, String> {
    write(&make(recorded))?;
    let report = do_install()?;
    if recorded != crate::VERSION {
        write(&make(crate::VERSION))?;
    }
    Ok(report)
}

/// What `refresh` does, decided from the version the installed helper recorded in its `config.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refresh {
    /// No configuration: the helper is not installed. A refresh never turns the helper on.
    NotInstalled,
    /// The installed helper is this version or newer: nothing to do.
    Current,
    /// The installed helper is older (or its version is unreadable): install this program in its place.
    Refresh {
        /// The version the installed helper recorded.
        from: String,
    },
}

/// [`refresh_decision`] that also compares builds: a helper of the same version but another build (a release candidate and the
/// release, a rebuild) is refreshed. `installed_build` is the build id of the installed program file and `this_build` that of this
/// program; when either cannot be read, or the recorded version is newer (never a downgrade), the version decides alone.
pub fn refresh_decision_by_build(recorded: Option<&str>, this: &str, installed_build: Option<&str>, this_build: Option<&str>) -> Refresh {
    match (refresh_decision(recorded, this), recorded, installed_build, this_build) {
        (Refresh::Current, Some(r), Some(installed), Some(mine)) if installed != mine && !newer_version(r, this) => {
            Refresh::Refresh { from: r.to_string() }
        }
        (decision, ..) => decision,
    }
}

/// Whether `recorded` is a newer version than `this` (at least, and not equal).
fn newer_version(recorded: &str, this: &str) -> bool {
    dyno_core::helper_wire::version_at_least(recorded, this) && !dyno_core::helper_wire::version_at_least(this, recorded)
}

/// The refresh decision: `recorded` is the version in `config.json` (`None`: no configuration), `this` the version of this
/// program.
pub fn refresh_decision(recorded: Option<&str>, this: &str) -> Refresh {
    match recorded {
        None => Refresh::NotInstalled,
        Some(r) if dyno_core::helper_wire::version_at_least(r, this) => Refresh::Current,
        Some(r) => Refresh::Refresh { from: r.to_string() },
    }
}

/// The elevated refresh after an update (`dyno-helper refresh`, run by the installer from the newly installed copy): when the
/// helper is installed and older than this program, installs this program over it for the owner recorded in `config.json`
/// (the policy file and the data folder stay). Nothing recorded means nothing installed: nothing is done and the helper is not
/// turned on. The same trust checks as `install` apply (the program must be in its place on Windows, signed on macOS).
///
/// # Errors
/// What went wrong, with the next step; the installer logs it and carries on (a failed refresh never fails the update).
pub fn refresh() -> Result<Report, RefreshError> {
    let paths = helper_paths();
    let host = this_host();
    // Like the daemon at start (serve.rs `lock_folders`): the data root must be protected before `config.json` is read. On
    // Windows `%ProgramData%` lets any user create folders, and a planted `config.json` would name its own owner. `ensure_root`
    // makes the data folder, empty and locked, when it is missing (a refresh on a PC without the helper leaves that empty folder
    // behind; it holds nothing and does not turn the helper on).
    let trusted = || -> Result<(), String> {
        if host != dyno_core::helper::HelperHost::Windows {
            return Ok(());
        }
        crate::protect::TrustGuard::system(host, &paths.data_dir)
            .ensure_root(&paths.data_dir, crate::protect::OnUntrusted::Refuse)
            .map_err(|e| e.to_string())
    };
    let builds = || {
        (
            dyno_platform::build_id::file_build_id(&paths.binary),
            Some(dyno_platform::build_id::own_build_id()),
        )
    };
    refresh_with(&trusted, &|| HelperConfig::load(&paths.config), &builds, &mut |owner, from| {
        install_recorded(owner, Some(from))
    })
}

/// Why a refresh did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefreshError {
    /// The helper's data folder is not protected, so `config.json` was not read and nothing was changed.
    Refused(String),
    /// Anything else (a damaged configuration, a failed install).
    Failed(String),
}

impl std::fmt::Display for RefreshError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RefreshError::Refused(why) => write!(
                f,
                "The helper was not refreshed: {why}. It is left as it is; Settings > Dyno > Administrator readings offers Update the helper, which repairs the folder."
            ),
            RefreshError::Failed(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for RefreshError {}

/// Says a refusal where the installer's details and the OS log can show it (the command line has no logger).
pub fn log_refusal(e: &RefreshError) {
    log::warn!("{e}");
    paddock_service::OsLog::write(
        paddock_service::os_log::open(&dyno_helper_service::spec()).as_ref(),
        log::Level::Warn,
        &e.to_string(),
    );
}

/// [`refresh`] over its three steps, so each can be replaced in a test: the trust check of the data folder, the read of
/// `config.json` (only after the check passed), the build ids of the installed and of this program, and the install.
///
/// # Errors
/// [`RefreshError::Refused`] when the folder is not protected (distinct, so the installer's note can say so),
/// [`RefreshError::Failed`] for the rest.
pub fn refresh_with(
    trusted: &dyn Fn() -> Result<(), String>,
    load: &dyn Fn() -> Result<HelperConfig, crate::config::ConfigError>,
    builds: &dyn Fn() -> (Option<String>, Option<String>),
    install: &mut dyn FnMut(HelperUser, &str) -> Result<Report, String>,
) -> Result<Report, RefreshError> {
    if let Err(why) = trusted() {
        return Err(RefreshError::Refused(why));
    }
    let recorded = match load() {
        Ok(c) => Some(c),
        Err(crate::config::ConfigError::Unreadable(why)) => {
            log::info!(why = why.as_str(); "refresh: no helper configuration, nothing to refresh");
            None
        }
        Err(e @ crate::config::ConfigError::Invalid(_)) => {
            return Err(RefreshError::Failed(format!(
                "{e} The helper was left as it is; turn it off and on again in Settings > Dyno > Administrator readings."
            )));
        }
    };
    // Read only for an installed helper (hashing the program file is not free).
    let (installed_build, this_build) = if recorded.is_some() { builds() } else { (None, None) };
    let decision = refresh_decision_by_build(
        recorded.as_ref().map(|c| c.version.as_str()),
        crate::VERSION,
        installed_build.as_deref(),
        this_build.as_deref(),
    );
    log::info!(
        installed_build = installed_build.as_deref().unwrap_or("unreadable"), this_build = this_build.as_deref().unwrap_or("unreadable"),
        decision = format!("{decision:?}").as_str();
        "refresh: decided"
    );
    match decision {
        Refresh::NotInstalled => Ok(Report::default()),
        Refresh::Current => {
            log::info!("refresh: the installed helper is current");
            Ok(Report::default())
        }
        Refresh::Refresh { from } => {
            let owner = recorded
                .map(|c| c.owner)
                .ok_or_else(|| RefreshError::Failed("The helper's owner is not recorded.".into()))?;
            log::warn!(from = from.as_str(), to = crate::VERSION; "refresh: replacing the installed helper");
            install(owner, &from).map_err(RefreshError::Failed)
        }
    }
}

/// Says in the log and the OS log that an elevated `install` or `uninstall` is running, and from which program: a service
/// that vanishes after a restart is only explained by knowing who asked for its removal or replacement (ER-27).
fn audit_run(verb: &str, what: &str) {
    let exe = std::env::current_exe().map_or_else(|_| "?".into(), |p| p.display().to_string());
    let text = format!(
        "The Dyno helper's elevated {verb} {what} is running from {exe} (process {}).",
        std::process::id()
    );
    log::warn!("{text}");
    paddock_service::OsLog::write(
        paddock_service::os_log::open(&dyno_helper_service::spec()).as_ref(),
        log::Level::Info,
        &text,
    );
}

/// The elevated removal (the daemon could not be asked).
///
/// # Errors
/// What went wrong, in words that say what was removed and what was not.
pub fn uninstall() -> Result<Report, String> {
    #[cfg(unix)]
    if !crate::sys::is_elevated() {
        return Err(
            "Removing the helper needs administrator rights; use Dyno's Settings > Dyno > Administrator readings, or run this with sudo."
                .into(),
        );
    }
    audit_run("uninstall", "");
    let roots = install_roots(&OsKnownFolders).map_err(|e| e.to_string())?;
    uninstall_with(
        &|| uninstall_in_place(os_of(this_host()), &roots, &mut RealFiles, &system).map_err(|e| e.to_string()),
        &helper_paths(),
        &crate::logfile::quiesce_installed,
    )
}

/// [`uninstall`] over its two steps, so each can be replaced in a test: `remove_program` stops the daemon and removes the program and
/// the registration (nothing of the helper's own files); then what the helper wrote next to them goes too, unless a helper still runs
/// (one started by hand), which keeps all of it and ends the command with an error that says what was and was not removed (review 4,
/// N3: it was a log line nobody read and an exit code 0). The claim cannot come first: the registered daemon holds the lock until the
/// stop that is part of `remove_program`, so the program is gone when a hand-started helper is found.
fn uninstall_with(
    remove_program: &dyn Fn() -> Result<Report, String>,
    paths: &HelperPaths,
    quiesce_log: &dyn Fn(),
) -> Result<Report, String> {
    let report = remove_program()?;
    match remove_files_of_a_stopped_helper(paths, quiesce_log) {
        Ok(Removed { data, endpoint }) => {
            match data {
                Ok(note) => log::info!(note = note.as_str(); "uninstall: the data folder"),
                Err(why) => log::warn!(why = why.as_str(); "uninstall: the data folder was kept"),
            }
            if let Err(why) = endpoint {
                log::warn!(why = why.as_str(); "uninstall: the endpoint was kept");
            }
            Ok(report)
        }
        Err(why) => Err(format!("The helper's program and its registration were removed, but {why}")),
    }
}

/// Who holds the helper's owner lock while its data folder is removed. Built from a lock that was TAKEN (the type is the proof: no
/// caller can say "held" without one), or by the daemon itself in [`uninstall_self`].
#[derive(Debug)]
pub enum OwnerLockUse<'a> {
    /// [`remove_files_of_a_stopped_helper`] took the lock: the lock file is unlinked as the last file, the descriptor stays open until
    /// the caller lets go.
    Taken(&'a paddock_ipc::endpoint::OwnerLock),
    /// The daemon holds it (`uninstall_self` runs inside the helper that took it at its start): unlinked as the last file the same way.
    ThisDaemon,
    /// Nobody could take it (a refusal that is not "held", for example a file of another account): the lock file stays where it is and
    /// the note says why.
    Left(String),
}

/// What [`remove_files_of_a_stopped_helper`] did: the data folder's removal and the endpoint's, each its own answer.
#[derive(Debug)]
pub struct Removed {
    /// The data folder ([`remove_data_folder_with`]).
    pub data: Result<String, String>,
    /// The socket and its folder ([`remove_endpoint`]).
    pub endpoint: Result<String, String>,
}

/// The elevated removal of what a STOPPED helper left (the registered daemon was stopped first). Two looks come before anything is
/// touched, because a helper that runs (one started by hand, or a leftover) needs every file it has: the owner lock, claimed here
/// (the only proof that no helper runs, and only when the claim is answered), and, for every answer of the claim but "held", the
/// connect probe on the endpoint (review 4, N1: a loosened folder, a second name of the lock file, an old helper without a lock and
/// an unlinked lock file all let the claim answer something that is not "held" while a helper listened). A held lock, or anything
/// that answers on the endpoint, means a helper runs: then NOTHING is removed and the answer is the words to say. A claim refused
/// for another reason, with nothing answering, goes on and leaves the lock file. Returns what happened to the data folder and to the
/// endpoint.
///
/// # Errors
/// A helper still runs: its words (what it holds or where it answers, and that its files were left).
pub fn remove_files_of_a_stopped_helper(paths: &HelperPaths, quiesce_log: &dyn Fn()) -> Result<Removed, String> {
    let still_runs = |why: String| {
        Err(format!(
            "a helper still runs ({why}); its configuration, data, tools and socket were left in place. Stop it first, then remove the helper again"
        ))
    };
    // In the data folder, as the removal below names it (the one place the lock lives).
    let lock = paths
        .owner_lock
        .as_ref()
        .and_then(|p| p.file_name())
        .map(|name| paths.data_dir.join(name));
    #[cfg(unix)]
    let claim = lock.as_deref().map(paddock_ipc::endpoint::claim_owner);
    #[cfg(not(unix))]
    let claim: Option<Result<paddock_ipc::endpoint::OwnerLock, paddock_ipc::endpoint::OwnerError>> = {
        let _ = &lock;
        None
    };
    if let Some(Err(paddock_ipc::endpoint::OwnerError::Held { lock })) = &claim {
        return still_runs(format!("it holds {}", lock.display()));
    }
    // Every answer but "held" could not look, or looked wrongly: what answers on the endpoint is a live helper whatever the lock says.
    #[cfg(unix)]
    if paddock_ipc::endpoint::endpoint_answers(Path::new(&paths.endpoint)) {
        return still_runs(format!("it answers on {}", paths.endpoint));
    }
    let mut held = None;
    let use_of_lock = match claim {
        Some(Ok(taken)) => OwnerLockUse::Taken(held.insert(taken)),
        Some(Err(why)) => OwnerLockUse::Left(format!("the owner lock was left: {why}")),
        None => OwnerLockUse::Left("the helper has no owner lock file here".into()),
    };
    let data = remove_data_folder_with(paths, use_of_lock, quiesce_log);
    let endpoint = remove_endpoint(paths);
    // `held` lives to the end of this function: held until the folder and the endpoint are gone.
    drop(held);
    Ok(Removed { data, endpoint })
}

/// The helper's own folders in its data folder (the installed tools and the install staging).
const OWN_DIRS: [&str; 2] = ["tools", "staging"];

/// Removes what the helper wrote into its data folder (the files [`HelperPaths::own_file_names`] names, the tools and the staging
/// folder; the owner lock file last) and then the folder itself when nothing else is in it. A folder that is a link is refused (never followed), anything
/// else in it stays and is said so. Returns what happened in words for the log.
///
/// # Errors
/// What could not be removed.
fn remove_data_folder(paths: &HelperPaths, lock: OwnerLockUse) -> Result<String, String> {
    remove_data_folder_with(paths, lock, &crate::logfile::quiesce_installed)
}

/// [`remove_data_folder`] with the step that stops the helper's own log writing, which runs before anything is removed: a log
/// line from another thread would otherwise recreate `helper.log` between the unlink and the folder's removal and leave the
/// folder behind.
///
/// # Errors
/// What could not be removed.
fn remove_data_folder_with(paths: &HelperPaths, lock: OwnerLockUse, quiesce_log: &dyn Fn()) -> Result<String, String> {
    quiesce_log();
    // The lifecycle file lives beside the data folder (macOS) or in the logs folder (Linux): it goes with the helper, before the
    // folder above it is tried.
    if let Some(file) = &paths.lifecycle {
        // Best effort: a file that cannot be removed never stops the data folder and the audit log from going.
        match crate::lifecycle::remove(file) {
            Ok(()) => {
                if let Some(parent) = file.parent().filter(|p| p.file_name().is_some_and(|n| n == "dyno-helper")) {
                    // Linux: the unit's LogsDirectory (empty now); a folder with something else in it stays.
                    if let Err(e) = std::fs::remove_dir(parent) {
                        log::debug!(Error = e.to_string().as_str(); "Helper: the logs folder stays");
                    }
                }
            }
            Err(e) => log::warn!(Error = e.to_string().as_str(); "Helper: {} could not be removed", file.display()),
        }
    }
    let dir = &paths.data_dir;
    let meta = match std::fs::symlink_metadata(dir) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok("was not there".into()),
        Err(e) => return Err(format!("{} cannot be read: {e}", dir.display())),
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(format!(
            "{} is not the helper's own folder (a link or not a folder), so it was not touched",
            dir.display()
        ));
    }
    // The owner lock file is the last file to go, unlinked while its descriptor is still open (the caller holds it), unless the caller
    // could not take it and said to leave it.
    let lock_name = paths
        .owner_lock
        .as_ref()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned());
    let (remove_lock, lock_note) = match lock {
        OwnerLockUse::Taken(_) | OwnerLockUse::ThisDaemon => (lock_name.is_some(), None),
        OwnerLockUse::Left(note) => (false, Some(note)),
    };
    let own_names = paths.own_file_names();
    for entry in std::fs::read_dir(dir).map_err(|e| format!("{} cannot be read: {e}", dir.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        if lock_name.as_deref() == Some(name.as_str()) {
            continue; // last, below
        }
        let own_file = kind.is_file() && own_names.iter().any(|n| name == *n || name.starts_with(&format!("{n}.")));
        let own_dir = kind.is_dir() && OWN_DIRS.contains(&name.as_str());
        let path = entry.path();
        if own_file {
            std::fs::remove_file(&path).map_err(|e| format!("{} could not be removed: {e}", path.display()))?;
        } else if own_dir {
            std::fs::remove_dir_all(&path).map_err(|e| format!("{} could not be removed: {e}", path.display()))?;
        }
    }
    if let (true, Some(name)) = (remove_lock, &lock_name) {
        let path = dir.join(name);
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{} could not be removed: {e}", path.display())),
        }
    }
    match std::fs::remove_dir(dir) {
        Ok(()) => {
            // `.../Dyno` holds the helper's folder and nothing else of ours: it goes when it is empty (never with something in it).
            if let Some(parent) = dir.parent().filter(|p| p.file_name().is_some_and(|n| n == "Dyno")) {
                let _ = std::fs::remove_dir(parent);
            }
            Ok("removed".into())
        }
        // The owner lock was left on purpose (a helper may still run): that is what holds the folder, and the note says so.
        Err(e) if lock_note.is_some() => Ok(format!("left in place: {} ({e}); {}", dir.display(), lock_note.unwrap_or_default())),
        Err(e) => Ok(left_in_place_note(dir, &e, std::fs::read_dir(dir).map(Iterator::count))),
    }
}

/// What the log says when the data folder could not be removed: the real error, and whether the folder holds items (someone
/// else's), is empty (a service sandbox with a read-only parent: the unit has the service manager remove it after the stop), or
/// could not be listed (then nothing is claimed about its content).
fn left_in_place_note(dir: &Path, err: &std::io::Error, remaining: std::io::Result<usize>) -> String {
    let dir = dir.display();
    match remaining {
        Ok(0) => format!("left in place: {dir} is empty but could not be removed from here ({err}); systemd removes it after the stop"),
        Ok(n) => format!("left in place: {dir} holds {n} item(s) the helper did not write ({err})"),
        Err(list) => format!("left in place: {dir} could not be removed ({err}) and could not be listed ({list})"),
    }
}

/// Removes the helper's socket file (only a socket) and its folder when empty: a killed service cannot unlink its own socket.
///
/// # Errors
/// What could not be removed.
fn remove_endpoint(paths: &HelperPaths) -> Result<String, String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        let socket = Path::new(&paths.endpoint);
        match std::fs::symlink_metadata(socket) {
            Ok(m) if m.file_type().is_socket() => {
                std::fs::remove_file(socket).map_err(|e| format!("{} could not be removed: {e}", socket.display()))?;
            }
            Ok(_) => return Ok(format!("left in place: {} is not a socket", socket.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{} cannot be read: {e}", socket.display())),
        }
        if let Some(folder) = &paths.endpoint_dir {
            // Only an empty folder goes (a live owner's socket keeps it). Inside the unit's sandbox the runtime folder is a bind mount
            // this cannot remove ("Read-only file system"): the unit's stop step takes it (render.rs), and this says so.
            match std::fs::remove_dir(folder) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    log::warn!(Folder = folder.display().to_string().as_str(), Error = e.to_string().as_str(); "Helper: the endpoint folder stays (the unit's stop step removes an empty one)")
                }
            }
        }
        Ok("removed".into())
    }
    #[cfg(not(unix))]
    {
        let _ = paths;
        Ok("nothing to remove (a pipe goes with its process)".into())
    }
}

/// The daemon removing itself after an `Uninstall` request: the files first, the stop of its own job last.
///
/// # Errors
/// What went wrong.
pub fn uninstall_self(os: Os) -> Result<Report, String> {
    // The last step ends this process, so what the helper wrote goes first (a file this process holds open may stay: said in the log).
    match remove_data_folder(&helper_paths(), OwnerLockUse::ThisDaemon) {
        Ok(note) => log::info!(note = note.as_str(); "self-uninstall: the data folder"),
        Err(why) => log::warn!(why = why.as_str(); "self-uninstall: the data folder was kept"),
    }
    // The stop that ends this process cannot unlink the socket it serves on: remove it now (the listener's next accept fails once).
    if let Err(why) = remove_endpoint(&helper_paths()) {
        log::warn!(why = why.as_str(); "self-uninstall: the endpoint was kept");
    }
    let roots = install_roots(&OsKnownFolders).map_err(|e| e.to_string())?;
    uninstall_self_in_place(os, &roots, &mut RealFiles, &system).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_core::helper::HelperHost;
    use dyno_core::helper_paths::{HelperPaths, WindowsRoots};
    use paddock_service::testing::FakeFiles;
    use std::path::PathBuf;

    fn paths_in(dir: &Path) -> HelperPaths {
        let mut p = HelperPaths::for_host(
            HelperHost::Linux,
            &WindowsRoots {
                program_files: PathBuf::new(),
                program_data: PathBuf::new(),
                system_root: PathBuf::new(),
            },
        );
        p.data_dir = dir.join("data");
        p.config = dir.join("data").join("config.json");
        // Never the machine's real lifecycle file (ER-14): removal tests delete it.
        p.lifecycle = Some(dir.join("lifecycle").join("lifecycle.log"));
        p
    }

    #[cfg(unix)]
    #[test]
    fn the_folder_above_the_private_one_is_readable_by_everyone_so_a_standard_user_can_read_the_lifecycle_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = paddock_testkit::private_tempdir().unwrap();
        let mut paths = paths_in(dir.path());
        // The macOS layout: /Library/Application Support/Dyno/Helper (private) beside Dyno/helper-lifecycle.log (public).
        paths.data_dir = dir.path().join("Dyno").join("Helper");
        paths.config = paths.data_dir.join("config.json");
        paths.lifecycle = Some(dir.path().join("Dyno").join("helper-lifecycle.log"));
        write_config(&paths, &HelperConfig::new(HelperUser::Uid(501), "1.1.0"), &mut RealFiles).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&paths.data_dir), 0o700, "the helper's own folder stays private");
        assert_eq!(
            mode(paths.data_dir.parent().unwrap()),
            0o755,
            "the folder the lifecycle file sits in is readable by all"
        );
        // An install over an older one that left the parent private repairs it.
        std::fs::set_permissions(paths.data_dir.parent().unwrap(), std::fs::Permissions::from_mode(0o700)).unwrap();
        write_config(&paths, &HelperConfig::new(HelperUser::Uid(501), "1.1.1"), &mut RealFiles).unwrap();
        assert_eq!(mode(paths.data_dir.parent().unwrap()), 0o755);
    }

    #[test]
    fn a_lifecycle_file_that_cannot_be_removed_does_not_stop_the_rest_of_the_removal() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let mut paths = paths_in(dir.path());
        // A directory in the place of the file: removing it as a file fails.
        let blocked = dir.path().join("blocked-lifecycle");
        std::fs::create_dir_all(blocked.join("inside")).unwrap();
        paths.lifecycle = Some(blocked);
        std::fs::create_dir_all(&paths.data_dir).unwrap();
        std::fs::write(paths.data_dir.join("config.json"), "{}").unwrap();
        std::fs::write(paths.data_dir.join("audit.jsonl"), "").unwrap();
        remove_data_folder_with(&paths, OwnerLockUse::ThisDaemon, &|| {}).expect("a best-effort file never aborts the removal");
        assert!(!paths.data_dir.exists(), "the data folder and the audit log still went");
    }

    #[test]
    fn the_logs_folder_the_unit_made_goes_with_the_lifecycle_file_but_not_with_another_file() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let mut paths = paths_in(dir.path());
        let logs = dir.path().join("var-log").join("dyno-helper");
        std::fs::create_dir_all(&logs).unwrap();
        paths.lifecycle = Some(logs.join("lifecycle.log"));
        std::fs::write(logs.join("lifecycle.log"), "t=1 stopped pid=1 version=1\n").unwrap();
        remove_data_folder_with(&paths, OwnerLockUse::ThisDaemon, &|| {}).unwrap();
        assert!(!logs.exists(), "an empty dyno-helper logs folder is removed");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join("lifecycle.log"), "x").unwrap();
        std::fs::write(logs.join("someone-elses.log"), "keep").unwrap();
        remove_data_folder_with(&paths, OwnerLockUse::ThisDaemon, &|| {}).unwrap();
        assert!(
            logs.join("someone-elses.log").exists() && logs.exists(),
            "another file keeps the folder"
        );
    }

    #[test]
    fn uninstall_removes_the_lifecycle_file_and_its_empty_logs_folder() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let paths = paths_in(dir.path());
        let file = paths.lifecycle.clone().unwrap();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "t=1 stopped pid=1 version=1\n").unwrap();
        remove_data_folder_with(&paths, OwnerLockUse::ThisDaemon, &|| {}).unwrap();
        assert!(!file.exists());
        // A missing file is fine (a second uninstall).
        remove_data_folder_with(&paths, OwnerLockUse::ThisDaemon, &|| {}).unwrap();
    }

    #[test]
    fn the_configuration_is_written_private_and_replaced_in_one_step() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let paths = paths_in(dir.path());
        std::fs::create_dir_all(&paths.data_dir).unwrap();
        let files = FakeFiles::new();
        let mut fake = files.clone();
        let cfg = HelperConfig::new(HelperUser::Uid(501), "1.1.0");
        write_config(&paths, &cfg, &mut fake).unwrap();
        assert_eq!(HelperConfig::load(&paths.config).unwrap(), cfg);
        assert!(files.calls().iter().any(|c| c.starts_with("create_dir ") && c.ends_with(" 700")));
        let newer = HelperConfig::new(HelperUser::Sid("S-1-5-21-1".into()), "1.2.0");
        write_config(&paths, &newer, &mut fake).unwrap();
        assert_eq!(HelperConfig::load(&paths.config).unwrap(), newer);
        assert!(!paths.config.with_extension("json.new").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&paths.config).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn a_folder_that_cannot_be_made_or_a_config_that_cannot_be_written_says_so() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let paths = paths_in(dir.path());
        let files = FakeFiles::new();
        files.fail_with(Some(std::io::ErrorKind::PermissionDenied));
        let e = write_config(&paths, &HelperConfig::new(HelperUser::Uid(1), "1"), &mut files.clone()).unwrap_err();
        assert!(e.contains("data folder"), "{e}");
        // The folder step is fine but the real disk has no such folder: the file cannot be written.
        let e = write_config(&paths, &HelperConfig::new(HelperUser::Uid(1), "1"), &mut FakeFiles::new()).unwrap_err();
        assert!(e.contains("could not be written"), "{e}");
    }

    #[cfg(unix)]
    #[test]
    fn install_and_uninstall_refuse_to_run_without_administrator_rights() {
        if crate::sys::is_elevated() {
            return;
        }
        assert!(install(HelperUser::Uid(1)).unwrap_err().contains("administrator"));
        assert!(uninstall().unwrap_err().contains("administrator"));
    }

    #[test]
    fn the_hosts_map_to_the_oses() {
        assert_eq!(os_of(HelperHost::Macos), Os::MacOs);
        assert_eq!(os_of(HelperHost::Windows), Os::Windows);
        assert_eq!(os_of(HelperHost::Linux), Os::Linux);
    }

    #[test]
    fn a_thread_logging_while_the_data_folder_is_removed_cannot_leave_the_folder_behind() {
        // Another thread's log line recreating helper.log between the unlink and the folder's removal left the folder behind
        // at Turn off. The removal stops the log first.
        use log::{Level, Log, Record};
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        for round in 0..40 {
            let dir = paddock_testkit::private_tempdir().unwrap();
            let mut paths = paths_in(dir.path());
            paths.log = paths.data_dir.join("helper.log");
            std::fs::create_dir_all(&paths.data_dir).unwrap();
            std::fs::write(paths.data_dir.join("config.json"), b"x").unwrap();
            let logger = Arc::new(crate::logfile::HelperLog::new(paths.log.clone()).with(1 << 20, || 7));
            let gate = logger.gate();
            let stop = Arc::new(AtomicBool::new(false));
            // A failing assertion must not leave the logging thread running.
            struct StopOnDrop(Arc<AtomicBool>);
            impl Drop for StopOnDrop {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::SeqCst);
                }
            }
            let _stop_on_exit = StopOnDrop(stop.clone());
            let worker = {
                let (logger, stop) = (logger.clone(), stop.clone());
                std::thread::spawn(move || {
                    while !stop.load(Ordering::SeqCst) {
                        logger.log(&Record::builder().args(format_args!("a line")).level(Level::Info).build());
                    }
                })
            };
            // The thread is writing when the removal starts.
            let waited = std::time::Instant::now();
            while !paths.log.exists() {
                assert!(waited.elapsed().as_secs() < 20, "the logging thread never wrote its file");
                std::thread::yield_now();
            }
            let note = remove_data_folder_with(&paths, OwnerLockUse::ThisDaemon, &|| gate.quiesce()).unwrap();
            stop.store(true, Ordering::SeqCst);
            worker.join().unwrap();
            assert_eq!(note, "removed", "round {round}");
            assert!(!paths.data_dir.exists(), "round {round}: the folder is gone");
        }
    }

    /// VM check 7538: the folder was empty but could not be removed (the service's `/var/lib` is read-only), and the log said it
    /// "holds something the helper did not write": the error was swallowed and the cause hidden.
    #[cfg(unix)]
    #[test]
    fn an_empty_folder_that_cannot_be_removed_says_the_real_error_not_that_it_holds_something() {
        use std::os::unix::fs::PermissionsExt;
        let dir = paddock_testkit::private_tempdir().unwrap();
        let paths = paths_in(dir.path());
        std::fs::create_dir_all(&paths.data_dir).unwrap();
        // The parent refuses the removal of an entry (as the service's read-only `/var/lib` does).
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o555)).unwrap();
        if std::fs::create_dir(dir.path().join("probe")).is_ok() {
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
            return; // running as root: a read-only parent does not stop it
        }
        let note = remove_data_folder_with(&paths, OwnerLockUse::ThisDaemon, &|| {});
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        let note = note.unwrap();
        assert!(note.contains("left in place"), "{note}");
        assert!(!note.contains("holds something"), "the folder is empty: {note}");
        assert!(
            note.contains("empty") && note.contains("os error"),
            "the real error is named: {note}"
        );
    }

    #[test]
    fn a_folder_that_cannot_be_listed_is_not_called_empty_and_an_empty_one_names_systemd() {
        let dir = Path::new("/var/lib/dyno-helper");
        let err = std::io::Error::from_raw_os_error(30);
        let unlisted = left_in_place_note(dir, &err, Err(std::io::Error::from_raw_os_error(13)));
        assert!(
            unlisted.contains("could not be listed") && !unlisted.contains("empty"),
            "{unlisted}"
        );
        let empty = left_in_place_note(dir, &err, Ok(0));
        assert!(empty.contains("systemd removes it after the stop"), "{empty}");
        assert!(left_in_place_note(dir, &err, Ok(2)).contains("holds 2 item(s)"));
    }

    #[test]
    fn a_foreign_file_still_keeps_the_folder_in_place_with_the_log_quiesced() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let paths = paths_in(dir.path());
        std::fs::create_dir_all(&paths.data_dir).unwrap();
        std::fs::write(paths.data_dir.join("notes.txt"), b"someone else's").unwrap();
        let note = remove_data_folder_with(&paths, OwnerLockUse::ThisDaemon, &|| {}).unwrap();
        assert!(note.contains("left in place"), "{note}");
    }

    #[test]
    fn removing_the_data_folder_takes_only_the_helpers_own_files_and_the_folder_when_it_is_empty() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let paths = paths_in(dir.path());
        std::fs::create_dir_all(paths.data_dir.join("tools").join("smartmontools-7.5")).unwrap();
        std::fs::create_dir_all(paths.data_dir.join("staging")).unwrap();
        for f in [
            "config.json",
            "audit.jsonl",
            "helper.log",
            "helper.log.1",
            "tools/smartmontools-7.5/smartctl",
            "staging/setup.exe",
        ] {
            std::fs::write(paths.data_dir.join(f), b"x").unwrap();
        }
        std::fs::write(paths.data_dir.join("notes.txt"), b"someone else's").unwrap();
        let note = remove_data_folder(&paths, OwnerLockUse::ThisDaemon).unwrap();
        assert!(note.contains("left in place"), "{note}");
        let left: Vec<_> = std::fs::read_dir(&paths.data_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, ["notes.txt"], "only what the helper wrote went: {left:?}");
        std::fs::remove_file(paths.data_dir.join("notes.txt")).unwrap();
        assert_eq!(remove_data_folder(&paths, OwnerLockUse::ThisDaemon).unwrap(), "removed");
        assert!(!paths.data_dir.exists());
        assert_eq!(remove_data_folder(&paths, OwnerLockUse::ThisDaemon).unwrap(), "was not there");
    }

    /// The data folder as a running helper leaves it: the owner lock made by the real claim, and a configuration.
    #[cfg(unix)]
    fn folder_with_a_real_owner_lock(paths: &HelperPaths) -> (PathBuf, paddock_ipc::endpoint::OwnerLock) {
        std::fs::create_dir_all(&paths.data_dir).unwrap();
        let name = paths
            .owner_lock
            .as_ref()
            .and_then(|p| p.file_name())
            .expect("a Unix host has an owner lock");
        let lock = paths.data_dir.join(name);
        let held = paddock_ipc::endpoint::claim_owner(&lock).unwrap();
        std::fs::write(&paths.config, b"x").unwrap();
        (lock, held)
    }

    /// Regression (review 2, finding 2): the owner lock was in nobody's list, so Turn off and uninstall left `helper.lock` and with
    /// it the data folder (ENOTEMPTY, "holds 1 item(s) the helper did not write"). The lock here is made by the real claim, never
    /// written by hand.
    #[cfg(unix)]
    #[test]
    fn uninstall_removes_the_owner_lock_the_real_claim_made_and_the_folder_goes() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let paths = paths_in(dir.path());
        let (lock, held) = folder_with_a_real_owner_lock(&paths);
        drop(held); // the daemon was stopped before the elevated uninstall runs
        assert!(lock.exists());
        assert_eq!(remove_data_folder(&paths, OwnerLockUse::ThisDaemon).unwrap(), "removed");
        assert!(!paths.data_dir.exists(), "the data folder was left behind");
    }

    /// `uninstall_self`: this process holds the lock, so the file is unlinked without taking it again, as the last file.
    #[cfg(unix)]
    #[test]
    fn self_uninstall_removes_the_lock_file_while_this_process_still_holds_it() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let paths = paths_in(dir.path());
        let (lock, held) = folder_with_a_real_owner_lock(&paths);
        assert_eq!(remove_data_folder(&paths, OwnerLockUse::ThisDaemon).unwrap(), "removed");
        assert!(!lock.exists() && !paths.data_dir.exists());
        drop(held);
    }

    /// The paths of a helper in a temporary folder, endpoint included: the removal acts on them, so none may be the machine's.
    #[cfg(unix)]
    fn removable_paths_in(dir: &Path) -> HelperPaths {
        let mut paths = paths_in(dir);
        let run = dir.join("run").join("dyno-helper");
        std::fs::create_dir_all(&run).unwrap();
        paths.endpoint = run.join("helper.sock").to_string_lossy().into_owned();
        paths.endpoint_dir = Some(run);
        paths.owner_lock = Some(paths.data_dir.join("helper.lock"));
        paths
    }

    /// Everything of a helper under `paths` as a live one has it: the owner lock (the real claim), a configuration, the audit and the
    /// log, a tool, the staging folder, the lifecycle file and a socket somebody listens on.
    #[cfg(unix)]
    fn a_live_helpers_files(paths: &HelperPaths) -> (paddock_ipc::endpoint::OwnerLock, std::os::unix::net::UnixListener, Vec<PathBuf>) {
        let (lock, held) = folder_with_a_real_owner_lock(paths);
        std::fs::create_dir_all(paths.data_dir.join("tools")).unwrap();
        std::fs::create_dir_all(paths.data_dir.join("staging")).unwrap();
        let life = paths.lifecycle.clone().unwrap();
        std::fs::create_dir_all(life.parent().unwrap()).unwrap();
        let files = vec![
            lock,
            paths.config.clone(),
            paths.data_dir.join("audit.jsonl"),
            paths.data_dir.join("helper.log"),
            paths.data_dir.join("tools").join("smartctl"),
            paths.data_dir.join("staging").join("setup"),
            life,
        ];
        for f in files.iter().skip(2) {
            std::fs::write(f, b"x").unwrap();
        }
        let socket = std::os::unix::net::UnixListener::bind(&paths.endpoint).unwrap();
        (held, socket, files)
    }

    /// Review 3, finding 3: the elevated uninstall, told the lock is HELD (a helper started by hand runs), touches NOTHING: not its
    /// configuration, audit, log, tools, staging, lifecycle file or socket. It used to know the owner was live and delete them anyway.
    /// Once the helper has ended the same call removes everything, folder and endpoint included.
    #[cfg(unix)]
    #[test]
    fn the_elevated_uninstall_of_a_helper_that_still_runs_removes_nothing() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let paths = removable_paths_in(dir.path());
        let (held, socket, files) = a_live_helpers_files(&paths);
        let quiesced = std::cell::Cell::new(false);
        let refused = remove_files_of_a_stopped_helper(&paths, &|| quiesced.set(true)).expect_err("a held lock was passed");
        assert!(refused.contains("still runs") && refused.contains("Stop it first"), "{refused}");
        assert!(!quiesced.get(), "the helper's own log was stopped although nothing is removed");
        for f in &files {
            assert!(f.exists(), "{} of a live helper was removed", f.display());
        }
        assert!(Path::new(&paths.endpoint).exists(), "the live helper's socket was removed");
        assert!(std::os::unix::net::UnixStream::connect(&paths.endpoint).is_ok());
        drop(socket);
        drop(held);
        let Removed { data, endpoint } = remove_files_of_a_stopped_helper(&paths, &|| {}).unwrap();
        assert_eq!(data.unwrap(), "removed");
        assert_eq!(endpoint.unwrap(), "removed");
        assert!(!paths.data_dir.exists() && !Path::new(&paths.endpoint).exists());
    }

    /// Review 4, N1: whatever the claim answers, a helper that LISTENS keeps every file. Each case is a way the claim answers something
    /// that is not "held" for a live helper (RUN in review 3): a data folder loosened after the start (the strict claim refuses it
    /// before it looks at the lock), a second name of the lock file, a helper with no lock file at all (an old one), and the lock file
    /// unlinked while held. The socket is a real listener; the lock is the real claim.
    #[cfg(unix)]
    fn a_listening_helper_keeps_everything_when(perturb: impl FnOnce(&HelperPaths, &Path)) {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let paths = removable_paths_in(dir.path());
        let (held, socket, files) = a_live_helpers_files(&paths);
        let lock = paths.data_dir.join("helper.lock");
        perturb(&paths, &lock);
        let quiesced = std::cell::Cell::new(false);
        let refused = remove_files_of_a_stopped_helper(&paths, &|| quiesced.set(true)).expect_err("a listening helper was passed");
        assert!(refused.contains("still runs") && refused.contains("answers on"), "{refused}");
        assert!(!quiesced.get(), "the helper's own log was stopped although nothing is removed");
        for f in files.iter().filter(|f| **f != lock) {
            assert!(f.exists(), "{} of a live helper was removed", f.display());
        }
        assert!(
            std::os::unix::net::UnixStream::connect(&paths.endpoint).is_ok(),
            "the live helper's socket was removed"
        );
        drop((socket, held));
    }

    #[cfg(unix)]
    #[test]
    fn a_listening_helper_keeps_everything_when_its_data_folder_was_loosened() {
        use std::os::unix::fs::PermissionsExt;
        a_listening_helper_keeps_everything_when(|paths, _| {
            std::fs::set_permissions(&paths.data_dir, std::fs::Permissions::from_mode(0o777)).unwrap();
        });
    }

    #[cfg(unix)]
    #[test]
    fn a_listening_helper_keeps_everything_when_its_lock_file_has_a_second_name() {
        a_listening_helper_keeps_everything_when(|paths, lock| {
            std::fs::hard_link(lock, paths.data_dir.join("second-name")).unwrap();
        });
    }

    #[cfg(unix)]
    #[test]
    fn a_listening_helper_keeps_everything_when_it_holds_no_lock_file() {
        a_listening_helper_keeps_everything_when(|_, lock| {
            // An old helper: its lock is not there for the claim to find held (the real claim is dropped with the file).
            std::fs::remove_file(lock).unwrap();
        });
    }

    #[cfg(unix)]
    #[test]
    fn a_listening_helper_keeps_everything_when_its_lock_file_was_unlinked_while_held() {
        a_listening_helper_keeps_everything_when(|_, lock| {
            std::fs::remove_file(lock).unwrap();
            std::fs::write(lock, b"").unwrap(); // a new file under the old name, free to take
        });
    }

    /// The control of the four above: the same refusals with NOTHING listening go on (a loosened folder is the case here, the claim's
    /// refusal), so the probe is what holds the removal back, not the refusal.
    #[cfg(unix)]
    #[test]
    fn a_refused_claim_with_nothing_listening_still_removes_what_the_helper_wrote() {
        use std::os::unix::fs::PermissionsExt;
        let dir = paddock_testkit::private_tempdir().unwrap();
        let paths = removable_paths_in(dir.path());
        let (held, socket, _files) = a_live_helpers_files(&paths);
        drop((socket, held));
        std::fs::set_permissions(&paths.data_dir, std::fs::Permissions::from_mode(0o777)).unwrap();
        let Removed { data, .. } = remove_files_of_a_stopped_helper(&paths, &|| {}).unwrap();
        assert!(data.unwrap().contains("left in place"), "the removal did not go on");
        assert!(!paths.config.exists());
    }

    /// Review 4, N3: the command ends with an error when a helper still runs, and says what was removed (the program and the
    /// registration) and what was not. Through the same function the command calls, so the call site is covered: the files are removed
    /// by it when nothing runs, and kept by it when something does.
    #[cfg(unix)]
    #[test]
    fn the_uninstall_command_fails_with_true_words_when_a_helper_still_runs_and_succeeds_when_none_does() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let paths = removable_paths_in(dir.path());
        let (held, socket, files) = a_live_helpers_files(&paths);
        let program_removed = std::cell::Cell::new(0);
        let remove_program = || {
            program_removed.set(program_removed.get() + 1);
            Ok(Report::default())
        };
        let err = uninstall_with(&remove_program, &paths, &|| {}).expect_err("a live helper was reported as removed");
        assert_eq!(program_removed.get(), 1);
        assert!(
            err.starts_with("The helper's program and its registration were removed, but a helper still runs")
                && err.contains("left in place"),
            "{err}"
        );
        assert!(!err.contains("nothing of it was removed"), "{err}");
        for f in &files {
            assert!(f.exists(), "{} of a live helper was removed", f.display());
        }
        drop((socket, held));
        uninstall_with(&remove_program, &paths, &|| {}).expect("nothing runs, the uninstall failed");
        assert!(!paths.data_dir.exists() && !Path::new(&paths.endpoint).exists());
        // A failed removal of the program ends the command first and touches no file of the helper's.
        std::fs::create_dir_all(paths.endpoint_dir.as_ref().unwrap()).unwrap(); // the removal above took the socket's folder
        let (held, socket, files) = a_live_helpers_files(&paths);
        drop((socket, held));
        let failing = || Err("the service could not be removed".to_string());
        assert_eq!(
            uninstall_with(&failing, &paths, &|| {}).unwrap_err(),
            "the service could not be removed"
        );
        assert!(
            files.iter().all(|f| f.exists()),
            "files were removed after the program's removal failed"
        );
    }

    /// The lock stays held for the whole removal: a claim made while the files are being removed (from the step that stops the log,
    /// the first thing removal does) finds it held, and what the removal took it for is not given away at once.
    #[cfg(unix)]
    #[test]
    fn the_elevated_uninstall_holds_the_owner_lock_while_it_removes() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let paths = removable_paths_in(dir.path());
        let (held, socket, _files) = a_live_helpers_files(&paths);
        drop(socket);
        drop(held);
        let lock = paths.data_dir.join("helper.lock");
        let probed = std::cell::Cell::new(false);
        let probe = || {
            let again = paddock_ipc::endpoint::claim_owner(&lock);
            assert!(
                matches!(again, Err(paddock_ipc::endpoint::OwnerError::Held { .. })),
                "the lock was let go before the files were removed: {again:?}"
            );
            probed.set(true);
        };
        let Removed { data, .. } = remove_files_of_a_stopped_helper(&paths, &probe).unwrap();
        assert!(probed.get(), "the removal never ran its first step");
        assert_eq!(data.unwrap(), "removed");
    }

    /// A refusal of the claim that is not "held" proves no live helper: the removal goes on and leaves the lock file, saying why (here
    /// the lock file is a link, which the claim never follows). It must not be taken for a live helper.
    #[cfg(unix)]
    #[test]
    fn a_claim_refused_for_another_reason_goes_on_and_leaves_the_lock_file() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let paths = removable_paths_in(dir.path());
        std::fs::create_dir_all(&paths.data_dir).unwrap();
        std::fs::write(&paths.config, b"x").unwrap();
        let lock = paths.data_dir.join("helper.lock");
        let elsewhere = dir.path().join("elsewhere");
        std::fs::write(&elsewhere, b"not ours").unwrap();
        std::os::unix::fs::symlink(&elsewhere, &lock).unwrap();
        let Removed { data, .. } = remove_files_of_a_stopped_helper(&paths, &|| {}).unwrap();
        let note = data.unwrap();
        assert!(note.contains("left in place") && note.contains("was left"), "{note}");
        assert!(!paths.config.exists(), "the removal stopped at a refusal that is not a live helper");
        assert!(
            lock.symlink_metadata().is_ok() && elsewhere.exists(),
            "the lock file or what it points at was removed"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_data_folder_that_is_a_link_is_never_followed() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let paths = paths_in(dir.path());
        let elsewhere = dir.path().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("config.json"), b"not ours").unwrap();
        std::os::unix::fs::symlink(&elsewhere, &paths.data_dir).unwrap();
        assert!(remove_data_folder(&paths, OwnerLockUse::ThisDaemon).is_err());
        assert!(elsewhere.join("config.json").exists());
    }

    #[test]
    fn the_empty_dyno_parent_folder_goes_with_the_data_but_never_something_in_it() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let mut paths = paths_in(dir.path());
        paths.data_dir = dir.path().join("Dyno").join("Helper");
        std::fs::create_dir_all(&paths.data_dir).unwrap();
        std::fs::write(paths.data_dir.join("config.json"), b"x").unwrap();
        assert_eq!(remove_data_folder(&paths, OwnerLockUse::ThisDaemon).unwrap(), "removed");
        assert!(!dir.path().join("Dyno").exists(), "the empty parent went too");
        std::fs::create_dir_all(&paths.data_dir).unwrap();
        std::fs::write(dir.path().join("Dyno").join("Other app"), b"y").unwrap();
        assert_eq!(remove_data_folder(&paths, OwnerLockUse::ThisDaemon).unwrap(), "removed");
        assert!(dir.path().join("Dyno").join("Other app").exists(), "what else lives there stays");
    }

    #[cfg(unix)]
    #[test]
    fn a_stale_socket_and_its_empty_folder_are_removed_but_a_file_that_is_not_a_socket_is_not() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let mut paths = paths_in(dir.path());
        let run = dir.path().join("run").join("dyno-helper");
        std::fs::create_dir_all(&run).unwrap();
        paths.endpoint = run.join("helper.sock").to_string_lossy().into_owned();
        paths.endpoint_dir = Some(run.clone());
        let listener = std::os::unix::net::UnixListener::bind(&paths.endpoint).unwrap();
        drop(listener); // the file stays, as when the process is killed
        assert_eq!(remove_endpoint(&paths).unwrap(), "removed");
        assert!(!run.exists());
        std::fs::create_dir_all(&run).unwrap();
        std::fs::write(&paths.endpoint, b"not a socket").unwrap();
        assert!(remove_endpoint(&paths).unwrap().starts_with("left in place"));
        assert!(std::path::Path::new(&paths.endpoint).exists());
    }
}

#[cfg(test)]
mod refresh_tests {
    use super::*;

    #[test]
    fn nothing_recorded_means_the_helper_is_not_installed_and_is_never_turned_on() {
        assert_eq!(refresh_decision(None, "1.1.0"), Refresh::NotInstalled);
    }

    #[test]
    fn the_same_version_is_current_and_left_alone() {
        assert_eq!(refresh_decision(Some("1.1.0"), "1.1.0"), Refresh::Current);
    }

    #[test]
    fn an_older_or_unreadable_recorded_version_is_refreshed() {
        assert_eq!(refresh_decision(Some("1.0.0"), "1.1.0"), Refresh::Refresh { from: "1.0.0".into() });
        assert_eq!(refresh_decision(Some("junk"), "1.1.0"), Refresh::Refresh { from: "junk".into() });
    }

    #[test]
    fn a_newer_recorded_version_is_not_downgraded() {
        assert_eq!(refresh_decision(Some("1.2.0"), "1.1.0"), Refresh::Current);
    }

    #[test]
    fn another_build_of_the_same_version_is_refreshed_and_the_same_build_is_left_alone() {
        // (recorded version, installed build, this build, decision)
        let refresh = |from: &str| Refresh::Refresh { from: from.into() };
        let table = [
            (Some("1.1.0"), Some("aaaa"), Some("bbbb"), refresh("1.1.0")),
            (Some("1.1.0"), Some("aaaa"), Some("aaaa"), Refresh::Current),
            (Some("1.0.0"), Some("aaaa"), Some("aaaa"), refresh("1.0.0")),
            // Never a downgrade, whatever the builds say.
            (Some("1.2.0"), Some("aaaa"), Some("bbbb"), Refresh::Current),
            // A build that cannot be read leaves the version to decide.
            (Some("1.1.0"), None, Some("bbbb"), Refresh::Current),
            (Some("1.1.0"), Some("aaaa"), None, Refresh::Current),
            (None, Some("aaaa"), Some("bbbb"), Refresh::NotInstalled),
        ];
        for (recorded, installed, mine, want) in table {
            assert_eq!(
                refresh_decision_by_build(recorded, "1.1.0", installed, mine),
                want,
                "{recorded:?} {installed:?} {mine:?}"
            );
        }
    }
}

#[cfg(test)]
mod refresh_flow_tests {
    use super::*;
    use crate::config::ConfigError;
    use std::cell::{Cell, RefCell};

    fn config(version: &str) -> HelperConfig {
        HelperConfig::new(HelperUser::Uid(501), version)
    }

    #[test]
    fn a_config_in_an_untrusted_folder_is_never_read_and_nothing_is_installed() {
        let loaded = Cell::new(false);
        let installed = Cell::new(false);
        let r = refresh_with(
            &|| Err("the data folder is not protected".to_string()),
            &|| {
                loaded.set(true);
                Ok(config("0.0.1"))
            },
            &|| (None, None),
            &mut |_, _| {
                installed.set(true);
                Ok(Report::default())
            },
        );
        let Err(RefreshError::Refused(why)) = r else {
            panic!("a refused refresh must not look like success: {r:?}")
        };
        assert!(why.contains("not protected"), "{why}");
        assert!(!loaded.get(), "a planted config.json is not even read");
        assert!(!installed.get(), "a planted owner never becomes the helper's owner");
    }

    #[test]
    fn a_refusal_has_its_own_exit_code_and_a_sentence_for_the_installer_to_print() {
        use crate::cli::refresh_exit;
        assert_eq!(refresh_exit(&Ok(Report::default())), 0);
        assert_eq!(refresh_exit(&Err(RefreshError::Failed("x".into()))), 1);
        let refused = RefreshError::Refused("the data folder is not protected".into());
        assert_eq!(
            refresh_exit(&Err(refused.clone())),
            3,
            "distinct and non-zero, so the hook's NOTE runs"
        );
        let s = refused.to_string();
        assert!(s.contains("not protected") && s.contains("Settings"), "{s}");
    }

    #[test]
    fn the_version_recorded_during_an_install_is_the_old_one_when_there_is_one() {
        // A refresh passes the version it replaces; Settings' install reads what is recorded; a first install has none.
        assert_eq!(recorded_for_install(Some("0.0.1"), Some("9.9.9".into())), "0.0.1");
        assert_eq!(recorded_for_install(None, Some("0.5.0".into())), "0.5.0");
        assert_eq!(recorded_for_install(None, None), crate::VERSION);
    }

    #[test]
    fn a_trusted_older_helper_is_refreshed_for_the_recorded_owner() {
        let seen = RefCell::new(None);
        let r = refresh_with(&|| Ok(()), &|| Ok(config("0.0.1")), &|| (None, None), &mut |o, from| {
            *seen.borrow_mut() = Some((o, from.to_string()));
            Ok(Report::default())
        });
        assert!(r.is_ok());
        assert_eq!(seen.into_inner(), Some((HelperUser::Uid(501), "0.0.1".to_string())));
    }

    #[test]
    fn a_helper_of_this_version_but_another_build_is_refreshed_for_the_recorded_owner() {
        let seen = RefCell::new(None);
        let r = refresh_with(
            &|| Ok(()),
            &|| Ok(config(crate::VERSION)),
            &|| (Some("aaaa".into()), Some("bbbb".into())),
            &mut |o, from| {
                *seen.borrow_mut() = Some((o, from.to_string()));
                Ok(Report::default())
            },
        );
        assert!(r.is_ok());
        assert_eq!(seen.into_inner(), Some((HelperUser::Uid(501), crate::VERSION.to_string())));
        let installed = Cell::new(0);
        let same = refresh_with(
            &|| Ok(()),
            &|| Ok(config(crate::VERSION)),
            &|| (Some("aaaa".into()), Some("aaaa".into())),
            &mut |_, _| {
                installed.set(installed.get() + 1);
                Ok(Report::default())
            },
        );
        assert!(same.is_ok() && installed.get() == 0, "the same build installs nothing");
    }

    #[test]
    fn no_configuration_or_a_current_one_installs_nothing_and_a_damaged_one_is_reported() {
        let installed = Cell::new(0);
        let mut count = |_: HelperUser, _: &str| {
            installed.set(installed.get() + 1);
            Ok(Report::default())
        };
        assert!(refresh_with(
            &|| Ok(()),
            &|| Err(ConfigError::Unreadable("missing".into())),
            &|| (None, None),
            &mut count
        )
        .is_ok());
        assert!(refresh_with(&|| Ok(()), &|| Ok(config(crate::VERSION)), &|| (None, None), &mut count).is_ok());
        let e = refresh_with(
            &|| Ok(()),
            &|| Err(ConfigError::Invalid("damaged".into())),
            &|| (None, None),
            &mut count,
        )
        .unwrap_err()
        .to_string();
        assert!(e.contains("damaged") && e.contains("Settings"), "{e}");
        assert_eq!(installed.get(), 0);
    }

    #[test]
    fn the_new_version_is_recorded_only_after_the_install_succeeded() {
        let writes = RefCell::new(Vec::new());
        let mut write = |c: &HelperConfig| {
            writes.borrow_mut().push(c.version.clone());
            Ok(())
        };
        let make = |v: &str| config(v);
        // A refresh over 0.0.1: the old version stays on disk until the install is done.
        let ok = install_sequence("0.0.1", &make, &mut write, &mut || Ok(Report::default()));
        assert!(ok.is_ok());
        assert_eq!(*writes.borrow(), ["0.0.1".to_string(), crate::VERSION.to_string()]);
        // A failed install leaves the old version recorded, so the next update refreshes again.
        writes.borrow_mut().clear();
        let bad = install_sequence("0.0.1", &make, &mut write, &mut || Err("locked".to_string()));
        assert_eq!(bad, Err("locked".to_string()));
        assert_eq!(*writes.borrow(), ["0.0.1".to_string()]);
        // A first install records its own version once.
        writes.borrow_mut().clear();
        install_sequence(crate::VERSION, &make, &mut write, &mut || Ok(Report::default())).unwrap();
        assert_eq!(*writes.borrow(), [crate::VERSION.to_string()]);
    }
}
