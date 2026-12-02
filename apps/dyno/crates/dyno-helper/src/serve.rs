//! Starting the daemon from the files `install` wrote: read the configuration and token (fail closed when either is
//! damaged), open the fixed endpoint and serve until stopped.
#![cfg_attr(
    not(test),
    deny(clippy::let_underscore_must_use, clippy::let_underscore_future, clippy::let_underscore_untyped)
)]

use crate::audit::AuditLog;
use crate::dispatch::{Dispatcher, Parts};
use crate::logfile::{self, EarlySink, HelperLog};
use crate::paths::HelperPaths;
use crate::policy::{self, HelperPolicy};
use crate::refusal::StartError;
use crate::server::Daemon;
use crate::{orphan, startup};
use dyno_core::btm::LoginItemsReader;
use dyno_core::helper::HelperHost;
use dyno_core::helper_wire::{HelperInfo, StartFailure, HELPER_API};
use dyno_core::network_traffic::TrafficCounter;
use dyno_core::ports::{PlatformError, ProcessTraffic};
use paddock_env::Os;
use paddock_ipc::endpoint::{Access, Listener};
use paddock_ipc::AccountLimits;
use paddock_jobs::time::SystemClock;
use paddock_service::privileged::RealFiles;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Per-program traffic where it needs the helper (Windows), nothing elsewhere.
struct HelperTraffic;

impl ProcessTraffic for HelperTraffic {
    #[cfg(windows)]
    fn counters(&self) -> Result<Vec<TrafficCounter>, PlatformError> {
        dyno_platform::windows::traffic::WinTraffic.counters()
    }

