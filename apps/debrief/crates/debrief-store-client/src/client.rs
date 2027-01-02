//! The app side: [`StoreWorker`] starts and supervises the worker process (`debrief_ipc` frames, ADR 0017: lazy
//! start, restart with backoff, quarantine after repeated crashes, killed with Debrief, a memory cap, its own child
//! log), and [`RemoteStore`] implements the store ports for one store folder over it. It holds no events: every
//! reply is a page, a summary or an aggregate, and a scan streams batches with credits.
//!
//! A crashed worker is restarted by the next call, which reopens the store (the database is durable); the
//! call that saw the crash fails with a retryable [`StoreError::Engine`], and an import that was running is
//! reported as failed. Analyses and the query language are cancellable: a cancelled [`QueryControl`] cancels
//! the call, and the worker interrupts the running statement.

use crate::protocol::{
    self, Changed, ExportProject, Handle, Limits, OpenProject, OpenStore, OpenedProject, Paths, Session, Source, StoreOp, StoreRequest,
    ThirdPartyPlugin, WorkerStatus,
};
use debrief_core::analysis::{Anomaly, Comparison, FieldStats, LastWords, RequestSpan};
use debrief_core::api::{
    ChartData, ChartRequest, CompareRequest, CompletionRequest, ContextRequest, CorrelateRequest, ExportRequest, ExportResult,
    ExtractPreview, ExtractPreviewRequest, Facet, FacetRequest, FieldStatsRequest, Finding, MomentRequest, MomentSummary, ParsePreview,
    ParsePreviewRequest, QueryRequest, RequestsRequest, SourceContext, TraceRequest, WorkspaceState,
};
use debrief_core::batch::{EventBatch, EventId, SourceId};
use debrief_core::exceptions::ExceptionGroup;
use debrief_core::package::ProjectManifest;
use debrief_core::patterns::Pattern;
use debrief_core::ports::{
    Analysis, AnalysisRun, BarsReply, BarsRequest, Bounded, Console, DiagnosticRow, Diagnostics, EventsReply, EventsRequest, Filter,
    FixEvaluation, ImportSession, IndexStatus, Ingest, Inspect, LanesReply, LanesRequest, Maintain, MaintenanceAction, MaintenanceReport,
    OpenedFiles, PageQuery, PageReply, Positions, Profiles, Projects, Query, QuickFix, Search, SearchRequest, SegmentRow, SegmentsRequest,
    SqlExportRequest, SqlExportResult, SqlIdsRequest, SqlPageRequest, SqlRequest, SqlResult, SqlRow, SqlSchema, StoreError, StoreFields,
    StoreIndex, StoreMemory, StoreOverview, StoreResult, SummaryReply, TracesReply,
};
use debrief_core::ql::{Completion, QlError, QlResult, QueryControl};
use debrief_core::spans::infer::{SpanEvaluation, SpanProposal, SpanRuleCheck, SpanRuleRequest};
use debrief_core::spans::{RunsReply, RunsRequest};
use debrief_core::workspace::ProgressSnapshot;
use debrief_core::Profile;
use debrief_ipc::child_log::{ChildKind, ChildLogSpec};
use debrief_ipc::launch::{launch_until, Child, ChildSpec};
use debrief_ipc::peer::{NoCalls, PeerOptions};
use debrief_ipc::process::SpawnSpec;
use debrief_ipc::sandbox::SandboxSpec;
use debrief_ipc::supervisor::{ChildStatus, Supervisor, SupervisorConfig};
use debrief_ipc::waiting::{self, Caller, NoAnswer, Patience, Working};
use debrief_ipc::{IpcError, Json};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::collections::HashMap;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};
use std::time::Duration;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// When the worker no longer works. It waits for its plugins by the same rule, so it gets the time to end one that stands still and to go
/// on. How much processor time it used says nothing: a statement computes on every processor, in memory, for as long as it takes, and a
/// Cancel ends it. Each of its calls has threads that look for a Cancel and for progress, so a little processor time is no sign of work.
pub fn worker_patience() -> Patience {
    let plugin = Patience::default();
    Patience {
        stall: plugin.stall * 2,
        spin: Duration::MAX,
        ticks: true,
        ..plugin
    }
}

/// How often a call looks whether it was cancelled.
const POLL: Duration = Duration::from_millis(50);

/// Memory cap of the worker process by default: well above the import budget (768 MB), so only a runaway is stopped
/// (the job object kills the process; the supervisor restarts it). Analyses of 10M events peak near 1 GB.
pub const DEFAULT_MEMORY_CAP: u64 = 2 << 30;

/// How to start the worker.
#[derive(Clone)]
pub struct WorkerConfig {
    pub exe: PathBuf,
    /// Hard memory cap of the process (job object on Windows, address-space limit on Unix), bytes; `None` for none.
    pub memory_cap: Option<u64>,
    /// Restart policy (crash window, backoff, quarantine).
    pub supervisor: SupervisorConfig,
    /// The folder holding libduckdb when it is not next to the worker (put first on the worker's library path).
    pub lib_dir: Option<PathBuf>,
    /// Plugins the user turned off: their importers are not installed in the worker.
    pub disabled_plugins: Vec<String>,
    /// Write the worker's standard error to its child log (the app; tests leave it off).
    pub child_log: bool,
    /// Safe mode: the worker starts no plugin.
    pub safe_mode: bool,
    /// Installed third-party plugins the worker starts for their importers (ADR 0027; ignored in safe mode).
    pub third_party: Vec<ThirdPartyPlugin>,
    /// Where libduckdb is looked for before the worker starts (`None`: `lib_dir`, the worker's folder and the
    /// library path), so a missing library is a clear message instead of a failing process.
    pub library_dirs: Option<Vec<PathBuf>>,
    /// How the worker uses memory (the Low memory mode setting); applies when the worker starts.
    pub memory_mode: protocol::MemoryMode,
    /// The worker's knobs (Settings ▸ Performance); applies when the worker starts.
    pub tuning: protocol::StoreTuning,
    /// Hears what the host's memory watcher sees of the worker (the warning at 80% of the cap, the stop, the peak).
    pub memory_listener: Option<debrief_ipc::memory_watch::MemoryListener>,
    /// Where the worker notes its unfinished exports; it removes at its start what an earlier one left. `None`: it exports nothing.
    pub part_notes: Option<PathBuf>,
    /// Extra environment for the worker (and the plugin processes it starts). Tests that kill a worker on purpose point
    /// `TMPDIR` at a folder they own, since a killed host cannot remove the private folders it made.
    pub env: Vec<(String, String)>,
    /// How long a worker that starts may do nothing ([`debrief_ipc::process::DEFAULT_CONNECT_WINDOW`]; an exit ends the
    /// wait at once). Tests that start a freshly built worker use [`WorkerConfig::for_tests`].
    pub connect_window: Duration,
    /// When a call is given up because the worker no longer works. Only tests set other times.
    #[doc(hidden)]
    pub patience: Patience,
}

