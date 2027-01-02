//! One plugin's processes as the host sees them: the supervised child that serves the plugin (started on first
//! use, restarted with backoff, quarantined after repeated failures, its settings restored after a restart), the
//! elevated child for operations that need administrator rights (started through the administrator prompt on
//! first use), and the host services the plugin calls back (ADR 0017 §4).
//!
//! Call-scoped data (the text of a file being imported, an annotator's view) stays on the calling thread: a call
//! is a streamed request whose callbacks are *pumped* to the caller, which serves them with its borrowed data
//! between the items of the answer. No copy of a file is made and nothing borrowed crosses threads.

use crate::needs::{Ended, Held, Needs, NotWanted, Process};
use crate::output::{save_output, ForwardedLog, OutputRequest};
use crate::sandbox::{sandbox_for, sandbox_for_third_party, PluginHome};
use debrief_core::limits;
use debrief_core::plugin::annotate::{AnnotationView, ViewFilter};
use debrief_core::plugin::tools::{ToolCtx, Waiter};
use debrief_ipc::child_log::{ChildKind, ChildLogSpec};
use debrief_ipc::elevation::Elevation;
use debrief_ipc::launch::{launch_until, Child, ChildSpec};
use debrief_ipc::memory_watch::MemoryUse;
use debrief_ipc::peer::{code, decode_request, encode_reply, CallCtx, CallStream, Handler};
use debrief_ipc::process::SpawnSpec;
use debrief_ipc::supervisor::{ChildStatus, Lease, Stop, Supervisor, SupervisorConfig};
use debrief_ipc::waiting::{self, Caller, Meanwhile, NoAnswer, Patience, Working};
use debrief_ipc::{IpcError, Json, Peer, RemoteError};
use debrief_plugin_api::manifest::{Manifest, Permission};
use debrief_plugin_api::protocol::{HostFileRef, HostRequest, PluginRequest, ToolFail, WireEvent, WireViewRecord, WorkFor, READ_CHUNK};
use debrief_plugin_api::serve::ELEVATED_ROLE;
use debrief_plugin_api::tools::{FailureReason, OpSpec, TaskSink, ToolTask};
use paddock_limits::{LimitExceeded, Quantity, Scope};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// How long a pumped callback may wait for the calling thread.
const PUMP_WAIT: Duration = Duration::from_secs(120);
/// How often the calling thread looks for callbacks while it waits for items.
const PUMP_POLL: Duration = Duration::from_millis(5);
/// Items a streamed call may have in flight.
const CREDIT: u32 = 4;

/// How to start a plugin's process.
#[derive(Debug, Clone)]
pub struct PluginSpec {
    /// The program serving the plugin (`debrief-plugins` for the built-ins).
    pub exe: PathBuf,
    /// Its arguments (`--plugin <id>`).
    pub args: Vec<String>,
    /// Permissions the user granted (the built-ins': what they ask for).
    pub granted: Vec<Permission>,
    /// How long it may do nothing while it starts.
    pub connect_window: Duration,
    /// When a call is given up.
    #[doc(hidden)]
    pub patience: Patience,
    /// Restart policy (backoff, quarantine).
    pub supervisor: SupervisorConfig,
    /// Where its standard error goes.
    pub log: Option<ChildLogSpec>,
    /// Whether its elevated process is started with administrator rights (the prompt on Windows). Only tests turn
    /// this off, to run the elevated role as an ordinary process.
    #[doc(hidden)]
    pub elevate: bool,
    /// A third-party plugin's folders (ADR 0027): it then runs contained by the launcher
    /// ([`debrief_plugin_api::sandbox::sandbox_for_third_party`]) and its tools get its private data folder.
    pub home: Option<PluginHome>,
    /// The SHA-256 its program must have: checked before every start, so a program changed after it was installed
    /// never runs.
    pub program_sha256: Option<[u8; 32]>,
}

/// The SHA-256 of the file at `path`.
pub fn sha256_of(path: &std::path::Path) -> std::io::Result<[u8; 32]> {
    use sha2::Digest;
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut h = sha2::Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().into())
}

impl PluginSpec {
    pub fn new(exe: impl Into<PathBuf>, id: &str) -> PluginSpec {
        let log = ChildLogSpec::new(format!("plugin-{id}"), ChildKind::Plugin);
        PluginSpec {
            exe: exe.into(),
            args: vec!["--plugin".into(), id.into()],
            granted: Vec::new(),
            connect_window: debrief_ipc::process::DEFAULT_CONNECT_WINDOW,
            patience: Patience::default(),
            supervisor: SupervisorConfig {
                log: Some(log.clone()),
                ..SupervisorConfig::new(format!("plugin \"{id}\""))
            },
            log: Some(log),
            elevate: true,
            home: None,
            program_sha256: None,
        }
    }

    /// The spec of an installed third-party plugin: its own program (no arguments), contained, verified by hash.
    pub fn third_party(exe: impl Into<PathBuf>, id: &str, home: PluginHome, sha256: [u8; 32], granted: Vec<Permission>) -> PluginSpec {
        PluginSpec {
            args: Vec::new(),
            granted,
            home: Some(home),
            program_sha256: Some(sha256),
            ..PluginSpec::new(exe, id)
        }
    }
}

/// What Settings ▸ Performance puts on plugin processes (ADR 0031): memory caps over what the manifests ask for, the
/// CPU share, and who hears the memory watcher. Read at every start of a plugin's process.
#[derive(Debug, Clone, Default)]
pub struct PluginLimits {
    /// The cap of a plugin whose manifest names none (bytes); `None`: [`crate::sandbox::DEFAULT_MEMORY_LIMIT`].
    pub default_memory: Option<u64>,
    /// Caps the user set for single plugins (bytes), over what their manifests ask for.
    pub memory: std::collections::BTreeMap<String, u64>,
    /// The plugins' CPU share in percent (exact on Windows; on Unix below 100 only lowers the priority).
    pub cpu_rate_percent: Option<u8>,
    /// Hears the memory watcher of every plugin process (warning at 80%, stop, peak).
    pub memory_listener: Option<debrief_ipc::memory_watch::MemoryListener>,
}

impl PluginLimits {
    /// The memory cap of `manifest`'s plugin: the user's override, else what the manifest asks for, else the default;
    /// always within the bounds every plugin gets ([`debrief_plugin_api::sandbox::MIN_MEMORY_LIMIT`] to
    /// [`debrief_plugin_api::manifest::MAX_MEMORY_LIMIT`]).
    pub fn memory_cap(&self, manifest: &Manifest) -> u64 {
        self.own_memory(manifest)
            .or(self.default_memory)
            .unwrap_or(crate::sandbox::DEFAULT_MEMORY_LIMIT)
            .clamp(
                debrief_plugin_api::sandbox::MIN_MEMORY_LIMIT,
                debrief_plugin_api::manifest::MAX_MEMORY_LIMIT,
            )
    }

    /// The cap that is this plugin's alone: the user's override, else what its manifest asks for.
    fn own_memory(&self, manifest: &Manifest) -> Option<u64> {
        self.memory.get(&*manifest.id).copied().or(manifest.memory_limit)
    }

    /// The stop of `manifest`'s plugin over its memory cap. Which limit it is says what raises it: the setting for all
    /// plugins, or the plugin's own cap.
    fn over_memory(&self, manifest: &Manifest, u: &MemoryUse) -> LimitExceeded {
        let row = match self.own_memory(manifest) {
            Some(_) => limits::PLUGIN_OWN_MEMORY,
            None => limits::PLUGIN_MEMORY,
        };
        let stop = LimitExceeded::new(row.id, Quantity::Bytes(u.limit), Scope::Plugin);
        // conformance: dropped-error — only for two units that differ; both are bytes here
        stop.reaching(Quantity::Bytes(u.used)).unwrap_or(stop)
    }

