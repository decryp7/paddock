//! Starting a child process the supervisor owns: below-normal priority, no console window, a cleared
//! environment, killed with Debrief (a job object with KILL_ON_JOB_CLOSE on Windows, which also carries the
//! sandbox's limits; on Unix the child exits when its stdin, the lifeline, closes). [`crate::launch`] writes its
//! bootstrap to stdin and accepts its connection.

//!
//! With [`SpawnSpec::log`] the child's standard error is captured into its [`crate::child_log`] (with start
//! and exit lines); without it, standard error is discarded.

use crate::child_log::{self, ChildLog, ChildLogSpec, Exit};
use crate::memory_watch::MemoryUse;
use crate::memory_watch::{MemoryEvent, MemoryListener, MemoryWatch, Verdict};
use crate::IpcError;
use std::io::{BufRead, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Longest piece of a child's standard error read as one line.
const MAX_STDERR_LINE: u64 = 8 * 1024;
/// How long the standard error reader waits for the OS to publish an exit status after end of output.
const EXIT_WAIT: Duration = Duration::from_secs(2);

/// Environment variables every child gets by default ([`SpawnSpec::keep_env`]): what the OS and the
/// runtime need, and the coverage profile path so instrumented test builds can report. Nothing else of
/// Debrief's environment (tokens, proxies, user variables) reaches a child unless it is named.
pub const KEPT_ENV: &[&str] = &[
    "PATH",
    "SystemRoot",
    "SYSTEMROOT",
    "windir",
    "TEMP",
    "TMP",
    "TMPDIR",
    "LANG",
    "LC_ALL",
    "RUST_BACKTRACE",
    "LLVM_PROFILE_FILE",
    "CARGO_LLVM_COV",
    "XDG_RUNTIME_DIR",
];

/// How long a child whose lifeline was cut may take to exit before it is killed: the child's own stop budget plus a
/// margin ([`crate::child::STOP_BUDGET`], [`crate::child::STOP_MARGIN`]). A grace shorter than the budget killed the store
/// worker in the middle of its exit; a child that stops sooner ends the wait with it.
pub const KILL_GRACE: Duration = crate::child::STOP_BUDGET.saturating_add(crate::child::STOP_MARGIN);

/// How to start a child.
#[derive(Debug, Clone)]
pub struct SpawnSpec {
    pub exe: PathBuf,
    pub args: Vec<String>,
    /// Extra environment.
    pub env: Vec<(String, String)>,
    /// The only variables of Debrief's environment the child inherits (default [`KEPT_ENV`]); every child
    /// starts from an empty environment plus these and `env`, so it learns nothing ambient.
    pub keep_env: &'static [&'static str],
    /// Working directory (default: inherited).
    pub current_dir: Option<PathBuf>,
    /// Names the process in messages: "the AI engine", "plugin \"x\"".
    pub label: String,
    /// Prefix of the private address (see [`PrivateEndpoint::create_named`]).
    pub endpoint_prefix: String,
    /// How long the child may use no processor time until its handshake is done ([`UNTIL_CONNECTED`]: it is waited for until it connects or
    /// exits). One that uses it is waited for; one that only waits,
    /// for a slow disk for example, counts as doing nothing.
    pub connect_window: Duration,
    /// Run at below-normal priority so the analysis stays responsive.
    pub below_normal_priority: bool,
    /// Capture standard error into this child log (see [`crate::child_log`]); `None` discards it.
    pub log: Option<ChildLogSpec>,
    /// The child's sandbox: the launcher applies its job limits (Windows), the child the rest
    /// ([`crate::sandbox`]).
    pub sandbox: crate::sandbox::SandboxSpec,
    /// Hears what the memory watcher sees of a capped child (the warning at 80%, the stop, the peak at the end; see
    /// [`crate::memory_watch`]). Ignored without a memory cap.
    pub memory_listener: Option<MemoryListener>,
    /// The private socket the child connects to (Unix; set by [`crate::launch::launch`]): the one socket a contained
    /// macOS child's sandbox profile lets it reach.
    pub ipc_socket: Option<PathBuf>,
}

/// A connect window without an end: the host waits until the child connects or exits. For tests, whose children
/// start late on a loaded machine: a fixed window then stopped a child that was still starting, and every restart
/// started late again (CI 7096). The test runner's hang detector, not a clock, ends a child that never connects.
pub const UNTIL_CONNECTED: Duration = Duration::MAX;