impl WorkerConfig {
    /// The configuration of a test that starts a worker it just built: it waits until the worker connects or exits
    /// ([`debrief_ipc::process::UNTIL_CONNECTED`], ADR 0071), never on a fixed window, since the first run of a fresh binary on
    /// macOS is held by the OS for far longer than the product's window (CI 7919 and 7925). The test runner's slow-timeout is
    /// the only hang guard. Tests that examine the window itself keep [`WorkerConfig::new`] and set their own.
    #[cfg(any(test, feature = "test-support"))]
    pub fn for_tests(exe: impl Into<PathBuf>) -> WorkerConfig {
        WorkerConfig {
            connect_window: debrief_ipc::process::UNTIL_CONNECTED,
            ..WorkerConfig::new(exe, None)
        }
    }

    /// `part_notes`: see [`WorkerConfig::part_notes`].
    pub fn new(exe: impl Into<PathBuf>, part_notes: Option<PathBuf>) -> WorkerConfig {
        WorkerConfig {
            connect_window: debrief_ipc::process::DEFAULT_CONNECT_WINDOW,
            patience: worker_patience(),
            exe: exe.into(),
            memory_cap: Some(DEFAULT_MEMORY_CAP),
            supervisor: SupervisorConfig::new("the store worker"),
            lib_dir: None,
            disabled_plugins: Vec::new(),
            child_log: false,
            safe_mode: false,
            third_party: Vec::new(),
            library_dirs: None,
            memory_mode: protocol::MemoryMode::Normal,
            tuning: protocol::StoreTuning::default(),
            memory_listener: None,
            part_notes,
            env: Vec::new(),
        }
    }
}

/// What the worker is started with that can change while Debrief runs (Settings ▸ Performance): read at every start, so
/// a changed value reaches the worker's next start (after a crash, a cap stop or [`StoreWorker::reset`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerLaunch {
    pub memory_cap: Option<u64>,
    pub memory_mode: protocol::MemoryMode,
    pub tuning: protocol::StoreTuning,
}

impl WorkerLaunch {
    fn args(&self) -> Vec<String> {
        let mut args = self.memory_mode.args();
        args.extend(self.tuning.args());
        args
    }
}

/// The environment variable a platform searches for shared libraries, and its separator.
fn library_path_var() -> (&'static str, char) {
    if cfg!(windows) {
        ("PATH", ';')
    } else if cfg!(target_os = "macos") {
        ("DYLD_LIBRARY_PATH", ':')
    } else {
        ("LD_LIBRARY_PATH", ':')
    }
}

/// The worker's library path: `lib_dir` first, then what Debrief itself searches (so a development build finds the
/// libduckdb of `fetch-libduckdb.sh` that is on Debrief's own path).
pub fn library_path_env(lib_dir: Option<&Path>) -> Option<(String, String)> {
    let (var, sep) = library_path_var();
    let inherited = std::env::var(var).ok().filter(|v| !v.is_empty());
    let value = match (lib_dir, inherited) {
        (Some(d), Some(rest)) => format!("{}{sep}{rest}", d.display()),
        (Some(d), None) => d.display().to_string(),
        (None, Some(rest)) => rest,
        (None, None) => return None,
    };
    Some((var.to_string(), value))
}

/// The file name of libduckdb on this platform.
pub fn libduckdb_file() -> &'static str {
    if cfg!(windows) {
        "duckdb.dll"
    } else if cfg!(target_os = "macos") {
        "libduckdb.dylib"
    } else {
        "libduckdb.so"
    }
}

/// The first of `dirs` that holds `file`.
pub fn find_library(file: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    dirs.iter().map(|d| d.join(file)).find(|p| p.is_file())
}

/// The loader's library path variables: on macOS also `DYLD_FALLBACK_LIBRARY_PATH`, where cargo and nextest put
/// the native library folders of a development build (a system shell drops `DYLD_LIBRARY_PATH`, SIP).
fn library_path_vars() -> &'static [&'static str] {
    if cfg!(windows) {
        &["PATH"]
    } else if cfg!(target_os = "macos") {
        &["DYLD_LIBRARY_PATH", "DYLD_FALLBACK_LIBRARY_PATH"]
    } else {
        &["LD_LIBRARY_PATH"]
    }
}

/// Where the worker's loader looks for libduckdb: the bundled folder, the worker's folder, the library path.
fn library_search(cfg: &WorkerConfig) -> Vec<PathBuf> {
    library_search_in(cfg, &|k| std::env::var_os(k))
}