    /// `spec` with these limits (the normal process; an elevated one caps itself by its manifest).
    fn apply(&self, manifest: &Manifest, spec: &mut SpawnSpec) {
        spec.sandbox.memory_limit = Some(self.memory_cap(manifest));
        if let Some(p) = self.cpu_rate_percent.filter(|p| *p < 100) {
            spec.sandbox.cpu_rate_percent = Some(p.max(1));
        }
        spec.memory_listener = self.memory_listener.clone();
    }
}

/// A callback the calling thread serves.
struct Pumped {
    req: HostRequest,
    reply: mpsc::Sender<Result<Vec<u8>, RemoteError>>,
}

/// What the plugin may call back: call-scoped requests go to the pump of their call; task reports go to the
/// context of the tool's last call.
#[derive(Default)]
pub(crate) struct HostServices {
    /// File ids and view tickets → the pump of the call that registered them.
    pumps: Mutex<HashMap<u64, mpsc::Sender<Pumped>>>,
    next: AtomicU64,
    /// Tool id → the context of its last call (task reports outlive the call that started the task).
    tasks: Mutex<HashMap<String, ToolCtx>>,
    /// The plugin whose requests these are (set once it exists).
    plugin: OnceLock<Weak<PluginProcess>>,
    /// Who needs its processes.
    needs: Mutex<Needs<Peer>>,
    /// A third-party plugin's private data folder (its tools' data folder instead of the app's).
    own_data: Option<PathBuf>,
    /// Output streams of the elevated process being saved now.
    outputs: AtomicUsize,
    /// The elevated process' forwarded standard error (set once the process exists).
    elevated_log: OnceLock<ForwardedLog>,
}

impl HostServices {
    fn ticket(&self) -> u64 {
        self.next.fetch_add(1, Ordering::Relaxed) + 1
    }

    pub(crate) fn remember_tool(&self, tool: &str, ctx: &ToolCtx) {
        lock(&self.tasks).insert(tool.to_string(), ctx.clone().with_waiter(None));
    }

    fn pump(&self, id: u64, req: HostRequest) -> Result<Vec<u8>, RemoteError> {
        let Some(tx) = lock(&self.pumps).get(&id).cloned() else {
            return Err(RemoteError::new(code::INVALID, format!("no call is waiting for {id}")));
        };
        let (reply, rx) = mpsc::channel();
        tx.send(Pumped { req, reply })
            .map_err(|_| RemoteError::new(code::CANCELLED, "the call ended"))?;
        rx.recv_timeout(PUMP_WAIT)
            .map_err(|_| RemoteError::new(code::CANCELLED, "the call ended"))?
    }
}

impl HostServices {
    /// Tells Jobs of a task of `tool`, if the tool was called. The only way to do it: the book is free again before anybody is told, because
    /// whoever hears it may call a tool, which writes into the book.
    /// What one thread tells arrives in its order. Two threads that tell at the same moment are not put in order here.
    fn tell(&self, tool: &str, what: impl FnOnce(&dyn TaskSink)) {
        // A line of its own: inside an `if let` the lock would be held until its end.
        let ctx = lock(&self.tasks).get(tool).cloned();
        if let Some(ctx) = ctx {
            what(&**ctx.sink());
        }
    }

    /// Tells Jobs that the work in `lost` is over, because its process has ended.
    fn lost(&self, lost: Vec<Held>) {
        for held in lost {
            if let Held::Task { tool, task } = held {
                self.tell(&tool, |jobs| jobs.finished(&tool, &task));
            }
        }
    }

    /// The process behind `peer` began a task. Jobs hears that before the task is held, so when the process ends meanwhile, Jobs hears the
    /// end after the start, whoever notices the end first.
    fn task_started(&self, peer: &Peer, work: WorkFor, tool: String, task: &ToolTask) -> Result<(), NotWanted> {
        self.tell(&tool, |jobs| jobs.started(&tool, task));
        let held = Held::Task {
            tool,
            task: task.id.clone(),
        };
        let wanted = lock(&self.needs).holds(peer, work, held.clone());
        if wanted.is_err() {
            self.lost(vec![held]);
        } else if peer.is_closed() {
            self.forget_ended();
        }
        wanted
    }

    /// Does `work` while the process behind `peer` holds `held`.
    fn while_held<T>(&self, peer: &Peer, of: WorkFor, held: &Held, work: impl FnOnce() -> T) -> Result<T, NotWanted> {
        lock(&self.needs).holds(peer, of, held.clone())?;
        let _released = AtEnd(|| self.released(peer, held));
        Ok(work())
    }

    /// Does `work` while the process behind `peer` waits for it, an elevated operation.
    fn while_elevated<T>(&self, peer: &Peer, of: WorkFor, work: impl FnOnce() -> T) -> Result<T, NotWanted> {
        lock(&self.needs).elevated_begins(peer, of)?;
        let _ends = AtEnd(|| lock(&self.needs).elevated_ends(peer, of));
        Ok(work())
    }

    /// What the processes that have ended still held is over.
    fn forget_ended(&self) {
        let lost = lock(&self.needs).forget(Peer::is_closed);
        self.lost(lost);
    }

    /// The process behind `peer` no longer holds `held`, and may be the one that waited for that to be taken out of use.
    fn released(&self, peer: &Peer, held: &Held) {
        let (process, lost) = lock(&self.needs).releases(peer, held);
        self.lost(lost);
        if process == Process::Stays {
            return;
        }
        let (Some(plugin), peer) = (self.plugin.get().and_then(Weak::upgrade), peer.clone()) else {
            return;
        };
        // Not on this thread: it serves the process that ends by this.
        let left = std::thread::Builder::new()
            .name("debrief-plugin-leaves".into())
            .spawn(move || plugin.leaves(&peer));
        if let Err(e) = left {
            log::warn!("A plugin's process stays in use, because there is no thread to end it: {e}");
        }
    }

    /// The data folder the host gives `tool`: a third-party plugin's own folder, else the app's of the tool's last
    /// call.
    fn data_dir_of(&self, tool: &str) -> Option<PathBuf> {
        self.own_data
            .clone()
            .or_else(|| lock(&self.tasks).get(tool).and_then(|c| c.data_dir().map(PathBuf::from)))
    }