/// The product's connect window: how long a starting child may do nothing at all before the launch gives up. An exit ends the wait at once,
/// and a child that uses processor time or reads or writes something is waited for. Tests that start a fresh binary use [`UNTIL_CONNECTED`]
/// (ADR 0071).
pub const DEFAULT_CONNECT_WINDOW: Duration = paddock_proc::STALL;

impl SpawnSpec {
    pub fn new(exe: impl Into<PathBuf>, label: impl Into<String>) -> SpawnSpec {
        SpawnSpec {
            exe: exe.into(),
            args: Vec::new(),
            env: Vec::new(),
            keep_env: KEPT_ENV,
            current_dir: None,
            label: label.into(),
            endpoint_prefix: crate::endpoint::prefix::DEFAULT.into(),
            connect_window: DEFAULT_CONNECT_WINDOW,
            below_normal_priority: true,
            log: None,
            sandbox: crate::sandbox::SandboxSpec::unrestricted(),
            memory_listener: None,
            ipc_socket: None,
        }
    }
}

/// The exit line of one child, written once (by whoever sees the exit first).
struct ExitNote {
    log: Arc<ChildLog>,
    pid: u32,
    written: AtomicBool,
    /// Debrief asked the child to stop: whatever its status, it was stopped by Debrief.
    stopping: AtomicBool,
}

impl ExitNote {
    fn write(&self, status: Option<ExitStatus>) {
        if self.written.swap(true, Ordering::SeqCst) {
            return;
        }
        let exit = if self.stopping.load(Ordering::SeqCst) {
            Exit::StoppedByDebrief
        } else {
            status.as_ref().map(Exit::of).unwrap_or(Exit::Unknown)
        };
        self.log.exited(Some(self.pid), exit);
    }
}

/// The OS process behind a [`ChildProcess`]: started by the standard library, or (a contained child on Windows) in
/// an AppContainer by [`crate::contain`].
enum OsChild {
    /// The child and, read right after the spawn (while no one could have reaped it), its identity.
    Std(Child, Option<paddock_proc::ProcessId>),
    #[cfg(windows)]
    Contained(crate::contain::Contained),
}

impl OsChild {
    /// Who it is for the system. `None`: when it started can't be read.
    fn identity(&self) -> Option<paddock_proc::ProcessId> {
        match self {
            OsChild::Std(_, id) => *id,
            // Its handle is open, so nobody else has this number yet.
            #[cfg(windows)]
            OsChild::Contained(c) => paddock_proc::ProcessId::of(c.id()),
        }
    }

    fn id(&self) -> u32 {
        match self {
            OsChild::Std(c, _) => c.id(),
            #[cfg(windows)]
            OsChild::Contained(c) => c.id(),
        }
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "the liveness check of a held child, reaping it if it ended; most callers look once or with the memory sample, but the exit note and the kill grace poll it (the try_wait class, to move to an event wait in the class fix)"
    )]
    fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        match self {
            OsChild::Std(c, _) => c.try_wait(),
            #[cfg(windows)]
            OsChild::Contained(c) => c.try_wait(),
        }
    }

    /// Ends the child's whole process group and tree (Unix: every child is the leader of its own group, see
    /// [`ChildProcess::spawn`]), so what it started (a grandchild of the worker) ends with it even when its
    /// own clean-up never runs. It goes by the child's identity ([`paddock_proc::kill_tree`]): a leader that was
    /// reaped and whose pid was handed on is left alone. Without an identity (its start time could not be read) a child
    /// that is not reaped yet is still ours: its group is ended through its pid (`unreaped`). On Windows the job object
    /// ends the tree too; the identity is the fallback when Windows gave the child no job.
    fn kill_group(&self, unreaped: bool) {
        match self {
            OsChild::Std(_, Some(id)) => {
                paddock_proc::kill_tree(*id);
            }
            OsChild::Std(c, None) if unreaped => paddock_proc::end_unreaped_group(c.id()).logged("a child process"),
            OsChild::Std(_, None) => {}
            // A contained child (Windows only) is in a job object that ends its tree.
            #[cfg(windows)]
            OsChild::Contained(_) => {}
        }
    }

    fn kill(&mut self) -> std::io::Result<()> {
        match self {
            OsChild::Std(c, _) => c.kill(),
            #[cfg(windows)]
            OsChild::Contained(c) => c.kill(),
        }
    }

    fn wait(&mut self) -> std::io::Result<ExitStatus> {
        match self {
            OsChild::Std(c, _) => c.wait(),
            #[cfg(windows)]
            OsChild::Contained(c) => c.wait(),
        }
    }
}