    #[cfg(not(windows))]
    fn counters(&self) -> Result<Vec<TrafficCounter>, PlatformError> {
        Err(PlatformError::Unsupported(
            "Traffic per program needs no helper on this system.".into(),
        ))
    }
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// The OS the helper runs on, in `paddock-service`'s words.
pub fn os_of(host: HelperHost) -> Os {
    match host {
        HelperHost::Windows => Os::Windows,
        HelperHost::Macos => Os::MacOs,
        HelperHost::Linux => Os::Linux,
    }
}

/// The lifecycle file (macOS and Linux; there is none on Windows, where a standard user can make the folder and the Event Log says the
/// same): `None` event reads how the last run ended, `Some` records one.
fn note(paths: &HelperPaths, event: Option<&str>) {
    let Some(path) = &paths.lifecycle else { return };
    note_to(path, event, REMOVED.load(Ordering::SeqCst));
}

/// Set when the helper removed itself (an Uninstall request, the orphan watch): its files are gone and must stay gone.
static REMOVED: AtomicBool = AtomicBool::new(false);

fn note_to(path: &Path, event: Option<&str>, removed: bool) {
    // After the helper removed itself its files are gone: a late `stopped` would bring the file (and, on Linux, its folder) back.
    if removed && event.is_some() {
        return;
    }
    match event {
        None => crate::lifecycle::log_previous_run(path),
        Some(event) => crate::lifecycle::record(path, event),
    }
}

/// Opens the system endpoint and serves until `stop` is set. Before that it checks, by the facts of the open objects, that the
/// program, the data folder and the configuration are protected (fail closed), reads the policy file (defaults and a note
/// when it is not usable), starts the helper's log and the orphan watch. The endpoint is bound as the first instance in a
/// folder only this account can change (a squatter's earlier pipe or socket is an error, not a hijack), and clients check the
/// same before they send anything.
///
/// # Errors
/// Why the helper will not start, with the kind of refusal (the service's exit code).
pub fn serve(paths: &HelperPaths, stop: Arc<AtomicBool>) -> Result<(), StartError> {
    serve_with(paths, stop, None)
}

/// [`serve`] that also hands the lines written before the data folder is verified to `early` (the service passes its OS log,
/// see `paddock_service::service_main`: it has no console, and the folder's file cannot be used yet).
///
/// # Errors
/// Why the helper will not start, with the kind of refusal (`service_main` writes it, once, to the OS log).
pub fn serve_with(paths: &HelperPaths, stop: Arc<AtomicBool>, early: Option<EarlySink>) -> Result<(), StartError> {
    // First of all, before the log, the lifecycle file or any folder is touched: the owner lock in the helper's own persistent private
    // data folder (never beside the socket, so no removal of the runtime folder frees a live owner's lock). A second helper stops
    // here and changes nothing the live one uses (rule 53), on Unix. The claim never repairs the folder: a loose one is refused as
    // `NotProtected`, because its mode is the evidence the protected-location checks below read.
    // Limit (review 3, finding 7; recorded, not closed): this claim and the lock protect against a helper that takes the lock. A
    // lock-less 1.1.0 helper that still runs is refused only by the connect probe in `bind_system`, which runs after `starting` is
    // written to the lifecycle file and the helper's log is opened, so "changes nothing the live one uses" holds against new helpers only. Windows takes no lock here: the first pipe instance made in
    // `start` is the lock, and `start` writes before it (the data root, the log, the policy watcher) as it always did, so on
    // Windows a second helper is not refused before it writes (review 2, finding 8; an administrator or SYSTEM only, and the
    // SCM serialises the service; not changed, because it cannot be run here).
    let owner = match claim_owner(paths) {
        Ok(owner) => owner,
        Err(e) => {
            let refusal = owner_refusal(&e, paths);
            if refusal.record {
                // No live owner is proven: the lifecycle file says why the helper is down, as for any other refusal.
                note(paths, Some(&format!("refused:{:?}", refusal.failure)));
            }
            return Err(StartError::new(refusal.failure, refusal.message));
        }
    };
    // Until the data folder is verified the log goes to standard error and no file in the folder is touched.
    let mut log = HelperLog::new(paths.log.clone()).deferred();
    if let Some(sink) = early.clone() {
        log = log.with_early_sink(sink);
    }
    let log_gate = log.install();
    log::info!(version = crate::VERSION, host = format!("{:?}", paths.host).as_str(); "Helper: starting");
    // The build id of this program is read now, not on the first `Build` request: the file may be replaced while the helper runs,
    // and the id must be the one of the program that is running (it is cached for the process).
    log::info!(build = dyno_platform::build_id::own_build_id().as_str(); "Helper: build");
    note(paths, None);
    note(paths, Some("starting"));
    let result = start(paths, stop, &log_gate, early, owner);
    match &result {
        Ok(()) => note(paths, Some("stopped")),
        Err(e) => note(paths, Some(&format!("refused:{:?}", e.failure))),
    }
    // A refusal is written once, by `service_main`, with its cause chain, code and next step.
    result
}

fn start(
    paths: &HelperPaths,
    stop: Arc<AtomicBool>,
    log_gate: &crate::logfile::LogGate,
    os_log: Option<EarlySink>,
    owner: paddock_ipc::endpoint::OwnerLock,
) -> Result<(), StartError> {
    let mut files = RealFiles;
    let trust = Arc::new(crate::protect::TrustGuard::system(paths.host, &paths.data_dir));
    lock_folders(&trust, paths).map_err(|m| StartError::new(StartFailure::NotProtected, m))?;
    let program = std::env::current_exe().unwrap_or_else(|_| paths.binary.clone());
    let pending = paths.config.with_extension("json.new");
    let checks = startup::verdicts(
        &mut files,
        &mut paddock_service::privileged::trust_real::RealTrust,
        &program,
        &paths.data_dir,
        &paths.config,
        &[
            ("the policy file", paths.policy.as_path()),
            ("the audit log", paths.audit.as_path()),
            ("the pending configuration", pending.as_path()),
        ],
    );
    for v in &checks {
        log::info!(what = v.what, protected = v.result.is_ok(), detail = v.result.as_ref().err().map_or("", String::as_str); "Helper: protected-location check");
    }
    startup::require_all(&checks).map_err(|m| StartError::new(StartFailure::NotProtected, m))?;
    // The data folder and what is in it are verified: the log may open its file there now.
    log_gate.arm();
    let config = startup::load_config(&mut files, &paths.config).map_err(|m| StartError::new(StartFailure::BadConfig, m))?;
    let loaded = policy::load(&mut files, &paths.policy);
    let audit = AuditLog::new(paths.audit.clone());
    // Stopped with the log before the data folder is removed, so no audited request writes after that.
    crate::logfile::register_gate(audit.gate());
    if let Some(note) = &loaded.note {
        log::info!(note = note.as_str(); "Helper: policy file");
        if loaded.policy == HelperPolicy::default() && note.contains("ignored") {
            if let Err(why) = audit.record(&dyno_core::helper_wire::AuditEntry {
                at: now(),
                peer: None,
                what: "The policy file was not used".into(),
                verdict: dyno_core::helper_wire::AuditVerdict::Refused,
                detail: note.chars().take(300).collect(),
            }) {
                log::error!(why = why.as_str(); "Helper: the audit log could not record that the policy file was not used");
            }
        }
    }
    let policy_in_force = Arc::new(Mutex::new(loaded.policy));
    let _policy_watch = watch_policy(paths, policy_in_force.clone());
    if let Some(dir) = &paths.endpoint_dir {
        // systemd creates it (RuntimeDirectory); elsewhere the daemon does, root's and closed to others.
        create_endpoint_dir(dir)
            .map_err(|e| StartError::new(StartFailure::Endpoint, format!("The helper cannot create {}: {e}", dir.display())))?;
    }
    let listener = Listener::bind_system(&paths.endpoint, &Access::system_for_all_users(), owner).map_err(|e| {
        StartError::new(
            StartFailure::Endpoint,
            format!("The helper cannot open its endpoint {}: {e}", paths.endpoint),
        )
    })?;
    log::info!(endpoint = paths.endpoint.as_str(), owner = config.owner.to_arg().as_str(), version = crate::VERSION; "Helper: serving");
    note(paths, Some("serving"));
    let remove = removal(paths.clone(), stop.clone(), "an Uninstall request from the app", os_log.clone());
    let orphan_remove = removal(paths.clone(), stop.clone(), "the app it serves has been gone for an hour", os_log);
    let _orphan = start_orphan_watch(config.app.clone(), orphan_remove);
    let log_path = paths.log.clone();
    let dispatcher = Arc::new(Dispatcher::new(Parts {
        info: HelperInfo {
            version: crate::VERSION.to_string(),
            api: HELPER_API,
            host: paths.host,
            agent_exe: String::new(),
        },
        traffic: Box::new(HelperTraffic),
        audit,
        clock: Box::new(now),
        login_items: login_items_reader(),
        holders: crate::tools::holder_source(paths.host),
        extras: crate::tools::extras_reader(paths.host),
        counters: crate::tools::counter_reader(paths.host),
        memory: Box::new(dyno_platform::helper_counters::SystemMemory),
        processes: crate::tools::process_sweeper(paths.host),
        smart: crate::tools::smart_reader(paths.host, &paths.data_dir.join("tools"), Arc::new(SystemClock), trust.clone()),
        tools: crate::tools::installer(paths.host, &paths.data_dir, Arc::new(SystemClock), trust),
        firewall: crate::tools::firewall_reader(paths.host, Arc::new(SystemClock)),
        wakes: crate::tools::wake_scheduler(paths.host),
        wol: crate::tools::wol_reader(paths.host),
        log_tail: Box::new(move |n| logfile::tail(&log_path, n)),
        on_uninstall: Box::new(move || remove()),
    }));
    Daemon {
        listener,
        owner: config.owner,
        admin_rule: crate::sys::admin_rule(),
        limits: AccountLimits::new(Arc::new(SystemClock)),
        dispatcher,
        policy: policy_in_force,
        stop,
    }
    .run()
    .map_err(|m| StartError::new(StartFailure::Other, m))
}

/// The owner lock of this helper: `helper.lock` in its data folder (Unix). On Windows nothing is taken (the first instance of the
/// pipe is the lock).
fn claim_owner(paths: &HelperPaths) -> Result<paddock_ipc::endpoint::OwnerLock, paddock_ipc::endpoint::OwnerError> {
    paddock_ipc::endpoint::claim_owner(paths.owner_lock.as_deref().unwrap_or(Path::new("")))
}

/// How a refused claim ends the start.
#[derive(Debug, PartialEq, Eq)]
struct OwnerRefusal {
    /// The kind of refusal (the service's exit code).
    failure: StartFailure,
    /// Whether the lifecycle file records it. Not for a held lock: a live helper owns that file and its last line must stay its own.
    record: bool,
    message: String,
}

/// Maps a refused claim: a held lock is a live owner (`Endpoint`, nothing written); every other refusal proves no live owner and is
/// a folder or file that is not protected (`NotProtected`, "Repair puts it right"), recorded like any other refusal.
fn owner_refusal(e: &paddock_ipc::endpoint::OwnerError, paths: &HelperPaths) -> OwnerRefusal {
    use paddock_ipc::endpoint::OwnerError;
    match e {
        OwnerError::Held { lock } => OwnerRefusal {
            failure: StartFailure::Endpoint,
            record: false,
            message: format!(
                "A Dyno helper is already running (it holds {}) and was not touched. To replace it, stop it first (`launchctl bootout system/<label>` or `systemctl stop dyno-helper`)",
                lock.display()
            ),
        },
        OwnerError::Unsupported { .. } | OwnerError::Refused(_) => OwnerRefusal {
            failure: StartFailure::NotProtected,
            record: true,
            message: format!(
                "The helper will not start: {e}. Repair puts it right; otherwise fix the folder {} (root's, not writable by others)",
                paths.data_dir.display()
            ),
        },
    }
}

/// Windows: the data root (which holds `config.json`) must be protected before it is read, or the helper does not start (a
/// folder a user made is left for Repair to remove); `tools` and `staging` are locked, and emptied if a user made them.
/// Failing to lock those two only disables installing and running tools (they are checked again before every use).
fn lock_folders(trust: &crate::protect::TrustGuard, paths: &HelperPaths) -> Result<(), String> {
    use crate::protect::OnUntrusted;
    if paths.host != dyno_core::helper::HelperHost::Windows {
        return Ok(());
    }
    trust
        .ensure_root(&paths.data_dir, OnUntrusted::Refuse)
        .map_err(|e| format!("The helper will not start: {e}"))?;
    for sub in ["tools", "staging"] {
        if let Err(e) = trust.ensure_root(&paths.data_dir.join(sub), OnUntrusted::Purge) {
            log::error!(Folder = sub, Error = e.to_string().as_str(); "Helper: a folder could not be locked; tools stay off until Repair");
        }
    }
    Ok(())
}

/// Runs the self-removal with `removed` raised first: the last step of the real removal (`systemctl disable --now`, `launchctl bootout`)
/// sends this process SIGTERM, so a `stopped` note can be written before this function would have raised it. A removal that fails left
/// the helper's files, so the flag goes down again.
fn remove_self_with<T>(removed: &AtomicBool, uninstall: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    removed.store(true, Ordering::SeqCst);
    let result = uninstall();
    if result.is_err() {
        removed.store(false, Ordering::SeqCst);
    }
    result
}

/// Removes the helper after a moment (the caller of `Uninstall` gets its answer first; the removal ends with the stop of this
/// very job).
fn removal(paths: HelperPaths, stop: Arc<AtomicBool>, why: &'static str, os_log: Option<EarlySink>) -> Arc<dyn Fn() + Send + Sync> {
    Arc::new(move || {
        // The log is stopped before the data folder is removed, so the reason is said first, to the log and to the OS log.
        log::warn!(why = why; "Helper: removing itself: {why}");
        if let Some(sink) = &os_log {
            sink(
                log::Level::Warn,
                &format!("The Dyno helper is removing itself and its service: {why}."),
            );
        }
        let (paths, stop) = (paths.clone(), stop.clone());
        let spawned = std::thread::Builder::new().name("helper-remove".into()).spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(500));
            if let Err(e) = remove_self_with(&REMOVED, || crate::setup::uninstall_self(os_of(paths.host))) {
                log::error!(error = e.as_str(); "Helper: removing itself failed");
            }
            stop.store(true, Ordering::SeqCst);
        });
        if let Err(e) = spawned {
            log::error!(error = e.to_string().as_str(); "Helper: the removal thread could not be started; the helper stays");
        }
    })
}