    /// Answers `req` from the plugin's normal process, or its elevated one (`elevated`), which alone may stream
    /// output files and forward its standard error.
    fn serve(&self, ctx: &CallCtx, req: HostRequest, elevated: bool) -> Result<Vec<u8>, RemoteError> {
        let only_elevated = || {
            Err(RemoteError::new(
                code::INVALID,
                "only the plugin's elevated process streams output files and forwards its standard error",
            ))
        };
        match req {
            HostRequest::SaveOutput { .. } | HostRequest::Log { .. } if !elevated => only_elevated(),
            HostRequest::SaveOutput {
                work,
                tool,
                stream,
                folder,
                name,
                max_bytes,
            } => {
                let data = self.data_dir_of(&tool);
                let req = OutputRequest {
                    data_dir: data.as_deref(),
                    stream,
                    folder: &folder,
                    name: &name,
                    max_bytes,
                };
                let saved = self
                    .while_held(ctx.peer(), work, &Held::Output(stream), || save_output(ctx, &req, &self.outputs))
                    .map_err(refused)?;
                if let (Err(why), Some(log)) = (&saved, self.elevated_log.get()) {
                    log.note(why);
                }
                encode_reply(&saved)
            }
            HostRequest::Log { lines, dropped } => {
                if let Some(log) = self.elevated_log.get() {
                    log.lines(lines, dropped);
                }
                encode_reply(&())
            }
            HostRequest::ReadFile { id, .. } => self.pump(id, req),
            HostRequest::ViewSelect { ticket, .. } | HostRequest::ViewInstances { ticket } | HostRequest::ViewTimeRange { ticket } => {
                self.pump(ticket, req)
            }
            HostRequest::TaskStarted { work, tool, task } => {
                self.task_started(ctx.peer(), work, tool, &task).map_err(refused)?;
                encode_reply(&())
            }
            HostRequest::TaskProgress { tool, task, fraction } => {
                self.tell(&tool, |jobs| jobs.progress(&tool, &task, fraction));
                encode_reply(&())
            }
            HostRequest::TaskFinished { tool, task } => {
                self.tell(&tool, |jobs| jobs.finished(&tool, &task));
                self.released(ctx.peer(), &Held::Task { tool, task });
                encode_reply(&())
            }
            HostRequest::InvokeElevated { .. } if elevated => {
                Err(RemoteError::new(code::INVALID, "the elevated process runs its operations itself"))
            }
            HostRequest::InvokeElevated { work, tool, op, args } => {
                let plugin = self.plugin.get().and_then(Weak::upgrade);
                let plugin = plugin.ok_or_else(|| RemoteError::new(code::INVALID, "this process cannot run elevated operations"))?;
                let peer = ctx.peer();
                let unwanted = || ctx.is_cancelled() || lock(&self.needs).wanted(peer, work).is_err();
                let answer = self
                    .while_elevated(peer, work, || plugin.invoke_elevated(&tool, &op, args, work, &unwanted))
                    .map_err(refused)?;
                encode_reply(&answer)
            }
        }
    }
}

/// Does this when it is dropped, so after a panic too: the connection catches one and goes on.
struct AtEnd<F: FnMut()>(F);

impl<F: FnMut()> Drop for AtEnd<F> {
    fn drop(&mut self) {
        (self.0)();
    }
}

/// What a plugin hears that works for a call nobody waits for.
fn refused(why: NotWanted) -> RemoteError {
    match why {
        NotWanted::Cancelled => CallCtx::cancelled_error(),
        NotWanted::Over => RemoteError::new(code::INVALID, "the call that this is for is over, so Debrief does nothing for it"),
    }
}

impl Handler for HostServices {
    fn call(&self, ctx: &CallCtx, body: &[u8]) -> Result<Vec<u8>, RemoteError> {
        self.serve(ctx, decode_request(body)?, false)
    }
}

/// The process that answers a call, and who supervises it.
struct Leased<'a> {
    sup: &'a Supervisor<Child>,
    lease: Lease<Child>,
}

/// The host services as the plugin's elevated process reaches them.
struct ElevatedServices(Arc<HostServices>);

impl Handler for ElevatedServices {
    fn call(&self, ctx: &CallCtx, body: &[u8]) -> Result<Vec<u8>, RemoteError> {
        self.0.serve(ctx, decode_request(body)?, true)
    }
}

/// A file the host reads by ranges for the plugin (a large dump), instead of holding it in memory.
pub trait RangeSource: Send + Sync {
    fn len(&self) -> u64;
    /// Up to `len` bytes at `offset` (fewer at the end).
    fn read_at(&self, offset: u64, len: usize) -> std::io::Result<Vec<u8>>;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Which process of the plugin runs a request. Only [`RunsIn::Elevated`] may open the administrator prompt, so whatever goes to the
/// elevated process says here whether it may.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum RunsIn {
    #[default]
    Normal,
    /// It starts when there is none.
    Elevated,
    /// Refused when there is none.
    ElevatedIfItRuns,
}

impl RunsIn {
    /// Where the operation runs that somebody asks for. One that only asks about what runs or ends it opens no prompt.
    pub fn of(op: &OpSpec) -> RunsIn {
        match (op.elevated, op.starts_nothing || op.poll) {
            (false, _) => RunsIn::Normal,
            (true, false) => RunsIn::Elevated,
            (true, true) => RunsIn::ElevatedIfItRuns,
        }
    }

    /// Where it runs when nobody asked for it.
    fn unasked(self) -> RunsIn {
        match self {
            RunsIn::Normal => RunsIn::Normal,
            RunsIn::Elevated | RunsIn::ElevatedIfItRuns => RunsIn::ElevatedIfItRuns,
        }
    }
}

/// The data one call lends the plugin: files (read with `ReadFile`): bytes the host holds, then files it reads
/// by ranges; and an annotator's view.
#[derive(Default)]
pub(crate) struct Lent<'a> {
    /// The import that the call is for, if it is for one: its Cancel ends the call.
    pub import: Option<Importing<'a>>,
    /// Whether a call that is for no import was cancelled: that ends it too.
    pub cancelled: Option<&'a dyn Fn() -> bool>,
    /// Who waits for a tool's call: can cancel it, and hears when it takes long.
    pub waiter: Option<&'a dyn Waiter>,
    pub runs_in: RunsIn,
    pub files: Vec<&'a [u8]>,
    pub ranges: Vec<&'a dyn RangeSource>,
    pub view: Option<&'a dyn AnnotationView>,
}

impl Lent<'_> {
    fn asked_to_stop(&self) -> bool {
        self.import.as_ref().is_some_and(|i| i.progress.is_cancelled_flag())
            || self.cancelled.is_some_and(|c| c())
            || self.waiter.is_some_and(|w| w.cancelled())
    }

    /// Tells whoever waits that the call hears nothing from `plugin`, until it is dropped.
    fn told(&self, plugin: &str) -> Told<'_> {
        if let Some(w) = self.waiter {
            w.waits_for(Some(plugin));
        }
        Told {
            _import: self.import.as_ref().map(|i| i.progress.waits_for(plugin, &i.file)),
            waiter: self.waiter,
        }
    }
}

struct Told<'a> {
    _import: Option<debrief_core::workspace::WaitShown<'a>>,
    waiter: Option<&'a dyn Waiter>,
}

impl Drop for Told<'_> {
    fn drop(&mut self) {
        if let Some(w) = self.waiter {
            w.waits_for(None);
        }
    }
}

/// An import that waits for a plugin, and the name of the file that the plugin has.
pub(crate) struct Importing<'a> {
    pub progress: &'a debrief_core::workspace::ImportProgress,
    pub file: String,
}

/// Ids registered for one call; removed when the call ends.
struct Registration<'s> {
    services: &'s HostServices,
    ids: Vec<u64>,
}

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        let mut p = lock(&self.services.pumps);
        for id in &self.ids {
            p.remove(id);
        }
    }
}

/// Serves one pumped callback with the call's lent data.
fn serve_pumped(p: &Pumped, lent: &Lent, file_ids: &[u64]) -> Result<Vec<u8>, RemoteError> {
    match &p.req {
        HostRequest::ReadFile { id, offset, len } => {
            let i = file_ids
                .iter()
                .position(|f| f == id)
                .ok_or_else(|| RemoteError::new(code::INVALID, "unknown file"))?;
            let want = (*len).min(READ_CHUNK) as usize;
            if let Some(data) = lent.files.get(i) {
                let start = usize::try_from(*offset).unwrap_or(usize::MAX).min(data.len());
                let end = start.saturating_add(want).min(data.len());
                return encode_reply(&data[start..end].to_vec());
            }
            let source = lent
                .ranges
                .get(i - lent.files.len())
                .ok_or_else(|| RemoteError::new(code::INVALID, "unknown file"))?;
            let mut bytes = source
                .read_at(*offset, want)
                .map_err(|e| RemoteError::new(code::INTERNAL, format!("cannot read the file: {e}")))?;
            bytes.truncate(want);
            encode_reply(&bytes)
        }
        HostRequest::ViewSelect { filter, limit, .. } => {
            let view = lent.view.ok_or_else(|| RemoteError::new(code::INVALID, "no view for this call"))?;
            let rows: Result<Vec<WireViewRecord>, String> = serde_json::from_value::<ViewFilter>(filter.0.clone())
                .map_err(|e| format!("invalid filter: {e}"))
                .and_then(|f| view.select(&f, *limit as usize).map_err(|e| format!("{e:#}")))
                .map(|rows| {
                    rows.into_iter()
                        .map(|r| WireViewRecord {
                            event: WireEvent::of(&r.record),
                            source: r.source,
                            instance: r.instance,
                        })
                        .collect()
                });
            encode_reply(&rows)
        }
        HostRequest::ViewInstances { .. } => encode_reply(&lent.view.map(|v| v.instances()).unwrap_or_default()),
        HostRequest::ViewTimeRange { .. } => encode_reply(&lent.view.and_then(|v| v.time_range())),
        _ => Err(RemoteError::new(code::INVALID, "not a call-scoped request")),
    }
}