/// A job object on Windows; nothing elsewhere.
#[cfg(windows)]
type Job = Option<crate::job::JobGuard>;
#[cfg(not(windows))]
type Job = ();

/// A started child. Killed (and reaped) on drop.
pub struct ChildProcess {
    child: Arc<Mutex<Option<OsChild>>>,
    stdin: Mutex<Option<Box<dyn Write + Send>>>,
    pid: u32,
    label: String,
    exit_note: Option<Arc<ExitNote>>,
    /// What the child used when the host stopped it over its memory cap, once it did.
    over_memory: Arc<Mutex<Option<MemoryUse>>>,
    /// Debrief has reaped it.
    ended: Arc<AtomicBool>,
    /// The most memory the watcher saw the child use (bytes; 0 when it is not watched).
    memory_peak: Arc<AtomicU64>,
    /// What the launcher could not enforce of its sandbox.
    sandbox_notes: Vec<crate::sandbox::Note>,
    _job: Job,
}

/// How often the host looks at the memory of a capped child.
pub const MEMORY_LOOK: Duration = Duration::from_millis(200);

/// "512 MB": a memory cap for messages.
pub(crate) fn megabytes(bytes: u64) -> String {
    format!("{} MB", bytes.div_ceil(1 << 20))
}

/// What the memory watcher of one child shares with its [`ChildProcess`].
struct Watched {
    pid: u32,
    child: Arc<Mutex<Option<OsChild>>>,
    over: Arc<Mutex<Option<MemoryUse>>>,
    peak: Arc<AtomicU64>,
    log: Option<Arc<ChildLog>>,
    label: String,
    listener: Option<MemoryListener>,
}