#[cfg(target_os = "macos")]
fn login_items_reader() -> Box<dyn LoginItemsReader> {
    Box::new(dyno_platform::btm_reader::SfltoolReader::new(
        Box::new(dyno_platform::runner::SystemRunner),
        Arc::new(SystemClock),
    ))
}

/// Login items exist on macOS only; elsewhere the request says so.
#[cfg(not(target_os = "macos"))]
fn login_items_reader() -> Box<dyn LoginItemsReader> {
    struct NoLoginItems;
    impl LoginItemsReader for NoLoginItems {
        fn read(&self, _uid: u32) -> Result<dyno_core::btm::LoginItemsReply, PlatformError> {
            Err(PlatformError::Unsupported("Login items are a macOS reading.".into()))
        }
    }
    Box::new(NoLoginItems)
}

/// Reloads the policy when the policy file's folder changes. A watcher that cannot start leaves the policy read at start.
fn watch_policy(paths: &HelperPaths, policy: Arc<Mutex<HelperPolicy>>) -> Option<paddock_watch::WatchHandle> {
    let (path, parent) = (paths.policy.clone(), paths.policy.parent()?.to_path_buf());
    let debouncer = Arc::new(paddock_watch::Debouncer::new(
        Arc::new(SystemClock),
        std::time::Duration::from_millis(500),
        std::time::Duration::from_secs(5),
    ));
    paddock_watch::spawn(debouncer, &paddock_watch::NotifySource, &parent, false, move || {
        let loaded = policy::load(&mut RealFiles, &path);
        if let Some(note) = &loaded.note {
            log::info!(note = note.as_str(); "Helper: policy file reloaded");
        }
        *policy.lock().unwrap_or_else(|p| p.into_inner()) = loaded.policy;
    })
    .map_err(|e| log::warn!(error = e.to_string().as_str(); "Helper: the policy file is read at start only"))
    .ok()
}