fn library_search_in(cfg: &WorkerConfig, env: &dyn Fn(&str) -> Option<std::ffi::OsString>) -> Vec<PathBuf> {
    if let Some(dirs) = &cfg.library_dirs {
        return dirs.clone();
    }
    let mut dirs: Vec<PathBuf> = cfg.lib_dir.iter().cloned().collect();
    dirs.extend(cfg.exe.parent().map(Path::to_path_buf));
    for var in library_path_vars() {
        if let Some(path) = env(var) {
            dirs.extend(std::env::split_paths(&path));
        }
    }
    if cfg!(target_os = "linux") {
        dirs.extend(
            [
                "/usr/lib",
                "/usr/local/lib",
                "/usr/lib/x86_64-linux-gnu",
                "/usr/lib/aarch64-linux-gnu",
            ]
            .map(PathBuf::from),
        );
    }
    dirs
}

/// The folder the worker must be told about because its loader would not look there by itself: libduckdb was found
/// only on a fallback path of this process (a development build), not in the bundled folder or next to the worker.
fn extra_library_dir(cfg: &WorkerConfig, found: &Path, child_env: &[(String, String)]) -> Option<PathBuf> {
    let dir = found.parent()?;
    let known = cfg.lib_dir.as_deref() == Some(dir) || cfg.exe.parent() == Some(dir);
    let (var, _) = library_path_var();
    let given = child_env
        .iter()
        .any(|(k, v)| k == var && std::env::split_paths(v).any(|p| p == dir));
    (!known && !given).then(|| dir.to_path_buf())
}

/// One live worker process and the stores opened in it.
pub struct Conn {
    child: Child,
    /// Store folder -> handle in this process.
    handles: Mutex<HashMap<PathBuf, u64>>,
    patience: Patience,
}

impl debrief_ipc::supervisor::Connection for Conn {
    fn pid(&self) -> Option<u32> {
        Some(self.child.pid())
    }
    fn kill(&self) {
        self.child.stop();
    }
}

struct Inner {
    sup: Supervisor<Conn>,
    disabled: Vec<String>,
    safe_mode: bool,
    /// The installed third-party plugins now (sent with every open, so a restarted worker has them too).
    third_party: Mutex<Vec<ThirdPartyPlugin>>,
    /// Why the worker cannot start (its database library is missing).
    unavailable: Option<String>,
    /// What the worker's next start uses.
    launch: Arc<Mutex<WorkerLaunch>>,
}

/// Variables Windows needs to create a third-party plugin's AppContainer (they name the profile folders, not
/// secrets); the worker starts those plugins itself.
const CONTAINER_ENV: &[&str] = &["USERPROFILE", "LOCALAPPDATA", "APPDATA"];

/// The supervised worker process. Cheap to clone.
#[derive(Clone)]
pub struct StoreWorker {
    inner: Arc<Inner>,
}

impl StoreWorker {
    /// Prepares the worker; it starts on the first call.
    pub fn new(cfg: WorkerConfig) -> StoreResult<StoreWorker> {
        debrief_core::limits::register();
        let mut spawn = SpawnSpec::new(cfg.exe.clone(), "the store worker");
        spawn.endpoint_prefix = debrief_ipc::endpoint::prefix::STORE.into();
        spawn.connect_window = cfg.connect_window;
        // Imports and queries run at normal priority: they are what the user waits for.
        spawn.below_normal_priority = false;
        spawn.memory_listener = cfg.memory_listener.clone();
        if let Some(kv) = library_path_env(cfg.lib_dir.as_deref()) {
            spawn.env.push(kv);
        }
        spawn.env.extend(cfg.env.iter().cloned());
        if cfg!(windows) {
            spawn.env.extend(
                CONTAINER_ENV
                    .iter()
                    .filter_map(|k| std::env::var(k).ok().map(|v| (k.to_string(), v))),
            );
        }
        let found = find_library(libduckdb_file(), &library_search(&cfg));
        if let Some(dir) = found.as_deref().and_then(|f| extra_library_dir(&cfg, f, &spawn.env)) {
            let (var, sep) = library_path_var();
            match spawn.env.iter_mut().find(|(k, _)| k == var) {
                Some((_, v)) => *v = format!("{}{sep}{v}", dir.display()),
                None => spawn.env.push((var.to_string(), dir.display().to_string())),
            }
        }
        let unavailable = found.is_none().then(|| {
            format!(
                "the store worker cannot start: its database library ({}) was not found next to it",
                libduckdb_file()
            )
        });
        let mut sup_cfg = cfg.supervisor.clone();
        if cfg.child_log {
            let log = ChildLogSpec::new("store-worker", ChildKind::StoreWorker).with_version(env!("CARGO_PKG_VERSION"));
            spawn.log = Some(log.clone());
            sup_cfg.log = Some(log);
        }
        // It opens the user's store folders and the files they import by path: a memory cap and a cleared
        // environment, no file-system restriction (ADR 0017 §6: workers have their own sandbox).
        let spec = {
            let mut c = ChildSpec::new(spawn).sandbox(SandboxSpec {
                memory_limit: cfg.memory_cap,
                ..SandboxSpec::unrestricted()
            });
            c.peer = PeerOptions {
                max_frame: protocol::MAX_MESSAGE_BYTES,
                ..c.peer
            };
            c
        };
        let launch_now = Arc::new(Mutex::new(WorkerLaunch {
            memory_cap: cfg.memory_cap,
            memory_mode: cfg.memory_mode,
            tuning: cfg.tuning.clone(),
        }));
        let (now, patience) = (launch_now.clone(), cfg.patience);
        let part_notes = cfg.part_notes.as_deref().and_then(|folder| {
            let arg = protocol::part_notes_arg(folder);
            if arg.is_none() {
                log::warn!("the store worker gets no folder for its unfinished exports and writes none: {folder:?} is no text");
            }
            arg
        });
        let sup = Supervisor::new(sup_cfg, move |stop| {
            let mut spec = spec.clone();
            let current = lock(&now).clone();
            spec.spawn.args = current.args();
            spec.spawn.args.extend(part_notes.clone());
            spec.spawn.sandbox.memory_limit = current.memory_cap;
            // In the environment at spawn: DuckDB's jemalloc may read it before the worker's `main` runs.
            spec.spawn.env.extend(crate::allocator::worker_env(current.tuning.allocator_arenas));
            Ok(Conn {
                child: launch_until(&spec, Arc::new(NoCalls), stop)?,
                handles: Mutex::new(HashMap::new()),
                patience,
            })
        });
        Ok(StoreWorker {
            inner: Arc::new(Inner {
                sup,
                disabled: cfg.disabled_plugins,
                safe_mode: cfg.safe_mode,
                third_party: Mutex::new(cfg.third_party),
                unavailable,
                launch: launch_now,
            }),
        })
    }