/// Watches the real memory (`paddock_proc::process_memory`: PSS, physical footprint or private working set, never the resident
/// size, which counts pages the allocator freed; rule 26) of the child `pid` and stops it once it uses more than `limit` (the memory cap of its
/// sandbox), the same way on every platform: rlimits and job commit limits count reservations and commitments that
/// allocators make up front (see `SandboxSpec::memory_limit`). Tells the listener at 80% of the cap, at the stop and
/// when the child ends ([`crate::memory_watch`]). Ends with the child.
fn watch_memory(limit: u64, w: Watched) {
    let spawned = std::thread::Builder::new().name("debrief-child-memory".into()).spawn(move || {
        let mut watch = MemoryWatch::new(limit);
        let mut last = 0;
        let tell = |e: MemoryEvent| {
            if let Some(l) = &w.listener {
                l.tell(&w.label, e);
            }
        };
        loop {
            std::thread::sleep(MEMORY_LOOK);
            let ended = lock(&w.child).as_mut().is_none_or(|c| matches!(c.try_wait(), Ok(Some(_))));
            if ended {
                return tell(MemoryEvent::Ended(watch.ended(last)));
            }
            last = paddock_proc::process_memory(w.pid).unwrap_or(0);
            let verdict = watch.observe(last);
            w.peak.store(watch.peak(), Ordering::Relaxed);
            match verdict {
                Verdict::Fine => {}
                Verdict::Warn(u) => tell(MemoryEvent::Warning(u)),
                Verdict::Stop(u) => {
                    // Before the kill: whoever sees the connection break finds the reason.
                    *lock(&w.over) = Some(u);
                    if let Some(l) = &w.log {
                        l.record(&child_log::ChildEvent::Note(format!(
                            "Stopped: it used {} of memory, more than its cap of {}",
                            megabytes(u.used),
                            megabytes(limit)
                        )));
                    }
                    if let Some(c) = lock(&w.child).as_mut() {
                        let _ = c.kill();
                    }
                    return tell(MemoryEvent::Stopped(u));
                }
            }
        }
    });
    drop(spawned);
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Reads a child's standard error into its log until end of output, then records how it exited (unless
/// Debrief is already stopping it, which records that itself).
/// Test seam: the stderr readers of children logged under these names read their output but never record their exit, so a
/// test can stop a child whose exit nobody has noted yet (the order in which Debrief's stop and the reader race).
#[cfg(any(test, feature = "test-support"))]
static HELD_READERS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Holds the exit-recording half of the stderr reader of every child logged under `name` started from now on (tests).
#[cfg(any(test, feature = "test-support"))]
pub fn hold_exit_reader(name: &str) {
    lock(&HELD_READERS).push(child_log::log_name(name));
}

fn reader_held(_name: &str) -> bool {
    #[cfg(any(test, feature = "test-support"))]
    return lock(&HELD_READERS).iter().any(|n| n == _name);
    #[cfg(not(any(test, feature = "test-support")))]
    false
}

fn capture_stderr(
    stderr: impl Read + Send + 'static,
    log: Arc<ChildLog>,
    child: Arc<Mutex<Option<OsChild>>>,
    note: Arc<ExitNote>,
    held: bool,
) {
    let spawned = std::thread::Builder::new().name("debrief-child-stderr".into()).spawn(move || {
        let mut r = std::io::BufReader::new(stderr);
        let mut line = Vec::new();
        loop {
            line.clear();
            match r.by_ref().take(MAX_STDERR_LINE).read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => log.output(&String::from_utf8_lossy(&line)),
            }
        }
        if held {
            return;
        }
        let deadline = std::time::Instant::now() + EXIT_WAIT;
        while std::time::Instant::now() < deadline {
            let status = match lock(&child).as_mut() {
                // Taken: Debrief is stopping it and records the exit.
                None => return,
                Some(c) => c.try_wait().ok().flatten(),
            };
            if let Some(s) = status {
                return note.write(Some(s));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    });
    // Without a thread the pipe is dropped with the closure: the child's writes fail instead of blocking.
    drop(spawned);
}

impl ChildProcess {
    /// Starts the program with a piped stdin (its lifeline), no stdout, and stderr captured into its child
    /// log when the spec names one (discarded otherwise). A spec whose sandbox is
    /// [`crate::sandbox::Containment::Launcher`] is contained before it runs any code.
    pub fn spawn(spec: &SpawnSpec) -> Result<ChildProcess, IpcError> {
        let fail = |e: String| {
            let msg = format!("cannot start {} ({}): {e}", spec.label, spec.exe.display());
            if let Some(l) = &spec.log {
                child_log::get(l).record(&child_log::ChildEvent::Note(format!("Could not start: {msg}")));
            }
            IpcError::Spawn(msg)
        };
        #[cfg(windows)]
        if let crate::sandbox::Containment::Launcher { name, read, write } = &spec.sandbox.containment {
            let container = crate::contain::Container::open(name).map_err(|e| fail(e.to_string()))?;
            for (paths, w) in [(read, false), (write, true)] {
                for p in paths {
                    container.grant(p, w).map_err(|e| fail(e.to_string()))?;
                }
            }
            let mut contained = spec.clone();
            // The container can only enter folders granted to it.
            if !read.iter().chain(write).any(|r| Some(r) == contained.current_dir.as_ref()) {
                contained.current_dir = read.first().cloned();
            }
            let limits = crate::job::JobLimits::of(spec);
            let started = crate::contain::spawn(&contained, &container, spec.sandbox.network, &limits, spec.log.is_some())
                .map_err(|e| fail(e.to_string()))?;
            let stderr = started.stderr.map(|f| Box::new(f) as Box<dyn Read + Send>);
            return Ok(ChildProcess::assemble(
                spec,
                OsChild::Contained(started.child),
                Some(Box::new(started.stdin)),
                stderr,
                Some(started.job),
            ));
        }
        let (exe, args) = launcher_command(spec);
        // The canonical constructor (no console window on Windows); the creation flags below add the priority.
        let mut cmd = paddock_proc::command(&exe);
        cmd.args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(if spec.log.is_some() { Stdio::piped() } else { Stdio::null() });
        // The one clearing function: `keep_env` plus the restricting variables (ER-47).
        paddock_proc::clean_env(&mut cmd, spec.keep_env);
        cmd.envs(spec.env.iter().map(|(k, v)| (k, v)));
        if let Some(d) = &spec.current_dir {
            cmd.current_dir(d);
        }
        // Its own process group, so a kill reaches what it starts too (posix_spawn supports it; no `pre_exec`).
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // No console window; below-normal priority when asked.
            let priority = if spec.below_normal_priority { 0x0000_4000 } else { 0 };
            cmd.creation_flags(paddock_proc::CREATE_NO_WINDOW | priority);
        }
        #[cfg(target_os = "linux")]
        let report = match spec.sandbox.contained() {
            true => crate::sandbox::contain_before_exec(&mut cmd, &spec.sandbox, &spec.exe).map_err(fail)?,
            false => None,
        };
        let mut child = cmd.spawn().map_err(|e| fail(e.to_string()))?;
        #[cfg(target_os = "linux")]
        let sandbox_notes = report.map(|r| r.notes()).unwrap_or_default();
        #[cfg(not(target_os = "linux"))]
        let sandbox_notes: Vec<crate::sandbox::Note> = Vec::new();
        // Lowered from here rather than in a `pre_exec` hook: a hook forces fork+exec instead of
        // posix_spawn, and on macOS a concurrent fork can then inherit another spawn's exec-status pipe
        // and keep that spawn waiting forever.
        #[cfg(unix)]
        if spec.below_normal_priority {
            // SAFETY: setpriority takes plain integers and has no memory effects; it only lowers the
            // priority of our own child.
            unsafe {
                libc::setpriority(libc::PRIO_PROCESS, child.id() as libc::id_t, unix_nice(&spec.sandbox));
            }
        }
        #[cfg(windows)]
        let job = crate::job::JobGuard::assign(&child, &crate::job::JobLimits::of(spec));
        #[cfg(not(windows))]
        let job = ();
        let stdin = child.stdin.take().map(|s| Box::new(s) as Box<dyn Write + Send>);
        let stderr = child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>);
        let leader = paddock_proc::ProcessId::of(child.id());
        let mut process = ChildProcess::assemble(spec, OsChild::Std(child, leader), stdin, stderr, job);
        if let Some(log) = process.log() {
            for n in &sandbox_notes {
                log.record(&child_log::ChildEvent::Note(n.log_line()));
            }
        }
        process.sandbox_notes = sandbox_notes;
        Ok(process)
    }

    /// The bookkeeping of a started child: its log, its exit line and its standard error reader.
    fn assemble(
        spec: &SpawnSpec,
        child: OsChild,
        stdin: Option<Box<dyn Write + Send>>,
        stderr: Option<Box<dyn Read + Send>>,
        job: Job,
    ) -> ChildProcess {
        let pid = child.id();
        let child = Arc::new(Mutex::new(Some(child)));
        let over_memory = Arc::new(Mutex::new(None));
        let memory_peak = Arc::new(AtomicU64::new(0));
        let exit_note = spec.log.as_ref().map(|l| {
            let log = child_log::get(l);
            log.started(pid);
            let note = Arc::new(ExitNote {
                log: log.clone(),
                pid,
                written: AtomicBool::new(false),
                stopping: AtomicBool::new(false),
            });
            if let Some(err) = stderr {
                capture_stderr(err, log, child.clone(), note.clone(), reader_held(&l.name));
            }
            note
        });
        if let Some(limit) = spec.sandbox.memory_limit {
            watch_memory(
                limit,
                Watched {
                    pid,
                    child: child.clone(),
                    over: over_memory.clone(),
                    peak: memory_peak.clone(),
                    log: exit_note.as_ref().map(|n| n.log.clone()),
                    label: spec.label.clone(),
                    listener: spec.memory_listener.clone(),
                },
            );
        }
        ChildProcess {
            child,
            stdin: Mutex::new(stdin),
            pid,
            label: spec.label.clone(),
            exit_note,
            over_memory,
            ended: Arc::default(),
            memory_peak,
            sandbox_notes: Vec::new(),
            _job: job,
        }
    }

    /// The child's log, when its output is captured.
    pub fn log(&self) -> Option<&Arc<ChildLog>> {
        self.exit_note.as_ref().map(|n| &n.log)
    }

    /// From now on, however the child ends, Debrief stopped it.
    fn mark_stopping(&self) {
        if let Some(n) = &self.exit_note {
            n.stopping.store(true, Ordering::SeqCst);
        }
    }

    fn note_exit(&self, status: Option<ExitStatus>) {
        if let Some(n) = &self.exit_note {
            n.write(status);
        }
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// The most memory the host's watcher saw the child use, in bytes (0 when it has no memory cap).
    pub fn memory_peak(&self) -> u64 {
        self.memory_peak.load(Ordering::Relaxed)
    }

    /// What the launcher could not enforce of the child's sandbox (Linux: the landlock status the child reported).
    pub fn sandbox_notes(&self) -> &[crate::sandbox::Note] {
        &self.sandbox_notes
    }

    /// Writes `value` as one JSON line to the child's stdin (its bootstrap).
    pub fn send_line<T: serde::Serialize>(&self, value: &T) -> Result<(), IpcError> {
        let line = serde_json::to_string(value).map_err(|e| IpcError::Protocol(e.to_string()))?;
        let wrote = lock(&self.stdin)
            .as_mut()
            .map(|s| s.write_all(format!("{line}\n").as_bytes()).and_then(|_| s.flush()));
        // The handshake is the first thing a child reads, so a failed write means it died while starting (one
        // that exits at once can break the pipe before Debrief writes).
        match wrote {
            Some(Ok(())) => Ok(()),
            _ => Err(IpcError::Died(match self.exit_soon() {
                Some(s) => format!("{} exited while starting ({s})", self.label),
                None => format!("{} closed the connection while starting", self.label),
            })),
        }
    }

    /// The exit status, if the child has exited.
    pub fn try_exit(&self) -> Option<ExitStatus> {
        lock(&self.child).as_mut().and_then(|c| c.try_wait().ok().flatten())
    }

    /// Whether the child has exited (or was killed).
    pub fn exited(&self) -> bool {
        lock(&self.child).as_mut().is_none_or(|c| matches!(c.try_wait(), Ok(Some(_))))
    }

    /// Who the child is for the system, for a question about its end that may come later. `None`: it isn't known, or the child was stopped.
    pub(crate) fn identity(&self) -> Option<paddock_proc::ProcessId> {
        lock(&self.child).as_ref().and_then(OsChild::identity)
    }

    /// Becomes true when Debrief has reaped the child.
    pub(crate) fn ended(&self) -> Arc<AtomicBool> {
        self.ended.clone()
    }

    /// What the child used when Debrief stopped it over its memory cap; `None` when it was not stopped for that.
    pub fn over_memory(&self) -> Option<MemoryUse> {
        *lock(&self.over_memory)
    }

    /// Describes how the child ended, waiting briefly for the OS to publish its exit status.
    pub fn exit_text(&self) -> String {
        if let Some(u) = self.over_memory() {
            return format!(
                "{} used more than its memory cap of {} and was stopped",
                self.label,
                megabytes(u.limit)
            );
        }
        match self.exit_soon() {
            Some(s) => format!("{} exited ({s})", self.label),
            None => format!("{} closed the connection", self.label),
        }
    }

    /// The exit status, waiting up to 200 ms for the OS to publish it.
    fn exit_soon(&self) -> Option<ExitStatus> {
        for _ in 0..20 {
            if let Some(s) = self.try_exit() {
                return Some(s);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }

    /// Debrief begins to stop the child: an exit it already made on its own is recorded as its own (a crash stays a crash),
    /// and from now on however it ends is a stop by Debrief. Call it before anything that makes a well-behaved child exit
    /// (closing its connection or its lifeline): that exit can be seen at once, and must not read as the child's own
    /// (CI 7981: "exit code 0" logged for a child Debrief stopped).
    pub(crate) fn begin_stop(&self) {
        self.note_own_exit();
        self.mark_stopping();
    }

    /// Closes the child's stdin: a well-behaved child exits on its own (this is what happens when Debrief dies).
    pub fn close_lifeline(&self) {
        self.begin_stop();
        *lock(&self.stdin) = None;
    }

    /// A child that already ended on its own is recorded as such (crash or normal), before Debrief stops it.
    fn note_own_exit(&self) {
        if let Some(s) = self.try_exit() {
            self.note_exit(Some(s));
        }
    }

    /// Stops a child whose connection broke (a call failed as a process failure): it has most likely ended on its own, so the
    /// OS is given a moment to publish its exit, which is recorded as its own (a crash), before Debrief stops it.
    pub fn kill_after_failure(&self) {
        self.note_published_exit();
        self.kill();
    }

    /// Records the child's own exit, waiting up to 200 ms for the OS to publish it ([`ChildProcess::exit_soon`]): a child
    /// whose connection just broke has usually exited, but its status can lag the broken pipe. One still running is left to
    /// the stop that follows.
    pub(crate) fn note_published_exit(&self) {
        if let Some(s) = self.exit_soon() {
            self.note_exit(Some(s));
        }
    }

    /// Stops the child and reaps it: its lifeline is closed first and a well-behaved child exits at once
    /// (see [`crate::child::child_main`]); one that has not after [`KILL_GRACE`] is killed.
    pub fn kill(&self) {
        self.begin_stop();
        *lock(&self.stdin) = None;
        let taken = lock(&self.child).take();
        if let Some(mut c) = taken {
            let deadline = std::time::Instant::now() + KILL_GRACE;
            let mut ended = false;
            while std::time::Instant::now() < deadline {
                if matches!(c.try_wait(), Ok(Some(_))) {
                    ended = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            // Whatever it started and left behind ends now too.
            c.kill_group(!ended);
            if !ended {
                let _ = c.kill();
                ended = c.wait().is_ok();
            }
            self.ended.store(ended, Ordering::SeqCst);
            self.note_exit(None);
        }
    }

    /// Closes the lifeline and waits up to `grace` for the child to exit on its own; kills it after that.
    pub fn close(&self, grace: Duration) {
        self.close_lifeline();
        let deadline = std::time::Instant::now() + grace;
        while std::time::Instant::now() < deadline {
            if self.try_exit().is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        self.kill();
    }
}

impl Drop for ChildProcess {
    fn drop(&mut self) {
        self.kill();
    }
}

/// The program and arguments that start `spec`: the program itself, or on macOS for a contained child,
/// `sandbox-exec` with the sandbox profile in front of it. The contained program is named by its resolved path: the
/// profile cannot read the symlinks on the way (macOS' `/var` → `/private/var`), so exec through them is denied.
fn launcher_command(spec: &SpawnSpec) -> (PathBuf, Vec<String>) {
    #[cfg(target_os = "macos")]
    if let Some(profile) = crate::sandbox::launcher_profile(&spec.sandbox, &spec.exe, spec.ipc_socket.as_deref()) {
        let exe = std::fs::canonicalize(&spec.exe).unwrap_or_else(|_| spec.exe.clone());
        let mut args = vec!["-p".to_string(), profile, exe.to_string_lossy().into_owned()];
        args.extend(spec.args.iter().cloned());
        return (PathBuf::from("/usr/bin/sandbox-exec"), args);
    }
    (spec.exe.clone(), spec.args.clone())
}

/// The nice level of a below-normal child on Unix: 10, or 19 (the lowest) when its sandbox asks for a CPU share below
/// 100% (Unix has no hard CPU cap for one process, so a share only lowers the priority; ADR 0031 §1).
#[cfg_attr(not(unix), allow(dead_code))]
fn unix_nice(sandbox: &crate::sandbox::SandboxSpec) -> i32 {
    match sandbox.cpu_rate_percent {
        Some(p) if p < 100 => 19,
        _ => 10,
    }
}

/// Real memory of this process, in bytes (0 if unknown): `paddock_proc::process_memory`, not the resident size (rule 26). The
/// name and the `rss_bytes` wire fields predate that; they carry this figure.
pub fn current_rss_bytes() -> u64 {
    paddock_proc::process_memory(std::process::id()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn rss_is_reported() {
        assert!(super::current_rss_bytes() > 0);
    }

    /// Regression: a contained plugin in a folder reached through a symlink (macOS' temp folder) exited with
    /// `sandbox-exec`'s status 71, as its profile cannot read the symlink to exec the program through it.
    #[test]
    #[cfg(target_os = "macos")]
    fn a_contained_program_is_started_by_its_resolved_path() {
        let t = tempfile::tempdir().unwrap();
        let real = t.path().canonicalize().unwrap().join("real");
        std::fs::create_dir_all(real.join("bin")).unwrap();
        std::fs::write(real.join("bin/x"), b"").unwrap();
        let link = t.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let mut spec = super::SpawnSpec::new(link.join("bin/x"), "x");
        spec.sandbox = crate::sandbox::SandboxSpec {
            containment: crate::sandbox::Containment::Launcher {
                name: "debrief.plugin.x".into(),
                read: vec![link.clone()],
                write: Vec::new(),
            },
            ..crate::sandbox::SandboxSpec::locked()
        };
        let (program, args) = super::launcher_command(&spec);
        assert_eq!(program, std::path::Path::new("/usr/bin/sandbox-exec"));
        assert_eq!(args[2], real.join("bin/x").to_string_lossy());
    }

    #[test]
    fn a_cpu_share_below_100_lowers_the_unix_priority_further() {
        let mut s = crate::sandbox::SandboxSpec::unrestricted();
        assert_eq!(super::unix_nice(&s), 10);
        s.cpu_rate_percent = Some(100);
        assert_eq!(super::unix_nice(&s), 10);
        s.cpu_rate_percent = Some(50);
        assert_eq!(super::unix_nice(&s), 19);
    }

    /// Starts the fake worker that `actions` (given the file the grandchild's pid goes to) describes and takes the identity of the grandchild whose pid it wrote, as soon as
    /// the record is complete (`Ended` when the grandchild was already gone, never the process that got its pid next).
    #[cfg(unix)]
    fn start_fake_worker(
        d: &std::path::Path,
        actions: fn(&std::path::Path) -> paddock_testkit::Actions,
    ) -> (super::ChildProcess, paddock_testkit_start::Recorded) {
        let pid_file = d.join("grandchild.pid");
        let worker = paddock_testkit::StandIn::new(d, "worker")
            .answers(actions(&pid_file))
            .install()
            .unwrap();
        let child = super::ChildProcess::spawn(&super::SpawnSpec::new(worker.program(), "fake worker")).unwrap();
        let grandchild = paddock_testkit_start::recorded::read_pid_file(&pid_file, "the fake worker's child");
        (child, grandchild)
    }

    /// Fails unless `grandchild` is gone within a few seconds (a blind probe fails too: `has_ended` is false while the process
    /// table cannot be read), ending it by identity first, so a pid handed on is never signalled (rule 53, ER-14).
    #[cfg(unix)]
    fn assert_grandchild_ends(grandchild: paddock_testkit_start::Recorded) {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !grandchild.has_ended() {
            if std::time::Instant::now() >= end {
                if let Some(id) = grandchild.running() {
                    let _ = paddock_proc::end(id);
                }
                panic!("the grandchild (pid {}) was left behind", grandchild.pid());
            }
            std::thread::yield_now();
        }
    }

    /// A fake worker that starts a grandchild, ignores its lifeline and SIGTERM, and stays.
    #[cfg(unix)]
    fn staying_worker(pid_file: &std::path::Path) -> paddock_testkit::Actions {
        use paddock_testkit::{Actions, Spawn};
        Actions::new()
            .ignores_term()
            .spawns(&Spawn::new("sleep").args(["60"]).pid_file(pid_file))
            .sleeps(std::time::Duration::from_secs(120))
    }

    /// A child killed after its grace period takes what it started with it (a worker's own child, which on
    /// macOS has no parent-death signal and whose exit hook never runs under SIGKILL).
    #[cfg(unix)]
    #[test]
    fn a_child_killed_after_its_grace_takes_its_own_children_with_it() {
        let d = tempfile::tempdir().unwrap();
        let (child, grandchild) = start_fake_worker(d.path(), staying_worker);
        child.kill();
        assert_grandchild_ends(grandchild);
    }

    /// A child whose start time could not be read has no identity, but while it is not reaped it is still ours: its group
    /// is ended through its pid (the same arm as `paddock_proc::Supervised::kill`).
    #[cfg(unix)]
    #[test]
    fn a_child_without_an_identity_still_has_its_group_ended() {
        let d = tempfile::tempdir().unwrap();
        let (child, grandchild) = start_fake_worker(d.path(), staying_worker);
        if let Some(super::OsChild::Std(_, id)) = super::lock(&child.child).as_mut() {
            *id = None;
        }
        child.kill();
        assert_grandchild_ends(grandchild);
    }

    /// A leader that exits by itself and leaves a grandchild behind: the kill still ends the grandchild.
    #[cfg(unix)]
    #[test]
    fn a_leader_that_exited_by_itself_leaves_no_grandchild_after_the_kill() {
        let d = tempfile::tempdir().unwrap();
        let (child, grandchild) = start_fake_worker(d.path(), |pid_file| {
            paddock_testkit::Actions::new().spawns(&paddock_testkit::Spawn::new("sleep").args(["60"]).pid_file(pid_file))
        });
        child.kill();
        assert_grandchild_ends(grandchild);
    }
}