/// A plugin's processes.
pub struct PluginProcess {
    manifest: Manifest,
    sup: Supervisor<Child>,
    elevated: Mutex<Option<Arc<Supervisor<Child>>>>,
    spec: PluginSpec,
    /// The permissions granted now (revoking one restarts the process with fewer).
    granted: Arc<Mutex<Vec<Permission>>>,
    services: Arc<HostServices>,
    /// The settings last applied, restored when the process restarts.
    settings: Arc<Mutex<Option<serde_json::Value>>>,
    /// What the launcher reported it could not enforce at the last start (Linux: landlock).
    reported: Arc<Mutex<Vec<debrief_ipc::sandbox::Note>>>,
    /// Settings ▸ Performance's limits, read at every start.
    limits: Arc<Mutex<PluginLimits>>,
}

impl PluginProcess {
    /// The process of the plugin `manifest` describes; started on first use.
    pub fn new(manifest: Manifest, spec: PluginSpec) -> Arc<PluginProcess> {
        let process = PluginProcess::create(manifest, spec);
        // conformance: dropped-error — it can't be set already: the process was made on the line above
        let _ = process.services.plugin.set(Arc::downgrade(&process));
        process
    }

    fn create(manifest: Manifest, spec: PluginSpec) -> Arc<PluginProcess> {
        // The elevated process' forwarded standard error goes to a log of its own next to the plugin's.
        let log_name = spec
            .log
            .as_ref()
            .map_or_else(|| format!("plugin-{}", manifest.id), |l| l.name.clone());
        let services = Arc::new(HostServices {
            own_data: spec.home.as_ref().map(|h| h.data_dir.clone()),
            elevated_log: OnceLock::from(ForwardedLog::new(ChildLogSpec::new(
                format!("{log_name}-elevated"),
                ChildKind::Plugin,
            ))),
            ..HostServices::default()
        });
        let settings: Arc<Mutex<Option<serde_json::Value>>> = Arc::default();
        let granted = Arc::new(Mutex::new(spec.granted.clone()));
        let handler: Arc<dyn Handler> = services.clone();
        let restore_settings = settings.clone();
        let reported: Arc<Mutex<Vec<debrief_ipc::sandbox::Note>>> = Arc::default();
        let limits: Arc<Mutex<PluginLimits>> = Arc::default();
        let (m, s, g, r, l) = (manifest.clone(), spec.clone(), granted.clone(), reported.clone(), limits.clone());
        let watched_by = Arc::downgrade(&services);
        let start = move |stop: &Stop| {
            verify_program(&m, &s)?;
            let mut child_spec = spec_now(&m, &s, &g, false);
            lock(&l).apply(&m, &mut child_spec.spawn);
            let child = launch_until(&child_spec, handler.clone(), stop)?;
            *lock(&r) = child.sandbox_notes().to_vec();
            watched(child, watched_by.clone())
        };
        let patience = spec.patience;
        let restore = move |c: &Child, restarted: bool, stop: &Stop| {
            let values = lock(&restore_settings).clone();
            match (restarted, values) {
                (true, Some(v)) => settings_applied(c, v, patience, stop),
                _ => Ok(()),
            }
        };
        let sup = Supervisor::with_restore(spec.supervisor.clone(), start, restore);
        Arc::new(PluginProcess {
            manifest,
            sup,
            elevated: Mutex::new(None),
            spec,
            granted,
            services,
            settings,
            reported,
            limits,
        })
    }

    /// Settings ▸ Performance's limits; they apply from the process' next start.
    pub fn set_limits(&self, limits: PluginLimits) {
        *lock(&self.limits) = limits;
    }

    /// How long a start of its process may take to connect.
    pub fn connect_window(&self) -> Duration {
        self.spec.connect_window
    }

    /// The memory cap its process gets at its next start (bytes).
    pub fn memory_cap(&self) -> u64 {
        lock(&self.limits).memory_cap(&self.manifest)
    }

