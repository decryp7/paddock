//! A supervised child: its whole process tree is ended on drop, on [`Supervised::terminate`] and when it exceeds a
//! memory cap, so nothing leaks. A [`Registry`] knows every supervised tree, so [`end_all`] can end them at shutdown or
//! in a panic hook even when the owners never get to drop them.
#![cfg_attr(
    not(test),
    deny(
        clippy::let_underscore_must_use,
        clippy::let_underscore_future,
        clippy::let_underscore_untyped
    )
)]

use crate::Leftover;
use crate::gone::{Machine, ThisMachine, wait_gone_on};
use crate::identity::{ProcessId, StartTime};
use crate::tree::{self, Presence, Terminated, kill_tree};
use crate::usage;
use crate::watch::{MemoryEvent, MemoryListener, MemoryWatch, Verdict};
use std::collections::BTreeSet;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// The roots of the trees that are being supervised, by identity (a root that ended and was reaped has a pid the OS may
/// hand on; [`Registry::end_all`] leaves such a pid alone). Cheap to clone; clones share the list.
#[derive(Debug, Clone, Default)]
pub struct Registry(Arc<Mutex<BTreeSet<ProcessId>>>);

impl Registry {
    /// An empty registry.
    pub fn new() -> Registry {
        Registry::default()
    }

    fn add(&self, id: ProcessId) {
        lock(&self.0).insert(id);
    }

    fn remove(&self, id: ProcessId) {
        lock(&self.0).remove(&id);
    }

    /// The pids of the roots of the trees still supervised.
    pub fn pids(&self) -> Vec<u32> {
        lock(&self.0).iter().map(|id| id.pid()).collect()
    }

    /// Ends every registered tree now and forgets them; returns how many were registered. The owning [`Supervised`]
    /// values still reap their children when they are dropped or waited for.
    pub fn end_all(&self) -> usize {
        let roots = std::mem::take(&mut *lock(&self.0));
        if !roots.is_empty() {
            // One look at the table for every tree (ER-20), as a scope's end takes.
            let os = tree::OnceRead::now();
            for root in &roots {
                tree::kill_tree_with(&os, *root);
            }
        }
        roots.len()
    }
}

/// The registry [`Supervised::spawn`] uses.
pub fn global_registry() -> &'static Registry {
    static GLOBAL: OnceLock<Registry> = OnceLock::new();
    GLOBAL.get_or_init(Registry::new)
}

/// Ends every tree supervised through [`Supervised::spawn`]: call it from the app's exit and panic paths.
pub fn end_all() -> usize {
    global_registry().end_all()
}

/// How memory is measured for a cap: bytes used by the tree rooted at the pid. Defaults to real memory
/// ([`usage::tree_memory`]); tests and hosts with a better figure pass their own.
pub type Sampler = Arc<dyn Fn(u32) -> u64 + Send + Sync>;

/// A memory cap for a supervised child: the whole tree's memory (real memory per OS, rule 26: PSS on Linux so shared pages count once, the physical footprint on macOS) may not
/// exceed `limit`; it is warned at 80% and ended over the cap (rule 26: a 17 GB idle browser).
#[derive(Clone)]
pub struct MemoryCap {
    /// Bytes.
    pub limit: u64,
    /// Names the child in events: "the browser", `plugin "x"`.
    pub label: String,
    /// Hears the warning, the stop and the peak at the end.
    pub listener: Option<MemoryListener>,
    /// How often the memory is looked at.
    pub every: Duration,
    /// Another way to measure; `None` uses [`usage::tree_memory`].
    pub sampler: Option<Sampler>,
    /// Windows: also give the child's job object a hard per-process commit limit of `limit` (`JOB_OBJECT_LIMIT_PROCESS_MEMORY`),
    /// so an allocation past it fails in the child at once and a polling watcher cannot be outrun. Ignored elsewhere.
    pub hard_commit: bool,
}

impl MemoryCap {
    /// A cap of `limit` bytes, looked at every 200 ms.
    pub fn new(limit: u64, label: impl Into<String>) -> MemoryCap {
        MemoryCap {
            limit,
            label: label.into(),
            listener: None,
            every: Duration::from_millis(200),
            sampler: None,
            hard_commit: false,
        }
    }

    /// Also enforce `limit` as a hard commit limit of the job object (Windows; see [`MemoryCap::hard_commit`]).
    #[must_use]
    pub fn hard_commit(mut self) -> MemoryCap {
        self.hard_commit = true;
        self
    }

    /// Tells `listener` what the watcher sees.
    pub fn listener(mut self, listener: MemoryListener) -> MemoryCap {
        self.listener = Some(listener);
        self
    }
}

impl std::fmt::Debug for MemoryCap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryCap")
            .field("limit", &self.limit)
            .field("label", &self.label)
            .finish_non_exhaustive()
    }
}

/// What the memory watcher shares with its [`Supervised`].
#[derive(Default)]
struct Shared {
    /// The cap the tree was ended over, once it was (0 = not).
    over: AtomicU64,
    /// The most memory the watcher saw.
    peak: AtomicU64,
}

/// The sampler of a cap without one of its own: the tree's memory, walked by identity from the root (ADR 0033). On Windows a
/// child in a job is measured through the job's member list, which needs no scan of the machine and follows no parent pid.
#[cfg(windows)]
fn default_sampler(root: ProcessId, job: Option<Arc<crate::job::Job>>) -> Sampler {
    if let Some(job) = job {
        return Arc::new(move |_| match job.pids() {
            Some(pids) => usage::tree_memory_of(&usage::OsSource::default(), &pids),
            None => usage::tree_memory_from(&usage::OsSource::default(), root),
        });
    }
    Arc::new(move |_| usage::tree_memory_from(&usage::OsSource::default(), root))
}

#[cfg(not(windows))]
fn default_sampler(root: ProcessId) -> Sampler {
    Arc::new(move |_| usage::tree_memory_from(&usage::OsSource::default(), root))
}

struct Watcher {
    stop: mpsc::Sender<()>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Watcher {
    fn start(
        id: ProcessId,
        cap: MemoryCap,
        shared: Arc<Shared>,
        #[cfg(windows)] job: Option<Arc<crate::job::Job>>,
    ) -> Watcher {
        let pid = id.pid();
        let (stop, stopped) = mpsc::channel::<()>();
        let thread = std::thread::Builder::new()
            .name("paddock-proc-memory".into())
            .spawn(move || {
                #[cfg(windows)]
                let fallback = default_sampler(id, job.clone());
                #[cfg(not(windows))]
                let fallback = default_sampler(id);
                let sample = cap.sampler.clone().unwrap_or(fallback);
                let tell = |e: MemoryEvent| {
                    if let Some(l) = &cap.listener {
                        l.tell(&cap.label, e);
                    }
                };
                let mut watch = MemoryWatch::new(cap.limit);
                let mut last = 0;
                loop {
                    // pace: how often the memory is looked at; it bounds nothing
                    // clock: matter — how often it is looked, and it ends nothing
                    match stopped.recv_timeout(cap.every) {
                        Err(RecvTimeoutError::Timeout) => {}
                        // Told to stop, or the Supervised is gone.
                        Ok(()) | Err(RecvTimeoutError::Disconnected) => {
                            return tell(MemoryEvent::Ended(watch.ended(last)));
                        }
                    }
                    last = sample(pid);
                    let verdict = watch.observe(last);
                    shared.peak.store(watch.peak(), Ordering::Relaxed);
                    match verdict {
                        Verdict::Fine => {}
                        Verdict::Warn(u) => tell(MemoryEvent::Warning(u)),
                        Verdict::Stop(u) => {
                            shared.over.store(cap.limit.max(1), Ordering::Relaxed);
                            // Windows: through the job first (by handle); then by identity, since the owner may have
                            // reaped the child meanwhile.
                            #[cfg(windows)]
                            if let Some(j) = &job {
                                j.terminate();
                            }
                            kill_tree(id);
                            return tell(MemoryEvent::Stopped(u));
                        }
                    }
                }
            });
        let thread = match thread {
            Ok(thread) => Some(thread),
            Err(e) => {
                log::error!(
                    "the memory watcher thread could not be started, so the cap is not enforced: {e}"
                );
                None
            }
        };
        Watcher { stop, thread }
    }

    fn finish(mut self) {
        // Its receiver is gone when the watcher has already ended (it stopped the child itself).
        paddock_env::nobody_waits(self.stop.send(()));
        if let Some(t) = self.thread.take()
            && crate::cleanup::join("the memory watcher thread", t)
        {
            log::warn!("the memory watcher thread panicked while it was being stopped");
        }
    }
}

/// A child that is killed with its whole tree when dropped.
pub struct Supervised {
    /// Until it has ended and was reaped. With `left` beside it, it was told to end, and that it has is not known.
    child: Option<Child>,
    /// Who was left of the tree besides the child when it was ended; `None` until then.
    left: Option<Leftover>,
    /// Windows: the kill-on-close job the child runs in (`None` when Windows refused one; the tree kill still applies).
    #[cfg(windows)]
    job: Option<Arc<crate::job::Job>>,
    /// The child's pid, kept after it was reaped for the registry and the log.
    pid: u32,
    /// The root by identity; `None` only when the OS would not say when the child started.
    process: Option<ProcessId>,
    /// The log has said that the end of the child cannot be read.
    unread: bool,
    /// [`Supervised::wait_told`] gave up on the child: nobody waits a second time.
    waited: bool,
    registry: Registry,
    watcher: Option<Watcher>,
    shared: Arc<Shared>,
    /// Unix: the child's registration with this process's orphan guardian, which ends the child's group (and removes its
    /// folder) if this process dies without ending it ([`crate::guardian`]); dropped after the tree is ended here.
    #[cfg(unix)]
    pub(crate) guard: Option<crate::guardian::Registration>,
}

/// The process group a child starts in.
#[derive(Clone, Copy)]
enum Group<'a> {
    /// Its own; the orphan guardian removes this folder with it.
    Own(Option<&'a std::path::Path>),
    /// This process's.
    #[cfg(not(windows))]
    Callers,
}

/// Whether a look at a child that has ended reaps it.
#[derive(Clone, Copy)]
enum Reap {
    Now,
    Later,
}

/// The exit status of a child that has ended, which stays unreaped.
fn peek(child: &mut Child) -> std::io::Result<Option<ExitStatus>> {
    #[cfg(unix)]
    return crate::sys::peek_child(child.id());
    // Windows: the held handle keeps the process known.
    #[cfg(not(unix))]
    child.try_wait()
}

/// One look at a child that was not reaped yet. When the system doesn't say, its identity is asked, and the reason is beside the answer.
fn look_at(
    child: &mut Child,
    process: Option<ProcessId>,
    reap: Reap,
) -> (Presence, Option<std::io::Error>) {
    #[cfg(test)]
    if let Some(seen) = tests::STAYS.get() {
        return (seen, None);
    }
    let said = match reap {
        Reap::Now => child.try_wait(),
        Reap::Later => peek(child),
    };
    match said {
        Ok(Some(_)) => (Presence::Gone, None),
        Ok(None) => (Presence::Running, None),
        Err(why) => (
            process.map_or(Presence::Unknown, |id| id.presence()),
            Some(why),
        ),
    }
}

/// The wait for one child of this process, which is asked through its handle.
struct Own<'a> {
    child: std::cell::RefCell<&'a mut Child>,
    process: Option<ProcessId>,
    reap: Reap,
    /// Why the system didn't say whether it has ended, the last time.
    unread: std::cell::RefCell<Option<std::io::Error>>,
    clock: ThisMachine,
}