/// Starts the orphan watch over the app's location, when the install recorded one.
fn start_orphan_watch(app: Option<std::path::PathBuf>, remove: Arc<dyn Fn() + Send + Sync>) -> Option<orphan::Watch> {
    let watch = orphan::Watch::new(app?, |p| p.exists(), Arc::new(SystemClock), orphan::GRACE, move || remove());
    watch.check();
    if let Err(e) = watch.watch_parent(&paddock_watch::NotifySource) {
        log::warn!(error = e.to_string().as_str(); "Helper: the app's folder is checked at start only");
    }
    Some(watch)
}

#[cfg(unix)]
fn create_endpoint_dir(dir: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().recursive(true).mode(0o755).create(dir)
}

#[cfg(not(unix))]
fn create_endpoint_dir(dir: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;

    #[test]
    fn the_removed_flag_is_up_before_the_removal_can_stop_the_process_and_down_again_when_it_fails() {
        let flag = AtomicBool::new(false);
        let mut during = None;
        let done = remove_self_with(&flag, || {
            // The last step of the real removal (systemctl disable --now, launchctl bootout) sends this process SIGTERM: whatever
            // runs next, `stopped` included, must already see the flag.
            during = Some(flag.load(Ordering::SeqCst));
            Ok(())
        });
        assert!(done.is_ok());
        assert_eq!(during, Some(true), "the flag was not set while the removal ran");
        assert!(flag.load(Ordering::SeqCst));
        let failed = remove_self_with(&flag, || Err::<(), _>("the service manager refused".to_string()));
        assert!(failed.is_err());
        assert!(
            !flag.load(Ordering::SeqCst),
            "a removal that failed leaves the helper's files, so the stop note may be written"
        );
    }

    #[test]
    fn nothing_is_written_after_the_helper_removed_itself() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let file = dir.path().join("lifecycle.log");
        // The self-uninstall removed the file; the `stopped` note that follows serve's return must not bring it back.
        note_to(&file, Some("stopped"), true);
        assert!(!file.exists(), "the removed lifecycle file was recreated by the stop note");
    }
}

