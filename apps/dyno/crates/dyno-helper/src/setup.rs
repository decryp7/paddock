//! Installing and removing the helper, as the elevated `install` and `uninstall` commands and the daemon's own removal
//! run them. The registration, the protected copy and their checks are `paddock-service`'s (through
//! `dyno-helper-service`); this file adds what is the helper's own: the data folder and `config.json`, written before the
//! service is registered so that its first start finds them.

use crate::config::HelperConfig;
use crate::elevate::{helper_paths, this_host};
use crate::paths::HelperPaths;
use crate::serve::os_of;
use dyno_core::helper::HelperHost;
use dyno_core::helper_wire::HelperUser;
use dyno_core::names::HELPER;
use dyno_helper_service::{install_in_place, install_roots, uninstall_in_place, uninstall_self_in_place};
use paddock_env::Os;
use paddock_service::privileged::files::FileKind;
use paddock_service::privileged::trust::{parent_of, verify_chain, TrustPort};
use paddock_service::privileged::trust_real::RealTrust;
use paddock_service::privileged::{OsKnownFolders, Prepare, ProgramHash, ProtectedFiles, RealFiles, Report};
use paddock_service::{RealSystem, Switch, System};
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
        let Some(parent) = paths
            .data_dir
            .parent()
            .filter(|p| p.file_name().is_some_and(|n| n == HELPER.folder))
        else {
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
/// registration. Run again (an update, or over an older helper) it takes the old registration over. With [`Switch::Leave`] a helper that is
/// switched off stays off, and where none is installed nothing is done and an error says so.
///
/// # Errors
/// What went wrong, with the next step.
pub fn install(owner: HelperUser, switch: Switch, only: Option<ProgramHash>) -> Result<Report, String> {
    install_recorded(owner, None, switch, only)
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
fn install_recorded(owner: HelperUser, recorded: Option<&str>, switch: Switch, only: Option<ProgramHash>) -> Result<Report, String> {
    #[cfg(unix)]
    if !crate::sys::is_elevated() {
        return Err(
            "Installing the helper needs administrator rights; turn it on from Dyno (Settings > Dyno > Administrator readings).".into(),
        );
    }
    audit_run("install", &format!("({switch:?})"));
    let source = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .map_err(|e| format!("This program's own path cannot be read: {e}"))?;
    let (host, paths) = (this_host(), helper_paths());
    // The folders come from the OS, never from the environment (an elevated process may inherit a user-writable one).
    let roots = install_roots(&OsKnownFolders).map_err(|e| e.to_string())?;
    let recorded = || {
        // Repair: the data root and its tools and staging folders are locked first; one a user made is removed (links are
        // removed, never followed), so nothing in it is trusted. Then the configuration is written into the locked root.
        #[cfg(windows)]
        crate::protect::TrustGuard::system(host, &paths.data_dir)
            .prepare_folders(&paths.data_dir, crate::protect::OnUntrusted::Purge)
            .map_err(|e| e.to_string())?;
        Ok(recorded_for_install(
            recorded,
            HelperConfig::load(&paths.config).ok().map(|c| c.version),
        ))
    };
    let app = crate::orphan::app_location(&source);
    let make = |version: &str| HelperConfig::new(owner.clone(), version).with_app(app.clone());
    install_sequence(
        &recorded,
        &make,
        &mut |c| write_config(&paths, c, &mut RealFiles),
        &mut |configure| {
            install_in_place(
                os_of(host),
                &roots,
                &source,
                switch,
                configure,
                &mut RealFiles,
                &mut RealTrust,
                only.clone(),
                &system,
            )
            .map_err(|e| e.to_string())
        },
    )
}

/// The order of an install. `do_install` gets what it runs once nothing refuses the install any more and before the service is touched: the
/// folder and the version of `recorded`, and the configuration with that version, which the first start of the service finds. A refused install
/// (not the helper that may be installed, or none to update) so leaves no folder and no configuration. Only after the install succeeded the
/// configuration names this program's version: a failed one is tried again by the next refresh.
fn install_sequence(
    recorded: &dyn Fn() -> Result<String, String>,
    make: &dyn Fn(&str) -> HelperConfig,
    write: &mut dyn FnMut(&HelperConfig) -> Result<(), String>,
    do_install: &mut dyn FnMut(Prepare<'_>) -> Result<Report, String>,
) -> Result<Report, String> {
    let mut named = None;
    let report = do_install(&mut || {
        let version = recorded()?;
        write(&make(&version))?;
        named = Some(version);
        Ok(())
    })?;
    if named.as_deref() != Some(crate::VERSION) {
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
/// (the policy file and the data folder stay). Neither recorded nor registered means not installed: nothing is done and the helper is not
/// turned on; one that the person switched off is replaced and stays off. The same trust checks as `install` apply. On macOS, where no installer runs it, it is refused, because nobody says which
/// helper may be installed.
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
    let registered = || {
        let roots = install_roots(&OsKnownFolders).map_err(|e| e.to_string())?;
        let start = dyno_helper_service::registered_start(os_of(host), &roots, system());
        start.map(|start| start.is_some())
    };
    refresh_with(
        &trusted,
        &|| HelperConfig::load(&paths.config),
        &registered,
        &builds,
        &mut |owner, from, switch| install_recorded(owner, Some(from), switch, None),
    )
}

/// Why a refresh did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefreshError {
    /// The helper's data folder is not protected, so `config.json` was not read and nothing was changed.
    Refused(String),
    /// The service is there and its configuration isn't, so nobody knows whose helper it is. Nothing was changed.
    NobodyRecorded(String),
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
            RefreshError::NobodyRecorded(why) => write!(
                f,
                "The helper was not refreshed, because its configuration is gone: {why} It is left as it is; turn it off and on again in Settings > Dyno > Administrator readings."
            ),
            RefreshError::Failed(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for RefreshError {}

/// Says a failure in the OS log: the command line has no logger, and on Windows nobody sees what an elevated program prints. Where the OS log
/// is standard error (Linux) the caller has said it there already.
pub fn log_failure(why: &str) {
    let note = for_the_os_log(why);
    log::warn!("{note}");
    let os_log = paddock_service::os_log::open(&dyno_helper_service::spec());
    if !os_log.is_standard_error() {
        os_log.write(log::Level::Error, &note);
    }
}

/// So many characters of one note go to the OS log.
const MAX_NOTE: usize = 2000;

/// A line break in it would look like a line of its own in the log.
fn one_line(text: &str) -> String {
    let line = text.replace(char::is_control, " ");
    paddock_service::os_log::cut(&line, MAX_NOTE)
}

fn for_the_os_log(text: &str) -> String {
    one_line(&without_account_names(text))
}

/// `text` without the names of the accounts in its paths (`C:\Users\…`, `/Users/…`, `/home/…`).
fn without_account_names(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    // The next folder of homes, wherever it stands.
    while let Some(end) = ["\\Users\\", "/Users/", "/home/"]
        .iter()
        .filter_map(|homes| {
            rest.to_ascii_lowercase()
                .find(&homes.to_ascii_lowercase())
                .map(|at| at + homes.len())
        })
        .min()
    {
        out.push_str(&rest[..end]);
        out.push('…');
        // An account name can have spaces, so it ends only at what a path or a sentence puts behind it. An apostrophe inside it (O'Neil) is part of it.
        let name = &rest[end..];
        let name = name.char_indices().find_map(|(at, c)| {
            let ends = match c {
                '\'' => !name[at + 1..].starts_with(char::is_alphanumeric),
                c => ['\\', '/', '"', '`', ')', ':', ';', ',', '\n'].contains(&c),
            };
            ends.then_some(at)
        });
        rest = name.map_or("", |at| &rest[end + at..]);
    }
    out.push_str(rest);
    out
}

/// [`refresh`] over its steps, so each can be replaced in a test: the trust check of the data folder, the read of
/// `config.json` (only after the check passed), whether the service is there without one, the build ids of the installed and of this
/// program, and the install.
///
/// # Errors
/// [`RefreshError::Refused`] when the folder is not protected (distinct, so the installer's note can say so),
/// [`RefreshError::Failed`] for the rest.
pub fn refresh_with(
    trusted: &dyn Fn() -> Result<(), String>,
    load: &dyn Fn() -> Result<HelperConfig, crate::config::ConfigError>,
    registered: &dyn Fn() -> Result<bool, String>,
    builds: &dyn Fn() -> (Option<String>, Option<String>),
    install: &mut dyn FnMut(HelperUser, &str, Switch) -> Result<Report, String>,
) -> Result<Report, RefreshError> {
    if let Err(why) = trusted() {
        return Err(RefreshError::Refused(why));
    }
    let recorded = match load() {
        Ok(c) => Some(c),
        Err(crate::config::ConfigError::Missing(why)) => match registered() {
            Ok(false) => {
                log::info!(why = why.as_str(); "refresh: no helper configuration, nothing to refresh");
                None
            }
            Ok(true) => return Err(RefreshError::NobodyRecorded(why)),
            Err(e) => {
                return Err(RefreshError::NobodyRecorded(format!(
                    "{why} Whether its service is there is not known: {e}"
                )))
            }
        },
        Err(e) => {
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
            // Nobody clicked "Turn on".
            install(owner, &from, Switch::Leave).map_err(RefreshError::Failed)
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
    let text = one_line(&text);
    log::warn!("{text}");
    let os_log = paddock_service::os_log::open(&dyno_helper_service::spec());
    if os_log.is_standard_error() {
        // The first line on standard error is what Dyno shows as the reason when the step fails.
        println!("{text}");
    } else {
        os_log.write(log::Level::Info, &text);
    }
}

/// An elevated removal that is done: the service and the installed program are gone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removed {
    /// Its steps.
    pub report: Report,
    /// What is still there of the helper's data, in sentences. It does no harm there, and nobody may read "done" as "all gone".
    pub stays: Vec<String>,
}

/// The elevated removal (the daemon could not be asked).
///
/// # Errors
/// What went wrong.
pub fn uninstall() -> Result<Removed, String> {
    #[cfg(unix)]
    if !crate::sys::is_elevated() {
        return Err(
            "Removing the helper needs administrator rights; use Dyno's Settings > Dyno > Administrator readings, or run this with sudo."
                .into(),
        );
    }
    audit_run("uninstall", "");
    let report = uninstall_in_place(
        os_of(this_host()),
        &install_roots(&OsKnownFolders).map_err(|e| e.to_string())?,
        &mut RealFiles,
        &system,
    )
    .map_err(|e| e.to_string())?;
    // The program and the registration are gone: what the helper wrote next to them goes too (its log of the removal is the
    // installer's own phase list above, printed by the command).
    let paths = helper_paths();
    let stays = what_stays(remove_data_folder(&paths), remove_endpoint(&paths));
    Ok(Removed { report, stays })
}

/// What is left after a removal, from what became of the data folder and of the endpoint.
fn what_stays(data: Result<DataFolder, String>, endpoint: Result<String, String>) -> Vec<String> {
    let data = match data {
        Ok(DataFolder::Removed | DataFolder::WasNotThere) => None,
        Ok(DataFolder::Stays(why)) | Err(why) => Some(why),
    };
    data.into_iter().chain(endpoint.err()).collect()
}

/// The helper's own files in its data folder (a name or a prefix of the rotated logs).
const OWN_FILES: [&str; 3] = ["config.json", "audit.jsonl", "helper.log"];
/// The helper's own folders in its data folder (the installed tools and the install staging).
const OWN_DIRS: [&str; 2] = ["tools", "staging"];

/// What became of the helper's data folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataFolder {
    /// It is gone.
    Removed,
    /// There was none.
    WasNotThere,
    /// Not all of it is gone. The text says what stays and why.
    Stays(String),
}

/// Removes what the helper wrote into its data folder (`config.json`, the audit log, the logs, the tools and the staging
/// folder) and then the folder itself when nothing else is in it. A folder that is a link is refused (never followed), anything
/// else in it stays and is said so. On Windows nothing is removed unless only administrators can change the folder and the one above it.
///
/// # Errors
/// What could not be removed.
pub fn remove_data_folder(paths: &HelperPaths) -> Result<DataFolder, String> {
    remove_data_folder_with(paths, &crate::logfile::quiesce_installed, &mut RealTrust)
}

/// [`remove_data_folder`] with the step that stops the helper's own log writing, which runs before anything is removed: a log
/// line from another thread would otherwise recreate `helper.log` between the unlink and the folder's removal and leave the
/// folder behind.
///
/// # Errors
/// What could not be removed.
pub fn remove_data_folder_with(paths: &HelperPaths, quiesce_log: &dyn Fn(), trust: &mut dyn TrustPort) -> Result<DataFolder, String> {
    if paths.host == HelperHost::Windows && !is_our_folder(paths, trust)? {
        return Ok(DataFolder::WasNotThere);
    }
    quiesce_log();
    // The lifecycle file lives beside the data folder (macOS) or in the logs folder (Linux): it goes with the helper, before the
    // folder above it is tried.
    if let Some(file) = &paths.lifecycle {
        // Best effort: a file that cannot be removed never stops the data folder and the audit log from going.
        match crate::lifecycle::remove(file) {
            Ok(()) => {
                if let Some(parent) = file.parent().filter(|p| p.file_name().is_some_and(|n| n == HELPER.program)) {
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
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(DataFolder::WasNotThere),
        Err(e) => return Err(format!("{} cannot be read: {e}", dir.display())),
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(format!(
            "{} is not the helper's own folder (a link or not a folder), so it was not touched",
            dir.display()
        ));
    }
    for entry in std::fs::read_dir(dir).map_err(|e| format!("{} cannot be read: {e}", dir.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        let own_file = kind.is_file() && OWN_FILES.iter().any(|n| name == *n || name.starts_with(&format!("{n}.")));
        let own_dir = kind.is_dir() && OWN_DIRS.contains(&name.as_str());
        let path = entry.path();
        if own_file {
            std::fs::remove_file(&path).map_err(|e| format!("{} could not be removed: {e}", path.display()))?;
        } else if own_dir {
            std::fs::remove_dir_all(&path).map_err(|e| format!("{} could not be removed: {e}", path.display()))?;
        }
    }
    match std::fs::remove_dir(dir) {
        Ok(()) => {
            // `.../Dyno` holds the helper's folder and nothing else of ours: it goes when it is empty (never with something in it).
            if let Some(parent) = dir.parent().filter(|p| p.file_name().is_some_and(|n| n == HELPER.folder)) {
                let _ = std::fs::remove_dir(parent);
            }
            Ok(DataFolder::Removed)
        }
        Err(e) => Ok(DataFolder::Stays(why_it_stays(
            dir,
            &e,
            std::fs::read_dir(dir).map(Iterator::count),
        ))),
    }
}

/// Whether the data folder is there, on Windows. Everybody may make folders in `C:\ProgramData`, so what is removed with all rights has to be
/// what the helper made: a real folder, that only administrators can change, below folders of the same kind. [`verify_chain`] looks at them all.
///
/// # Errors
/// It is there and somebody else could change it, or that isn't known. Then it stays as it is.
fn is_our_folder(paths: &HelperPaths, trust: &mut dyn TrustPort) -> Result<bool, String> {
    let dir = paths.data_dir.to_string_lossy().into_owned();
    let stays = |why: String| {
        format!(
            "The helper's data folder {dir} was not removed, because not only administrators can change it: {why} Look at it and delete it as an administrator."
        )
    };
    let above = parent_of(&dir, trust.style());
    for place in above.iter().chain([&dir]) {
        match trust.node(place) {
            Ok(Some(_)) => {}
            Ok(None) => return Ok(false),
            Err(e) => {
                return Err(format!(
                    "The helper's data folder {dir} was not removed: {place} cannot be read: {e}"
                ))
            }
        }
    }
    verify_chain(trust, &dir, FileKind::Dir, Some(&dir), false).map_err(|e| stays(e.describe()))?;
    Ok(true)
}

/// What the log says when the data folder could not be removed: the real error, and whether the folder holds items (someone
/// else's), is empty (a service sandbox with a read-only parent: the unit has the service manager remove it after the stop), or
/// could not be listed (then nothing is claimed about its content).
fn why_it_stays(dir: &Path, err: &std::io::Error, remaining: std::io::Result<usize>) -> String {
    let dir = dir.display();
    match remaining {
        Ok(0) => format!("{dir} stays: it is empty but could not be removed from here ({err}); systemd removes it after the stop"),
        Ok(n) => format!("{dir} stays: it holds {n} item(s) the helper did not write ({err})"),
        Err(list) => format!("{dir} stays: it could not be removed ({err}) and could not be listed ({list})"),
    }
}

/// Removes the helper's socket file (only a socket) and its folder when empty: a killed service cannot unlink its own socket.
///
/// # Errors
/// What could not be removed.
pub fn remove_endpoint(paths: &HelperPaths) -> Result<String, String> {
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
            let _ = std::fs::remove_dir(folder);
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
    match remove_data_folder(&helper_paths()) {
        Ok(became) => log::info!(became = format!("{became:?}").as_str(); "self-uninstall: the data folder"),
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
    use paddock_service::privileged::trust;
    use paddock_service::privileged::trust_fake::{self, FakePort};

    fn why(became: Result<DataFolder, String>) -> String {
        match became {
            Ok(DataFolder::Stays(why)) => why,
            other => panic!("it stays: {other:?}"),
        }
    }

    #[test]
    fn what_is_left_after_a_removal_is_said() {
        let fine = || Ok("removed".to_string());
        for gone in [DataFolder::Removed, DataFolder::WasNotThere] {
            assert_eq!(what_stays(Ok(gone), fine()), Vec::<String>::new());
        }
        assert_eq!(what_stays(Ok(DataFolder::Stays("two items".into())), fine()), ["two items"]);
        assert_eq!(
            what_stays(Err("not ours".into()), Err("no socket".into())),
            ["not ours", "no socket"]
        );
    }

    #[test]
    fn a_note_for_the_os_log_names_no_account() {
        for (text, noted) in [
            (r"C:\Users\Ann Lee\Apps\x.exe: denied", r"C:\Users\…\Apps\x.exe: denied"),
            (r"C:\users\ann\a and C:\Users\bob\b", r"C:\users\…\a and C:\Users\…\b"),
            ("(/Users/ann) and /home/bob/x", "(/Users/…) and /home/…/x"),
            ("/home/ann", "/home/…"),
            (r"C:\Users\Pat O'Neil\x.exe: denied", r"C:\Users\…\x.exe: denied"),
            ("'/Users/ann' is there", "'/Users/…' is there"),
            ("'/Users/ann'", "'/Users/…'"),
            (
                r"C:\Program Files\Paddock Dyno Helper: é",
                r"C:\Program Files\Paddock Dyno Helper: é",
            ),
        ] {
            assert_eq!(for_the_os_log(text), noted);
        }
    }

    #[test]
    fn a_note_for_the_os_log_is_one_line_with_an_end() {
        assert_eq!(for_the_os_log("denied\r\nsecond\tline"), "denied  second line");
        assert_eq!(for_the_os_log(&"x".repeat(MAX_NOTE + 1)).chars().count(), MAX_NOTE);
        assert_eq!(for_the_os_log("/Users/ann\nx/y"), "/Users/… x/y");
    }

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

    /// A Windows PC as the helper leaves it: only administrators can change its folders. Nothing of it is real.
    fn windows_pc() -> (HelperPaths, FakePort) {
        let roots = WindowsRoots {
            program_files: PathBuf::from(r"C:\Program Files"),
            program_data: PathBuf::from(r"C:\ProgramData"),
            system_root: PathBuf::from(r"C:\Windows"),
        };
        let paths = HelperPaths::for_host(HelperHost::Windows, &roots);
        assert_eq!(paths.data_dir, Path::new(DATA));
        let mut pc = trust_fake::windows_machine(|_| trust_fake::locked());
        pc.put(ABOVE, trust_fake::locked()).put(DATA, trust_fake::locked());
        (paths, pc)
    }

    const ABOVE: &str = r"C:\ProgramData\Paddock Dyno";
    const DATA: &str = r"C:\ProgramData\Paddock Dyno\Helper";

    fn link() -> trust::Node {
        trust::Node {
            kind: FileKind::Symlink,
            ..trust_fake::locked()
        }
    }

    /// As everybody can make it in `C:\ProgramData`, with the rights that a folder gets there.
    fn made_by_a_user() -> trust::Node {
        let mut node = trust_fake::inherited_from_program_data();
        if let trust::Security::Windows(security) = &mut node.security {
            security.owner = "S-1-5-21-111-222-333-1001".into();
        }
        node
    }

    /// It belongs to the administrators, and everybody may still take away what is made in it.
    fn users_may_delete_in_it() -> trust::Node {
        let mut node = trust_fake::locked();
        if let trust::Security::Windows(security) = &mut node.security {
            let all = trust::Ace::allow(trust::SID_USERS, trust::right::DELETE_CHILD);
            security.dacl.get_or_insert_default().push(all);
        }
        node
    }

    #[test]
    fn only_a_data_folder_that_administrators_alone_can_change_is_removed() {
        for (place, node, says) in [
            (DATA, link(), "link"),
            (ABOVE, link(), "link"),
            (ABOVE, made_by_a_user(), ABOVE),
            (DATA, made_by_a_user(), DATA),
            (ABOVE, users_may_delete_in_it(), "FILE_DELETE_CHILD"),
        ] {
            let (paths, mut pc) = windows_pc();
            pc.put(place, node);
            let stopped = std::cell::Cell::new(false);
            let why = remove_data_folder_with(&paths, &|| stopped.set(true), &mut pc).unwrap_err();
            assert!(why.contains(says) && why.contains("was not removed"), "{why}");
            assert!(why.contains("delete it as an administrator"), "{why}");
            assert!(pc.calls.is_empty(), "{:?}", pc.calls);
            assert!(!stopped.get(), "the log goes on while nothing is removed");
        }
        // Only the question: a removal would go to the real folder of the PC that runs this test.
        let (paths, mut pc) = windows_pc();
        assert_eq!(is_our_folder(&paths, &mut pc), Ok(true));
    }

    #[test]
    fn a_data_folder_that_is_not_there_is_no_refusal() {
        for gone in [&[DATA][..], &[ABOVE, DATA]] {
            let (paths, mut pc) = windows_pc();
            for place in gone {
                let key = pc.key(place);
                pc.nodes.remove(&key);
            }
            let stopped = std::cell::Cell::new(false);
            let became = remove_data_folder_with(&paths, &|| stopped.set(true), &mut pc);
            assert_eq!(became, Ok(DataFolder::WasNotThere));
            assert!(!stopped.get());
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_folder_above_the_private_one_is_readable_by_everyone_so_a_standard_user_can_read_the_lifecycle_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = paddock_testkit::private_tempdir().unwrap();
        let mut paths = paths_in(dir.path());
        // The macOS layout: /Library/Application Support/Dyno/Helper (private) beside Dyno/helper-lifecycle.log (public).
        paths.data_dir = dir.path().join(HELPER.folder).join("Helper");
        paths.config = paths.data_dir.join("config.json");
        paths.lifecycle = Some(dir.path().join(HELPER.folder).join("helper-lifecycle.log"));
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
        remove_data_folder_with(&paths, &|| {}, &mut RealTrust).expect("a best-effort file never aborts the removal");
        assert!(!paths.data_dir.exists(), "the data folder and the audit log still went");
    }

    #[test]
    fn the_logs_folder_the_unit_made_goes_with_the_lifecycle_file_but_not_with_another_file() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let mut paths = paths_in(dir.path());
        let logs = dir.path().join("var-log").join("paddock-dyno-helper");
        std::fs::create_dir_all(&logs).unwrap();
        paths.lifecycle = Some(logs.join("lifecycle.log"));
        std::fs::write(logs.join("lifecycle.log"), "t=1 stopped pid=1 version=1\n").unwrap();
        remove_data_folder_with(&paths, &|| {}, &mut RealTrust).unwrap();
        assert!(!logs.exists(), "an empty paddock-dyno-helper logs folder is removed");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join("lifecycle.log"), "x").unwrap();
        std::fs::write(logs.join("someone-elses.log"), "keep").unwrap();
        remove_data_folder_with(&paths, &|| {}, &mut RealTrust).unwrap();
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
        remove_data_folder_with(&paths, &|| {}, &mut RealTrust).unwrap();
        assert!(!file.exists());
        // A missing file is fine (a second uninstall).
        remove_data_folder_with(&paths, &|| {}, &mut RealTrust).unwrap();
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
        for switch in [Switch::Leave, Switch::TurnOn] {
            assert!(install(HelperUser::Uid(1), switch, None).unwrap_err().contains("administrator"));
        }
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
            let note = remove_data_folder_with(&paths, &|| gate.quiesce(), &mut RealTrust).unwrap();
            stop.store(true, Ordering::SeqCst);
            worker.join().unwrap();
            assert_eq!(note, DataFolder::Removed, "round {round}");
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
        let note = remove_data_folder_with(&paths, &|| {}, &mut RealTrust);
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        let note = why(note);
        assert!(!note.contains("holds something"), "the folder is empty: {note}");
        assert!(
            note.contains("empty") && note.contains("os error"),
            "the real error is named: {note}"
        );
    }

    #[test]
    fn a_folder_that_cannot_be_listed_is_not_called_empty_and_an_empty_one_names_systemd() {
        // conformance: abs-path — a path of another system as text; nothing here asks this system about it
        let dir = Path::new("/var/lib/paddock-dyno-helper");
        let err = std::io::Error::from_raw_os_error(30);
        let unlisted = why_it_stays(dir, &err, Err(std::io::Error::from_raw_os_error(13)));
        assert!(
            unlisted.contains("could not be listed") && !unlisted.contains("empty"),
            "{unlisted}"
        );
        let empty = why_it_stays(dir, &err, Ok(0));
        assert!(empty.contains("systemd removes it after the stop"), "{empty}");
        assert!(why_it_stays(dir, &err, Ok(2)).contains("holds 2 item(s)"));
    }

    #[test]
    fn a_foreign_file_still_keeps_the_folder_in_place_with_the_log_quiesced() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let paths = paths_in(dir.path());
        std::fs::create_dir_all(&paths.data_dir).unwrap();
        std::fs::write(paths.data_dir.join("notes.txt"), b"someone else's").unwrap();
        why(remove_data_folder_with(&paths, &|| {}, &mut RealTrust));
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
        why(remove_data_folder(&paths));
        let left: Vec<_> = std::fs::read_dir(&paths.data_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, ["notes.txt"], "only what the helper wrote went: {left:?}");
        std::fs::remove_file(paths.data_dir.join("notes.txt")).unwrap();
        assert_eq!(remove_data_folder(&paths), Ok(DataFolder::Removed));
        assert!(!paths.data_dir.exists());
        assert_eq!(remove_data_folder(&paths), Ok(DataFolder::WasNotThere));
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
        assert!(remove_data_folder(&paths).is_err());
        assert!(elsewhere.join("config.json").exists());
    }

    #[test]
    fn the_empty_dyno_parent_folder_goes_with_the_data_but_never_something_in_it() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let mut paths = paths_in(dir.path());
        paths.data_dir = dir.path().join(HELPER.folder).join("Helper");
        std::fs::create_dir_all(&paths.data_dir).unwrap();
        std::fs::write(paths.data_dir.join("config.json"), b"x").unwrap();
        assert_eq!(remove_data_folder(&paths), Ok(DataFolder::Removed));
        assert!(!dir.path().join(HELPER.folder).exists(), "the empty parent went too");
        std::fs::create_dir_all(&paths.data_dir).unwrap();
        std::fs::write(dir.path().join(HELPER.folder).join("Other app"), b"y").unwrap();
        assert_eq!(remove_data_folder(&paths), Ok(DataFolder::Removed));
        assert!(
            dir.path().join(HELPER.folder).join("Other app").exists(),
            "what else lives there stays"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_stale_socket_and_its_empty_folder_are_removed_but_a_file_that_is_not_a_socket_is_not() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let mut paths = paths_in(dir.path());
        let run = dir.path().join("run").join("paddock-dyno-helper");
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
            &never,
            &|| (None, None),
            &mut |_, _, _| {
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
        let r = refresh_with(
            &|| Ok(()),
            &|| Ok(config("0.0.1")),
            &never,
            &|| (None, None),
            &mut |o, from, switch| {
                *seen.borrow_mut() = Some((o, from.to_string(), switch));
                Ok(Report::default())
            },
        );
        assert!(r.is_ok());
        assert_eq!(seen.into_inner(), Some((HelperUser::Uid(501), "0.0.1".to_string(), Switch::Leave)));
    }

    #[test]
    fn a_helper_of_this_version_but_another_build_is_refreshed_for_the_recorded_owner() {
        let seen = RefCell::new(None);
        let r = refresh_with(
            &|| Ok(()),
            &|| Ok(config(crate::VERSION)),
            &never,
            &|| (Some("aaaa".into()), Some("bbbb".into())),
            &mut |o, from, switch| {
                *seen.borrow_mut() = Some((o, from.to_string(), switch));
                Ok(Report::default())
            },
        );
        assert!(r.is_ok());
        assert_eq!(
            seen.into_inner(),
            Some((HelperUser::Uid(501), crate::VERSION.to_string(), Switch::Leave))
        );
        let installed = Cell::new(0);
        let same = refresh_with(
            &|| Ok(()),
            &|| Ok(config(crate::VERSION)),
            &never,
            &|| (Some("aaaa".into()), Some("aaaa".into())),
            &mut |_, _, _| {
                installed.set(installed.get() + 1);
                Ok(Report::default())
            },
        );
        assert!(same.is_ok() && installed.get() == 0, "the same build installs nothing");
    }

    /// Asked only when there is no configuration.
    fn never() -> Result<bool, String> {
        panic!("the service is not asked about")
    }

    /// The installer refreshes only a helper whose service is there, so "nothing to do" would read as done.
    #[test]
    fn a_service_without_its_configuration_is_not_told_as_refreshed() {
        for (registered, says) in [(Ok(true), "missing"), (Err("access denied".to_string()), "access denied")] {
            let missing = || Err(ConfigError::Missing("missing.".into()));
            let mut nothing = |_: HelperUser, _: &str, _: Switch| panic!("nobody knows for whom");
            let why = refresh_with(&|| Ok(()), &missing, &|| registered.clone(), &|| (None, None), &mut nothing).unwrap_err();
            assert!(matches!(why, RefreshError::NobodyRecorded(_)), "{why:?}");
            let text = why.to_string();
            assert!(text.contains(says) && text.contains("turn it off and on again"), "{text}");
        }
    }

    #[test]
    fn no_configuration_or_a_current_one_installs_nothing_and_a_damaged_one_is_reported() {
        let installed = Cell::new(0);
        let mut count = |_: HelperUser, _: &str, _: Switch| {
            installed.set(installed.get() + 1);
            Ok(Report::default())
        };
        assert!(refresh_with(
            &|| Ok(()),
            &|| Err(ConfigError::Missing("missing".into())),
            &|| Ok(false),
            &|| (None, None),
            &mut count
        )
        .is_ok());
        assert!(refresh_with(&|| Ok(()), &|| Ok(config(crate::VERSION)), &never, &|| (None, None), &mut count).is_ok());
        // Nobody knows what stands in a file that can't be read, so it doesn't count as no helper.
        for broken in [ConfigError::Invalid("damaged".into()), ConfigError::Unreadable("damaged".into())] {
            let broken = std::cell::RefCell::new(Some(broken));
            let load = || Err(broken.take().unwrap());
            let e = refresh_with(&|| Ok(()), &load, &never, &|| (None, None), &mut count)
                .unwrap_err()
                .to_string();
            assert!(e.contains("damaged") && e.contains("Settings"), "{e}");
        }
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
        let ok = install_sequence(&|| Ok("0.0.1".into()), &make, &mut write, &mut |configure| {
            configure()?;
            Ok(Report::default())
        });
        assert!(ok.is_ok());
        assert_eq!(*writes.borrow(), ["0.0.1".to_string(), crate::VERSION.to_string()]);
        // A failed install leaves the old version recorded, so the next update refreshes again.
        writes.borrow_mut().clear();
        let bad = install_sequence(&|| Ok("0.0.1".into()), &make, &mut write, &mut |configure| {
            configure()?;
            Err("locked".to_string())
        });
        assert_eq!(bad, Err("locked".to_string()));
        assert_eq!(*writes.borrow(), ["0.0.1".to_string()]);
        // A first install records its own version once.
        writes.borrow_mut().clear();
        install_sequence(&|| Ok(crate::VERSION.into()), &make, &mut write, &mut |configure| {
            configure()?;
            Ok(Report::default())
        })
        .unwrap();
        assert_eq!(*writes.borrow(), [crate::VERSION.to_string()]);
        // Refused before anything is touched, for example an update where no helper is installed: nothing is written.
        writes.borrow_mut().clear();
        let read = Cell::new(false);
        let recorded = || {
            read.set(true);
            Ok("0.0.1".to_string())
        };
        let refused = install_sequence(&recorded, &make, &mut write, &mut |_| Err("isn't installed".to_string()));
        assert!(refused.is_err() && writes.borrow().is_empty() && !read.get());
    }
}