    /// What the worker's next start uses (Settings ▸ Performance changed); a running worker keeps its values.
    pub fn set_launch(&self, launch: WorkerLaunch) {
        *lock(&self.inner.launch) = launch;
    }

    /// What the worker's next start uses.
    pub fn launch_settings(&self) -> WorkerLaunch {
        lock(&self.inner.launch).clone()
    }

    /// The installed third-party plugins now: the next open sends them, and a running worker applies them at
    /// once (changed grants restart a plugin in its new sandbox; a plugin no longer listed stops).
    pub fn set_third_party(&self, plugins: Vec<ThirdPartyPlugin>) -> StoreResult<()> {
        *lock(&self.inner.third_party) = plugins.clone();
        if self.status().state != debrief_ipc::supervisor::ChildState::Running {
            return Ok(());
        }
        let body = encode(&plugins)?;
        self.on_lease(&nobody_cancels, |c| {
            Ok(decode::<()>(raw(c, &StoreRequest::SetPlugins(body), &nobody_cancels)?)?)
        })
    }

    fn third_party(&self) -> Vec<ThirdPartyPlugin> {
        lock(&self.inner.third_party).clone()
    }

    /// Supervisor state (running, restarts, quarantine).
    pub fn status(&self) -> ChildStatus {
        self.inner.sup.status()
    }

    /// Starts the worker now when it is not running, so the first store call does not wait for its start (Debrief
    /// does this in the background after the main window's first paint). Blocks while the worker starts: call it on a
    /// background thread. A worker that cannot start reports why here and again on the first call.
    pub fn warm_up(&self) -> StoreResult<()> {
        self.check_available()?;
        self.inner.sup.lease().map(drop).map_err(ipc_error)
    }

    /// The worker's own report (starts it if needed).
    pub fn worker_status(&self) -> StoreResult<WorkerStatus> {
        self.on_lease(&nobody_cancels, |c| Ok(decode(raw(c, &StoreRequest::Status, &nobody_cancels)?)?))
    }

    /// Stops the worker (it starts again on the next call).
    pub fn shutdown(&self) {
        self.inner.sup.shutdown();
    }

    /// Lifts a quarantine after repeated crashes.
    pub fn reset(&self) {
        self.inner.sup.reset();
    }

    /// Opens the store in `dir` (or creates it, replacing a store there that is not open).
    pub fn open_store(&self, dir: &Path, profile: Profile, create: bool, limits: Option<Limits>) -> StoreResult<RemoteStore> {
        self.open_with_files(dir, profile, create, limits, OpenedFiles::default())
    }

    /// Opens the store in `dir` again and gives it back `files`, what was opened in it and removed from it before: without them it
    /// finds no new file, and reads the removed ones again.
    pub fn reopen_store(&self, dir: &Path, profile: Profile, limits: Option<Limits>, files: OpenedFiles) -> StoreResult<RemoteStore> {
        self.open_with_files(dir, profile, false, limits, files)
    }

    fn open_with_files(
        &self,
        dir: &Path,
        profile: Profile,
        create: bool,
        limits: Option<Limits>,
        files: OpenedFiles,
    ) -> StoreResult<RemoteStore> {
        self.check_available()?;
        let store = RemoteStore {
            worker: self.clone(),
            dir: dir.to_path_buf(),
            profile: Arc::new(Mutex::new(profile)),
            parsers: Arc::new(Mutex::new(None)),
            files: Arc::new(Files::new(files)),
            limits,
            closed: Arc::default(),
            imports: Arc::default(),
        };
        self.on_lease(&nobody_cancels, |c| store.ensure_open(c, create, &nobody_cancels))?;
        Ok(store)
    }

    /// Opens a project: a `<name>.debrief` folder in place, or an `.debriefz` extracted into a new folder under
    /// `dest_root`. Returns the store (in the project's folder) and the project's manifest.
    pub fn open_project(
        &self,
        path: &Path,
        dest_root: &Path,
        profile: Profile,
        limits: Option<Limits>,
    ) -> StoreResult<(RemoteStore, ProjectManifest)> {
        self.check_available()?;
        let req = OpenProject {
            path: path.to_path_buf(),
            dest_root: dest_root.to_path_buf(),
            profile,
            disabled_plugins: self.inner.disabled.clone(),
            safe_mode: self.inner.safe_mode,
            third_party: self.third_party(),
            limits: limits.clone(),
            parsers: None,
        };
        let opened = self.on_lease(&nobody_cancels, |c| {
            let opened: OpenedProject = decode(raw(c, &StoreRequest::OpenProject(encode(&req)?), &nobody_cancels)?)?;
            lock(&c.handles).insert(opened.dir.clone(), opened.store);
            Ok(opened)
        })?;
        let store = RemoteStore {
            worker: self.clone(),
            dir: opened.dir,
            profile: Arc::new(Mutex::new(req.profile)),
            parsers: Arc::new(Mutex::new(None)),
            files: Arc::new(Files::new(opened.files)),
            limits,
            closed: Arc::default(),
            imports: Arc::default(),
        };
        // Reopening after a restart uses the profile with the project's overrides merged in.
        store.remember_profile(&store.active_profile()?);
        Ok((store, opened.manifest))
    }