    /// The stop of its process over its memory cap, as the limit it broke.
    pub(crate) fn over_memory(&self, u: &MemoryUse) -> LimitExceeded {
        lock(&self.limits).over_memory(&self.manifest, u)
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn id(&self) -> &str {
        &self.manifest.id
    }

    /// The process' state (not started, running, quarantined).
    pub fn status(&self) -> ChildStatus {
        self.sup.status()
    }

    /// Whether the plugin was granted `p`.
    pub fn granted(&self, p: Permission) -> bool {
        lock(&self.granted).contains(&p) && self.manifest.asks_for(p)
    }

    /// The permissions granted now.
    pub fn granted_now(&self) -> Vec<Permission> {
        lock(&self.granted).clone()
    }

    /// Changes the granted permissions: the process stops now and starts again on next use, in the sandbox of the
    /// new grants (revoking a permission takes effect at once). A call that waits for a start gets the process of the new grants.
    pub fn set_granted(&self, granted: Vec<Permission>) {
        *lock(&self.granted) = granted;
        self.start_over();
    }

    /// The sandbox its process gets with the current grants and limits.
    pub fn sandbox(&self) -> debrief_ipc::SandboxSpec {
        let mut c = spec_now(&self.manifest, &self.spec, &self.granted, false);
        lock(&self.limits).apply(&self.manifest, &mut c.spawn);
        c.spawn.sandbox
    }

    /// Its sandbox status: one line per restriction this system cannot enforce (Linux without landlock:
    /// [`debrief_ipc::sandbox::FILES_NOT_CONFINED`]), from what the host knows before the start and what the launcher
    /// reported at the last start. Empty when everything holds.
    pub fn sandbox_status(&self) -> Vec<String> {
        sandbox_status(debrief_ipc::sandbox::host_notes(&self.sandbox()), lock(&self.reported).clone())
    }

    /// Whether it is a third-party plugin (installed from a package).
    pub fn third_party(&self) -> bool {
        self.spec.home.is_some()
    }

    /// The data folder its tools get: its own private folder for a third-party plugin, else `app`.
    pub fn tool_data_dir(&self, app: Option<&std::path::Path>) -> Option<String> {
        match &self.spec.home {
            Some(h) => Some(h.data_dir.to_string_lossy().into_owned()),
            None => app.map(|d| d.to_string_lossy().into_owned()),
        }
    }

    pub(crate) fn services(&self) -> &HostServices {
        &self.services
    }

    /// Starts the process now (in the background at app start), so the first call does not wait for it.
    pub fn warm_up(&self) {
        let _ = self.sup.lease();
    }

    /// Lifts a quarantine of its processes.
    pub fn reset(&self) {
        self.sup.reset();
        if let Some(e) = lock(&self.elevated).as_ref() {
            e.reset();
        }
    }

    /// Stops its processes because the plugin ends. Whoever waits for a start hears that it was stopped.
    pub fn shutdown(&self) {
        self.each(Supervisor::shutdown);
    }

    /// Stops its processes (they start again on next use, and for whoever waits for a start now).
    pub fn start_over(&self) {
        self.each(Supervisor::start_over);
    }

    /// The process behind `peer` is taken out of use, if it still is in use.
    fn leaves(&self, peer: &Peer) {
        log::info!(Plugin = self.id(); "The process of a plugin did not stop a call after a cancel. Nobody needs it any more, so the next call gets a fresh one");
        self.each(|sup| sup.retire_if(|c| c.peer() == peer));
    }

    fn each(&self, act: impl Fn(&Supervisor<Child>)) {
        act(&self.sup);
        let elevated = lock(&self.elevated).clone();
        if let Some(e) = elevated {
            act(&e);
        }
    }

    pub(crate) fn remember_settings(&self, values: serde_json::Value) {
        *lock(&self.settings) = Some(values);
    }

    fn elevated_sup(&self) -> Arc<Supervisor<Child>> {
        lock(&self.elevated)
            .get_or_insert_with(|| {
                let (manifest, spec, granted) = (self.manifest.clone(), self.spec.clone(), self.granted.clone());
                let services = self.services.clone();
                let handler: Arc<dyn Handler> = Arc::new(ElevatedServices(services.clone()));
                let mut cfg = self.spec.supervisor.clone();
                cfg.label = format!("{} (elevated)", cfg.label);
                cfg.start_while_wanted = true;
                Arc::new(Supervisor::new(cfg, move |stop| {
                    if let Some(log) = services.elevated_log.get() {
                        log.restart();
                    }
                    let child = launch_until(&spec_now(&manifest, &spec, &granted, true), handler.clone(), stop)?;
                    watched(child, Arc::downgrade(&services))
                }))
            })
            .clone()
    }

    /// Runs `tool op` in the elevated process for the plugin's normal process: only an operation the manifest
    /// declares elevated, with the app's data folder of the tool's last call. Work for no call never starts the process: nobody asked for
    /// the prompt.
    fn invoke_elevated(&self, tool: &str, op: &str, args: Json, work: WorkFor, unwanted: &dyn Fn() -> bool) -> Result<Json, ToolFail> {
        let fail = |message: String| ToolFail { reason: None, message };
        let op_spec = self
            .manifest
            .tools
            .iter()
            .find(|t| t.id == tool)
            .and_then(|t| t.ops.iter().find(|o| o.name == op && o.elevated));
        let Some(op_spec) = op_spec else {
            return Err(fail(format!(
                "\"{tool} {op}\" is not an elevated operation of plugin \"{}\"",
                self.id()
            )));
        };
        let data_dir = self.services.data_dir_of(tool).map(|d| d.to_string_lossy().into_owned());
        let req = PluginRequest::InvokeTool {
            tool: tool.into(),
            op: op.into(),
            args,
            data_dir,
        };
        let lent = Lent {
            cancelled: Some(unwanted),
            runs_in: match work {
                WorkFor::Call(_) => RunsIn::of(op_spec),
                WorkFor::NoCall => RunsIn::of(op_spec).unasked(),
            },
            ..Lent::default()
        };
        match self.asked::<Result<Json, ToolFail>>(req, &lent) {
            Ok(r) => r,
            Err(IpcError::Denied(m)) => Err(ToolFail {
                reason: Some(FailureReason::Denied),
                message: m,
            }),
            Err(e) => Err(fail(format!("{tool} {op} (elevated): {e}"))),
        }
    }

    /// One call, on the elevated process when `elevated`.
    pub fn call<Rep: serde::de::DeserializeOwned>(&self, req: PluginRequest, elevated: bool) -> Result<Rep, IpcError> {
        let lent = Lent {
            runs_in: if elevated { RunsIn::Elevated } else { RunsIn::Normal },
            ..Lent::default()
        };
        self.asked(req, &lent)
    }

    /// A call of the normal process, for `import` if it is for one.
    pub(crate) fn ask<Rep: serde::de::DeserializeOwned>(&self, req: PluginRequest, import: Option<Importing>) -> Result<Rep, IpcError> {
        self.asked(req, &Lent { import, ..Lent::default() })
    }

    /// One call that lends the plugin no data and streams nothing.
    pub(crate) fn asked<Rep: serde::de::DeserializeOwned>(&self, req: PluginRequest, lent: &Lent) -> Result<Rep, IpcError> {
        self.call_lending(|_, _| req, lent, |_| Err(IpcError::Protocol("unexpected item".into())))
    }

    /// A streamed call whose callbacks are served on this thread with `lent`; `on_item` receives each item.
    /// Returns the answer. It has no limit in time: it is given up only when the process no longer works ([`Working`]), or cancelled.
    pub(crate) fn call_lending<Rep: serde::de::DeserializeOwned>(
        &self,
        make: impl FnOnce(&[HostFileRef], u64) -> PluginRequest,
        lent: &Lent,
        mut on_item: impl FnMut(Vec<u8>) -> Result<(), IpcError>,
    ) -> Result<Rep, IpcError> {
        let (tx, rx) = mpsc::channel::<Pumped>();
        let mut reg = Registration {
            services: &self.services,
            ids: Vec::new(),
        };
        let lens = lent.files.iter().map(|f| f.len() as u64).chain(lent.ranges.iter().map(|r| r.len()));
        let files: Vec<HostFileRef> = lens
            .map(|len| {
                let id = self.services.ticket();
                reg.ids.push(id);
                HostFileRef { id, len }
            })
            .collect();
        let ticket = self.services.ticket();
        reg.ids.push(ticket);
        {
            let mut p = lock(&self.services.pumps);
            for id in &reg.ids {
                p.insert(*id, tx.clone());
            }
        }
        drop(tx);
        let file_ids: Vec<u64> = files.iter().map(|f| f.id).collect();
        let req = make(&files, ticket);
        let elevated = (lent.runs_in != RunsIn::Normal).then(|| self.elevated_sup());
        let sup = elevated.as_deref().unwrap_or(&self.sup);
        loop {
            let held = self.held(sup, lent)?;
            let answer = match self.begun(&held, &req) {
                Ok(Some(stream)) => self.answer(&held, stream, lent, &rx, &file_ids, &mut on_item),
                Ok(None) => {
                    // It was taken out of use a moment ago: the next one is another process.
                    sup.retire(&held.lease);
                    continue;
                }
                Err(e) => Err(e),
            };
            return answer.map_err(|e| sup.failed(&held.lease, e));
        }
    }

    /// Sends the call and lists it, in one step: what the plugin asks on its behalf finds it. `None` when the process was taken out of use.
    fn begun(&self, held: &Leased, req: &PluginRequest) -> Result<Option<CallStream>, IpcError> {
        let peer = held.lease.conn.peer();
        lock(&self.services.needs).begins(peer, || {
            let stream = peer.stream_request(req, CREDIT)?;
            Ok((stream.id(), stream))
        })
    }

    /// The process, started when there is none. A Cancel ends the wait, and after [`Patience::tell`] whoever
    /// waits hears for what.
    fn held<'s>(&self, sup: &'s Supervisor<Child>, lent: &Lent) -> Result<Leased<'s>, IpcError> {
        if lent.runs_in == RunsIn::ElevatedIfItRuns {
            let lease = sup.running().ok_or(IpcError::NotRunning)?;
            return Ok(Leased { sup, lease });
        }
        let (since, mut shown) = (Instant::now(), None);
        let lease = sup.lease_while(|| {
            if shown.is_none() && since.elapsed() >= self.spec.patience.tell {
                shown = Some(lent.told(&self.manifest.name));
            }
            !lent.asked_to_stop()
        })?;
        Ok(Leased { sup, lease })
    }

    /// Waits for the answer ([`waiting::answer`]), and serves what the plugin asks meanwhile. A process that is asked to stop a call and
    /// does not in time is taken out of use as soon as nobody else needs it ([`Needs`]), so an import of somebody else goes on.
    fn answer<Rep: serde::de::DeserializeOwned>(
        &self,
        held: &Leased,
        mut stream: CallStream,
        lent: &Lent,
        asks: &mpsc::Receiver<Pumped>,
        file_ids: &[u64],
        on_item: &mut dyn FnMut(Vec<u8>) -> Result<(), IpcError>,
    ) -> Result<Rep, IpcError> {
        let c = &held.lease.conn;
        let peer = c.peer();
        let call = stream.id();
        let mut caller = PluginCaller {
            process: self,
            lent,
            asks,
            file_ids,
            conn: peer,
            call,
            on_item,
            shown: None,
        };
        let answer = waiting::answer(&mut stream, Working::on(c.pid(), self.spec.patience), PUMP_POLL, &mut caller);
        drop(caller);
        let how = match &answer {
            Err(NoAnswer::StillRuns) => Ended::GivenUp,
            Err(NoAnswer::EndedAfterCancel(_)) => Ended::Broken,
            Err(NoAnswer::Failed(e)) if e.is_process_failure() => Ended::Broken,
            Ok(_) | Err(NoAnswer::Cancelled | NoAnswer::Failed(_)) => Ended::Answered,
        };
        let (process, lost) = lock(&self.services.needs).ends(peer, call, how);
        self.services.lost(lost);
        match (process, how) {
            // Who supervises it ends it.
            (_, Ended::Broken) if matches!(answer, Err(NoAnswer::Failed(_))) => {}
            (_, Ended::Broken) => {
                log::info!(Plugin = self.id(); "A call was cancelled, and the plugin's process ended before it answered");
                held.sup.retire(&held.lease);
            }
            (Process::Leaves, _) => {
                log::info!(Plugin = self.id(); "A call was cancelled, and the plugin's process is taken out of use, because nobody needs it");
                held.sup.retire(&held.lease);
            }
            (Process::Stays, Ended::GivenUp) => {
                log::info!(Plugin = self.id(); "A plugin's process did not stop a call after a cancel, and stays until nobody else needs it");
            }
            (Process::Stays, _) => {}
        }
        match answer {
            Ok(b) => debrief_ipc::wire::decode(&b).map_err(|e| IpcError::Protocol(format!("{}: {e}", peer.label()))),
            Err(NoAnswer::Failed(e)) => Err(e),
            Err(NoAnswer::Cancelled | NoAnswer::StillRuns | NoAnswer::EndedAfterCancel(_)) => Err(IpcError::Cancelled),
        }
    }
}