#[cfg(all(test, unix))]
mod owner_tests {
    use super::*;
    use dyno_core::helper::HelperHost;
    use dyno_core::helper_paths::{HelperPaths, WindowsRoots};
    use paddock_ipc::endpoint::{Guard, OwnerError};
    use std::path::PathBuf;

    /// Paths of a helper that lives entirely in `dir` (never the machine's real folders, ER-14): the data folder `data` (not yet
    /// made), the lifecycle file in `life` (made, so a write of it would show) and the socket in `run` (not made).
    fn paths_in(dir: &Path) -> HelperPaths {
        let mut paths = HelperPaths::for_host(
            HelperHost::Linux,
            &WindowsRoots {
                program_files: PathBuf::new(),
                program_data: PathBuf::new(),
                system_root: PathBuf::new(),
            },
        );
        paths.data_dir = dir.join("data");
        paths.config = paths.data_dir.join("config.json");
        paths.log = paths.data_dir.join("helper.log");
        paths.owner_lock = Some(paths.data_dir.join("helper.lock"));
        let lifecycle = dir.join("life").join("lifecycle.log");
        std::fs::create_dir_all(lifecycle.parent().unwrap()).unwrap();
        paths.lifecycle = Some(lifecycle);
        let run = dir.join("run");
        paths.endpoint = run.join("helper.sock").to_string_lossy().into_owned();
        paths.endpoint_dir = Some(run);
        paths
    }