    /// A missing database library, as the error of every call that would start the worker.
    fn check_available(&self) -> StoreResult<()> {
        match &self.inner.unavailable {
            Some(m) => Err(StoreError::Engine(m.clone())),
            None => Ok(()),
        }
    }

    /// Runs `f` on the worker, started when it does not run. Whoever cancels stops waiting for the start too. A failure of the worker
    /// itself is counted, whoever hears of it.
    fn on_lease<T>(&self, cancelled: &dyn Fn() -> bool, f: impl FnOnce(&Conn) -> Result<T, Failed>) -> StoreResult<T> {
        let lease = self.inner.sup.lease_while(|| !cancelled()).map_err(ipc_error)?;
        f(&lease.conn).map_err(|failed| {
            if let Failed::Worker(e) = &failed {
                self.inner.sup.report(&lease, e);
            }
            match failed {
                _ if cancelled() => StoreError::Cancelled,
                Failed::Worker(e) => ipc_error(e),
                Failed::Store(e) => e,
            }
        })
    }
}

/// Why a call on the worker has no result.
enum Failed {
    /// The worker itself failed, or the connection to it.
    Worker(IpcError),
    Store(StoreError),
}

impl From<StoreError> for Failed {
    fn from(e: StoreError) -> Failed {
        Failed::Store(e)
    }
}

/// For a call that nobody can cancel.
fn nobody_cancels() -> bool {
    false
}

/// Prefix of the error of a call whose worker failed.
pub const CRASHED: &str = "the store worker stopped";

fn ipc_error(e: IpcError) -> StoreError {
    match e {
        IpcError::Remote(r) if r.code == debrief_ipc::peer::code::CANCELLED => StoreError::Cancelled,
        IpcError::Remote(r) => protocol::from_remote(r),
        IpcError::Cancelled => StoreError::Cancelled,
        other => StoreError::Engine(format!("{CRASHED} ({other}); try again")),
    }
}

fn decode<T: DeserializeOwned>(j: Json) -> StoreResult<T> {
    serde_json::from_value(j.0).map_err(|e| StoreError::Engine(format!("the store worker sent an invalid reply: {e}")))
}

fn encode(body: &impl Serialize) -> StoreResult<Json> {
    serde_json::to_value(body)
        .map(Json)
        .map_err(|e| StoreError::Invalid(format!("cannot encode the request: {e}")))
}

fn json(bytes: &[u8]) -> StoreResult<Json> {
    debrief_ipc::wire::decode(bytes).map_err(|e| StoreError::Engine(format!("the store worker sent an invalid reply: {e}")))
}

/// A call whose progress nobody looks at.
fn raw(c: &Conn, req: &StoreRequest, cancelled: &dyn Fn() -> bool) -> Result<Json, Failed> {
    let bytes = ask(c, req, 1, cancelled, &mut |_| Ok(()))?;
    Ok(json(&bytes)?)
}

/// The one way a call goes to the worker. It is waited for as a plugin is ([`waiting::answer`]): it ends with the answer, with a Cancel, or
/// when the worker no longer works. An error of `item` ends it too.
fn ask(
    c: &Conn,
    req: &StoreRequest,
    credit: u32,
    cancelled: &dyn Fn() -> bool,
    item: &mut dyn FnMut(Vec<u8>) -> StoreResult<()>,
) -> Result<Vec<u8>, Failed> {
    struct Asker<'a> {
        cancelled: &'a dyn Fn() -> bool,
        item: &'a mut dyn FnMut(Vec<u8>) -> StoreResult<()>,
        refused: Option<StoreError>,
    }
    impl Caller for Asker<'_> {
        fn cancelled(&self) -> bool {
            (self.cancelled)()
        }
        fn item(&mut self, bytes: Vec<u8>) -> Result<(), IpcError> {
            (self.item)(bytes).map_err(|e| {
                self.refused = Some(e);
                IpcError::Cancelled
            })
        }
    }
    let worker = |e| Failed::Worker(died(c, e));
    let mut stream = c.child.peer().stream_request(req, credit).map_err(worker)?;
    let mut asker = Asker {
        cancelled,
        item,
        refused: None,
    };
    let answer = waiting::answer(&mut stream, Working::on(c.child.pid(), c.patience), POLL, &mut asker);
    if let Some(e) = asker.refused {
        return Err(Failed::Store(e));
    }
    answer.map_err(|no| match no {
        // The worker interrupts the statement; one that does not stop in time is left to finish.
        NoAnswer::Cancelled | NoAnswer::StillRuns => Failed::Store(StoreError::Cancelled),
        NoAnswer::EndedAfterCancel(e) | NoAnswer::Failed(e) => worker(e),
    })
}

fn died(c: &Conn, e: IpcError) -> IpcError {
    match e {
        IpcError::Died(_) if c.child.exited() => IpcError::Died(c.child.exit_text()),
        other => other,
    }
}

/// One store folder in the worker; implements the store ports. Cheap to clone.
#[derive(Clone)]
pub struct RemoteStore {
    worker: StoreWorker,
    dir: PathBuf,
    profile: Arc<Mutex<Profile>>,
    /// The parser library last set (sent again when the worker reopens the store after a restart).
    parsers: Arc<Mutex<Option<debrief_core::parser::ParserSetup>>>,
    /// What is opened in it (sent again when the worker reopens the store after a restart).
    files: Arc<Files>,
    limits: Option<Limits>,
    /// Whether it was closed, for all its clones. Held while the store is opened, so that no closing gets in between.
    closed: Arc<RwLock<bool>>,
    /// How many imports it and its clones began that have not ended.
    imports: Arc<AtomicUsize>,
}