/// `child`, and a thread that waits for its end: what it held is over then, also when nobody calls the plugin any more.
fn watched(child: Child, services: Weak<HostServices>) -> Result<Child, IpcError> {
    let peer = child.peer().clone();
    std::thread::Builder::new()
        .name("debrief-plugin-ends".into())
        .spawn(move || {
            peer.wait_closed(None);
            if let Some(services) = services.upgrade() {
                services.forget_ended();
            }
        })
        .map_err(|e| IpcError::Spawn(format!("there is no thread to watch its process: {e}")))?;
    Ok(child)
}

/// Who waits for a plugin's answer: serves what the plugin asks, and tells the person when nothing is heard from it.
struct PluginCaller<'a> {
    process: &'a PluginProcess,
    lent: &'a Lent<'a>,
    asks: &'a mpsc::Receiver<Pumped>,
    file_ids: &'a [u64],
    conn: &'a Peer,
    call: u64,
    on_item: &'a mut dyn FnMut(Vec<u8>) -> Result<(), IpcError>,
    shown: Option<Told<'a>>,
}

impl Caller for PluginCaller<'_> {
    /// Known here before the plugin hears it, so it can't ask for an elevated operation in between.
    fn cancelled(&self) -> bool {
        let cancelled = self.lent.asked_to_stop();
        if cancelled {
            lock(&self.process.services.needs).cancelled(self.conn, self.call);
        }
        cancelled
    }

    fn item(&mut self, bytes: Vec<u8>) -> Result<(), IpcError> {
        (self.on_item)(bytes)
    }

    fn meanwhile(&mut self, quiet: Option<Duration>) -> Meanwhile {
        let mut now = Meanwhile::default();
        while let Ok(p) = self.asks.try_recv() {
            now.asked = true;
            let _ = p.reply.send(serve_pumped(&p, self.lent, self.file_ids));
        }
        now.waits_for_us = lock(&self.process.services.needs).waits_for_elevated(self.conn, self.call);
        let waits = !now.asked && quiet.is_some_and(|q| q >= self.process.spec.patience.tell);
        if waits != self.shown.is_some() {
            self.shown = waits.then(|| self.lent.told(&self.process.manifest.name));
        }
        now
    }
}

/// Gives a process that was started again its settings. It is waited for as every call is, until the start is stopped.
fn settings_applied(c: &Child, values: serde_json::Value, patience: Patience, stop: &Stop) -> Result<(), IpcError> {
    struct Starts<'a>(&'a Stop);
    impl Caller for Starts<'_> {
        fn cancelled(&self) -> bool {
            self.0.asked()
        }
        fn item(&mut self, _: Vec<u8>) -> Result<(), IpcError> {
            Ok(())
        }
    }
    let req = PluginRequest::ApplySettings { values: Json(values) };
    let mut stream = c.peer().stream_request(&req, CREDIT)?;
    match waiting::answer(&mut stream, Working::on(c.pid(), patience), PUMP_POLL, &mut Starts(stop)) {
        Ok(_) => Ok(()),
        Err(NoAnswer::Failed(e)) => Err(e),
        Err(NoAnswer::Cancelled | NoAnswer::StillRuns | NoAnswer::EndedAfterCancel(_)) => Err(IpcError::Cancelled),
    }
}

/// Refuses to start a third-party plugin whose program is not the one that was installed.
fn verify_program(manifest: &Manifest, spec: &PluginSpec) -> Result<(), IpcError> {
    let Some(expected) = spec.program_sha256 else {
        return Ok(());
    };
    match sha256_of(&spec.exe) {
        Ok(actual) if actual == expected => Ok(()),
        Ok(_) => Err(IpcError::Spawn(format!(
            "the program of plugin \"{}\" changed after it was installed, so Debrief does not run it; reinstall the plugin",
            manifest.id
        ))),
        Err(e) => Err(IpcError::Spawn(format!(
            "cannot check the program of plugin \"{}\" ({}): {e}; reinstall the plugin",
            manifest.id,
            spec.exe.display()
        ))),
    }
}

/// The status lines of `host` and `reported` notes: gaps only (not information), each once; a file gap the
/// launcher reported replaces the host's own guess about files.
fn sandbox_status(host: Vec<debrief_ipc::sandbox::Note>, reported: Vec<debrief_ipc::sandbox::Note>) -> Vec<String> {
    use debrief_ipc::sandbox::Gap;
    let reported_files = reported.iter().any(|n| n.gap == Gap::Files);
    let mut lines: Vec<String> = Vec::new();
    for n in host
        .into_iter()
        .filter(|n| !(reported_files && n.gap == Gap::Files))
        .chain(reported)
    {
        if n.gap != Gap::Info && !lines.contains(&n.message) {
            lines.push(n.message);
        }
    }
    lines
}

/// The plugin's own program folder as its working folder, never the shared temp folder (another local user could plant
/// files there). A bare program name has an empty parent, which would fail the spawn: then the folder is not set.
fn program_folder(exe: &std::path::Path) -> Option<PathBuf> {
    exe.parent().filter(|p| !p.as_os_str().is_empty()).map(std::path::Path::to_path_buf)
}