impl Machine for Own<'_> {
    fn look(&self, ids: &[ProcessId]) -> Vec<Presence> {
        let (seen, why) = look_at(&mut self.child.borrow_mut(), self.process, self.reap);
        if why.is_some() {
            self.unread.replace(why);
        }
        vec![seen; ids.len()]
    }

    fn now(&self) -> Duration {
        #[cfg(test)]
        if tests::STAYS.get().is_some() {
            return tests::CLOCK.get();
        }
        self.clock.now()
    }

    fn pause(&self, pause: Duration) {
        #[cfg(test)]
        if tests::STAYS.get().is_some() {
            return tests::CLOCK.set(tests::CLOCK.get() + pause);
        }
        self.clock.pause(pause);
    }
}

/// Waits for the end of a child that was told to end, by the rule of [`crate::wait_gone`]. What the last look saw, when the
/// wait gave up.
fn wait_for_end(
    child: &mut Child,
    process: Option<ProcessId>,
    reap: Reap,
    say: &mut dyn FnMut(&str),
) -> Option<Presence> {
    // Its start is only for the line that names it: the handle needs none.
    let named = process.unwrap_or_else(|| ProcessId::new(child.id(), StartTime::from_micros(0)));
    let own = Own {
        child: std::cell::RefCell::new(child),
        process,
        reap,
        unread: std::cell::RefCell::default(),
        clock: ThisMachine::now(),
    };
    let still = wait_gone_on(&own, &[named], say);
    if let Some(why) = own.unread.take() {
        log::warn!(
            "Whether child {} has ended could not be read ({why}), so its identity was asked",
            named.pid()
        );
    }
    let (_, seen) = still.first()?;
    say(&format!(
        "{named} was told to end, and it is not known whether it has; nobody waits for it any more"
    ));
    Some(*seen)
}

/// The answer about a child that was told to end, by what a look at it `seen`.
fn told_to_end(pid: u32, process: Option<ProcessId>, seen: Presence) -> Leftover {
    match (seen, process) {
        (Presence::Gone, _) => Leftover::Nobody,
        (Presence::Running, Some(id)) => Leftover::Programs(vec![id], None),
        (Presence::Running | Presence::Unknown, _) => Leftover::NotKnown(format!(
            "child {pid} was told to end, and it is not known whether it has"
        )),
    }
}

/// Reaps a child that was told to end and hasn't yet, whenever that is: a process that lives on would otherwise keep a zombie (Unix). One
/// thread for one child; it ends with the child or with this process, and sends nobody a signal.
fn reap_later(mut child: Child) -> Option<std::thread::JoinHandle<()>> {
    let pid = child.id();
    let reap = move || match child.wait() {
        Ok(status) => {
            log::info!("Child {pid}, which nobody waited for any more, has ended ({status})");
        }
        Err(why) => log::warn!(
            "The end of child {pid}, which nobody waits for any more, can't be waited for: {why}"
        ),
    };
    match std::thread::Builder::new()
        .name("paddock-proc-reap".into())
        .spawn(reap)
    {
        Ok(thread) => Some(thread),
        Err(why) => {
            log::warn!(
                "Child {pid} was told to end and is not reaped when it does, because no thread could be started: {why}"
            );
            None
        }
    }
}

/// Why nothing more is known of a child that this process has let go of.
fn taken_over() -> std::io::Error {
    std::io::Error::other("the child was waited for already")
}

impl Supervised {
    /// Starts `cmd` in a process group (Unix: the guard's, led by its keeper, when the orphan guardian is on; else its own),
    /// registered in the [`global_registry`].
    pub fn spawn(cmd: Command) -> std::io::Result<Supervised> {
        Supervised::spawn_in(global_registry(), cmd, None)
    }

    /// Like [`Supervised::spawn`], in this process's own group: a program that reads from the terminal must be in the group the terminal
    /// talks to, and a Ctrl+C there reaches it directly. Unix: no orphan guardian, which works on a group of its own. Windows: the same as
    /// [`Supervised::spawn`].
    pub fn spawn_at_terminal(cmd: Command) -> std::io::Result<Supervised> {
        #[cfg(windows)]
        return Supervised::spawn(cmd);
        #[cfg(not(windows))]
        Supervised::spawn_full(global_registry(), cmd, None, ProcessId::of, Group::Callers)
    }

    /// Like [`Supervised::spawn`] with a memory cap.
    pub fn spawn_capped(cmd: Command, cap: MemoryCap) -> std::io::Result<Supervised> {
        Supervised::spawn_in(global_registry(), cmd, Some(cap))
    }

    /// Starts `cmd` registered in `registry`, optionally under a memory cap.
    pub fn spawn_in(
        registry: &Registry,
        cmd: Command,
        cap: Option<MemoryCap>,
    ) -> std::io::Result<Supervised> {
        Supervised::spawn_identified(registry, cmd, cap, ProcessId::of, None)
    }

    /// Like [`Supervised::spawn`], optionally with a memory cap, for a child that works in `folder` (a throwaway browser
    /// profile): if this process dies without ending the child (a SIGKILL, a crash), the child's group is ended and then
    /// `folder` is removed (Unix, [`crate::guardian`]). Every child gets the group end; only this start removes a folder.
    pub fn spawn_owning_folder(
        cmd: Command,
        cap: Option<MemoryCap>,
        folder: &std::path::Path,
    ) -> std::io::Result<Supervised> {
        Supervised::spawn_identified(global_registry(), cmd, cap, ProcessId::of, Some(folder))
    }

    /// [`Supervised::spawn_in`] for a child of a [`crate::scope::Scope`]: `folder` (the scope's) is removed by the orphan
    /// guardian if this process dies without ending the child (Unix), as [`Supervised::spawn_owning_folder`] does. Windows:
    /// the child joins `outer` (the scope's job) before its own job, so its own job nests under the scope's (a job a process
    /// joins must be empty or already in the process's chain of jobs: Microsoft Learn, AssignProcessToJobObject).
    pub(crate) fn spawn_scoped(
        registry: &Registry,
        cmd: Command,
        folder: Option<&std::path::Path>,
        #[cfg(windows)] outer: Option<&crate::job::Job>,
    ) -> std::io::Result<Supervised> {
        #[cfg(windows)]
        return Supervised::spawn_full(
            registry,
            cmd,
            None,
            ProcessId::of,
            Group::Own(folder),
            outer,
        );
        #[cfg(not(windows))]
        Supervised::spawn_identified(registry, cmd, None, ProcessId::of, folder)
    }

    /// [`Supervised::spawn_in`] with the way the child's identity is read (tests: a child whose start time is unknown).
    fn spawn_identified(
        registry: &Registry,
        cmd: Command,
        cap: Option<MemoryCap>,
        identify: fn(u32) -> Option<ProcessId>,
        folder: Option<&std::path::Path>,
    ) -> std::io::Result<Supervised> {
        #[cfg(windows)]
        return Supervised::spawn_full(registry, cmd, cap, identify, Group::Own(folder), None);
        #[cfg(not(windows))]
        Supervised::spawn_full(registry, cmd, cap, identify, Group::Own(folder))
    }