    fn serve_once(paths: &HelperPaths) -> StartError {
        serve_with(paths, Arc::new(AtomicBool::new(false)), None).expect_err("the helper was served")
    }

    /// A second helper on a data folder whose owner lock is held stops before it writes anything: no lifecycle file, no log, no
    /// socket (rule 53). The live owner's socket is still there, the same file, and still answers (review 2, finding 3: a refused
    /// start must not take the live owner's endpoint away). It is refused by the lock alone: no probe runs, because the socket is
    /// the live one's own and the lock is checked first.
    #[test]
    fn a_second_helper_is_refused_by_the_lock_and_the_live_owners_socket_is_untouched() {
        use std::os::unix::fs::MetadataExt;
        let dir = paddock_testkit::private_tempdir().unwrap();
        let paths = paths_in(dir.path());
        std::fs::create_dir_all(&paths.data_dir).unwrap();
        let run = paths.endpoint_dir.clone().unwrap();
        std::fs::create_dir_all(&run).unwrap();
        let held = claim_owner(&paths).unwrap();
        let live = std::os::unix::net::UnixListener::bind(&paths.endpoint).unwrap();
        let inode = std::fs::symlink_metadata(&paths.endpoint).unwrap().ino();
        let before = std::fs::read_dir(dir.path()).unwrap().count();
        let e = serve_once(&paths);
        assert_eq!(e.failure, StartFailure::Endpoint, "{}", e.message);
        assert!(
            e.message.contains("already running") && e.message.contains("stop it first"),
            "{}",
            e.message
        );
        let lifecycle = paths.lifecycle.clone().unwrap();
        assert!(
            !lifecycle.exists(),
            "the lifecycle file was written: a live owner's last line must stay its own"
        );
        assert!(!paths.log.exists(), "a refused helper wrote its log");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), before);
        assert_eq!(
            std::fs::symlink_metadata(&paths.endpoint).unwrap().ino(),
            inode,
            "the live owner's socket was replaced"
        );
        assert!(
            std::os::unix::net::UnixStream::connect(&paths.endpoint).is_ok(),
            "the live owner's socket is gone or dead"
        );
        drop(live);
        drop(held);
    }

    /// The typed answer is `Held` (nothing else), and the mapping gives the endpoint kind without a record.
    #[test]
    fn a_held_lock_is_held_and_only_held() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let paths = paths_in(dir.path());
        std::fs::create_dir_all(&paths.data_dir).unwrap();
        let _held = claim_owner(&paths).unwrap();
        let e = claim_owner(&paths).expect_err("a held lock was claimed twice");
        assert!(matches!(e, OwnerError::Held { .. }), "{e:?}");
        let r = owner_refusal(&e, &paths);
        assert_eq!((r.failure, r.record), (StartFailure::Endpoint, false));
    }

    /// Review 2, finding 7: a missing data folder and a link used to be `NotProtected` ("Repair puts it right") and the lifecycle
    /// file said why; they must not read as a live owner (`Endpoint`) nor lose the note. Each refusal is its own guard.
    #[test]
    fn a_missing_or_linked_data_folder_is_not_protected_recorded_and_never_a_live_owner() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let paths = paths_in(dir.path());
        // Missing folder: the folder guard.
        let e = claim_owner(&paths).expect_err("a missing folder was claimed");
        assert!(matches!(&e, OwnerError::Refused(r) if r.guard == Guard::FolderMissing), "{e:?}");
        let lifecycle = paths.lifecycle.clone().unwrap();
        let refused = serve_once(&paths);
        assert_eq!(refused.failure, StartFailure::NotProtected, "{}", refused.message);
        assert!(
            std::fs::read_to_string(&lifecycle).unwrap().contains("refused:NotProtected"),
            "the refusal was not recorded"
        );
        assert!(
            !paths.data_dir.exists() && !paths.log.exists(),
            "a refused helper made its data folder"
        );
        // A link as the data folder: the folder-link guard, not the same words.
        let real = dir.path().join("real");
        std::fs::create_dir_all(&real).unwrap();
        std::os::unix::fs::symlink(&real, &paths.data_dir).unwrap();
        let e = claim_owner(&paths).expect_err("a linked folder was claimed");
        assert!(matches!(&e, OwnerError::Refused(r) if r.guard == Guard::FolderLink), "{e:?}");
        assert!(!real.join("helper.lock").exists(), "a lock was made through the link");
        assert_eq!(serve_once(&paths).failure, StartFailure::NotProtected);
        // A lock file that is a link: the file-link guard.
        std::fs::remove_file(&paths.data_dir).unwrap();
        std::fs::create_dir_all(&paths.data_dir).unwrap();
        std::os::unix::fs::symlink(real.join("elsewhere"), paths.owner_lock.as_ref().unwrap()).unwrap();
        let e = claim_owner(&paths).expect_err("a linked lock file was claimed");
        assert!(matches!(&e, OwnerError::Refused(r) if r.guard == Guard::FileLink), "{e:?}");
        assert_eq!(owner_refusal(&e, &paths).failure, StartFailure::NotProtected);
    }

    /// Review 3, finding 1: a data folder that others can write to is NOT repaired by the claim. On main a loose root folder was
    /// `NotProtected` because its mode was the only evidence that what is in it can be trusted (a file planted while it was loose);
    /// a claim that tightened it first made that check pass. The start is refused as `NotProtected` and recorded, and the folder, its
    /// contents and the lock file are exactly as they were.
    #[test]
    fn a_loose_data_folder_is_refused_not_repaired_and_left_as_it_was() {
        use std::os::unix::fs::PermissionsExt;
        let dir = paddock_testkit::private_tempdir().unwrap();
        let paths = paths_in(dir.path());
        std::fs::create_dir_all(&paths.data_dir).unwrap();
        std::fs::set_permissions(&paths.data_dir, std::fs::Permissions::from_mode(0o775)).unwrap();
        let planted = paths.data_dir.join("planted");
        std::fs::write(&planted, b"x").unwrap();
        let e = claim_owner(&paths).expect_err("a loose folder was claimed");
        assert!(matches!(&e, OwnerError::Refused(r) if r.guard == Guard::FolderMode), "{e:?}");
        let refused = serve_once(&paths);
        assert_eq!(refused.failure, StartFailure::NotProtected, "{}", refused.message);
        assert!(
            std::fs::read_to_string(paths.lifecycle.as_ref().unwrap())
                .unwrap()
                .contains("refused:NotProtected"),
            "the refusal was not recorded"
        );
        assert_eq!(
            std::fs::metadata(&paths.data_dir).unwrap().permissions().mode() & 0o777,
            0o775,
            "the folder was repaired"
        );
        assert!(
            planted.exists() && !paths.owner_lock.as_ref().unwrap().exists(),
            "the refused start changed the folder"
        );
        assert!(!paths.log.exists(), "a refused helper wrote its log");
    }
}