/// The child spec of a plugin's process that starts now: with the permissions that are granted now.
fn spec_now(manifest: &Manifest, spec: &PluginSpec, granted: &Mutex<Vec<Permission>>, elevated: bool) -> ChildSpec {
    child_spec(manifest, spec, &lock(granted), elevated)
}

fn child_spec(manifest: &Manifest, spec: &PluginSpec, granted: &[Permission], elevated: bool) -> ChildSpec {
    let label = if elevated {
        format!("plugin \"{}\" (elevated)", manifest.id)
    } else {
        format!("plugin \"{}\"", manifest.id)
    };
    let mut s = SpawnSpec::new(spec.exe.clone(), label);
    s.args = spec.args.clone();
    s.current_dir = program_folder(&spec.exe);
    s.endpoint_prefix = debrief_ipc::endpoint::prefix::PLUGIN.into();
    s.connect_window = spec.connect_window;
    s.log = if elevated { None } else { spec.log.clone() };
    s.sandbox = match &spec.home {
        Some(home) => {
            s.current_dir = Some(home.program_dir.clone());
            sandbox_for_third_party(manifest, granted, home)
        }
        None => sandbox_for(manifest, granted, elevated),
    };
    let mut c = ChildSpec::new(s);
    c.peer.protocol = debrief_plugin_api::PROTOCOL;
    if elevated {
        c.role = ELEVATED_ROLE.into();
    }
    if elevated && spec.elevate {
        c.elevation = Elevation::Required {
            reason: format!("{} needs administrator rights for this", manifest.name),
        };
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use debrief_ipc::sandbox::{Gap, Note, FILES_NOT_CONFINED};

    #[test]
    fn the_sandbox_status_lists_each_gap_once_and_prefers_what_the_launcher_reported() {
        assert!(sandbox_status(Vec::new(), Vec::new()).is_empty());
        let host = vec![
            Note::new(Gap::Files, FILES_NOT_CONFINED),
            Note::new(Gap::Info, "how it is enforced"),
        ];
        assert_eq!(sandbox_status(host.clone(), Vec::new()), [FILES_NOT_CONFINED]);
        assert_eq!(
            sandbox_status(host.clone(), vec![Note::new(Gap::Files, FILES_NOT_CONFINED)]),
            [FILES_NOT_CONFINED]
        );
        let partly = Note::new(Gap::Files, "landlock is only partly supported");
        let seccomp = Note::new(Gap::Syscalls, "seccomp is not available");
        assert_eq!(
            sandbox_status(host, vec![partly.clone(), seccomp.clone()]),
            [partly.message, seccomp.message]
        );
    }

    #[test]
    fn a_bare_program_name_sets_no_working_folder_instead_of_an_empty_one() {
        assert_eq!(program_folder(std::path::Path::new("p.exe")), None);
        assert_eq!(program_folder(std::path::Path::new("")), None);
        assert_eq!(
            program_folder(&std::path::Path::new("plugins").join("p.exe")),
            Some(PathBuf::from("plugins"))
        );
    }

    /// A plugin without a home of its own starts in its program's folder, never in the shared temp folder.
    #[test]
    fn a_plugin_without_a_home_does_not_start_in_the_shared_temp_folder() {
        let exe = std::path::Path::new("plugins").join("p.exe");
        let spec = PluginSpec::new(exe.clone(), "p.cwd");
        let c = child_spec(&manifest_of("p.cwd", None), &spec, &[], false);
        assert_eq!(c.spawn.current_dir.as_deref(), exe.parent());
    }

    fn manifest_of(id: &str, memory: Option<u64>) -> Manifest {
        let mut m: Manifest = serde_json::from_value(serde_json::json!({
            "id": id, "name": "X", "version": "1.0.0", "protocol": debrief_plugin_api::PROTOCOL,
            "permissions": [], "importers": [], "configParsers": [], "markerKinds": [], "annotators": [],
            "transforms": [], "tools": [], "profileImporters": [], "documentImporters": []
        }))
        .unwrap();
        m.memory_limit = memory;
        m
    }

    #[test]
    fn the_users_cap_wins_over_the_manifest_which_wins_over_the_default() {
        const MB: u64 = 1 << 20;
        let asks = manifest_of("p.asks", Some(2048 * MB));
        let quiet = manifest_of("p.quiet", None);
        let none = PluginLimits::default();
        assert_eq!(none.memory_cap(&quiet), crate::sandbox::DEFAULT_MEMORY_LIMIT);
        assert_eq!(none.memory_cap(&asks), 2048 * MB);
        let mut l = PluginLimits {
            default_memory: Some(768 * MB),
            ..PluginLimits::default()
        };
        assert_eq!((l.memory_cap(&quiet), l.memory_cap(&asks)), (768 * MB, 2048 * MB));
        // The limit that stopped a plugin is the one that raises its cap.
        let used = MemoryUse {
            used: 800 * MB,
            peak: 900 * MB,
            limit: 768 * MB,
        };
        let id = |l: &PluginLimits, m: &Manifest| l.over_memory(m, &used).id;
        assert_eq!(
            (id(&l, &quiet), id(&l, &asks)),
            (limits::PLUGIN_MEMORY.id, limits::PLUGIN_OWN_MEMORY.id)
        );
        let stop = l.over_memory(&quiet, &used);
        assert_eq!(
            (stop.limit, stop.reached),
            (Quantity::Bytes(768 * MB), Some(Quantity::Bytes(800 * MB)))
        );
        l.memory.insert("p.asks".into(), 512 * MB);
        l.memory.insert("p.quiet".into(), 1);
        assert_eq!(
            l.over_memory(&quiet, &used).id,
            limits::PLUGIN_OWN_MEMORY.id,
            "the user's own cap for it"
        );
        assert_eq!(l.memory_cap(&asks), 512 * MB, "the user's override wins");
        assert_eq!(
            l.memory_cap(&quiet),
            debrief_plugin_api::sandbox::MIN_MEMORY_LIMIT,
            "within the bounds every plugin gets"
        );
        l.memory.insert("p.quiet".into(), u64::MAX);
        assert_eq!(l.memory_cap(&quiet), debrief_plugin_api::manifest::MAX_MEMORY_LIMIT);
    }

    /// What Jobs was told.
    #[derive(Default)]
    struct Jobs(Mutex<Vec<&'static str>>);

    impl debrief_plugin_api::tools::TaskSink for Jobs {
        fn started(&self, _: &str, _: &ToolTask) {
            lock(&self.0).push("started");
        }
        fn progress(&self, _: &str, _: &str, _: Option<f32>) {}
        fn finished(&self, _: &str, _: &str) {
            lock(&self.0).push("over");
        }
    }

    /// A connection to a process that only listens, and the process's end of it: the connection is open for as long as that is there.
    fn connected(rt: &tokio::runtime::Runtime) -> (Peer, tokio::io::DuplexStream) {
        let options = debrief_ipc::peer::PeerOptions::new("a plugin");
        let (ours, theirs) = tokio::io::duplex(1024);
        let peer = Peer::start(ours, Arc::new(debrief_ipc::peer::NoCalls), options, rt.handle());
        (peer, theirs)
    }

    /// Jobs shows no task of a process that ended, or of a call that is over, at the moment when the task began.
    #[test]
    fn a_task_that_begins_as_its_process_ends_is_over() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        for (work, closed, says) in [
            (WorkFor::NoCall, false, &["started"][..]),
            (WorkFor::NoCall, true, &["started", "over"]),
            (WorkFor::Call(1), false, &["started", "over"]),
        ] {
            let (peer, _process) = connected(&rt);
            if closed {
                peer.close();
            }
            let (jobs, services) = (Arc::new(Jobs::default()), HostServices::default());
            services.remember_tool("fake.tool", &ToolCtx::new(None, jobs.clone()));
            let task = ToolTask {
                id: "recording".into(),
                label: "A recording".into(),
                kind: "perfmon".into(),
                stoppable: true,
            };
            let begun = services.task_started(&peer, work, "fake.tool".into(), &task);
            assert_eq!(begun.is_ok(), work == WorkFor::NoCall, "{work:?}");
            assert_eq!(lock(&jobs.0).as_slice(), says, "{work:?}, closed: {closed}");
            let held = lock(&services.needs).forget(|_| true).len();
            assert_eq!(held, usize::from(says.len() == 1), "{work:?}, closed: {closed}");
        }
    }

    /// Looks, each time that it is told of a task, whether the book of the tools' calls is free.
    #[derive(Default)]
    struct LooksAtTheBook {
        services: OnceLock<Weak<HostServices>>,
        told: Mutex<Vec<(&'static str, bool)>>,
    }

    impl LooksAtTheBook {
        fn told(&self, what: &'static str) {
            let services = self.services.get().and_then(Weak::upgrade).expect("the services are there");
            let free = services.tasks.try_lock().is_ok();
            lock(&self.told).push((what, free));
        }
    }

    impl TaskSink for LooksAtTheBook {
        fn started(&self, _: &str, _: &ToolTask) {
            self.told("started");
        }
        fn progress(&self, _: &str, _: &str, _: Option<f32>) {
            self.told("progress");
        }
        fn finished(&self, _: &str, _: &str) {
            self.told("finished");
        }
    }

    /// Whoever hears of a task may call a tool of the plugin at once, which writes into the book.
    #[test]
    fn the_book_of_the_calls_is_free_while_jobs_is_told_of_a_task() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (sink, services) = (Arc::new(LooksAtTheBook::default()), Arc::new(HostServices::default()));
        sink.services.set(Arc::downgrade(&services)).unwrap();
        services.remember_tool("fake.tool", &ToolCtx::new(None, sink.clone()));
        let options = || debrief_ipc::peer::PeerOptions::new("a plugin");
        let (ours, theirs) = tokio::io::duplex(1024);
        let host = Peer::start(ours, services.clone(), options(), rt.handle());
        let plugin = Peer::start(theirs, Arc::new(debrief_ipc::peer::NoCalls), options(), rt.handle());
        let ask = |req: HostRequest| {
            let answer: Result<(), _> = plugin.request(&req, Some(paddock_testkit::HANG_GUARD));
            answer.expect("the host answers");
        };
        let (tool, id) = (|| "fake.tool".to_string(), || "recording".to_string());
        let task = ToolTask {
            id: id(),
            label: "A recording".into(),
            kind: "perfmon".into(),
            stoppable: true,
        };
        services.task_started(&host, WorkFor::NoCall, tool(), &task).unwrap();
        ask(HostRequest::TaskProgress {
            tool: tool(),
            task: id(),
            fraction: None,
        });
        ask(HostRequest::TaskFinished { tool: tool(), task: id() });
        services.lost(vec![Held::Task { tool: tool(), task: id() }]);
        let told = [("started", true), ("progress", true), ("finished", true), ("finished", true)];
        assert_eq!(lock(&sink.told).as_slice(), told);
    }

    /// Call 1 runs in a process, and Debrief's own code panics while it does `work` for it.
    fn panics_in(work: impl Fn(&HostServices, &Peer, WorkFor)) -> (HostServices, Peer) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (services, (peer, _process)) = (HostServices::default(), connected(&rt));
        let begun = lock(&services.needs).begins(&peer, || Ok::<_, IpcError>((1, ())));
        assert_eq!(begun.unwrap(), Some(()));
        let work = std::panic::AssertUnwindSafe(|| work(&services, &peer, WorkFor::Call(1)));
        assert!(std::panic::catch_unwind(work).is_err());
        (services, peer)
    }

    #[test]
    fn a_call_waits_for_no_elevated_operation_after_a_panic() {
        let (services, peer) = panics_in(|services, peer, call| {
            let _ = services.while_elevated(peer, call, || {
                assert!(lock(&services.needs).waits_for_elevated(peer, 1));
                panic!("between its begin and its end")
            });
        });
        assert!(!lock(&services.needs).waits_for_elevated(&peer, 1));
    }

    /// Two calls run in a process that does nothing. The one that an elevated operation runs for is excused for as long as that runs, and
    /// the other one is not.
    #[test]
    fn only_the_call_that_waits_for_an_elevated_operation_is_excused() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (peer, _process) = connected(&rt);
        let p = PluginProcess::new(manifest_of("p.waits", None), PluginSpec::new("/no/program", "p.waits"));
        for call in [1, 2] {
            let begun = lock(&p.services.needs).begins(&peer, || Ok::<_, IpcError>((call, ())));
            assert_eq!(begun.unwrap(), Some(()));
        }
        let (_, asks) = mpsc::channel();
        let excused = || {
            [1, 2].map(|call| {
                let mut caller = PluginCaller {
                    process: &p,
                    lent: &Lent::default(),
                    asks: &asks,
                    file_ids: &[],
                    conn: &peer,
                    call,
                    on_item: &mut |_| Ok(()),
                    shown: None,
                };
                caller.meanwhile(None).waits_for_us
            })
        };
        assert_eq!(excused(), [false, false]);
        assert_eq!(p.services.while_elevated(&peer, WorkFor::Call(1), excused), Ok([true, false]));
        assert_eq!(excused(), [false, false]);
    }

    #[test]
    fn a_process_holds_no_file_after_a_panic() {
        let (services, _) = panics_in(|services, peer, call| {
            let _ = services.while_held(peer, call, &Held::Output(7), || panic!("between its begin and its end"));
        });
        assert_eq!(lock(&services.needs).forget(|_| true), []);
    }

    #[test]
    fn limits_reach_the_sandbox_of_the_next_start() {
        let p = PluginProcess::new(manifest_of("p.limits", None), PluginSpec::new("/no/program", "p.limits"));
        assert_eq!(p.sandbox().memory_limit, Some(crate::sandbox::DEFAULT_MEMORY_LIMIT));
        assert_eq!(p.sandbox().cpu_rate_percent, None);
        let mut l = PluginLimits {
            cpu_rate_percent: Some(25),
            ..PluginLimits::default()
        };
        l.memory.insert("p.limits".into(), 300 << 20);
        p.set_limits(l.clone());
        assert_eq!(p.sandbox().memory_limit, Some(300 << 20));
        assert_eq!(p.memory_cap(), 300 << 20);
        assert_eq!(p.sandbox().cpu_rate_percent, Some(25));
        // 100% is no limit at all.
        l.cpu_rate_percent = Some(100);
        p.set_limits(l);
        assert_eq!(p.sandbox().cpu_rate_percent, None);
    }

    #[test]
    fn a_plugin_that_never_started_has_the_status_the_host_can_tell() {
        let m: Manifest = serde_json::from_value(serde_json::json!({
            "id": "com.example.x", "name": "X", "version": "1.0.0", "protocol": debrief_plugin_api::PROTOCOL,
            "permissions": [], "importers": [], "configParsers": [], "markerKinds": [], "annotators": [],
            "transforms": [], "tools": [], "profileImporters": [], "documentImporters": []
        }))
        .unwrap();
        let p = PluginProcess::new(m, PluginSpec::new("/no/program", "com.example.x"));
        let expected: Vec<String> = debrief_ipc::sandbox::host_notes(&p.sandbox())
            .into_iter()
            .map(|n| n.message)
            .collect();
        assert_eq!(p.sandbox_status(), expected);
        if debrief_ipc::sandbox::files_confinable() {
            assert!(p.sandbox_status().is_empty());
        } else {
            assert_eq!(p.sandbox_status(), [FILES_NOT_CONFINED]);
        }
    }
}