    /// The start itself; on Windows `outer` is a job the child joins before its own (see [`Supervised::spawn_scoped`]).
    fn spawn_full(
        registry: &Registry,
        mut cmd: Command,
        cap: Option<MemoryCap>,
        identify: fn(u32) -> Option<ProcessId>,
        group: Group<'_>,
        #[cfg(windows)] outer: Option<&crate::job::Job>,
    ) -> std::io::Result<Supervised> {
        // Unix: the guarded group exists before the child (a keeper leads it, registered with the guardian), and the child
        // starts inside it, so an owner killed at any point of this start leaves no unguarded child (ADR 0119 WP-1, review
        // round 2). Without a guard the child leads a group of its own.
        #[cfg(unix)]
        let mut guard = match group {
            Group::Own(folder) => crate::guardian::prepare(folder),
            Group::Callers => None,
        }
        .and_then(|g| i32::try_from(g.group()).ok().map(|pgid| (g, pgid)))
        .map(|(g, pgid)| {
            use std::os::unix::process::CommandExt;
            #[expect(
                clippy::disallowed_methods,
                reason = "a supervised child, held and ended by its starter"
            )]
            cmd.process_group(pgid);
            g
        });
        #[cfg(unix)]
        if guard.is_none() && matches!(group, Group::Own(_)) {
            crate::sys::own_group(&mut cmd);
        }
        #[cfg(not(unix))]
        crate::sys::own_group(&mut cmd);
        let child = crate::command::spawn_retrying(&mut cmd)?;
        #[cfg(all(test, unix))]
        crate::guardian::hold_after_spawn();
        let pid = child.id();
        // Not reaped yet, so the pid is still this child's.
        let process = identify(pid);
        // Ending this child by identity (`kill_tree`, from any caller) ends its guarded group too.
        #[cfg(unix)]
        if let (Some(g), Some(id)) = (guard.as_mut(), process) {
            g.bind(id);
        }
        // Windows: the kill-on-close job ends the tree when this process dies; the folder is the caller's to sweep.
        #[cfg(not(unix))]
        let Group::Own(_folder) = group;
        #[cfg(windows)]
        if let Some(outer) = outer
            && let Err(e) = outer.add(&child)
        {
            log::warn!(
                "Child {pid} could not join its scope's job ({e}); its own job still ends it"
            );
        }
        #[cfg(windows)]
        let job = {
            let hard = cap.as_ref().filter(|c| c.hard_commit).map(|c| c.limit);
            match crate::job::Job::assign(&child, hard) {
                Ok(job) => Some(Arc::new(job)),
                // A hard limit that cannot be set must not become a child without one: the launch fails.
                Err(e) if hard.is_some() => {
                    let mut child = child;
                    crate::cleanup::logged(
                        "killing the child whose hard limit failed",
                        child.kill(),
                    );
                    crate::cleanup::logged(
                        "reaping the child whose hard limit failed",
                        child.wait(),
                    );
                    log::error!(
                        "The hard memory limit of child {pid} could not be set in its job object, so it was not started: {e}"
                    );
                    return Err(std::io::Error::new(
                        e.kind(),
                        format!("cannot set the hard memory limit in the child's job object: {e}"),
                    ));
                }
                Err(e) => {
                    log::warn!(
                        "Child {pid} has no job object, so programs that it leaves behind may run on: {e}"
                    );
                    None
                }
            }
        };
        let shared = Arc::new(Shared::default());
        if process.is_none() {
            log::warn!(
                "The start time of child {pid} could not be read: it is ended through its handle and its process group only, \
                 without the registry, the tree walk or a memory cap"
            );
        }
        let watcher = process.and_then(|id| {
            registry.add(id);
            #[cfg(windows)]
            let w = cap.map(|c| Watcher::start(id, c, shared.clone(), job.clone()));
            #[cfg(not(windows))]
            let w = cap.map(|c| Watcher::start(id, c, shared.clone()));
            w
        });
        Ok(Supervised {
            left: None,
            child: Some(child),
            #[cfg(windows)]
            job,
            pid,
            process,
            unread: false,
            waited: false,
            registry: registry.clone(),
            watcher,
            shared,
            #[cfg(unix)]
            guard,
        })
    }

    /// Lowers the child's priority (Unix; Windows lowered it at the start, see [`crate::lower_priority`]). Done through the
    /// held child right after the spawn, so no fork window is needed. Only a child that has not ended is touched (an ended one
    /// may be reaped and its pid reused, rule 53). False when it is gone or the OS refused.
    pub fn lower_priority(&mut self) -> bool {
        self.child
            .as_mut()
            // conformance: dropped-error — a child that may have ended is not touched, and `false` says so
            .is_some_and(|c| matches!(c.try_wait(), Ok(None)) && crate::sys::lower_child(c))
    }

    /// Whether the child runs in a kill-on-close job object (Windows; always false elsewhere, where the process group
    /// plays that part).
    pub fn in_job(&self) -> bool {
        #[cfg(windows)]
        {
            self.job.is_some()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    /// The process id while the child has not been killed or waited for.
    pub fn id(&self) -> Option<u32> {
        self.child.as_ref().map(Child::id)
    }

    /// The child by identity while it has not been killed or waited for.
    pub fn process(&self) -> Option<ProcessId> {
        self.child.as_ref().and(self.process)
    }

    /// The child's piped standard input, once.
    pub fn take_stdin(&mut self) -> Option<ChildStdin> {
        self.child.as_mut()?.stdin.take()
    }

    /// The child's piped standard output, once.
    pub fn take_stdout(&mut self) -> Option<ChildStdout> {
        self.child.as_mut()?.stdout.take()
    }

    /// The child's piped standard error, once.
    pub fn take_stderr(&mut self) -> Option<ChildStderr> {
        self.child.as_mut()?.stderr.take()
    }

    /// Whether the process still runs. One that the OS says nothing of counts as running, unless its identity is known to be gone.
    pub fn is_running(&mut self) -> bool {
        self.child.as_mut().is_some_and(|c| {
            #[cfg(test)]
            if let Some(seen) = tests::STAYS.get() {
                return seen != Presence::Gone;
            }
            let said = c.try_wait();
            #[cfg(test)]
            let said = if tests::NO_WORD.get() {
                Err(std::io::Error::other("no word"))
            } else {
                said
            };
            may_run(said, self.process, |id| id.presence())
        })
    }

    /// The most memory the watcher has seen (0 without a cap).
    pub fn memory_peak(&self) -> u64 {
        self.shared.peak.load(Ordering::Relaxed)
    }

    /// The cap the tree was ended over, if it was.
    pub fn stopped_over_memory(&self) -> Option<u64> {
        match self.shared.over.load(Ordering::Relaxed) {
            0 => None,
            cap => Some(cap),
        }
    }

    /// The exit status of a child that has ended, without taking it over: on Unix the root may be reaped, but the guard,
    /// the job and the registry entry are kept, so [`Supervised::kill`] or [`Supervised::terminate`] afterwards still end
    /// the rest of its group (helpers it left behind). `None` while it runs, after [`Supervised::wait`] or
    /// [`Supervised::kill`] took the child, or when the OS cannot say, which the log names once; [`Supervised::peek`] gives that as an error.
    /// Repeated calls give the same status.
    pub fn exit_status(&mut self) -> Option<ExitStatus> {
        let id = self.child.as_ref()?.id();
        match self.try_exit_status() {
            Ok(status) => status,
            Err(e) => {
                if !std::mem::replace(&mut self.unread, true) {
                    log::warn!("Whether child {id} has ended is not known: {e}");
                }
                None
            }
        }
    }

    /// [`Supervised::exit_status`], where `None` says only that the child still runs.
    ///
    /// # Errors
    ///
    /// The system does not say, or the child was taken over before.
    pub fn try_exit_status(&mut self) -> std::io::Result<Option<ExitStatus>> {
        self.child.as_mut().ok_or_else(taken_over)?.try_wait()
    }

    /// The exit status of a child that has ended, and nothing else: it is not reaped, so [`Supervised::kill`] still knows its whole tree
    /// and [`crate::Looker::totals`] can still be read. `None` while it runs.
    ///
    /// # Errors
    ///
    /// The system does not say, or the child was taken over before.
    pub fn peek(&mut self) -> std::io::Result<Option<ExitStatus>> {
        peek(self.child.as_mut().ok_or_else(taken_over)?)
    }

    /// A way to look at the child's tree from another thread; `None` when its identity could not be read. Drop it before
    /// [`Supervised::let_go`].
    pub fn looker(&self) -> Option<crate::look::Looker> {
        self.process().map(|root| {
            crate::look::Looker::new(
                root,
                #[cfg(windows)]
                self.job.clone(),
            )
        })
    }

    /// What still runs of the child's tree after the child itself has ended: its process group (Unix, without the group's keeper), its
    /// job (Windows, without the console hosts of the system). A helper that left the group on purpose (`setsid`) is not found here, and one
    /// that is on its way out is not left. On Linux one that starts another program and ends while this looks can be missed as long as the group
    /// has another member, such as its keeper: "nobody" means that this look saw nobody.
    pub fn left_behind(&self) -> Leftover {
        #[cfg(windows)]
        let found = self.job.as_deref().map_or_else(
            || Leftover::NotKnown("it has no job that could be asked".into()),
            crate::job::Job::programs,
        );
        #[cfg(not(windows))]
        let found = self.group_leader().map_or_else(
            || Leftover::NotKnown("the start time of its process could not be read".into()),
            |leader| group_members(leader, ProcessId::of),
        );
        found.without(self.process)
    }

    /// Lets the rest of a child's tree run on: for a child that ended well and left a helper for later on purpose. Waits for the child,
    /// takes its guard away and ends nothing; [`Supervised::left_behind`] names it before. Until this call the tree ends with this
    /// process, as every supervised one.
    pub fn let_go(mut self) {
        if let Some(mut c) = self.child.take() {
            crate::cleanup::logged("waiting for a child before its tree is let go", c.wait());
        }
        if let Some(w) = self.watcher.take() {
            w.finish();
        }
        // Unregistered before it is dropped, so the release that follows finds no group and no job to end.
        #[cfg(unix)]
        drop(self.guard.take());
        #[cfg(windows)]
        if let Some(job) = self.job.take() {
            crate::cleanup::logged("letting the job of a child go", job.let_go());
        }
    }

    /// Waits for the child to end (a memory stop or [`Supervised::kill`] from elsewhere ends it too), reaps it and
    /// forgets the tree. `None` if it was already reaped, or when the OS cannot say how it ended (the log has the reason).
    /// `None` at once, too, for a child that [`Supervised::kill`] gave up on: whether it runs, [`Supervised::is_running`] says.
    pub fn wait(&mut self) -> Option<ExitStatus> {
        if self.left.is_some() {
            return None;
        }
        let mut c = self.child.take()?;
        let status = match c.wait() {
            Ok(status) => Some(status),
            Err(e) => {
                log::warn!(
                    "How child {} ended is not known, because it could not be waited for: {e}",
                    c.id()
                );
                None
            }
        };
        let left = self.release().unwrap_or(Leftover::Nobody);
        left.clone().logged("what a program left behind");
        self.left = Some(left);
        status
    }

    /// Asks the process to quit (SIGTERM; Windows has no polite equivalent without a window), waits up to `grace` for it,
    /// then ends the tree. For browsers, where an abrupt kill during start-up can leave a copy of the app behind on
    /// macOS. Idempotent.
    pub fn terminate(&mut self, grace: Duration) -> Terminated {
        if !self.is_running() {
            self.kill().logged("a program that had ended");
            return Terminated::Gone;
        }
        if self.gave_up() {
            return Terminated::ToldToEnd;
        }
        if self.process.is_some_and(tree::ask) {
            let end = Instant::now().checked_add(grace);
            while self.is_running() && end.is_some_and(|e| Instant::now() < e) {
                std::thread::sleep(Duration::from_millis(25));
            }
        }
        let how = if self.is_running() {
            Terminated::Killed
        } else {
            Terminated::Gracefully
        };
        self.kill().logged("a program asked to quit");
        if self.gave_up() {
            Terminated::ToldToEnd
        } else {
            how
        }
    }

    /// Ends the whole process tree now, reaps it and says who still runs of it: the caller tells whoever waits for the end
    /// ([`Leftover::logged`] when there is nobody). What belongs to the tree, such as its folder, may go only on [`Leftover::Nobody`].
    ///
    /// It waits for the child's end by the rule of [`crate::wait_gone`]: after 10 s a line in the log names the child, and it gives up
    /// when nothing has moved for [`crate::STALL`]. The answer then names a child that didn't end (hung in the system on a dead disk, for
    /// example), and a thread of its own reaps it whenever it does.
    ///
    /// Called again it ends nobody and waits for nobody: it looks once more at those who were left.
    pub fn kill(&mut self) -> Leftover {
        self.kill_on(&tree::RealOs)
    }

    /// [`Supervised::kill`], where `say` hears whom it waits for, instead of the log.
    pub fn kill_saying(&mut self, say: &mut dyn FnMut(&str)) -> Leftover {
        self.kill_by(&tree::RealOs, say)
    }

    /// Waits for the end of a child that the caller has told to end, by the rule of [`Supervised::kill`], and says whether it has ended. It is
    /// not reaped: [`Supervised::peek`] still gives its status, and [`crate::Looker::totals`] what its tree used. `kill` comes after it, for
    /// what is left, and doesn't wait again for a child that this gave up on.
    pub fn wait_told(&mut self, say: &mut dyn FnMut(&str)) -> bool {
        let first = self.left.is_none() && !self.waited;
        match self.child.as_mut().filter(|_| first) {
            Some(child) => {
                self.waited = wait_for_end(child, self.process, Reap::Later, say).is_some();
                !self.waited
            }
            None => !self.is_running(),
        }
    }

    /// Whether the child was told to end and hasn't, as far as this knows.
    pub(crate) fn gave_up(&self) -> bool {
        self.left.is_some() && self.child.is_some()
    }

    /// Who is still left of a tree that was ended, by a new look; `None` when it was not ended yet.
    fn look_again(&mut self) -> Option<Leftover> {
        let left = self.left.take()?.again();
        self.left = Some(left.clone());
        let Some(child) = self.child.as_mut() else {
            return Some(left);
        };
        let (seen, _) = look_at(child, self.process, Reap::Now);
        if seen == Presence::Gone {
            self.child = None;
        }
        Some(told_to_end(self.pid, self.process, seen).and(left))
    }

    /// Whether this child is guarded if this process dies: registered with the orphan guardian (Unix) or in a kill-on-close job
    /// (Windows).
    pub(crate) fn guarded(&self) -> bool {
        #[cfg(unix)]
        {
            self.guard.is_some()
        }
        #[cfg(windows)]
        {
            self.job.is_some()
        }
        #[cfg(not(any(unix, windows)))]
        {
            false
        }
    }

    /// The leader of the child's process group by identity (Unix): the keeper of its guarded group, or the child itself when
    /// it is not guarded.
    pub(crate) fn group_leader(&self) -> Option<ProcessId> {
        #[cfg(unix)]
        if let Some(g) = self.guard.as_ref() {
            return Some(g.keeper_id());
        }
        self.process
    }

    /// [`Supervised::kill`] over `os` (a scope's end shares one look at the table among its children, ER-20).
    pub(crate) fn kill_on(&mut self, os: &dyn tree::Os) -> Leftover {
        self.kill_by(os, &mut |line| log::warn!("{line}"))
    }

    fn kill_by(&mut self, os: &dyn tree::Os, say: &mut dyn FnMut(&str)) -> Leftover {
        if let Some(left) = self.look_again() {
            return left;
        }
        let mut still = Leftover::Nobody;
        let mut left = Leftover::Nobody;
        if let Some(mut c) = self.child.take() {
            // Windows: the job's members are the tree (each identified through a handle that checks it is in the job), and
            // the job ends them all at once, by handle, with no pid to go stale.
            #[cfg(windows)]
            let members = self.job.as_ref().and_then(|job| {
                let members = job.members();
                job.terminate();
                // Who can't be looked at ends with the job, and `Job::left` says who is left of it.
                members.map(|m| m.ids)
            });
            #[cfg(not(windows))]
            let members = None;
            // Not reaped yet (`try_wait` reaps one that has ended): its pid and group are still its own. On Windows the
            // `Child`'s handle pins the pid until it is dropped, reaped or not.
            // conformance: dropped-error — a child that may be reaped is ended by its identity only
            let unreaped = matches!(c.try_wait(), Ok(None)) || cfg!(windows);
            let ending = self.process.map(|id| {
                if unreaped {
                    tree::kill_tree_on(os, id, true, members)
                } else {
                    tree::kill_tree_on(os, id, false, None)
                }
            });
            match ending {
                Some(_) => {}
                None if unreaped => {
                    // No start time, but an unreaped child is ours by definition (ADR 0033 decision 4): its group too.
                    log::warn!(
                        "Ending child {} without its identity: through its handle and its process group only",
                        self.pid
                    );
                    // A guarded child does not lead its group: its group is ended through the keeper (round 4, P2-3).
                    #[cfg(unix)]
                    let guarded = self.guard.as_ref().map(|g| g.end_group());
                    #[cfg(unix)]
                    let ended = guarded.unwrap_or_else(|| tree::end_unreaped_group(self.pid));
                    #[cfg(not(unix))]
                    let ended = tree::end_unreaped_group(self.pid);
                    left = ended;
                }
                None => {
                    left = Leftover::NotKnown(format!(
                        "child {} had ended, and its start time could not be read",
                        self.pid
                    ));
                }
            }
            crate::cleanup::logged("killing the child", c.kill());
            let seen = if self.waited {
                let (seen, _) = look_at(&mut c, self.process, Reap::Now);
                (seen != Presence::Gone).then_some(seen)
            } else {
                wait_for_end(&mut c, self.process, Reap::Now, say)
            };
            if let Some(seen) = seen {
                still = told_to_end(self.pid, self.process, seen);
                self.child = Some(c);
            }
            if let Some(ending) = ending {
                // What still held the tree is ended first: the answer is about the time after that.
                let held = self.release();
                left = ending.left_after(held);
            }
        }
        // The child is asked through its handle, not as one of the others.
        let left = left
            .and(self.release().unwrap_or(Leftover::Nobody))
            .without(self.process);
        self.left = Some(left.clone());
        still.and(left)
    }

    /// measure: ends the job as soon as it lists a program that it didn't list before. `begins` is called in front of that.
    #[cfg(all(test, windows))]
    pub(crate) fn measure_end_at_a_start(&self, begins: impl FnOnce()) {
        let job = self.job.as_ref().unwrap();
        let known = job.pids().unwrap();
        paddock_testkit::wait_for("a new program of the job", || {
            let asked = std::time::Instant::now();
            while asked.elapsed() < Duration::from_millis(200) {
                if job.pids().unwrap().iter().any(|pid| !known.contains(pid)) {
                    return Some(());
                }
            }
            None
        });
        begins();
        job.terminate();
    }

    /// Forgets the tree and ends what is left of its guarded group or job. Who still runs of that is the answer; `None` without either.
    fn release(&mut self) -> Option<Leftover> {
        // The memory watcher ends first: it ends the child by identity (`kill_tree`), which needs the guarded group's entry
        // (round 4, P2-2); then the registry forgets the root.
        if let Some(w) = self.watcher.take() {
            w.finish();
        }
        if let Some(id) = self.process {
            self.registry.remove(id);
        }
        // After the tree was ended (or the child ended by itself): what is left of the guarded group (a helper that left the
        // tree but not the group) ends through its keeper, then the guardian forgets the group and the keeper ends.
        #[cfg(unix)]
        if let Some(g) = self.guard.take() {
            return Some(g.end_group());
        }
        // Windows: whatever of the tree is left (helpers that left it included) ends with its job. It is not left to the job's closing:
        // somebody else may still hold it ([`crate::Looker`]).
        #[cfg(windows)]
        if let Some(job) = self.job.take() {
            job.terminate();
            return Some(job.left());
        }
        None
    }
}

/// The processes of the group `leader` leads or led, without the leader. The group is judged only while its number is still the
/// leader's: POSIX hands no pid on while a group with that number exists.
#[cfg(not(windows))]
fn group_members(leader: ProcessId, read: impl Fn(u32) -> Option<ProcessId>) -> Leftover {
    // Not a look at the whole machine: the launcher asks after every step (22 ms against 0.1 on a Mac).
    let members = tree::members_of(leader.pid());
    let left = || left_in_group(leader, members);
    tree::left_if_its(leader.pid(), Some(leader), read, left)
}

/// [`group_members`] over who was found.
#[cfg(not(windows))]
fn left_in_group(leader: ProcessId, members: Option<tree::Members>) -> Leftover {
    let left = members.map(|mut m| {
        m.running.retain(|id| *id != leader);
        m.leaving.clear();
        m
    });
    tree::left_of(leader.pid(), left)
}

impl Drop for Supervised {
    fn drop(&mut self) {
        // Whoever ended it before has had the answer.
        if self.left.is_none() {
            self.kill().logged("a program nobody waits for");
        }
        if let Some(child) = self.child.take() {
            drop(reap_later(child));
        }
    }
}

/// Whether a child may still run, after what the OS `said` about it.
fn may_run(
    said: std::io::Result<Option<ExitStatus>>,
    process: Option<ProcessId>,
    look: impl Fn(ProcessId) -> crate::Presence,
) -> bool {
    match said {
        Ok(status) => status.is_none(),
        Err(why) => {
            log::warn!("Whether a child has ended can't be read ({why}); its identity is asked");
            process.is_none_or(|id| look(id) != crate::Presence::Gone)
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::testchild::{Mode, child};
    use std::io::{BufRead, BufReader, Read};
    use std::process::Stdio;
    use std::sync::Mutex;

    thread_local! {
        /// The OS does not say on this thread whether a child has ended.
        pub(super) static NO_WORD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// What each look at a child sees on this thread, whatever has become of it. The wait for its end then goes by [`CLOCK`].
        pub(crate) static STAYS: std::cell::Cell<Option<Presence>> = const { std::cell::Cell::new(None) };
        pub(super) static CLOCK: std::cell::Cell<Duration> = const { std::cell::Cell::new(Duration::ZERO) };
    }

    /// A child that was ended and stays, as far as the looks at it say: the child, the answer and what was said meanwhile.
    fn given_up_on(seen: Presence) -> (Supervised, Leftover, Vec<String>) {
        let mut s = Supervised::spawn_in(&Registry::new(), child(Mode::Sleep), None).unwrap();
        STAYS.set(Some(seen));
        CLOCK.set(Duration::ZERO);
        let mut said = Vec::new();
        let left = s.kill_saying(&mut |line| said.push(line.to_string()));
        (s, left, said)
    }

    #[test]
    fn a_child_that_can_not_be_ended_is_named_and_given_up_on_when_nothing_has_moved() {
        let (mut s, left, said) = given_up_on(Presence::Running);
        let id = s.process.unwrap();
        assert_eq!(left, Leftover::Programs(vec![id], None));
        let waited = CLOCK.get();
        assert!(
            waited >= crate::STALL && waited < crate::STALL + Duration::from_secs(10),
            "{waited:?}"
        );
        let first = format!("waiting for the end of {id}, told to end 10 s ago");
        assert!(said[0].contains(&first), "{said:?}");
        let last = said.last().unwrap();
        assert!(last.contains("it is not known whether it has"), "{said:?}");
        STAYS.set(None);
        assert_eq!(s.kill(), Leftover::Nobody, "it has ended since");
    }

    /// Whoever asks a second time, a `Drop` after a `close` for example, must not read "given up on" as "ended".
    #[test]
    fn a_child_given_up_on_is_not_over_for_whoever_asks_again() {
        let (mut s, _, _) = given_up_on(Presence::Running);
        let named = Leftover::Programs(vec![s.process.unwrap()], None);
        let waited = CLOCK.get();
        assert_eq!((s.kill(), s.kill()), (named.clone(), named));
        assert!(s.is_running());
        assert_eq!(s.wait(), None);
        let how = s.terminate(Duration::from_secs(100));
        assert_eq!(how, Terminated::ToldToEnd);
        assert_eq!(CLOCK.get(), waited, "nobody waits a second time");
        STAYS.set(None);
        assert_eq!(s.kill(), Leftover::Nobody);
        assert!(!s.is_running());
        assert_eq!(s.terminate(Duration::ZERO), Terminated::Gone);
    }

    #[test]
    fn a_child_that_can_not_be_looked_at_is_not_known_to_have_ended() {
        let (s, left, said) = given_up_on(Presence::Unknown);
        assert!(
            matches!(&left, Leftover::NotKnown(why) if why.contains("told to end")),
            "{left:?}"
        );
        assert!(said[0].contains("cannot be looked at"), "{said:?}");
        STAYS.set(None);
        drop(s);
    }

    #[test]
    fn terminate_says_that_a_child_was_only_told_to_end() {
        let mut s = Supervised::spawn_in(&Registry::new(), child(Mode::Sleep), None).unwrap();
        STAYS.set(Some(Presence::Running));
        assert_eq!(s.terminate(Duration::ZERO), Terminated::ToldToEnd);
        STAYS.set(None);
    }

    /// The launcher of a step waits before it has read what the child used, and ends the rest of the tree after that.
    #[test]
    fn a_child_waited_for_unreaped_keeps_its_status_and_is_waited_for_once() {
        let start = || Supervised::spawn_in(&Registry::new(), child(Mode::Sleep), None).unwrap();
        let mut s = start();
        let _ = crate::kill_tree(s.process.unwrap());
        assert!(s.wait_told(&mut |_| ()));
        assert!(s.peek().unwrap().is_some_and(|status| !status.success()));
        assert_eq!(s.kill(), Leftover::Nobody);
        assert!(s.wait_told(&mut |_| ()), "nobody is left to wait for");

        let mut s = start();
        let named = Leftover::Programs(vec![s.process.unwrap()], None);
        STAYS.set(Some(Presence::Running));
        CLOCK.set(Duration::ZERO);
        let mut said = Vec::new();
        assert!(!s.wait_told(&mut |line| said.push(line.to_string())));
        let waited = CLOCK.get();
        assert!(waited >= crate::STALL, "{waited:?}");
        assert!(said[0].contains("told to end 10 s ago"), "{said:?}");
        assert!(!s.wait_told(&mut |_| ()));
        assert_eq!(s.kill(), named);
        assert_eq!(CLOCK.get(), waited, "nobody waits a second time");
        STAYS.set(None);
        assert_eq!(s.kill(), Leftover::Nobody);
    }

    /// What is left of a tree besides its child is asked again too, so a second call does not say that nobody is left.
    #[test]
    fn a_helper_that_was_left_is_still_named_by_the_next_call() {
        let mut other = Supervised::spawn(child(Mode::Sleep)).unwrap();
        let helper = Leftover::Programs(vec![other.process.unwrap()], None);
        let mut s = Supervised::spawn_in(&Registry::new(), child(Mode::Sleep), None).unwrap();
        assert_eq!(s.kill(), Leftover::Nobody);
        s.left = Some(helper.clone());
        assert_eq!((s.kill(), s.kill()), (helper.clone(), helper));
        assert_eq!(other.kill(), Leftover::Nobody);
        assert_eq!(s.kill(), Leftover::Nobody);
    }

    /// The system reaps for nobody who asks for no status, so the end of the thread is the proof.
    #[test]
    fn a_child_given_up_on_is_reaped_when_it_ends() {
        let mut ended = child(Mode::Sleep).spawn().unwrap();
        ended.kill().unwrap();
        reap_later(ended).unwrap().join().unwrap();
    }

    /// The end of its `Supervised` starts that thread: afterwards the system no longer knows the number, not even as a zombie's.
    #[cfg(unix)]
    #[test]
    fn a_child_given_up_on_does_not_stay_a_zombie() {
        let (s, _, _) = given_up_on(Presence::Running);
        let pid = s.id().unwrap();
        STAYS.set(None);
        drop(s);
        paddock_testkit::wait::wait_until("the child to be reaped", || {
            crate::sys::pid_exists(pid) == crate::sys::Exists::No
        });
    }

    #[test]
    fn a_running_child_that_the_os_says_nothing_of_is_running() {
        let mut s = Supervised::spawn(child(Mode::Sleep)).unwrap();
        NO_WORD.set(true);
        let runs = s.is_running();
        NO_WORD.set(false);
        assert!(runs);
    }

    #[test]
    fn a_child_that_the_os_says_nothing_of_may_run_until_its_identity_is_gone() {
        use crate::Presence;
        let me = ProcessId::of(std::process::id());
        let nothing = || Err(std::io::Error::other("no word"));
        for (look, runs) in [
            (Presence::Running, true),
            (Presence::Unknown, true),
            (Presence::Gone, false),
        ] {
            assert_eq!(may_run(nothing(), me, |_| look), runs, "{look:?}");
        }
        assert!(may_run(nothing(), None, |_| Presence::Gone));
        assert!(may_run(Ok(None), me, |_| Presence::Gone));
        assert!(!may_run(Ok(Some(ExitStatus::default())), me, |_| {
            Presence::Running
        }));
    }

    /// Somebody else has reaped it: the OS knows no such child any more.
    #[cfg(unix)]
    #[test]
    fn a_child_that_somebody_else_reaped_does_not_run() {
        let mut s = Supervised::spawn(child(Mode::Sleep)).unwrap();
        assert!(s.is_running());
        let pid = i32::try_from(s.pid).unwrap();
        s.child.as_mut().unwrap().kill().unwrap();
        // SAFETY: a child of this test that nobody has reaped, so the number is its own.
        let reaped = unsafe { libc::waitpid(pid, std::ptr::null_mut(), 0) };
        assert_eq!(reaped, pid);
        assert!(!s.is_running());
    }

    fn piped(mode: Mode) -> Command {
        let mut c = child(mode);
        c.stdout(Stdio::piped());
        c
    }

    fn told_line(r: &mut impl BufRead) -> ProcessId {
        let mut l = String::new();
        loop {
            l.clear();
            assert!(
                r.read_line(&mut l).unwrap() > 0,
                "the child ended before telling its grandchild"
            );
            if let Some(id) = crate::testchild::told_in(&l) {
                return id;
            }
        }
    }

    /// A group that nobody could list is not an empty one. One on its way out is nobody that a step left.
    #[cfg(unix)]
    #[test]
    fn who_is_left_of_a_group_that_cannot_be_read_is_not_known() {
        let me = ProcessId::of(std::process::id()).unwrap();
        let left = |leaving: &[u32], unread: &[u32]| {
            let members = tree::Members {
                running: vec![me],
                leaving: leaving.to_vec(),
                unread: unread.to_vec(),
            };
            left_in_group(me, Some(members))
        };
        assert_eq!(left(&[], &[]), Leftover::Nobody, "its keeper is nobody");
        assert_eq!(left(&[7], &[]), Leftover::Nobody);
        assert!(matches!(left(&[], &[7]), Leftover::NotKnown(why) if why.contains("pid 7,")));
        assert!(matches!(left_in_group(me, None), Leftover::NotKnown(_)));
    }

    /// A child that ended well and left a helper: the helper is named and lives on. The control is the next test: `kill` ends it.
    #[test]
    fn a_tree_that_is_let_go_is_named_and_lives_on() {
        let mut s = Supervised::spawn_in(&Registry::new(), piped(Mode::Leave), None).unwrap();
        let mut r = BufReader::new(s.take_stdout().unwrap());
        let grand = told_line(&mut r);
        let root = s.process().unwrap();
        paddock_testkit::wait::wait_for("the child's end", || s.peek().unwrap());
        assert_eq!(
            s.left_behind(),
            Leftover::Programs(vec![grand], None),
            "the helper, and neither the child nor the group's keeper"
        );
        s.let_go();
        assert!(root.has_ended());
        assert!(grand.confirmed_running(), "ended although it was let go");
        crate::end(grand);
    }

    /// Who is left beside a child that still runs is asked about the others.
    #[test]
    fn a_child_that_runs_alone_leaves_nobody_behind() {
        let mut s = Supervised::spawn_in(&Registry::new(), child(Mode::Sleep), None).unwrap();
        assert!(s.is_running());
        assert_eq!(s.left_behind(), Leftover::Nobody);
        assert_eq!(s.kill(), Leftover::Nobody);
    }

    /// Whoever is named here is ended by the launcher after a bad step. When somebody unknown has the number of the group, its members can
    /// be a stranger's (rule 53).
    #[cfg(not(windows))]
    #[test]
    fn the_members_of_a_group_whose_number_somebody_unknown_holds_are_not_named() {
        let mut s = Supervised::spawn_in(&Registry::new(), piped(Mode::Tree), None).unwrap();
        let mut r = BufReader::new(s.take_stdout().unwrap());
        let grand = told_line(&mut r);
        let leader = s.group_leader().unwrap();
        let seen = |read: fn(u32) -> Option<ProcessId>| group_members(leader, read);
        let (known, unknown) = (seen(ProcessId::of), seen(|_| None));
        assert_eq!(s.kill(), Leftover::Nobody);
        assert_eq!(known, Leftover::Programs(vec![grand], None));
        assert!(matches!(unknown, Leftover::NotKnown(_)), "{unknown:?}");
    }

    /// A child that is paused has not ended: macOS answers the question for ended children with a stopped one too. The child pauses
    /// itself, and a helper of its own lets it go on when the file is there, after 40 s at the latest.
    #[cfg(unix)]
    #[test]
    fn a_paused_child_has_not_ended_and_its_own_end_is_seen_afterwards() {
        let dir = tempfile::tempdir().unwrap();
        let go = dir.path().join("go");
        let mut c = crate::command("/bin/sh");
        c.args(["-c", crate::testchild::PAUSES]).env("GO", &go);
        let mut s = Supervised::spawn_in(&Registry::new(), c, None).unwrap();
        let id = s.process().unwrap();
        assert!(
            crate::statewait::wait_state(id, paddock_testkit::HANG_GUARD, |now| now
                == crate::RunState::Stopped),
            "the child pauses"
        );
        assert_eq!(s.peek().unwrap(), None, "paused is not ended");
        // The crate's other questions about an end say the same.
        assert_eq!(s.exit_status(), None);
        assert!(id.confirmed_running() && !crate::own::has_ended(id));
        assert!(!crate::sys::root_ended(id) && !crate::ended_among(&[id]).contains(&id));
        std::fs::write(&go, "").unwrap();
        let status = paddock_testkit::wait::wait_for("the child's end", || s.peek().unwrap());
        assert_eq!(status.code(), Some(3), "its own end");
        assert_eq!(s.wait(), Some(status));
    }

    /// The status is there before the child is reaped, with what it used; afterwards it is waited for as usual.
    #[test]
    fn a_child_that_ended_is_looked_at_before_it_is_reaped() {
        let mut s = Supervised::spawn_in(&Registry::new(), piped(Mode::Works), None).unwrap();
        let looker = s.looker().unwrap();
        let status = paddock_testkit::wait::wait_for("the child's end", || s.peek().unwrap());
        assert_eq!(status.code(), Some(3));
        let used = looker.totals().expect("it can still be read");
        assert!(
            u128::from(used.cpu_micros) >= crate::testchild::WORKED.as_micros(),
            "what the child has read of itself is in it: {used:?}"
        );
        assert_eq!(s.wait(), Some(status));
        assert!(
            s.peek().is_err(),
            "once waited for, there is nothing to look at"
        );
    }

    /// Somebody else collected the child, so the system does not say any more how it ended.
    #[cfg(unix)]
    #[test]
    fn an_end_that_the_system_does_not_tell_is_named_in_the_log() {
        let mut s = Supervised::spawn_in(&Registry::new(), piped(Mode::Complain), None).unwrap();
        paddock_testkit::wait::wait_for("the child's end", || s.peek().unwrap());
        let pid = i32::try_from(s.pid).unwrap();
        // SAFETY: the pid of this test's own child, which has ended and is not collected; no status is asked for.
        let got = unsafe { libc::waitpid(pid, std::ptr::null_mut(), 0) };
        assert_eq!(got, pid);
        let said = |words: &str| {
            let lines = crate::testchild::log_lines();
            lines.iter().filter(|l| l.contains(words)).count()
        };
        said("");
        assert_eq!((s.exit_status(), s.exit_status()), (None, None));
        assert_eq!(said("has ended is not known"), 1, "once");
        assert_eq!(s.wait(), None);
        assert_eq!(said("could not be waited for"), 1);
    }

    /// The root exits and its status is read, leaving a sleeping grandchild: the status stays, and `kill` afterwards still
    /// ends the grandchild (reading the status releases nothing).
    #[test]
    fn exit_status_is_stable_and_leaves_the_group_and_job_to_kill() {
        let mut s = Supervised::spawn_in(&Registry::new(), piped(Mode::Leave), None).unwrap();
        let mut r = BufReader::new(s.take_stdout().unwrap());
        let grand = told_line(&mut r);
        // conformance: hang-guard — the root exits at once; the bound only keeps a broken run from hanging
        let end = Instant::now() + Duration::from_secs(60);
        let status = loop {
            if let Some(st) = s.exit_status() {
                break st;
            }
            assert!(Instant::now() < end, "the child did not exit");
            std::thread::yield_now();
        };
        assert!(status.code().is_some(), "{status:?}");
        assert_eq!(s.exit_status(), Some(status), "the status stays");
        drop(s.kill());
        assert!(s.exit_status().is_none(), "kill took the child");
        let mut rest = Vec::new();
        r.read_to_end(&mut rest).unwrap();
        assert!(
            crate::testchild::is_gone(grand),
            "the grandchild survived kill after exit_status"
        );
        let mut running = Supervised::spawn(child(Mode::Sleep)).unwrap();
        assert!(
            running.exit_status().is_none(),
            "a running child has no status"
        );
        drop(running.kill());
    }

    #[test]
    fn a_windows_child_runs_in_a_kill_on_close_job() {
        let mut s = Supervised::spawn_in(&Registry::new(), piped(Mode::Sleep), None).unwrap();
        assert_eq!(s.in_job(), cfg!(windows));
        drop(s.kill());
        assert!(!s.in_job(), "the job closed with the tree");
    }

    /// The child starts a helper and exits: the helper is an orphan no tree walk finds, but the job still holds it.
    #[cfg(windows)]
    #[test]
    fn closing_the_job_ends_an_orphaned_helper() {
        let mut s = Supervised::spawn_in(&Registry::new(), piped(Mode::Leave), None).unwrap();
        let mut r = BufReader::new(s.take_stdout().unwrap());
        let grand = told_line(&mut r);
        assert!(s.wait().is_some());
        let mut rest = Vec::new();
        r.read_to_end(&mut rest).unwrap();
        assert!(
            crate::testchild::is_gone(grand),
            "the orphaned helper leaked"
        );
    }

    #[test]
    fn drop_ends_the_child_and_its_grandchild() {
        let reg = Registry::new();
        let mut s = Supervised::spawn_in(&reg, piped(Mode::Tree), None).unwrap();
        let mut r = BufReader::new(s.take_stdout().unwrap());
        let grand = told_line(&mut r);
        let id = s.process().unwrap();
        assert!(s.is_running() && grand.confirmed_running());
        assert_eq!(reg.pids(), vec![id.pid()]);
        drop(s);
        // The pipe is shared with the grandchild: EOF means every holder is dead.
        let mut rest = Vec::new();
        r.read_to_end(&mut rest).unwrap();
        assert!(crate::testchild::is_gone(id), "the child leaked");
        assert!(crate::testchild::is_gone(grand), "the grandchild leaked");
        assert!(reg.pids().is_empty(), "a dropped child leaves the registry");
    }

    /// macOS P1 (ADR 0033): a setuid child (`/usr/bin/top`, owned by root) runs under another effective user, which
    /// `proc_pidinfo` refuses; its identity comes from the sysctl, so it is registered, capped and ended with its group.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_setuid_child_has_an_identity_and_is_supervised() {
        let mut cmd = crate::command("/usr/bin/top");
        cmd.args(["-l", "0", "-s", "60"])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let reg = Registry::new();
        let mut s = Supervised::spawn_in(&reg, cmd, Some(MemoryCap::new(u64::MAX, "top"))).unwrap();
        let id = s.process().expect("a setuid child has an identity");
        assert_eq!(reg.pids(), vec![id.pid()]);
        assert!(s.watcher.is_some(), "the memory cap watches it");
        drop(s.kill());
        assert!(crate::testchild::is_gone(id), "the setuid child was ended");
        assert!(reg.pids().is_empty());
    }

    /// The child exits and is reaped (`is_running` reaps), leaving a helper in its process group: `kill` then finds the root
    /// gone with no new holder of its pid, so the group is still the root's and is signalled.
    #[cfg(unix)]
    #[test]
    fn a_reaped_childs_helper_is_ended_through_its_group() {
        let mut s = Supervised::spawn_in(&Registry::new(), piped(Mode::Leave), None).unwrap();
        let mut r = BufReader::new(s.take_stdout().unwrap());
        let grand = told_line(&mut r);
        // conformance: hang-guard — the child exits at once; the bound only keeps a broken run from hanging
        let end = Instant::now() + Duration::from_secs(60);
        while s.is_running() {
            assert!(Instant::now() < end, "the child did not exit");
            std::thread::yield_now();
        }
        assert!(grand.confirmed_running(), "the helper outlived the child");
        drop(s.kill());
        let mut rest = Vec::new();
        r.read_to_end(&mut rest).unwrap();
        assert!(
            crate::testchild::is_gone(grand),
            "the helper in the group was ended"
        );
    }

    /// A child whose start time could not be read is still ours while unreaped: it is ended with its process group, and is
    /// in no registry and under no cap.
    #[cfg(unix)]
    #[test]
    fn a_child_without_an_identity_is_ended_through_its_group_and_its_handle() {
        let reg = Registry::new();
        let cap = MemoryCap::new(u64::MAX, "x");
        let mut s =
            Supervised::spawn_identified(&reg, piped(Mode::Tree), Some(cap), |_| None, None)
                .unwrap();
        let mut r = BufReader::new(s.take_stdout().unwrap());
        let grand = told_line(&mut r);
        assert!(s.process().is_none() && reg.pids().is_empty() && s.watcher.is_none());
        assert_eq!(s.kill(), Leftover::Nobody);
        // At once: a grandchild that was missed ends by itself after a while.
        assert!(
            crate::own::has_ended(grand),
            "the grandchild in its group was ended"
        );
        // Reaped and without an identity: nothing more is signalled.
        let mut gone =
            Supervised::spawn_identified(&reg, child(Mode::Exit3), None, |_| None, None).unwrap();
        // conformance: hang-guard — the child exits at once; the bound only keeps a broken run from hanging
        let end = Instant::now() + Duration::from_secs(60);
        while gone.is_running() {
            assert!(Instant::now() < end, "the child did not exit");
            std::thread::yield_now();
        }
        assert!(matches!(gone.kill(), Leftover::NotKnown(_)));
        assert_eq!(gone.wait(), None);
    }

    #[test]
    fn end_all_ends_every_registered_tree() {
        let reg = Registry::new();
        let mut a = Supervised::spawn_in(&reg, piped(Mode::Tree), None).unwrap();
        let mut b = Supervised::spawn_in(&reg, piped(Mode::Sleep), None).unwrap();
        let mut r = BufReader::new(a.take_stdout().unwrap());
        let grand = told_line(&mut r);
        assert_eq!(reg.pids().len(), 2);
        assert_eq!(reg.end_all(), 2);
        assert!(reg.pids().is_empty());
        assert!(a.wait().is_some_and(|s| !s.success()));
        assert!(b.wait().is_some_and(|s| !s.success()));
        let mut rest = Vec::new();
        r.read_to_end(&mut rest).unwrap();
        assert!(crate::testchild::is_gone(grand));
        assert_eq!(reg.end_all(), 0);
    }

    #[test]
    fn the_global_registry_is_used_by_spawn() {
        let mut s = Supervised::spawn(child(Mode::Sleep)).unwrap();
        let pid = s.id().unwrap();
        assert!(global_registry().pids().contains(&pid));
        drop(s.kill());
        assert!(!global_registry().pids().contains(&pid));
    }

    #[test]
    fn kill_and_wait_are_idempotent() {
        let mut s = Supervised::spawn_in(&Registry::new(), child(Mode::Sleep), None).unwrap();
        assert!(s.is_running());
        drop(s.kill());
        drop(s.kill());
        assert!(!s.is_running());
        assert_eq!(s.id(), None);
        assert_eq!(s.wait(), None);
        assert!(s.take_stdout().is_none() && s.take_stdin().is_none() && s.take_stderr().is_none());
    }

    #[test]
    fn a_missing_program_is_an_error_not_a_registered_child() {
        let reg = Registry::new();
        assert!(
            Supervised::spawn_in(
                &reg,
                crate::command("/nonexistent/paddock-no-such-program"),
                None
            )
            .is_err()
        );
        assert!(reg.pids().is_empty());
    }

    /// On every system (a job on Windows, a group elsewhere).
    #[test]
    fn a_chain_of_programs_ends_with_the_step_that_started_it() {
        crate::testchild::chains_end_whole(|chain| {
            let mut first = child(Mode::Chain);
            chain.give(&mut first);
            Supervised::spawn(first).unwrap()
        });
    }

    /// Linux shows a program as ended (`Z`) once its first thread has ended, also while its other threads run on. It is gone when all have
    /// ended, collected or not.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_child_without_its_first_thread_runs_until_its_other_threads_end() {
        let dir = tempfile::tempdir().unwrap();
        let (gone, release) = (dir.path().join("gone"), dir.path().join("release"));
        let tool = paddock_testkit::StandIn::new(dir.path(), "tool")
            .answers(paddock_testkit::Actions::new().loses_its_first_thread(&gone, &release))
            .install()
            .unwrap();
        let mut s = Supervised::spawn(crate::command(tool.program())).unwrap();
        let id = s.process().unwrap();
        assert!(crate::statewait::still_running_after(id, || {
            paddock_testkit::wait::wait_until("the end of its first thread", || {
                gone.try_exists().unwrap()
            });
        }));
        let state = std::fs::read_to_string(format!("/proc/{}/stat", id.pid())).unwrap();
        assert_eq!(
            crate::runstate::parse_stat_state(&state),
            Some('Z'),
            "{state}"
        );
        let table = || crate::own::look(None, &[]).unwrap();
        let seen = |rows: &[crate::own::Seen]| rows.iter().find(|r| r.id == id).map(|r| r.zombie);
        assert_eq!(id.presence(), crate::Presence::Running);
        assert!(!crate::own::has_ended(id) && !crate::sys::root_ended(id));
        assert_eq!(
            seen(&table()),
            Some(false),
            "the list of leftovers names it"
        );
        assert_eq!(s.try_exit_status().unwrap(), None);
        std::fs::write(&release, "").unwrap();
        // Ended, and nobody has collected it yet: the leftovers leave it out.
        let ended = crate::statewait::state_after(id, || {
            paddock_testkit::wait::wait_for("its end", || {
                crate::sys::peek_child(id.pid()).unwrap()
            });
        });
        assert_eq!(ended, crate::RunState::Exited);
        assert_eq!(id.presence(), crate::Presence::Gone);
        assert!(crate::own::has_ended(id) && crate::sys::root_ended(id));
        assert_ne!(seen(&table()), Some(false));
        let status = paddock_testkit::wait::wait_for("its end", || s.try_exit_status().unwrap());
        assert_eq!(status.code(), Some(3));
    }

    /// Linux keeps the first 15 bytes of a program's name, so a longer one can end in the middle of a letter, and the line of `/proc` that
    /// holds it is no UTF-8 text. Such a program is known and ended like any other.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_program_whose_name_is_cut_in_the_middle_of_a_letter_is_known_and_ended() {
        let dir = tempfile::tempdir().unwrap();
        // 14 bytes, then a letter of two.
        let tool = dir.path().join("fourteen-bytes\u{e4}hnlich");
        std::os::unix::fs::symlink("/bin/sh", &tool).unwrap();
        let mut cmd = crate::command(&tool);
        // It ends when this test does: its input is closed then.
        cmd.args(["-c", "read x"]).stdin(Stdio::piped());
        let mut s = Supervised::spawn_in(&Registry::new(), cmd, None).unwrap();
        let input = s.take_stdin();
        let pid = s.id().unwrap();
        let line = std::fs::read(format!("/proc/{pid}/stat")).unwrap();
        assert!(
            std::str::from_utf8(&line).is_err(),
            "the name is not cut in a letter: {}",
            String::from_utf8_lossy(&line)
        );
        let known = ProcessId::of(pid);
        let runs = known.is_some_and(|id| {
            crate::statewait::wait_state(id, paddock_testkit::HANG_GUARD, |now| {
                now == crate::RunState::Running
            })
        });
        let listed = usage::snapshot().contains_key(&pid);
        let left = s.kill();
        drop(input);
        assert_eq!(
            (known.is_some(), runs, listed, left),
            (true, true, true, Leftover::Nobody)
        );
    }

    /// The answer of [`Supervised::kill`] is its caller's to tell, so it is not in the log as well: said once, not twice.
    #[cfg(unix)]
    #[test]
    fn who_is_left_after_a_kill_is_told_by_its_caller_alone() {
        /// The end of the group names this one as left.
        struct Leaves(ProcessId);
        impl tree::Os for Leaves {
            fn table(&self) -> usage::Table {
                usage::Table::new()
            }
            fn start_of(&self, _: u32) -> Option<crate::StartTime> {
                None
            }
            fn exists(&self, _: u32) -> crate::sys::Exists {
                crate::sys::Exists::No
            }
            fn end_group(&self, _: ProcessId) -> tree::GroupEnd {
                Leftover::Programs(vec![self.0], None).into()
            }
            fn kill_pid(&self, _: u32) -> bool {
                true
            }
        }
        let me = ProcessId::of(std::process::id()).unwrap();
        for reaped in [false, true] {
            let mut s = Supervised::spawn_in(&Registry::new(), child(Mode::Sleep), None).unwrap();
            if reaped {
                assert!(crate::sys::signal_pid(s.id().unwrap(), crate::sys::SIGKILL));
                paddock_testkit::wait_for("it to be reaped", || (!s.is_running()).then_some(()));
            }
            crate::testchild::log_lines();
            let left = s.kill_on(&Leaves(me));
            let said = crate::testchild::log_lines();
            // Its list of processes is empty, so of others it is not known.
            assert!(
                matches!(&left, Leftover::Programs(run, Some(_)) if *run == [me]),
                "reaped: {reaped}, {left:?}"
            );
            assert!(!said.iter().any(|l| l.contains("still run")), "{said:?}");
            // The control: the same look sees the line of a caller that tells it.
            left.logged("it");
            assert!(crate::testchild::log_lines()[0].contains("still run"));
        }
    }

    /// What the system does not end is named by whoever ended it: the answer comes from a look, not from the signals that were sent.
    #[cfg(unix)]
    #[test]
    fn a_program_the_end_did_not_reach_is_named_in_its_answer() {
        /// The table is the real one, and no signal reaches anybody.
        struct Deaf;
        impl tree::Os for Deaf {
            fn table(&self) -> usage::Table {
                tree::RealOs.table()
            }
            fn start_of(&self, pid: u32) -> Option<crate::StartTime> {
                tree::RealOs.start_of(pid)
            }
            fn exists(&self, pid: u32) -> crate::sys::Exists {
                tree::RealOs.exists(pid)
            }
            fn end_group(&self, _: ProcessId) -> tree::GroupEnd {
                Leftover::Nobody.into()
            }
            fn kill_pid(&self, _: u32) -> bool {
                true
            }
            fn end(&self, _: ProcessId) -> crate::Ending {
                crate::Ending::Ended
            }
        }
        let mut s = Supervised::spawn_in(&Registry::new(), piped(Mode::Tree), None).unwrap();
        let mut r = BufReader::new(s.take_stdout().unwrap());
        let grand = told_line(&mut r);
        assert_eq!(s.kill_on(&Deaf), Leftover::Programs(vec![grand], None));
        // Positive control: once it is ended, nobody is left.
        assert_eq!(crate::kill_tree(grand).left(), Leftover::Nobody);
        assert_eq!(s.kill(), Leftover::Nobody);
    }

    #[cfg(unix)]
    #[test]
    fn terminate_ends_a_polite_process_without_waiting_for_the_grace_period() {
        let mut s = Supervised::spawn_in(&Registry::new(), piped(Mode::Polite), None).unwrap();
        let mut r = BufReader::new(s.take_stdout().unwrap());
        let mut l = String::new();
        while crate::testchild::lines(&l) != ["ready"] {
            l.clear();
            assert!(r.read_line(&mut l).unwrap() > 0);
        }
        // It stops by itself on the polite request: not killed after the grace period.
        assert_eq!(
            s.terminate(Duration::from_secs(100)),
            Terminated::Gracefully
        );
        assert!(!s.is_running());
        assert_eq!(s.terminate(Duration::from_secs(1)), Terminated::Gone);
    }

    #[cfg(unix)]
    #[test]
    fn terminate_kills_a_process_that_ignores_sigterm_after_the_grace_period() {
        let mut s = Supervised::spawn_in(&Registry::new(), piped(Mode::IgnoreTerm), None).unwrap();
        let mut r = BufReader::new(s.take_stdout().unwrap());
        let mut l = String::new();
        while crate::testchild::lines(&l) != ["ready"] {
            l.clear();
            assert!(r.read_line(&mut l).unwrap() > 0);
        }
        assert_eq!(s.terminate(Duration::ZERO), Terminated::Killed);
        assert!(!s.is_running());
    }

    fn capped(
        limit: u64,
        sampler: impl Fn(u32) -> u64 + Send + Sync + 'static,
    ) -> (MemoryCap, Arc<Mutex<Vec<MemoryEvent>>>) {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let h = heard.clone();
        let mut cap =
            MemoryCap::new(limit, "the engine").listener(MemoryListener::new(move |label, e| {
                assert_eq!(label, "the engine");
                h.lock().unwrap().push(e);
            }));
        cap.every = Duration::from_millis(1);
        cap.sampler = Some(Arc::new(sampler));
        (cap, heard)
    }

    #[test]
    fn a_child_over_its_memory_cap_is_ended_with_its_tree() {
        let (cap, heard) = capped(1000, |_| 5000);
        let mut s = Supervised::spawn_in(&Registry::new(), piped(Mode::Tree), Some(cap)).unwrap();
        let mut r = BufReader::new(s.take_stdout().unwrap());
        // The watcher may end the tree before the child tells its grandchild: EOF then is the signal.
        let mut rest = Vec::new();
        r.read_to_end(&mut rest).unwrap();
        let status = s.wait().expect("reaped");
        assert!(!status.success());
        assert_eq!(s.stopped_over_memory(), Some(1000));
        assert_eq!(s.memory_peak(), 5000);
        let events = heard.lock().unwrap().clone();
        assert!(
            matches!(events.last(), Some(MemoryEvent::Stopped(u)) if u.used == 5000 && u.limit == 1000),
            "{events:?}"
        );
        if let Some(g) = crate::testchild::told_in(&String::from_utf8_lossy(&rest)) {
            assert!(
                crate::testchild::is_gone(g),
                "the grandchild survived the memory stop"
            );
        }
    }

    #[test]
    fn a_child_under_its_cap_is_warned_once_and_the_peak_is_reported_at_the_end() {
        // 850 of 1000: a warning; the sampler then stays there, so nothing more is said until the end.
        let samples = Arc::new(AtomicU64::new(0));
        let n = samples.clone();
        let (cap, heard) = capped(1000, move |_| {
            n.fetch_add(1, Ordering::SeqCst);
            850
        });
        let mut s = Supervised::spawn_in(&Registry::new(), child(Mode::Sleep), Some(cap)).unwrap();
        // Block until the watcher has sampled three times (it runs every millisecond), without sleeping.
        while samples.load(Ordering::SeqCst) < 3 {
            std::thread::yield_now();
        }
        drop(s.kill());
        let events = heard.lock().unwrap().clone();
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, MemoryEvent::Warning(_)))
                .count(),
            1,
            "{events:?}"
        );
        assert!(
            matches!(events.last(), Some(MemoryEvent::Ended(u)) if u.peak == 850),
            "{events:?}"
        );
        assert_eq!(s.stopped_over_memory(), None);
        assert!(s.memory_peak() >= 850);
    }

    #[test]
    fn the_real_sampler_reads_the_tree_memory() {
        let mut cap = MemoryCap::new(u64::MAX, "x");
        cap.every = Duration::from_millis(1);
        let s = Supervised::spawn_in(&Registry::new(), child(Mode::Sleep), Some(cap)).unwrap();
        // Bounded: a sampler that never reports fails the test instead of hanging it.
        let deadline = Instant::now() + Duration::from_secs(60);
        while s.memory_peak() == 0 && Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert!(
            s.memory_peak() > 0,
            "the real sampler never reported the tree's memory"
        );
        drop(s);
    }

    /// Windows: the job lists the child itself (the default sampler reads the job, not the machine).
    #[cfg(windows)]
    #[test]
    fn the_job_lists_the_child() {
        let s = Supervised::spawn_in(&Registry::new(), child(Mode::Sleep), None).unwrap();
        let pids = s
            .job
            .as_ref()
            .expect("a job")
            .pids()
            .expect("the job can be queried");
        assert!(pids.contains(&s.id().unwrap()), "{pids:?}");
    }

    #[test]
    fn a_capped_child_spawns_in_the_global_registry_and_the_cap_prints_without_its_hooks() {
        let cap = MemoryCap::new(u64::MAX, "the helper");
        let text = format!("{cap:?}");
        assert!(
            text.contains("MemoryCap") && text.contains("the helper"),
            "{text}"
        );
        let mut s = Supervised::spawn_capped(child(Mode::Sleep), cap).unwrap();
        let pid = s.id().unwrap();
        assert!(global_registry().pids().contains(&pid));
        assert_eq!(s.stopped_over_memory(), None);
        drop(s.kill());
        assert!(!global_registry().pids().contains(&pid));
    }

    /// Regression (macOS): a child whose freed pages stay resident is not over a cap that lies between its footprint and its
    /// resident size.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_child_whose_freed_pages_stay_resident_is_not_stopped_under_a_cap_between_footprint_and_resident_size()
     {
        use std::sync::atomic::AtomicBool;
        let cap_bytes = (crate::testchild::FREED_BYTES / 2) as u64;
        // The child really holds the memory while it touches it: the watcher looks only once it said `ready`.
        let ready = Arc::new(AtomicBool::new(false));
        let looks = Arc::new(AtomicU64::new(0));
        let (r2, l2) = (ready.clone(), looks.clone());
        let (cap, heard) = capped(cap_bytes, move |pid| {
            if !r2.load(Ordering::SeqCst) {
                return 0;
            }
            l2.fetch_add(1, Ordering::SeqCst);
            usage::tree_memory(pid)
        });
        let mut cmd = piped(Mode::Freed);
        cmd.stdin(Stdio::null());
        let mut s = Supervised::spawn_in(&Registry::new(), cmd, Some(cap)).unwrap();
        let mut r = BufReader::new(s.take_stdout().unwrap());
        let mut l = String::new();
        loop {
            l.clear();
            assert!(
                r.read_line(&mut l).unwrap() > 0,
                "the child ended before it was ready"
            );
            if crate::testchild::lines(&l)
                .first()
                .is_some_and(|p| *p == "ready")
            {
                break;
            }
        }
        let rss = usage::snapshot().get(&s.id().unwrap()).map_or(0, |e| e.rss);
        assert!(
            rss > cap_bytes,
            "precondition: the resident size {rss} is over the cap {cap_bytes}"
        );
        ready.store(true, Ordering::SeqCst);
        // Several looks after `ready`, counted instead of waited for.
        while looks.load(Ordering::SeqCst) < 5 && s.stopped_over_memory().is_none() {
            std::thread::yield_now();
        }
        assert_eq!(s.stopped_over_memory(), None, "{:?}", heard.lock().unwrap());
        assert!(s.is_running());
        assert!(s.memory_peak() < cap_bytes, "peak {}", s.memory_peak());
    }

    /// The child is lowered from the parent after the spawn (rule 52: bulk work lowered), read back from the OS.
    #[cfg(unix)]
    #[test]
    fn lower_priority_lowers_the_started_child_and_not_a_gone_one() {
        let mut s = Supervised::spawn(child(Mode::Sleep)).unwrap();
        let pid = s.id().unwrap();
        // SAFETY: getpriority takes two integers; the child is unreaped, so the pid is its own.
        let nice = |pid: u32| unsafe { libc::getpriority(libc::PRIO_PROCESS, pid as libc::id_t) };
        let own = crate::sys::own_niceness();
        assert_eq!(nice(pid), own, "starts at the parent's priority");
        assert!(s.lower_priority());
        // A parent already below the target (a niced test run) keeps its level.
        assert_eq!(nice(pid), own.max(crate::sys::LOWERED_NICE));
        drop(s.kill());
        assert!(!s.lower_priority(), "nothing left to lower");
    }

    /// A child that ended is not touched: its pid may be reused once it is reaped (rule 53).
    #[cfg(unix)]
    #[test]
    fn an_ended_child_is_not_lowered() {
        let mut s = Supervised::spawn(child(Mode::Exit3)).unwrap();
        while s.is_running() {
            std::thread::yield_now();
        }
        assert!(!s.lower_priority());
    }

    /// A child already below the target keeps its level and counts as lowered; one above is lowered to it.
    #[cfg(unix)]
    #[test]
    fn a_child_is_lowered_to_the_level_and_never_raised() {
        // SAFETY: getpriority/setpriority take plain integers; the pid is a child we hold unreaped.
        let nice = |pid: u32| unsafe { libc::getpriority(libc::PRIO_PROCESS, pid as libc::id_t) };
        let mut s = Supervised::spawn(child(Mode::Sleep)).unwrap();
        let pid = s.id().unwrap();
        // The child starts at our level; make it lower than the target first. Under a niced runner (plock's `nice -n 19`) we
        // are already lower than 15 and an unprivileged process cannot raise a child's priority, so start from our own level
        // when that is lower.
        let level = nice(0).max(15);
        unsafe { libc::setpriority(libc::PRIO_PROCESS, pid as libc::id_t, level) };
        assert!(s.lower_priority(), "already below the target");
        assert_eq!(nice(pid), level, "never raised");
        drop(s.kill());
    }
}

#[cfg(test)]
mod hard_commit_tests {
    use super::*;

    #[test]
    fn a_cap_is_soft_until_asked_to_be_a_hard_commit_limit() {
        assert!(!MemoryCap::new(1 << 20, "x").hard_commit);
        assert!(MemoryCap::new(1 << 20, "x").hard_commit().hard_commit);
    }
}