/// An import that a store began: counted from before the worker hears of it until its end.
struct Running(Arc<AtomicUsize>);

impl Running {
    fn begin(imports: &Arc<AtomicUsize>) -> Running {
        imports.fetch_add(1, Ordering::SeqCst);
        Running(imports.clone())
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// What the worker last said about a store's files.
struct Files {
    known: Mutex<OpenedFiles>,
    /// Held while an operation changes them, so that an older answer never replaces a newer one.
    changing: Mutex<()>,
}

impl Files {
    fn new(known: OpenedFiles) -> Files {
        Files {
            known: Mutex::new(known),
            changing: Mutex::new(()),
        }
    }

    /// Runs an operation that can change the files. What its reply says of them is known at once; only after a failed one `ask` asks.
    fn change<T>(
        &self,
        operation: impl FnOnce() -> StoreResult<Changed<T>>,
        ask: impl FnOnce() -> StoreResult<OpenedFiles>,
    ) -> StoreResult<T> {
        let _changing = lock(&self.changing);
        match operation() {
            Ok(done) => {
                *lock(&self.known) = done.files;
                Ok(done.reply)
            }
            Err(e) => {
                // Part of it may have happened. A worker that broke off knows nothing any more: what it said before is still right.
                if !matches!(&e, StoreError::Engine(m) if m.starts_with(CRASHED)) {
                    match ask() {
                        Ok(files) => *lock(&self.known) = files,
                        Err(e) => log::warn!("The list of the opened files could not be read; what was known of it before is used: {e}"),
                    }
                }
                Err(e)
            }
        }
    }
}

impl RemoteStore {
    #[cfg(test)]
    fn planted_end_calls(&self) -> usize {
        *self.closed.write().unwrap_or_else(PoisonError::into_inner) = true;
        for _ in 0..200 {
            if self.imports.load(Ordering::SeqCst) == 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        println!("PLANTED: closed first, counted {} afterwards", self.imports.load(Ordering::SeqCst));
        self.imports.load(Ordering::SeqCst)
    }

    /// From here on each call ends as cancelled. Says how many imports were running until then: counted before, because the thread that
    /// waits for an import gives it up as soon as it finds the store closed.
    fn end_calls(&self) -> usize {
        let mut closed = self.closed.write().unwrap_or_else(PoisonError::into_inner);
        let imports = self.imports.load(Ordering::SeqCst);
        *closed = true;
        imports
    }

    /// The store's handle in `conn`, opening it there first (after a restart: reopening the database). A closed store stays closed: a call
    /// that comes late ends like a cancelled one, because the store's folder may be going.
    fn ensure_open(&self, conn: &Conn, create: bool, cancelled: &dyn Fn() -> bool) -> Result<u64, Failed> {
        let closed = self.closed.read().unwrap_or_else(PoisonError::into_inner);
        if *closed {
            return Err(StoreError::Cancelled.into());
        }
        if !create {
            if let Some(h) = lock(&conn.handles).get(&self.dir) {
                return Ok(*h);
            }
        }
        let req = OpenStore {
            dir: self.dir.clone(),
            profile: lock(&self.profile).clone(),
            create,
            files: lock(&self.files.known).clone(),
            disabled_plugins: self.worker.inner.disabled.clone(),
            safe_mode: self.worker.inner.safe_mode,
            third_party: self.worker.third_party(),
            limits: self.limits.clone(),
            parsers: lock(&self.parsers).clone(),
        };
        let h: Handle = decode(raw(conn, &StoreRequest::OpenStore(encode(&req)?), cancelled)?)?;
        if h.wire != protocol::WIRE_VERSION {
            return Err(StoreError::Engine(format!(
                "the store worker speaks protocol {} but the app expects {}; reinstall Debrief so both are the same version",
                h.wire,
                protocol::WIRE_VERSION
            ))
            .into());
        }
        lock(&conn.handles).insert(self.dir.clone(), h.store);
        // One that was still open in the worker has lists of its own.
        *lock(&self.files.known) = h.files;
        Ok(h.store)
    }

    fn call<T: DeserializeOwned>(&self, op: StoreOp, body: &impl Serialize) -> StoreResult<T> {
        let body = encode(body)?;
        self.worker.on_lease(&nobody_cancels, |conn| {
            let store = self.ensure_open(conn, false, &nobody_cancels)?;
            Ok(decode(raw(conn, &StoreRequest::Call { store, op, body }, &nobody_cancels)?)?)
        })
    }

    /// A long call that `control` can cancel: it runs as a stream, so a cancel reaches the worker, which interrupts
    /// the statement; the call then fails with [`StoreError::Cancelled`]. The stream's items are the worker's
    /// progress ([`protocol::PROGRESS_EVERY`]), taken over by `control`.
    fn call_controlled<T: DeserializeOwned>(&self, op: StoreOp, body: &impl Serialize, control: &QueryControl) -> StoreResult<T> {
        control.check().map_err(|_| StoreError::Cancelled)?;
        let body = encode(body)?;
        let cancelled = || control.is_cancelled();
        self.worker.on_lease(&cancelled, |conn| {
            let store = self.ensure_open(conn, false, &cancelled)?;
            let req = StoreRequest::Call { store, op, body };
            // The worker's progress, relayed to the control (the app samples it for the UI).
            let bytes = ask(conn, &req, 1, &cancelled, &mut |bytes| {
                let p = debrief_ipc::wire::decode::<debrief_core::ql::QueryProgress>(&bytes)
                    .map_err(|e| StoreError::Engine(format!("the store worker sent an invalid progress for {}: {e}", op.name())))?;
                control.report(p);
                Ok(())
            })?;
            Ok(decode(json(&bytes)?)?)
        })
    }

    /// An analysis: cancellable through the thread's current control (`QueryControl::scope`; none: not).
    fn analysis<T: DeserializeOwned>(&self, op: StoreOp, body: &impl Serialize) -> StoreResult<T> {
        match QueryControl::current() {
            Some(control) => self.call_controlled(op, body, &control),
            None => self.call(op, body),
        }
    }

    /// Begins an import with `op`, and follows it.
    fn session(&self, op: StoreOp, body: &impl Serialize) -> StoreResult<ImportSession> {
        let running = Running::begin(&self.imports);
        let s: Session = self.changing_files(op, body)?;
        let (a, b, c) = (self.clone(), self.clone(), self.clone());
        ImportSession::remote(
            move || {
                a.call::<ProgressSnapshot>(StoreOp::SessionProgress, &s)
                    .unwrap_or_else(|_| ProgressSnapshot::stopped())
            },
            move || {
                let _ = b.call::<()>(StoreOp::SessionCancel, &s);
            },
            move || {
                let _running = running;
                c.call(StoreOp::SessionWait, &s)
            },
        )
    }

    /// The store folder.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// An operation that can change which files are opened or removed. They come with its reply, and are remembered for reopening after a
    /// restart.
    fn changing_files<T: DeserializeOwned>(&self, op: StoreOp, body: &impl Serialize) -> StoreResult<T> {
        self.files
            .change(|| self.call::<Changed<T>>(op, body), || self.call(StoreOp::OpenedFiles, &()))
    }

    /// Remembers the profile for reopening after a restart (the worker's store has it already).
    fn remember_profile(&self, profile: &Profile) {
        *lock(&self.profile) = profile.clone();
    }

    /// Remembers the parser library for reopening after a restart.
    fn remember_parsers(&self, setup: &debrief_core::parser::ParserSetup) {
        *lock(&self.parsers) = Some(setup.clone());
    }
}

#[path = "remote_ports.rs"]
mod remote_ports;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn a_reply_tells_the_files_by_itself_and_only_a_failed_operation_asks_for_them() {
        let of = |name: &str| OpenedFiles {
            roots: vec![name.into()],
            removed: vec![],
        };
        let broke_off = || StoreError::Engine(format!("{CRASHED}: signal 9"));
        let known_after = |operation: StoreResult<Changed<()>>, asked: StoreResult<OpenedFiles>| {
            let files = Files::new(of("before"));
            let _ = files.change(|| operation, || asked);
            let known = lock(&files.known).clone();
            known.roots
        };
        // The worker breaks off right after its reply: whoever asks then gets no answer.
        let done = Changed {
            reply: (),
            files: of("opened"),
        };
        assert_eq!(known_after(Ok(done), Err(broke_off())), of("opened").roots);
        let refused = || Err(StoreError::Invalid("no such folder".into()));
        assert_eq!(known_after(refused(), Ok(of("half"))), of("half").roots);
        assert_eq!(known_after(refused(), Err(broke_off())), of("before").roots);
        assert_eq!(known_after(Err(broke_off()), Ok(of("empty"))), of("before").roots);
    }

    /// ADR 0071 row 2: the product ends the start of a worker that does nothing at all for as long as every other program may stand still,
    /// and the tests that start a freshly built worker wait until it connects or exits.
    #[test]
    fn the_test_config_waits_until_connected_and_the_product_config_keeps_its_window() {
        use debrief_ipc::process::{DEFAULT_CONNECT_WINDOW, UNTIL_CONNECTED};
        assert_eq!(WorkerConfig::for_tests("worker").connect_window, UNTIL_CONNECTED);
        assert_eq!(WorkerConfig::new("worker", None).connect_window, DEFAULT_CONNECT_WINDOW);
        assert_eq!(DEFAULT_CONNECT_WINDOW, Duration::from_secs(300));
    }

    #[test]
    fn the_library_path_puts_the_bundled_folder_first() {
        let (var, sep) = library_path_var();
        let (name, value) = library_path_env(Some(Path::new("/opt/debrief/lib"))).unwrap();
        assert_eq!(name, var);
        assert!(value.starts_with("/opt/debrief/lib"), "{value}");
        if let Ok(rest) = std::env::var(var) {
            if !rest.is_empty() {
                assert_eq!(value, format!("/opt/debrief/lib{sep}{rest}"));
            }
        }
    }

    #[test]
    fn a_missing_database_library_is_a_clear_message_before_anything_starts() {
        let scratch = tempfile::tempdir().unwrap();
        let dir = scratch.path().to_path_buf();
        assert!(find_library("no-such-library.dll", std::slice::from_ref(&dir)).is_none());
        let mut cfg = WorkerConfig::for_tests(dir.join("debrief-store-worker-test.exe"));
        cfg.library_dirs = Some(vec![dir.join("no-such-folder")]);
        let w = StoreWorker::new(cfg).unwrap();
        let e = w
            .open_store(&dir.join("never-made"), Profile::default_profile(), true, None)
            .err()
            .unwrap();
        assert!(e.to_string().contains(libduckdb_file()), "{e}");
        assert!(w.status().pid.is_none(), "the worker was not started");
    }

    /// Regression (macOS CI, nextest): libduckdb was only on `DYLD_FALLBACK_LIBRARY_PATH` (cargo's native library
    /// folders; the shell had dropped `DYLD_LIBRARY_PATH`), so the worker was reported missing its library and,
    /// with its cleared environment, would not have found it either.
    #[test]
    fn a_library_found_on_a_fallback_path_is_searched_and_handed_to_the_worker() {
        let app = tempfile::tempdir().unwrap();
        let cfg = WorkerConfig::new(app.path().join("debrief-store-worker"), None);
        let env = |k: &str| match k {
            "DYLD_FALLBACK_LIBRARY_PATH" | "LD_LIBRARY_PATH" | "PATH" => Some(std::ffi::OsString::from("/dev/duckdb")),
            _ => None,
        };
        assert!(library_search_in(&cfg, &env).contains(&PathBuf::from("/dev/duckdb")));
        let found = Path::new("/dev/duckdb").join(libduckdb_file());
        assert_eq!(extra_library_dir(&cfg, &found, &[]), Some(PathBuf::from("/dev/duckdb")));
        // Next to the worker, or already on the worker's path: nothing to add.
        assert_eq!(extra_library_dir(&cfg, &app.path().join(libduckdb_file()), &[]), None);
        let (var, _) = library_path_var();
        assert_eq!(extra_library_dir(&cfg, &found, &[(var.to_string(), "/dev/duckdb".into())]), None);
    }

    /// A store of a worker that starts and never connects, and whether the start has begun.
    fn on_a_silent_worker() -> (RemoteStore, Arc<AtomicBool>) {
        let begun = Arc::new(AtomicBool::new(false));
        let starts = begun.clone();
        let silent = move |stop: &debrief_ipc::supervisor::Stop| {
            starts.store(true, Ordering::SeqCst);
            while !stop.asked() {
                std::thread::yield_now();
            }
            Err(IpcError::Cancelled)
        };
        let store = RemoteStore {
            worker: StoreWorker {
                inner: Arc::new(Inner {
                    sup: Supervisor::new(SupervisorConfig::new("the store worker"), silent),
                    disabled: Vec::new(),
                    safe_mode: false,
                    third_party: Mutex::default(),
                    unavailable: None,
                    launch: Arc::new(Mutex::new(WorkerLaunch {
                        memory_cap: None,
                        memory_mode: protocol::MemoryMode::Normal,
                        tuning: protocol::StoreTuning::default(),
                    })),
                }),
            },
            dir: PathBuf::from("store"),
            profile: Arc::new(Mutex::new(Profile::default_profile())),
            parsers: Arc::default(),
            files: Arc::new(Files::new(OpenedFiles::default())),
            limits: None,
            closed: Arc::default(),
            imports: Arc::default(),
        };
        (store, begun)
    }

    /// A query, an analysis and a scan end with their Cancel while the worker starts, and the start goes on for the others.
    #[test]
    fn a_cancel_is_heard_while_the_worker_starts() {
        use debrief_core::ports::{Analysis, Query};
        let (store, begun) = on_a_silent_worker();
        type Call = fn(&RemoteStore, &QueryControl) -> StoreResult<()>;
        let calls: [Call; 3] = [
            |s, c| s.run_query_with(&query(), c).map(drop),
            |s, c| c.scope(|| s.overview(&query())).map(drop),
            |s, c| c.scope(|| s.scan(&debrief_core::ports::Filter::default(), &mut |_| ControlFlow::Continue(()))),
        ];
        for call in calls {
            let control = QueryControl::new();
            let (tx, ended) = std::sync::mpsc::channel();
            let (waits, its) = (store.clone(), control.clone());
            std::thread::spawn(move || {
                let _ = tx.send(call(&waits, &its));
            });
            paddock_testkit::wait_until("the worker starts", || begun.load(Ordering::SeqCst));
            control.cancel();
            let answer = ended
                .recv_timeout(paddock_testkit::HANG_GUARD)
                .expect("the call ends after its Cancel");
            assert_eq!(answer, Err(StoreError::Cancelled));
        }
        store.worker.shutdown();
    }

    /// Whoever waits for an import gives up when the store closes, and that may come before the closing looks for imports to cancel.
    #[test]
    fn an_import_whose_wait_gives_up_at_the_closing_is_still_counted() {
        let (store, _) = on_a_silent_worker();
        let (running, waits) = (Running::begin(&store.imports), store.clone());
        let waiter = std::thread::spawn(move || {
            let _running = running;
            while !*waits.closed.read().unwrap() {
                std::thread::yield_now();
            }
        });
        assert_eq!(store.end_calls(), 1, "the import has to be cancelled");
        waiter.join().unwrap();
        assert_eq!(store.end_calls(), 0, "none runs any more");
    }

    /// Whoever waits for an import gives up when the store closes, and that may come before the closing looks for imports to cancel.
    #[test]
    fn planted_an_import_whose_wait_gives_up_at_the_closing_is_still_counted() {
        let (store, _) = on_a_silent_worker();
        let (running, waits) = (Running::begin(&store.imports), store.clone());
        let waiter = std::thread::spawn(move || {
            let _running = running;
            while !*waits.closed.read().unwrap() {
                std::thread::yield_now();
            }
        });
        assert_eq!(store.planted_end_calls(), 1, "the import has to be cancelled");
        waiter.join().unwrap();
        assert_eq!(store.planted_end_calls(), 0, "none runs any more");
    }

    fn query() -> debrief_core::api::QueryRequest {
        debrief_core::api::QueryRequest {
            query: debrief_core::query::Query::default(),
        }
    }

    /// The worker ends a plugin that stands still, and that takes it as long as the plugin may: it must not be taken for still itself. What
    /// it computes has no limit.
    #[test]
    fn the_worker_gets_the_time_to_end_a_plugin() {
        let worker = worker_patience();
        assert!(worker.stall > Patience::default().stall);
        assert_eq!((worker.spin, worker.ticks), (Duration::MAX, true));
        assert_eq!(WorkerConfig::new("worker", None).patience, worker);
    }

    #[test]
    fn crashes_are_retryable_and_cancels_are_typed() {
        let e = ipc_error(IpcError::Died("gone".into()));
        assert!(e.is_retryable() && e.to_string().contains(CRASHED));
        assert_eq!(
            ipc_error(IpcError::Remote(debrief_ipc::CallCtx::cancelled_error())),
            StoreError::Cancelled
        );
    }
}
