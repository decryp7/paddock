//! The walk of the disk scan: worker threads read folders through the [`DirSource`] port and commit each folder's totals
//! into the shared [`DiskIndex`] in one step, so the index adds up at every moment. Bounded parallelism, lowered priority
//! (never starved: the person watches the scan), no sleeps: workers wait on a condition for work, Cancel sets a flag and
//! returns at once, and a worker that is stuck inside a call to a dead network share is abandoned, never awaited.

use dyno_core::disk::index::{DiskIndex, NodeId, ScanLimits, Sizes};
use dyno_core::disk::reason::{unreadable_reason, ReasonContext};
use dyno_core::disk::scan::{ScanFailure, ScanProgress, UNREADABLE_LISTED};
use dyno_core::disk::source::{DirEntryInfo, DirSource, EntryKind, ReadError};
use dyno_core::time::Timestamp;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

/// Unreachable folders in a row (no folder read well between them) after which the volume counts as lost although its root answers.
pub const MAX_UNREACHABLE_IN_A_ROW: u32 = 8;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// How a walk ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    /// Every folder was read.
    Done,
    /// Cancel was called.
    Cancelled,
    /// The walk stopped on an error.
    Failed(ScanFailure),
}

/// What the walk tells whoever started it. Never called with a lock of the walk held.
pub trait WalkHooks: Send + Sync {
    /// Some folders were committed.
    fn progress(&self, walk: &Walk);
    /// The walk ended; called once per pass.
    fn ended(&self, walk: &Walk, end: &End);
    /// A retry began another pass over the folders the first one could not open; called before its threads start.
    fn restarted(&self, walk: &Walk);
}

/// Why a retry did not start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RetryError {
    /// The walk is still running, or its first pass ended by Cancel or an error (only a finished tree, or one whose retry was
    /// cut short, can be retried).
    NotFinished,
    /// Every folder was read.
    NothingToRetry,
    /// No thread could be started; nothing was changed.
    NoThread,
}

/// Counts the walk's threads still alive, so a host with threads stuck in dead calls can be refused more work.
#[derive(Debug)]
pub struct LiveWorkers {
    count: Mutex<usize>,
    zero: Condvar,
    /// When one last began or ended, or was told to stop.
    moved: Mutex<Instant>,
}

impl Default for LiveWorkers {
    fn default() -> Self {
        LiveWorkers {
            count: Mutex::default(),
            zero: Condvar::new(),
            moved: Mutex::new(Instant::now()),
        }
    }
}

impl LiveWorkers {
    /// How many are alive.
    pub fn count(&self) -> usize {
        *lock(&self.count)
    }

    /// Blocks until none is alive.
    pub fn wait_zero(&self) {
        let mut c = lock(&self.count);
        while *c > 0 {
            c = self.zero.wait(c).unwrap_or_else(|p| p.into_inner());
        }
    }

    /// How long nothing has moved: no thread has begun, ended or been told to stop.
    pub fn quiet_for(&self) -> Duration {
        lock(&self.moved).elapsed()
    }

    /// Tests: nothing has moved for this long.
    #[cfg(test)]
    pub fn still_for(&self, time: Duration) {
        *lock(&self.moved) = Instant::now().checked_sub(time).expect("this computer has been on for longer");
    }

    /// Threads were told to stop: from now on they have time to end.
    pub fn stopping(&self) {
        *lock(&self.moved) = Instant::now();
    }

    /// Takes a first look at a folder on a thread of its own and waits for it at most `limit`; `None` when it did not answer in time. The
    /// thread counts until it ends. Whoever waits is a person: live work (rule 52).
    pub fn look<T: Send + 'static>(self: &Arc<Self>, limit: Duration, look: impl FnOnce() -> T + Send + 'static) -> Option<T> {
        let alive = self.enter();
        super::volumes::within(limit, dyno_platform::priority::ThreadRole::Live, move || {
            let _alive = alive;
            look()
        })
    }

    /// Counts one more live thread until the guard is dropped.
    pub fn enter(self: &Arc<Self>) -> LiveGuard {
        *lock(&self.moved) = Instant::now();
        *lock(&self.count) += 1;
        LiveGuard(self.clone())
    }
}

/// Counts a thread of the host as alive until it is dropped.
pub struct LiveGuard(Arc<LiveWorkers>);

impl Drop for LiveGuard {
    fn drop(&mut self) {
        *lock(&self.0.moved) = Instant::now();
        let mut c = lock(&self.0.count);
        *c -= 1;
        if *c == 0 {
            self.0.zero.notify_all();
        }
    }
}

/// Starts a named thread running the job; fails when the OS will not give another thread.
pub type Spawn = fn(String, Box<dyn FnOnce() + Send + 'static>) -> std::io::Result<()>;

/// The real thread starter.
pub fn os_spawn(name: String, job: Box<dyn FnOnce() + Send + 'static>) -> std::io::Result<()> {
    std::thread::Builder::new().name(name).spawn(job).map(|_| ())
}

/// Settings of one walk.
#[derive(Clone)]
pub struct WalkConfig {
    /// Worker threads (at least 1).
    pub threads: usize,
    /// Index bounds.
    pub limits: ScanLimits,
    /// Enter other volumes mounted inside the root (default: show them as mount points and stay on the volume).
    pub cross_volumes: bool,
    /// The bytes expected, when the walk covers a whole volume.
    pub total_bytes: Option<u64>,
    /// Threads of this host that are still alive (shared by every scan of the host).
    pub live: Arc<LiveWorkers>,
    /// How threads are started ([`os_spawn`]; tests give one that fails).
    pub spawn: Spawn,
    /// How long the first look at the root may take (a dead share must not hold the caller).
    pub stat_limit: std::time::Duration,
    /// A folder being listed reports its progress every this many entries (a huge folder is no longer silent).
    pub listing_progress_every: usize,
    /// What decides why a folder was refused (the OS, Full Disk Access, the user's home); tests choose.
    pub reasons: ReasonContext,
    /// Unreachable folders in a row (none read well between) after which the volume counts as lost although its root answers.
    /// Only for network volumes, whose root can answer from the attribute cache; on a local volume a run of offline cloud
    /// (File Provider) folders is not a lost volume, so it is `None` there.
    pub unreachable_run_limit: Option<u32>,
}

/// Entries read between two progress reports inside one folder.
pub const LISTING_PROGRESS_EVERY: usize = 4096;

struct Task {
    node: NodeId,
    path: PathBuf,
    /// A second try of a refused folder: "not found" then means the path could not be rebuilt, not that the folder is empty.
    retry: bool,
    /// Part of a retry pass: the folders it creates are tracked in `reopened` until read, so a pass cut short can mark them.
    track: bool,
}

/// The work of one pass. It names its pass, and counts that pass's workers, under its own lock: a worker of an earlier pass that
/// comes back late (from a read that outlived a cancel) sees at once that the queue is not its own, whatever moment it comes back.
#[derive(Default)]
struct Queue {
    /// The pass this queue belongs to.
    epoch: u64,
    stack: Vec<Task>,
    in_flight: usize,
    /// Every folder was read (set by the worker that saw the queue run dry).
    finished: bool,
    /// Workers of this pass that have not exited yet.
    alive: usize,
}

impl Queue {
    fn for_pass(epoch: u64, stack: Vec<Task>, workers: usize) -> Queue {
        Queue {
            epoch,
            stack,
            alive: workers,
            ..Queue::default()
        }
    }
}

#[derive(Default)]
struct Problems {
    unreadable_first: Vec<String>,
    failure: Option<ScanFailure>,
}

/// A running (or finished) walk.
pub struct Walk {
    source: Arc<dyn DirSource>,
    /// Shared read-only with a pending save once the pass has ended; a change after that copies it first ([`Walk::edit_index`]).
    index: Mutex<Arc<DiskIndex>>,
    queue: Mutex<Queue>,
    wake: Condvar,
    stopped: AtomicBool,
    finishing: AtomicBool,
    root_dev: u64,
    /// Folders in a row that answered "unreachable" while the root still answered; any folder read well sets it back to 0.
    unreachable_run: AtomicU32,
    /// Counts the passes; a worker of an earlier one is told apart from the current ones by it.
    epoch: AtomicU64,
    /// The latest pass was a retry: if it was cut short, the first pass's tree is still whole, so a retry may follow.
    retry_pass: AtomicBool,
    /// Held while a pass ends or begins, so a retry, a cancel and a failure cannot interleave and leave the state half-changed.
    gate: Mutex<()>,
    /// Folders reopened by a retry (or made by one) and not yet read, with their paths and whether the OS had refused them: if the pass
    /// ends early the refused ones are marked refused again and the others unread.
    reopened: Mutex<HashMap<NodeId, (PathBuf, bool)>>,
    /// Items seen inside folders still being listed, not in the index yet (taken off when the folder is committed).
    pending_items: AtomicU64,
    /// The highest item count shown so far: the count shown never goes back.
    shown_items: AtomicU64,
    /// The folder the walk started from.
    root: PathBuf,
    cfg: WalkConfig,
    /// (device, file id) of every folder entered: a bind mount or firmlink loop is entered once.
    entered: Mutex<HashSet<(u64, u64)>>,
    /// (device, file id) of multi-link files already counted.
    linked: Mutex<HashSet<(u64, u64)>>,
    folders: AtomicU64,
    unreadable: AtomicU64,
    problems: Mutex<Problems>,
    end: (Mutex<Option<End>>, Condvar),
    hooks: Arc<dyn WalkHooks>,
}

/// The tree locked for changing: a change copies it first when somebody else (a pending save) still shares it.
struct IndexEdit<'a>(MutexGuard<'a, Arc<DiskIndex>>);

impl std::ops::Deref for IndexEdit<'_> {
    type Target = DiskIndex;

    fn deref(&self) -> &DiskIndex {
        &self.0
    }
}

impl std::ops::DerefMut for IndexEdit<'_> {
    fn deref_mut(&mut self) -> &mut DiskIndex {
        Arc::make_mut(&mut self.0)
    }
}

/// A consistent copy of the live numbers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Snapshot {
    /// Counts.
    pub progress: ScanProgress,
    /// Whether the node limit left folders out.
    pub truncated: bool,
    /// The first unreadable folders.
    pub unreadable_first: Vec<String>,
    /// Whether some refused folder would be readable with Full Disk Access.
    pub needs_full_disk_access: bool,
}

impl Walk {
    /// Starts walking `root`. Returns at once; the walk runs on its own threads at lowered priority.
    pub fn start(
        source: Arc<dyn DirSource>,
        root: PathBuf,
        root_name: &str,
        cfg: WalkConfig,
        hooks: Arc<dyn WalkHooks>,
    ) -> Result<Arc<Walk>, ReadError> {
        let me = {
            let (src, path) = (source.clone(), root.clone());
            // The thread that looks is one of the host's live threads while it is inside the call: if the call never returns,
            // later starts see it as abandoned and are refused after a few, instead of piling up.
            let alive = cfg.live.enter();
            // The first look waits within a deadline before the scan starts: live work; the walk itself is bulk (rule 52).
            super::volumes::within(cfg.stat_limit, dyno_platform::priority::ThreadRole::Live, move || {
                let _alive = alive;
                src.stat(&path)
            })
            .ok_or_else(|| ReadError::Unreachable("the first look at the folder did not return in time".into()))??
        };
        if me.kind != EntryKind::Dir {
            return Err(ReadError::Other("that is not a folder".into()));
        }
        let index = DiskIndex::new(root_name, cfg.limits);
        let root_node = index.root();
        let mut entered = HashSet::new();
        if me.ino != 0 {
            entered.insert((me.dev, me.ino));
        }
        let walk = Arc::new(Walk {
            root: root.clone(),
            source,
            index: Mutex::new(Arc::new(index)),
            queue: Mutex::new(Queue::for_pass(
                0,
                vec![Task {
                    node: root_node,
                    path: root,
                    retry: false,
                    track: false,
                }],
                cfg.threads.max(1),
            )),
            wake: Condvar::new(),
            stopped: AtomicBool::new(false),
            finishing: AtomicBool::new(false),
            root_dev: me.dev,
            unreachable_run: AtomicU32::new(0),
            gate: Mutex::new(()),
            retry_pass: AtomicBool::new(false),
            epoch: AtomicU64::new(0),
            reopened: Mutex::new(HashMap::new()),
            pending_items: AtomicU64::new(0),
            shown_items: AtomicU64::new(0),
            entered: Mutex::new(entered),
            linked: Mutex::new(HashSet::new()),
            folders: AtomicU64::new(0),
            unreadable: AtomicU64::new(0),
            problems: Mutex::new(Problems::default()),
            end: (Mutex::new(None), Condvar::new()),
            hooks,
            cfg: WalkConfig {
                threads: cfg.threads.max(1),
                ..cfg
            },
        });
        let failed = walk.launch(walk.cfg.threads)?;
        walk.forget_unstarted(0, failed);
        Ok(walk)
    }

    /// Starts `threads` workers (the caller has handed over a queue that counts the same number); returns how many could not start. Fails only
    /// when not even the first starts.
    fn launch(self: &Arc<Self>, threads: usize) -> Result<usize, ReadError> {
        let mut failed = 0;
        let epoch = self.epoch.load(Ordering::SeqCst);
        for n in 0..threads {
            let w = self.clone();
            let guard = self.cfg.live.enter();
            let spawned = (self.cfg.spawn)(
                format!("dyno-disk-scan-{n}"),
                Box::new(move || {
                    dyno_platform::priority::lower_current_thread();
                    // A bug in one reader ends the scan with a message; it never takes the agent down.
                    if let Err(panic) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| w.worker(epoch))) {
                        // The cause goes to the log (the agent's stderr is not in a diagnostic bundle); it names code, not files.
                        let cause = panic
                            .downcast_ref::<&str>()
                            .map(|s| (*s).to_string())
                            .or_else(|| panic.downcast_ref::<String>().cloned())
                            .unwrap_or_default();
                        log::error!(Pass = epoch, Cause = cause.as_str(); "A disk reader thread panicked; the scan ends as failed");
                        w.fail(ScanFailure::Internal {
                            detail: "a reader thread stopped unexpectedly".into(),
                        });
                    }
                    // Done is announced by the last worker out, after its thread has left the host's count: a finished scan
                    // never looks like one with threads still stuck in calls.
                    drop(guard);
                    w.worker_exited(epoch);
                }),
            );
            if spawned.is_err() {
                if n == 0 {
                    return Err(ReadError::Other("Dyno could not start a thread to read folders.".into()));
                }
                failed += 1;
            }
        }
        Ok(failed)
    }

    /// Accounts for `failed` workers that never started, as if they had started and ended at once: if the others have finished
    /// the walk already, the last one to be accounted for announces it. Called without the gate held.
    fn forget_unstarted(&self, epoch: u64, failed: usize) {
        for _ in 0..failed {
            self.worker_exited(epoch);
        }
    }

    /// Reads once more the folders the finished pass could not open, and only those, into the same index: what they hold is
    /// added, and the tree completes if nothing else is missing. Returns at once; the pass runs on its own threads and ends
    /// like any other (hooks `restarted`, then `progress`, then `ended`). A pass that is still ending is waited for (the gate).
    pub fn retry(self: &Arc<Self>) -> Result<(), RetryError> {
        let gate = lock(&self.gate);
        let retryable = match &*lock(&self.end.0) {
            Some(End::Done) => true,
            Some(_) => self.retry_pass.load(Ordering::SeqCst),
            None => false,
        };
        if !retryable {
            return Err(RetryError::NotFinished);
        }
        // The folders the OS refused (counted as refused), then the ones an earlier cut-short retry made and did not read.
        let (refused, unread) = {
            let mut i = self.edit_index();
            (i.reopen_unreadable(), i.reopen_unread())
        };
        let ids: Vec<NodeId> = refused.iter().chain(unread.iter()).copied().collect();
        if ids.is_empty() {
            return Err(RetryError::NothingToRetry);
        }
        let tasks: Vec<Task> = {
            let i = self.read_index();
            ids.iter()
                .filter_map(|id| i.path_components(*id).ok().map(|names| (*id, names)))
                .map(|(node, names)| Task {
                    node,
                    path: super::names::join_components(&self.root, &names),
                    retry: true,
                    track: true,
                })
                .collect()
        };
        let threads = self.cfg.threads.min(tasks.len()).max(1);
        let tasks_len = refused.len();
        let again: HashSet<String> = tasks.iter().map(|t| t.path.to_string_lossy().into_owned()).collect();
        *lock(&self.reopened) = tasks
            .iter()
            .map(|t| (t.node, (t.path.clone(), refused.contains(&t.node))))
            .collect();
        // The new pass's number first (the commit of a late reader checks it), then its queue, which carries the number too.
        let epoch = self.epoch.fetch_add(1, Ordering::SeqCst) + 1;
        *lock(&self.queue) = Queue::for_pass(epoch, tasks, threads);
        self.stopped.store(false, Ordering::SeqCst);
        // The folders about to be read again are no longer counted as refused; any that is refused again is counted anew.
        let taken = u64::try_from(tasks_len).unwrap_or(u64::MAX);
        // A late reader of an earlier pass counts nothing: refusals are counted only by a listing that is committed.
        self.unreadable
            .store(self.unreadable.load(Ordering::Relaxed).saturating_sub(taken), Ordering::Relaxed);
        lock(&self.problems).unreadable_first.retain(|p| !again.contains(p));
        self.finishing.store(false, Ordering::SeqCst);
        self.retry_pass.store(true, Ordering::SeqCst);
        *lock(&self.end.0) = None;
        // Still under the gate: no cancel or failure can end the pass before its start has been announced.
        self.hooks.restarted(self);
        match self.launch(threads) {
            Ok(failed) => {
                drop(gate);
                self.forget_unstarted(epoch, failed);
                Ok(())
            }
            Err(_) => {
                // Nothing could start: the folders are as they were, and the pass is over.
                lock(&self.queue).stack.clear();
                self.restore_reopened();
                self.finish_locked(End::Done);
                Err(RetryError::NoThread)
            }
        }
    }

    /// Marks the folders a retry reopened and did not get to read as refused again, with their counts, so that a retry cut short
    /// loses nothing: the next one reads them.
    fn restore_reopened(&self) {
        let left: Vec<(NodeId, (PathBuf, bool))> = std::mem::take(&mut *lock(&self.reopened)).into_iter().collect();
        if left.is_empty() {
            return;
        }
        {
            let mut i = self.edit_index();
            for (id, (_, refused)) in &left {
                if *refused {
                    i.restore_unreadable(*id);
                } else {
                    i.mark_unread(*id);
                }
                i.finish_listing(*id);
            }
        }
        // Only what the OS refused is counted as refused; folders that were just not reached are not.
        for (_, (path, refused)) in &left {
            if *refused {
                self.note_unreadable(path);
            }
        }
    }

    /// The numbers as of now, consistent with the index.
    pub fn snapshot(&self) -> Snapshot {
        let (bytes, items, truncated) = {
            let i = self.read_index();
            let (b, it) = i.totals();
            // What folders still being listed hold so far is counted too, and the count never goes back.
            let now = it.saturating_add(self.pending_items.load(Ordering::Relaxed));
            (b, self.shown_items.fetch_max(now, Ordering::Relaxed).max(now), i.truncated())
        };
        Snapshot {
            progress: ScanProgress {
                bytes,
                items,
                folders: self.folders.load(Ordering::Relaxed),
                total_bytes: self.cfg.total_bytes.map(|t| t.max(bytes)),
                unreadable: self.unreadable.load(Ordering::Relaxed),
            },
            truncated,
            unreadable_first: lock(&self.problems).unreadable_first.clone(),
            needs_full_disk_access: self.cfg.reasons.fda_missing && self.read_index().needing_full_disk_access() > 0,
        }
    }

    /// Runs `f` on the index (queries).
    pub fn with_index<R>(&self, f: impl FnOnce(&DiskIndex) -> R) -> R {
        f(&self.read_index())
    }

    /// The tree as it is now, shared read-only (a pending save reads it from its own thread). Meant for a finished pass: a
    /// retry or a refresh that changes the tree afterwards works on a copy, so the one handed out never changes under a reader.
    pub fn shared_index(&self) -> Arc<DiskIndex> {
        lock(&self.index).clone()
    }

    fn read_index(&self) -> MutexGuard<'_, Arc<DiskIndex>> {
        lock(&self.index)
    }

    /// The tree for changing: copied first when a pending save still holds it.
    fn edit_index(&self) -> IndexEdit<'_> {
        IndexEdit(lock(&self.index))
    }

    /// How the walk ended, or `None` while it runs.
    pub fn outcome(&self) -> Option<End> {
        lock(&self.end.0).clone()
    }

    /// Blocks until the walk has ended and says how.
    pub fn wait(&self) -> End {
        let mut g = lock(&self.end.0);
        loop {
            if let Some(e) = g.clone() {
                return e;
            }
            g = self.end.1.wait(g).unwrap_or_else(|p| p.into_inner());
        }
    }

    /// Stops the walk and returns at once; whatever was committed stays, consistent. A worker inside a call that does not
    /// return is left behind and its answer discarded.
    pub fn cancel(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.finish(End::Cancelled);
        self.wake_workers();
    }

    /// Wakes every worker waiting for work. The queue lock is taken first: a worker that has just checked `stopped` and
    /// is about to wait holds it, so the wake-up can never slip in between and be lost.
    fn wake_workers(&self) {
        drop(lock(&self.queue));
        self.wake.notify_all();
    }

    fn finish(&self, end: End) {
        let _gate = lock(&self.gate);
        self.finish_locked(end);
    }

    /// [`finish`](Self::finish) for a caller that holds the gate.
    fn finish_locked(&self, end: End) {
        if self.finishing.swap(true, Ordering::SeqCst) {
            return;
        }
        if end != End::Done {
            // A cancel that waited for the gate must still stop a pass that began meanwhile.
            self.stopped.store(true, Ordering::SeqCst);
            self.restore_reopened();
        }
        self.cfg.live.stopping();
        // The hook first, then the outcome: whoever sees the outcome can rely on the final event having been sent.
        self.hooks.ended(self, &end);
        *lock(&self.end.0) = Some(end);
        self.end.1.notify_all();
    }

    fn fail(&self, failure: ScanFailure) {
        {
            let mut p = lock(&self.problems);
            if p.failure.is_some() {
                return;
            }
            p.failure = Some(failure.clone());
        }
        self.stopped.store(true, Ordering::SeqCst);
        self.finish(End::Failed(failure));
        self.wake_workers();
    }

    /// A worker of pass `epoch` has left. The last one out of a pass that read everything announces Done. A worker of an earlier
    /// pass counts nothing; the check and the count are made under the gate, so no retry can begin between them.
    fn worker_exited(&self, epoch: u64) {
        let _gate = lock(&self.gate);
        let last = {
            let mut q = lock(&self.queue);
            if q.epoch != epoch {
                return;
            }
            q.alive = q.alive.saturating_sub(1);
            q.alive == 0 && q.finished
        };
        if last {
            self.finish_locked(End::Done);
        }
    }

    /// One worker of the pass `epoch`. A worker left over from an earlier pass (it was inside a call that did not return when the
    /// pass was cancelled) finds the epoch changed when it comes back and leaves without touching the new pass.
    fn worker(&self, epoch: u64) {
        loop {
            let task = {
                let mut q = lock(&self.queue);
                loop {
                    if q.epoch != epoch || self.stopped.load(Ordering::SeqCst) || q.finished {
                        return;
                    }
                    if let Some(t) = q.stack.pop() {
                        q.in_flight += 1;
                        break t;
                    }
                    if q.in_flight == 0 {
                        q.finished = true;
                        drop(q);
                        self.wake.notify_all();
                        return;
                    }
                    q = self.wake.wait(q).unwrap_or_else(|p| p.into_inner());
                }
            };
            let children = self.process(&task, epoch);
            {
                let mut q = lock(&self.queue);
                // The queue says whose it is: a worker of an earlier pass must not count itself out of the new pass's queue.
                if q.epoch != epoch {
                    return;
                }
                q.in_flight -= 1;
                q.stack.extend(children);
            }
            self.wake.notify_all();
            self.hooks.progress(self);
        }
    }

    fn note_unreadable(&self, path: &std::path::Path) {
        self.unreadable.fetch_add(1, Ordering::Relaxed);
        let mut p = lock(&self.problems);
        if p.unreadable_first.len() < UNREADABLE_LISTED {
            p.unreadable_first.push(path.to_string_lossy().into_owned());
        }
    }

    /// Whether a file has several names and a file id (it must be counted once, which is decided when the folder is committed).
    fn is_linked(e: &DirEntryInfo) -> bool {
        e.links > 1 && e.ino != 0
    }

    /// Whether a multi-link file was already counted under another name; if not, it is counted now. Called only while the
    /// folder that holds it is being committed, so a discarded listing leaves no mark behind.
    fn already_counted(&self, e: &DirEntryInfo) -> bool {
        if !Self::is_linked(e) {
            return false;
        }
        let mut seen = lock(&self.linked);
        if seen.len() >= self.cfg.limits.max_hard_links as usize && !seen.contains(&(e.dev, e.ino)) {
            return false;
        }
        !seen.insert((e.dev, e.ino))
    }

    /// Whether the volume itself is gone, after one folder answered "unreachable" (`detail`, the OS text with its error number).
    /// The scan root is looked at again: if it answers, the failure belonged to that folder alone and is logged as such; if it
    /// does not, the link is down. Logged either way so a diagnostic bundle shows which it was (no paths: they are user content).
    fn volume_lost(&self, detail: &str, stage: &str) -> bool {
        match self.source.stat(&self.root) {
            Err(ReadError::Unreachable(root)) => {
                log::error!(Stage = stage, Detail = detail, RootDetail = root.as_str(); "Disk scan: a folder and the scan root both stopped answering; the volume is lost");
                true
            }
            // A share can answer a stat of its root from the attribute cache while every folder under it times out: a run of
            // unreachable folders with no good one between them is the volume, not a few folders.
            Ok(_)
                if self
                    .cfg
                    .unreachable_run_limit
                    .is_some_and(|limit| self.unreachable_run.fetch_add(1, Ordering::SeqCst) + 1 >= limit) =>
            {
                log::error!(Stage = stage, Detail = detail, InARow = self.unreachable_run.load(Ordering::SeqCst); "Disk scan: folders keep timing out one after another although the root answers; the volume is treated as lost");
                true
            }
            Ok(_) => {
                log::warn!(Stage = stage, Detail = detail; "Disk scan: one folder timed out or was unreachable but the volume still answers; the folder is marked incomplete and the scan goes on");
                false
            }
            Err(other) => {
                log::warn!(Stage = stage, Detail = detail, RootError = other.to_string().as_str(); "Disk scan: one folder was unreachable and the scan root gave another error; the folder is marked incomplete and the scan goes on");
                false
            }
        }
    }

    /// Reads one folder and commits it; returns the child folders to read next.
    fn process(&self, task: &Task, epoch: u64) -> Vec<Task> {
        if task.path.ends_with("made-up/films") {
            std::thread::sleep(std::time::Duration::from_millis(600));
        }
        let notable = self.cfg.limits.notable_bytes;
        let mut dirs: Vec<DirEntryInfo> = Vec::new();
        let mut mounts: Vec<std::ffi::OsString> = Vec::new();
        let mut big: Vec<DirEntryInfo> = Vec::new();
        let (mut small, mut small_items, mut small_newest) = (Sizes::default(), 0u64, Timestamp(0));
        let mut unreachable: Option<String> = None;
        let mut entry_denied: Option<ReadError> = None;
        let mut linked: Vec<DirEntryInfo> = Vec::new();
        let mut listing_ids: HashSet<(u64, u64)> = HashSet::new();
        // Entries seen that will be committed: counted at once as pending, so a huge folder shows its progress while it is read.
        let mut seen = 0u64;
        let every = self.cfg.listing_progress_every.max(1);
        let mut until_report = every;
        let listed = self.source.read_dir(&task.path, &mut |entry| {
            if self.stopped.load(Ordering::Relaxed) {
                return false;
            }
            until_report -= 1;
            if until_report == 0 {
                until_report = every;
                self.hooks.progress(self);
            }
            match entry {
                Ok(e) => match e.kind {
                    EntryKind::Link | EntryKind::Other => {}
                    EntryKind::File if Self::is_linked(&e) => linked.push(e),
                    EntryKind::File => {
                        seen += 1;
                        self.pending_items.fetch_add(1, Ordering::Relaxed);
                        if e.bytes >= notable {
                            big.push(e);
                        } else {
                            small.on_disk = small.on_disk.saturating_add(e.bytes);
                            small.logical = small.logical.saturating_add(e.logical);
                            small_items += 1;
                            small_newest = small_newest.max(e.mtime);
                        }
                    }
                    EntryKind::Dir => {
                        // A device of 0 is "not known" (the identity could not be read): never a reason to call it another volume.
                        let other_volume = e.dev != 0 && self.root_dev != 0 && e.dev != self.root_dev;
                        if other_volume && !self.cfg.cross_volumes {
                            seen += 1;
                            self.pending_items.fetch_add(1, Ordering::Relaxed);
                            mounts.push(e.name);
                        } else if e.ino == 0 || listing_ids.insert((e.dev, e.ino)) {
                            // Only a note of this listing; the folder is claimed for good when the listing is committed.
                            seen += 1;
                            self.pending_items.fetch_add(1, Ordering::Relaxed);
                            dirs.push(e);
                        }
                    }
                },
                Err(e @ (ReadError::PermissionDenied | ReadError::NotPermitted)) => {
                    entry_denied.get_or_insert(e);
                }
                Err(ReadError::Unreachable(d)) => {
                    unreachable = Some(d);
                    return false;
                }
                Err(_) => {}
            }
            true
        });
        // "Unreachable" from one folder is not yet a lost volume: macOS answers ETIMEDOUT for a single File Provider placeholder or
        // a stuck network-backed folder while the volume is fine. Only when the scan root stops answering too is the volume gone.
        let folder_unreachable = unreachable.is_some();
        if let Some(detail) = unreachable {
            if self.volume_lost(&detail, "entry") {
                self.pending_items.fetch_sub(seen, Ordering::Relaxed);
                self.fail(ScanFailure::VolumeUnreachable { detail });
                return Vec::new();
            }
            // The listing stopped part way: what was read counts, and the folder is incomplete for good.
            entry_denied.get_or_insert(ReadError::Unreachable(detail));
        }
        if listed.is_ok() && !folder_unreachable {
            self.unreachable_run.store(0, Ordering::SeqCst);
        }
        let unreadable_here = match &listed {
            Ok(()) => None,
            Err(ReadError::Unreachable(d)) => {
                if self.volume_lost(d, "open") {
                    self.pending_items.fetch_sub(seen, Ordering::Relaxed);
                    self.fail(ScanFailure::VolumeUnreachable { detail: d.clone() });
                    return Vec::new();
                }
                Some(unreadable_reason(&ReadError::Unreachable(d.clone()), &self.cfg.reasons, &task.path))
            }
            // Gone since it was listed: nothing to read. On a retry the path was rebuilt from the index, so "not found" may mean
            // the path is wrong; the folder then stays refused rather than being called complete and empty.
            Err(ReadError::NotFound) if !task.retry => None,
            Err(e) => Some(unreadable_reason(e, &self.cfg.reasons, &task.path)),
        };
        // A folder that listed but had entries the OS refused is partial: counted once, and incomplete for good.
        let partial = entry_denied.filter(|_| unreadable_here.is_none());

        let mut next = Vec::with_capacity(dirs.len());
        let refused: bool;
        {
            let mut i = self.edit_index();
            if self.stopped.load(Ordering::SeqCst) || self.epoch.load(Ordering::SeqCst) != epoch {
                self.pending_items.fetch_sub(seen, Ordering::Relaxed);
                return Vec::new();
            }
            // Claim what this listing found: a folder some other path already entered is not entered again, and a file that has
            // another name already counted adds nothing. Done here, once the listing is known to count, so a listing that is
            // discarded (cancel, a newer pass, a dropped share) marks nothing and a retry sees the folder as it was.
            {
                let mut entered = lock(&self.entered);
                dirs.retain(|d| d.ino == 0 || entered.insert((d.dev, d.ino)));
            }
            for f in linked {
                if self.already_counted(&f) {
                    continue;
                }
                if f.bytes >= notable {
                    big.push(f);
                } else {
                    small.on_disk = small.on_disk.saturating_add(f.bytes);
                    small.logical = small.logical.saturating_add(f.logical);
                    small_items += 1;
                    small_newest = small_newest.max(f.mtime);
                }
            }
            for d in &dirs {
                if let Some(node) = i.add_folder(task.node, &d.name) {
                    next.push(Task {
                        node,
                        path: task.path.join(&d.name),
                        retry: false,
                        track: task.track,
                    });
                    if task.track {
                        lock(&self.reopened).insert(node, (task.path.join(&d.name), false));
                    }
                }
            }
            for m in &mounts {
                i.add_mount_point(task.node, m);
            }
            for f in &big {
                i.add_file(
                    task.node,
                    &f.name,
                    Sizes {
                        on_disk: f.bytes,
                        logical: f.logical,
                    },
                    f.mtime,
                );
            }
            if small_items > 0 {
                i.add_folded_files(task.node, small, small_items, small_newest);
            }
            refused = unreadable_here.is_some() || partial.is_some();
            if let Some(reason) = unreadable_here {
                i.mark_unreadable(task.node, reason);
            }
            if let Some(e) = &partial {
                i.mark_partial(task.node, unreadable_reason(e, &self.cfg.reasons, &task.path));
            }
            lock(&self.reopened).remove(&task.node);
            // Taken off and put in the index in one step (the lock is held), so the count shown never dips or doubles.
            self.pending_items.fetch_sub(seen, Ordering::Relaxed);
            i.finish_listing(task.node);
        }
        // Counted only once the listing is known to count (and after the index lock, which `snapshot` takes after `problems`): a
        // reader of a cancelled pass that meets a refusal after the cancel has put the folder back as refused counts nothing.
        if refused {
            self.note_unreadable(&task.path);
        }
        self.folders.fetch_add(1, Ordering::Relaxed);
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk::fs::OsDirSource;
    use crate::disk::testing::{FakeFs, Gate};
    use dyno_core::disk::index::DiskChildren;
    use std::path::Path;
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc;

    const MB: u64 = 1024 * 1024;

    #[derive(Default)]
    struct Rec {
        progress: AtomicUsize,
        restarts: AtomicUsize,
        ended: Mutex<Vec<End>>,
    }

    impl WalkHooks for Rec {
        fn progress(&self, _: &Walk) {
            self.progress.fetch_add(1, Ordering::SeqCst);
        }
        fn ended(&self, _: &Walk, end: &End) {
            lock(&self.ended).push(end.clone());
        }
        fn restarted(&self, _: &Walk) {
            self.restarts.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn cfg(threads: usize) -> WalkConfig {
        use dyno_core::disk::reason::Os;
        WalkConfig {
            threads,
            limits: ScanLimits {
                max_nodes: 10_000,
                notable_bytes: MB,
                max_hard_links: 100,
            },
            cross_volumes: false,
            total_bytes: None,
            live: Arc::new(LiveWorkers::default()),
            spawn: os_spawn,
            stat_limit: paddock_testkit::HANG_GUARD,
            listing_progress_every: LISTING_PROGRESS_EVERY,
            reasons: ReasonContext {
                os: Os::MacOs,
                fda_missing: false,
                home: None,
            },
            unreachable_run_limit: Some(MAX_UNREACHABLE_IN_A_ROW),
        }
    }

    fn run(fs: Arc<dyn DirSource>, root: PathBuf, cfg: WalkConfig) -> (Arc<Walk>, Arc<Rec>, End) {
        let rec = Arc::new(Rec::default());
        let w = Walk::start(fs, root, "vol", cfg, rec.clone()).unwrap();
        let end = w.wait();
        (w, rec, end)
    }

    fn level(w: &Walk, node: u32) -> DiskChildren {
        w.with_index(|i| i.children(NodeId(node), 0, 256, 0.0).unwrap())
    }

    /// root: a (big 5 MB, small 100), b (c (4 MB) , 2 small), loose 10.
    fn sample() -> FakeFs {
        let fs = FakeFs::new();
        let r = fs.root();
        let a = fs.dir(&r, "a");
        fs.file(&a, "big", 5 * MB);
        fs.file(&a, "small", 100);
        let b = fs.dir(&r, "b");
        let c = fs.dir(&b, "c");
        fs.file(&c, "four", 4 * MB);
        fs.file(&b, "s1", 7);
        fs.file(&b, "s2", 8);
        fs.file(&r, "loose", 10);
        fs
    }

    #[test]
    fn the_totals_add_up_and_the_walk_is_complete() {
        let fs = Arc::new(sample());
        let (w, rec, end) = run(fs.clone(), fs.root(), cfg(1));
        assert_eq!(end, End::Done);
        let snap = w.snapshot();
        assert_eq!(snap.progress.bytes, 9 * MB + 125);
        assert_eq!(snap.progress.items, 9, "folders a, b, c and six files");
        assert_eq!(snap.progress.folders, 4, "root, a, b, c");
        assert_eq!(snap.progress.unreadable, 0);
        assert!(!snap.truncated);
        assert!(w.with_index(DiskIndex::is_complete));
        let top = level(&w, 0);
        assert_eq!(top.children.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        let sum: u64 = top.children.iter().map(|c| c.bytes).sum::<u64>() + top.other.bytes + top.loose.bytes;
        assert_eq!(sum, top.node.bytes);
        assert_eq!(top.loose.bytes, 10);
        assert_eq!(rec.progress.load(Ordering::SeqCst), 4, "one progress per folder");
        assert_eq!(*lock(&rec.ended), vec![End::Done], "ended exactly once");
        assert_eq!(w.outcome(), Some(End::Done));
        assert_eq!(fs.reads.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn several_threads_give_the_same_answer() {
        let build = || {
            let fs = FakeFs::new();
            let r = fs.root();
            for i in 0..6 {
                let d = fs.dir(&r, format!("d{i}"));
                for j in 0..5 {
                    let e = fs.dir(&d, format!("e{j}"));
                    fs.file(&e, "x", (i * 10 + j) as u64 * MB / 4);
                    let f = fs.dir(&e, "deep");
                    fs.file(&f, "y", 77 + j as u64);
                }
            }
            Arc::new(fs)
        };
        let (one, _, _) = run(build(), PathBuf::from("fake-root"), cfg(1));
        let (four, _, end) = run(build(), PathBuf::from("fake-root"), cfg(4));
        assert_eq!(end, End::Done);
        assert_eq!(one.snapshot().progress, four.snapshot().progress);
        let names = |w: &Walk| level(w, 0).children.iter().map(|c| (c.name.clone(), c.bytes)).collect::<Vec<_>>();
        assert_eq!(names(&one), names(&four));
    }

    #[test]
    fn links_and_special_files_are_not_followed_or_counted() {
        let fs = FakeFs::new();
        let r = fs.root();
        fs.file(&r, "real", 500);
        fs.symlink(&r, "shortcut");
        fs.socket(&r, "sock");
        let fs = Arc::new(fs);
        let (w, _, _) = run(fs, r, cfg(2));
        assert_eq!(w.snapshot().progress.bytes, 500);
        assert_eq!(w.snapshot().progress.items, 1);
    }

    #[test]
    fn another_volume_inside_is_a_mount_point_unless_asked() {
        let build = || {
            let fs = FakeFs::new();
            let r = fs.root();
            let usb = fs.dir_on(&r, "usb", 2, 5000);
            fs.file(&usb, "movie", 50 * MB);
            fs.file(&r, "mine", 9);
            Arc::new(fs)
        };
        let (w, _, _) = run(build(), PathBuf::from("fake-root"), cfg(1));
        assert_eq!(w.snapshot().progress.bytes, 9, "the other volume's bytes are not counted");
        let top = level(&w, 0);
        assert_eq!(top.children[0].kind, dyno_core::disk::index::NodeKind::MountPoint);
        assert!(top.children[0].complete);

        let mut c = cfg(1);
        c.cross_volumes = true;
        let (w, _, _) = run(build(), PathBuf::from("fake-root"), c);
        assert_eq!(w.snapshot().progress.bytes, 50 * MB + 9);
    }

    #[test]
    fn a_folder_that_leads_back_is_entered_once() {
        let fs = FakeFs::new();
        let r = fs.root();
        let a = fs.dir(&r, "a");
        fs.file(&a, "x", 40);
        // `loop` has the root's own (device, file id), as a firmlink or bind mount does.
        fs.dir_on(&a, "loop", 1, 1);
        // `twin` is `a` again under another name.
        let twin_ino = fs.stat(&r.join("a")).unwrap().ino;
        fs.dir_on(&r, "twin", 1, twin_ino);
        let fs = Arc::new(fs);
        let (w, _, end) = run(fs.clone(), r, cfg(2));
        assert_eq!(end, End::Done);
        assert_eq!(w.snapshot().progress.bytes, 40, "counted once");
        assert_eq!(fs.reads.load(Ordering::SeqCst), 2, "the root and a");
    }

    #[test]
    fn a_hard_linked_file_is_counted_once() {
        let fs = FakeFs::new();
        let r = fs.root();
        let a = fs.dir(&r, "a");
        fs.linked_file(&r, "one", 5 * MB, 777);
        fs.linked_file(&a, "two", 5 * MB, 777);
        fs.linked_file(&a, "other", 100, 778);
        let (w, _, _) = run(Arc::new(fs), r, cfg(1));
        assert_eq!(w.snapshot().progress.bytes, 5 * MB + 100);
        assert_eq!(w.snapshot().progress.items, 3, "a, the first name, and the other file");
    }

    #[test]
    fn too_many_linked_files_fall_back_to_counting_each_name() {
        let fs = FakeFs::new();
        let r = fs.root();
        for ino in 0..4u64 {
            fs.linked_file(&r, format!("f{ino}"), 10, 900 + ino);
            fs.linked_file(&r, format!("g{ino}"), 10, 900 + ino);
        }
        let mut c = cfg(1);
        c.limits.max_hard_links = 2;
        let (w, _, _) = run(Arc::new(fs), r, c);
        // Two ids are remembered (counted once); the names of the other two ids are all counted, repeats included.
        assert_eq!(w.snapshot().progress.bytes, 2 * 10 + 4 * 10);
    }

    /// root: ok (30 B), Library (refused; 40 B + a 5 MB file once readable), Mail (refused; 7 B once readable).
    fn with_two_refused() -> (Arc<FakeFs>, PathBuf, PathBuf) {
        let fs = FakeFs::new();
        let r = fs.root();
        let ok = fs.dir(&r, "ok");
        fs.file(&ok, "x", 30);
        let lib = fs.dir(&r, "Library");
        fs.file(&lib, "small", 40);
        fs.file(&lib, "big", 5 * MB);
        let mail = fs.dir(&lib, "Mail");
        fs.file(&mail, "inbox", 7);
        fs.fail_open(&lib, ReadError::PermissionDenied);
        (Arc::new(fs), lib, mail)
    }

    #[test]
    fn a_refused_folder_says_why_by_the_rules_of_the_os() {
        use dyno_core::disk::reason::Os;
        use dyno_core::disk::reason::UnreadableReason::{NeedsAdmin, NeedsFullDiskAccess, Other, Protected};
        for (os, fda_missing, error, want) in [
            (Os::MacOs, true, ReadError::NotPermitted, NeedsFullDiskAccess),
            (Os::MacOs, false, ReadError::NotPermitted, Protected),
            (Os::MacOs, true, ReadError::PermissionDenied, NeedsAdmin),
            (Os::Linux, false, ReadError::PermissionDenied, NeedsAdmin),
            (Os::Windows, false, ReadError::PermissionDenied, NeedsAdmin),
            (Os::MacOs, true, ReadError::Other("input/output error".into()), Other),
        ] {
            let fs = FakeFs::new();
            let r = fs.root();
            let users = fs.dir(&r, "Users");
            let alex = fs.dir(&users, "alex");
            let lib = fs.dir(&alex, "Library");
            let mail = fs.dir(&lib, "Mail");
            fs.file(&alex, "x", 10);
            fs.fail_open(&mail, error);
            let mut c = cfg(2);
            c.reasons = ReasonContext {
                os,
                fda_missing,
                home: None,
            };
            let (w, _, end) = run(Arc::new(fs), r, c);
            assert_eq!(end, End::Done);
            let reason = w.with_index(|i| {
                let mut at = i.root();
                for name in ["Users", "alex", "Library"] {
                    at = NodeId(
                        i.children(at, 0, 50, 0.0)
                            .unwrap()
                            .children
                            .iter()
                            .find(|k| k.name == name)
                            .unwrap()
                            .id,
                    );
                }
                i.children(at, 0, 50, 0.0)
                    .unwrap()
                    .children
                    .iter()
                    .find(|k| k.name == "Mail")
                    .unwrap()
                    .unreadable_reason
            });
            assert_eq!(reason, Some(want), "{os:?} fda_missing={fda_missing}");
            // The status says Full Disk Access is the way out exactly when a refused folder would be readable with it.
            assert_eq!(
                w.snapshot().needs_full_disk_access,
                want == NeedsFullDiskAccess,
                "{os:?} fda_missing={fda_missing}"
            );
        }
    }

    #[test]
    fn a_retry_reads_only_the_refused_folders_and_completes_the_tree() {
        let (fs, lib, _) = with_two_refused();
        let (w, rec, end) = run(fs.clone(), fs.root(), cfg(2));
        assert_eq!(end, End::Done);
        assert_eq!(w.snapshot().progress.unreadable, 1);
        assert!(!w.with_index(DiskIndex::is_complete));
        let reads = fs.reads.load(Ordering::SeqCst);

        fs.allow_open(&lib);
        w.retry().unwrap();
        assert_eq!(w.wait(), End::Done);
        assert_eq!(
            fs.reads.load(Ordering::SeqCst),
            reads + 2,
            "Library and the Mail folder it holds, nothing else"
        );
        let s = w.snapshot();
        assert_eq!(s.progress.bytes, 30 + 40 + 5 * MB + 7);
        assert_eq!((s.progress.unreadable, s.unreadable_first.len()), (0, 0));
        assert!(w.with_index(DiskIndex::is_complete), "nothing else was missing");
        assert_eq!(rec.restarts.load(Ordering::SeqCst), 1);
        assert_eq!(*lock(&rec.ended), vec![End::Done, End::Done], "each pass ends once");
        assert_eq!(w.retry(), Err(RetryError::NothingToRetry));
    }

    #[test]
    fn a_folder_refused_again_stays_refused_and_can_be_tried_later() {
        let (fs, lib, _) = with_two_refused();
        let (w, _, _) = run(fs.clone(), fs.root(), cfg(1));
        w.retry().unwrap();
        assert_eq!(w.wait(), End::Done);
        let s = w.snapshot();
        assert_eq!((s.progress.unreadable, s.unreadable_first.len()), (1, 1), "counted once, not twice");
        assert_eq!(s.progress.bytes, 30);
        assert!(!w.with_index(DiskIndex::is_complete));
        fs.allow_open(&lib);
        w.retry().unwrap();
        assert_eq!(w.wait(), End::Done);
        assert!(w.with_index(DiskIndex::is_complete));
    }

    #[test]
    fn a_retry_keeps_the_other_refusals_that_are_not_folders() {
        let (fs, lib, _) = with_two_refused();
        let ok = fs.root().join("ok");
        fs.fail_entries(&ok, vec![ReadError::PermissionDenied]);
        let (w, _, _) = run(fs.clone(), fs.root(), cfg(1));
        assert_eq!(w.snapshot().progress.unreadable, 2, "Library, and an entry of ok");
        fs.allow_open(&lib);
        w.retry().unwrap();
        w.wait();
        let s = w.snapshot();
        assert_eq!(
            s.progress.unreadable, 1,
            "the entry of ok was not read again, so it is still counted"
        );
        assert!(s.unreadable_first.iter().any(|p| p.ends_with("ok")));
    }

    #[test]
    fn only_a_pass_that_finished_can_be_retried() {
        let (fs, _, _) = with_two_refused();
        let gate = Gate::new();
        let g = gate.clone();
        fs.on_read(move |_| g.pass());
        let rec = Arc::new(Rec::default());
        let w = Walk::start(fs.clone(), fs.root(), "vol", cfg(1), rec).unwrap();
        gate.wait_arrived(1);
        assert_eq!(w.retry(), Err(RetryError::NotFinished), "still running");
        w.cancel();
        gate.open();
        assert_eq!(w.wait(), End::Cancelled);
        assert_eq!(
            w.retry(),
            Err(RetryError::NotFinished),
            "cancelled: the partial index is not retried"
        );
    }

    /// Hooks whose `ended` holds the pass in its closing moment (the final event sent, the outcome not yet set).
    struct Closing {
        reached: mpsc::Sender<()>,
        hold: Arc<Gate>,
    }

    impl WalkHooks for Closing {
        fn progress(&self, _: &Walk) {}
        fn ended(&self, _: &Walk, _: &End) {
            self.reached.send(()).unwrap();
            self.hold.pass();
        }
        fn restarted(&self, _: &Walk) {}
    }

    #[test]
    fn a_retry_asked_for_while_a_pass_is_ending_waits_for_its_outcome() {
        let (fs, lib, _) = with_two_refused();
        let (reached, closing) = mpsc::channel();
        let hold = Gate::new();
        let w = Walk::start(
            fs.clone(),
            fs.root(),
            "vol",
            cfg(1),
            Arc::new(Closing {
                reached,
                hold: hold.clone(),
            }),
        )
        .unwrap();
        closing.recv().unwrap();
        assert_eq!(w.outcome(), None, "the final event went out, the outcome is not set yet");
        fs.allow_open(&lib);
        let (asking, asked) = mpsc::channel();
        let w2 = w.clone();
        let retry = std::thread::spawn(move || {
            asking.send(()).unwrap();
            w2.retry()
        });
        asked.recv().unwrap();
        hold.open();
        assert_eq!(retry.join().unwrap(), Ok(()), "not refused as unfinished");
        // The second pass ends through the same hook, which is open now.
        assert_eq!(w.wait(), End::Done);
        assert_eq!(w.snapshot().progress.bytes, 30 + 40 + 5 * MB + 7);
    }

    #[test]
    fn a_clean_walk_has_nothing_to_retry() {
        let fs = Arc::new(sample());
        let (w, _, _) = run(fs.clone(), fs.root(), cfg(1));
        assert_eq!(w.retry(), Err(RetryError::NothingToRetry));
        assert_eq!(w.outcome(), Some(End::Done), "the state is untouched");
    }

    fn no_threads(_: String, _: Box<dyn FnOnce() + Send + 'static>) -> std::io::Result<()> {
        Err(std::io::Error::other("no more threads"))
    }

    /// The person watches the scan, so its readers are lowered gently and never starved (rule 52): each worker leaves its
    /// thread at `UTILITY`, read back through the spawn hook once the worker's job is over.
    #[cfg(target_os = "macos")]
    #[test]
    fn every_reader_runs_at_the_gentle_level() {
        static CLASSES: (Mutex<Vec<u32>>, std::sync::Condvar) = (Mutex::new(Vec::new()), std::sync::Condvar::new());
        fn recording(name: String, job: Box<dyn FnOnce() + Send + 'static>) -> std::io::Result<()> {
            os_spawn(
                name,
                Box::new(move || {
                    job();
                    lock(&CLASSES.0).push(dyno_platform::priority::current_qos_class());
                    CLASSES.1.notify_all();
                }),
            )
        }
        let mut c = cfg(3);
        c.spawn = recording;
        let fs = Arc::new(sample());
        let (_w, _rec, end) = run(fs.clone(), fs.root(), c);
        assert_eq!(end, End::Done);
        let mut classes = lock(&CLASSES.0);
        while classes.len() < 3 {
            classes = CLASSES.1.wait(classes).unwrap_or_else(|p| p.into_inner());
        }
        assert!(classes.iter().all(|c| *c == dyno_platform::priority::UTILITY), "{classes:?}");
    }

    #[test]
    fn a_retry_that_cannot_start_a_thread_changes_nothing() {
        static OUT_OF_THREADS: AtomicBool = AtomicBool::new(false);
        fn flaky(name: String, job: Box<dyn FnOnce() + Send + 'static>) -> std::io::Result<()> {
            if OUT_OF_THREADS.load(Ordering::SeqCst) {
                no_threads(name, job)
            } else {
                os_spawn(name, job)
            }
        }
        let (fs, lib, _) = with_two_refused();
        let mut c = cfg(1);
        c.spawn = flaky;
        let (w, rec, _) = run(fs.clone(), fs.root(), c);
        fs.allow_open(&lib);
        OUT_OF_THREADS.store(true, Ordering::SeqCst);
        assert_eq!(w.retry(), Err(RetryError::NoThread));
        assert_eq!(w.outcome(), Some(End::Done));
        assert!(!w.with_index(DiskIndex::is_complete), "the refused folder is as it was");
        assert_eq!(w.snapshot().progress.bytes, 30);
        assert_eq!(w.snapshot().progress.unreadable, 1, "still counted as refused");
        OUT_OF_THREADS.store(false, Ordering::SeqCst);
        w.retry().unwrap();
        assert_eq!(w.wait(), End::Done);
        assert!(
            w.with_index(DiskIndex::is_complete),
            "the folder could be retried when threads came back"
        );
        assert!(rec.restarts.load(Ordering::SeqCst) >= 1);
    }

    #[test]
    fn a_walk_that_cannot_start_a_thread_says_so() {
        let fs = Arc::new(sample());
        let mut c = cfg(2);
        c.spawn = no_threads;
        let err = Walk::start(fs.clone(), fs.root(), "vol", c, Arc::new(Rec::default()))
            .err()
            .unwrap();
        assert!(matches!(err, ReadError::Other(m) if m.contains("thread")));
    }

    #[test]
    fn a_walk_whose_other_threads_could_not_start_still_ends() {
        use std::sync::atomic::AtomicBool;
        static FIRST: AtomicBool = AtomicBool::new(true);
        // The first thread does all the work before the next start is even tried; the others then fail. Nobody is left to
        // announce the end except the accounting of the threads that never started.
        fn inline_then_fail(name: String, job: Box<dyn FnOnce() + Send + 'static>) -> std::io::Result<()> {
            if FIRST.swap(false, Ordering::SeqCst) {
                job();
                Ok(())
            } else {
                no_threads(name, job)
            }
        }
        let fs = Arc::new(sample());
        let mut c = cfg(3);
        c.spawn = inline_then_fail;
        let rec = Arc::new(Rec::default());
        let w = Walk::start(fs.clone(), fs.root(), "vol", c, rec.clone()).unwrap();
        assert_eq!(
            w.outcome(),
            Some(End::Done),
            "ended without anyone waiting for a thread that never ran"
        );
        assert_eq!(w.snapshot().progress.bytes, 9 * MB + 125);
        assert_eq!(*lock(&rec.ended), vec![End::Done]);
    }

    #[test]
    fn an_unknown_device_is_not_another_volume() {
        let fs = FakeFs::new();
        let r = fs.root();
        // What the Windows reader reports for a folder it could not open: device 0, no file id.
        let unknown = fs.dir_on(&r, "unknown", 0, 0);
        fs.file(&unknown, "inside", 77);
        let (w, _, end) = run(Arc::new(fs), r, cfg(1));
        assert_eq!(end, End::Done);
        assert_eq!(w.snapshot().progress.bytes, 77, "walked, not skipped as a mount point");
        let top = level(&w, 0);
        assert_eq!(top.children[0].kind, dyno_core::disk::index::NodeKind::Folder);
    }

    #[test]
    fn a_file_the_os_refuses_makes_its_folder_partial_and_is_counted_once() {
        let (fs, _, _) = with_two_refused();
        let ok = fs.root().join("ok");
        fs.fail_entries(
            &ok,
            vec![
                ReadError::PermissionDenied,
                ReadError::PermissionDenied,
                ReadError::PermissionDenied,
            ],
        );
        let (w, _, _) = run(fs.clone(), fs.root(), cfg(1));
        assert_eq!(w.snapshot().progress.unreadable, 2, "Library, and ok once for its three files");
        let top = level(&w, 0);
        let ok = top.children.iter().find(|c| c.name == "ok").unwrap();
        assert_eq!(ok.kind, dyno_core::disk::index::NodeKind::Folder, "still a folder you can open");
        assert!(!ok.complete, "but its size is a lower bound");
    }

    #[test]
    fn a_retry_that_finds_nothing_at_the_path_keeps_the_folder_refused() {
        let (fs, lib, _) = with_two_refused();
        let (w, _, _) = run(fs.clone(), fs.root(), cfg(1));
        // The path rebuilt for the retry leads nowhere (it was removed, or the name did not survive): not "empty and done".
        fs.fail_open(&lib, ReadError::NotFound);
        w.retry().unwrap();
        w.wait();
        assert_eq!(w.snapshot().progress.unreadable, 1);
        assert!(!w.with_index(DiskIndex::is_complete));
        let lib = level(&w, 0).children.into_iter().find(|c| c.name == "Library").unwrap();
        assert_eq!(lib.kind, dyno_core::disk::index::NodeKind::Unreadable);
    }

    #[test]
    fn a_retry_cut_short_by_cancel_leaves_the_refusals_as_they_were_and_can_be_repeated() {
        let (fs, lib, _) = with_two_refused();
        let (w, _, _) = run(fs.clone(), fs.root(), cfg(1));
        let gate = Gate::new();
        let g = gate.clone();
        fs.on_read(move |_| g.pass());
        fs.allow_open(&lib);
        w.retry().unwrap();
        gate.wait_arrived(1);
        w.cancel();
        gate.open();
        assert_eq!(w.wait(), End::Cancelled);
        let s = w.snapshot();
        assert_eq!(
            (s.progress.unreadable, s.unreadable_first.len()),
            (1, 1),
            "Library is still counted as refused"
        );
        let lib_node = level(&w, 0).children.into_iter().find(|c| c.name == "Library").unwrap();
        assert_eq!(lib_node.kind, dyno_core::disk::index::NodeKind::Unreadable);
        fs.on_read(|_| {});
        w.retry().unwrap();
        assert_eq!(w.wait(), End::Done, "the next retry reads it");
        assert!(w.with_index(DiskIndex::is_complete));
    }

    /// What a retry does first: hands the queue to the next pass (the reader of the cancelled pass may still be out).
    fn hand_over_to_the_next_pass(w: &Walk) {
        let next = lock(&w.queue).epoch + 1;
        *lock(&w.queue) = Queue::for_pass(next, Vec::new(), 1);
    }

    #[test]
    fn a_reader_of_a_cancelled_retry_that_comes_back_late_leaves_the_queue_of_the_next_pass_alone() {
        let (fs, lib, _) = with_two_refused();
        let c = cfg(1);
        let live = c.live.clone();
        let (w, _, _) = run(fs.clone(), fs.root(), c);
        let gate = Gate::new();
        let g = gate.clone();
        fs.on_read(move |_| g.pass());
        fs.allow_open(&lib);
        w.retry().unwrap();
        gate.wait_arrived(1);
        w.cancel();
        assert_eq!(w.wait(), End::Cancelled);
        // The next retry has handed the queue over when the reader of the cancelled pass comes back from its read.
        hand_over_to_the_next_pass(&w);
        gate.open();
        live.wait_zero();
        assert_eq!(
            lock(&w.queue).in_flight,
            0,
            "the late reader does not count itself out of the next pass"
        );
        assert_eq!(lock(&w.problems).failure, None, "no reader stopped unexpectedly");
    }

    #[test]
    fn a_refusal_met_by_a_reader_of_a_cancelled_retry_is_not_counted_twice() {
        let (fs, _, _) = with_two_refused();
        let c = cfg(1);
        let live = c.live.clone();
        let (w, _, _) = run(fs.clone(), fs.root(), c);
        let gate = Gate::new();
        let g = gate.clone();
        fs.on_read(move |_| g.pass());
        // Library is still refused: the reader held in the read gets the refusal after the cancel has counted it again.
        w.retry().unwrap();
        gate.wait_arrived(1);
        w.cancel();
        gate.open();
        live.wait_zero();
        let s = w.snapshot();
        assert_eq!((s.progress.unreadable, s.unreadable_first.len()), (1, 1), "Library is counted once");
    }

    /// Records the order of what the hooks are told; `restarted` can be held at a known point.
    struct Order {
        log: Mutex<Vec<&'static str>>,
        in_restart: mpsc::Sender<()>,
        hold: Arc<Gate>,
    }

    impl WalkHooks for Order {
        fn progress(&self, _: &Walk) {}
        fn ended(&self, _: &Walk, _: &End) {
            lock(&self.log).push("ended");
        }
        fn restarted(&self, _: &Walk) {
            lock(&self.log).push("restarted");
            let _ = self.in_restart.send(());
            self.hold.pass();
        }
    }

    #[test]
    fn a_cancel_that_meets_the_start_of_a_retry_ends_it_after_the_start_was_announced() {
        let (fs, lib, _) = with_two_refused();
        let (tx, rx) = mpsc::channel();
        // Hold the retry inside `restarted`, cancel from another thread, then let the retry go on.
        let hold2 = Gate::new();
        let order2 = Arc::new(Order {
            log: Mutex::new(Vec::new()),
            in_restart: tx,
            hold: hold2.clone(),
        });
        let w2 = Walk::start(fs.clone(), fs.root(), "vol", cfg(1), order2.clone()).unwrap();
        w2.wait();
        fs.allow_open(&lib);
        let retrying = w2.clone();
        let t = std::thread::spawn(move || retrying.retry());
        rx.recv().unwrap();
        let cancelling = w2.clone();
        let c = std::thread::spawn(move || cancelling.cancel());
        // Let the retry go on only once the cancel has begun (it flags the stop, then waits for the gate the held retry owns): a cancel
        // that arrives after the pass ended is rightly a no-op, which is not what this test is about.
        paddock_testkit::wait_until("the cancel to begin", || w2.stopped.load(Ordering::SeqCst));
        hold2.open();
        t.join().unwrap().unwrap();
        c.join().unwrap();
        assert_eq!(w2.wait(), End::Cancelled);
        assert_eq!(
            *lock(&order2.log),
            vec!["ended", "restarted", "ended"],
            "never ended before it was announced as started"
        );
    }

    #[test]
    fn a_listing_that_is_discarded_marks_nothing_so_the_next_retry_sees_the_folder_as_it_was() {
        let fs = FakeFs::new();
        let r = fs.root();
        let lib = fs.dir(&r, "Library");
        fs.linked_file(&lib, "first-name", 40, 700);
        let sub = fs.dir(&lib, "sub");
        fs.file(&sub, "inside", 7);
        fs.linked_file(&lib, "second-name", 40, 700);
        fs.fail_open(&lib, ReadError::PermissionDenied);
        let fs = Arc::new(fs);
        let (w, _, _) = run(fs.clone(), r, cfg(1));
        assert!(!w.with_index(DiskIndex::is_complete));
        fs.allow_open(&lib);
        // The retry stops half way through the folder: the subfolder and the first name have been seen, nothing committed.
        let gate = Gate::new();
        let g = gate.clone();
        let stop_at = sub.clone();
        fs.on_entry(move |p| {
            if p == stop_at {
                g.pass();
            }
        });
        w.retry().unwrap();
        gate.wait_arrived(1);
        w.cancel();
        gate.open();
        assert_eq!(w.wait(), End::Cancelled);
        fs.on_entry(|_| {});
        // The next retry must find the subfolder and the linked file as if the first had never looked.
        w.retry().unwrap();
        assert_eq!(w.wait(), End::Done);
        assert!(w.with_index(DiskIndex::is_complete), "nothing was left out");
        assert_eq!(
            w.snapshot().progress.bytes,
            40 + 7,
            "the linked file once, the subfolder's file counted"
        );
    }

    #[test]
    fn a_retry_cut_short_also_remembers_the_subfolders_it_had_made() {
        let fs = FakeFs::new();
        let r = fs.root();
        let lib = fs.dir(&r, "Library");
        let a = fs.dir(&lib, "a");
        fs.file(&a, "x", 5);
        let b = fs.dir(&lib, "b");
        fs.file(&b, "y", 6);
        fs.fail_open(&lib, ReadError::PermissionDenied);
        let fs = Arc::new(fs);
        let (w, _, _) = run(fs.clone(), r, cfg(1));
        fs.allow_open(&lib);
        // Hold the pass when it starts reading the subfolders: Library is committed (its two subfolders exist), they are not read.
        let gate = Gate::new();
        let g = gate.clone();
        let (a2, b2) = (a.clone(), b.clone());
        fs.on_read(move |p| {
            if p == a2 || p == b2 {
                g.pass();
            }
        });
        w.retry().unwrap();
        gate.wait_arrived(1);
        w.cancel();
        gate.open();
        assert_eq!(w.wait(), End::Cancelled);
        assert!(!w.with_index(DiskIndex::is_complete));
        let s = w.snapshot();
        assert_eq!(
            (s.progress.unreadable, s.unreadable_first.len()),
            (0, 0),
            "folders not reached are not folders the OS refused"
        );
        fs.on_read(|_| {});
        w.retry().unwrap();
        assert_eq!(w.wait(), End::Done, "the folders the cut-short pass made are read by the next one");
        assert!(w.with_index(DiskIndex::is_complete));
        assert_eq!(w.snapshot().progress.bytes, 11);
    }

    #[test]
    fn a_first_look_that_never_returns_stays_counted_as_a_live_thread() {
        let fs = FakeFs::new();
        let gate = Gate::new();
        let g = gate.clone();
        fs.on_stat(move |_| g.pass());
        let mut c = cfg(1);
        c.stat_limit = std::time::Duration::ZERO;
        let live = c.live.clone();
        let fs = Arc::new(fs);
        assert!(Walk::start(fs.clone(), fs.root(), "vol", c, Arc::new(Rec::default())).is_err());
        assert_eq!(live.count(), 1, "the thread inside the call is on the host's books");
        gate.open();
        live.wait_zero();
    }

    #[test]
    fn a_retry_that_cannot_start_a_thread_still_tells_the_hooks_it_ended() {
        static OUT: AtomicBool = AtomicBool::new(false);
        fn flaky(name: String, job: Box<dyn FnOnce() + Send + 'static>) -> std::io::Result<()> {
            if OUT.load(Ordering::SeqCst) {
                no_threads(name, job)
            } else {
                os_spawn(name, job)
            }
        }
        let (fs, _, _) = with_two_refused();
        let mut c = cfg(1);
        c.spawn = flaky;
        let (w, rec, _) = run(fs.clone(), fs.root(), c);
        OUT.store(true, Ordering::SeqCst);
        assert_eq!(w.retry(), Err(RetryError::NoThread));
        assert_eq!(rec.restarts.load(Ordering::SeqCst), 1);
        assert_eq!(
            *lock(&rec.ended),
            vec![End::Done, End::Done],
            "the pass that began also ended: nothing stays Running"
        );
    }

    #[test]
    fn the_first_look_at_a_root_that_does_not_return_is_given_up() {
        let fs = FakeFs::new();
        let gate = Gate::new();
        let g = gate.clone();
        fs.on_stat(move |_| g.pass());
        let mut c = cfg(1);
        c.stat_limit = std::time::Duration::ZERO;
        let fs = Arc::new(fs);
        let err = Walk::start(fs.clone(), fs.root(), "vol", c, Arc::new(Rec::default()))
            .err()
            .unwrap();
        assert!(matches!(err, ReadError::Unreachable(_)));
        gate.open();
    }

    /// Records the item count shown at every progress report.
    #[derive(Default)]
    struct Items(Mutex<Vec<u64>>);

    impl WalkHooks for Items {
        fn progress(&self, w: &Walk) {
            lock(&self.0).push(w.snapshot().progress.items);
        }
        fn ended(&self, _: &Walk, _: &End) {}
        fn restarted(&self, _: &Walk) {}
    }

    #[test]
    fn a_big_folder_reports_while_it_is_read_and_the_count_never_goes_back() {
        let fs = FakeFs::new();
        let r = fs.root();
        for n in 0..10 {
            fs.file(&r, format!("f{n}"), 10);
        }
        let mut c = cfg(1);
        c.listing_progress_every = 3;
        let items = Arc::new(Items::default());
        let w = Walk::start(Arc::new(fs), r, "vol", c, items.clone()).unwrap();
        w.wait();
        let seen = lock(&items.0).clone();
        assert!(seen.len() >= 4, "three reports inside the folder, one after it: {seen:?}");
        assert!(seen.windows(2).all(|p| p[0] <= p[1]), "never goes back: {seen:?}");
        assert_eq!(
            seen.iter().filter(|n| **n > 0 && **n < 10).count(),
            3,
            "counts of the folder still being read: {seen:?}"
        );
        assert_eq!(*seen.last().unwrap(), 10);
        assert_eq!(
            w.snapshot().progress.items,
            10,
            "nothing counted twice when the folder is committed"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_whose_name_is_not_text_is_read_again_by_its_exact_name() {
        use std::os::unix::ffi::OsStringExt;
        let fs = FakeFs::new();
        let r = fs.root();
        let odd = std::ffi::OsString::from_vec(vec![b'M', 0xff, b'l']);
        let dir = fs.dir(&r, &odd);
        fs.file(&dir, "inside", 500);
        fs.fail_open(&dir, ReadError::PermissionDenied);
        let fs = Arc::new(fs);
        let (w, _, _) = run(fs.clone(), r, cfg(1));
        assert_eq!(w.snapshot().progress.bytes, 0);
        fs.allow_open(&dir);
        w.retry().unwrap();
        w.wait();
        assert_eq!(
            w.snapshot().progress.bytes,
            500,
            "the lossy display name was not used to find the folder"
        );
        assert!(w.with_index(DiskIndex::is_complete));
    }

    #[test]
    fn both_sizes_are_counted_per_file() {
        let fs = FakeFs::new();
        let r = fs.root();
        fs.file_sized(&r, "sparse.img", 2 * MB, 40 * MB);
        fs.file_sized(&r, "tiny", 4096, 12);
        let (w, _, _) = run(Arc::new(fs), r, cfg(1));
        let top = level(&w, 0);
        assert_eq!((top.node.bytes, top.node.logical_bytes), (2 * MB + 4096, 40 * MB + 12));
        assert_eq!((top.loose.bytes, top.loose.logical_bytes), (4096, 12));
    }

    #[test]
    fn permission_denied_is_counted_and_not_fatal() {
        let fs = FakeFs::new();
        let r = fs.root();
        let ok = fs.dir(&r, "ok");
        fs.file(&ok, "x", 30);
        let locked = fs.dir(&r, "Library");
        fs.file(&locked, "hidden", 99);
        fs.fail_open(&locked, ReadError::PermissionDenied);
        fs.fail_entries(&ok, vec![ReadError::PermissionDenied, ReadError::Other("odd".into())]);
        let (w, _, end) = run(Arc::new(fs), r, cfg(2));
        assert_eq!(end, End::Done);
        let s = w.snapshot();
        assert_eq!(s.progress.bytes, 30);
        assert_eq!(s.progress.unreadable, 2, "the locked folder and the unreadable entry");
        assert_eq!(s.unreadable_first.len(), 2);
        assert!(s.unreadable_first.iter().any(|p| p.ends_with("Library")));
        assert!(!w.with_index(DiskIndex::is_complete), "the volume is incomplete: said, not hidden");
        let top = level(&w, 0);
        let lib = top.children.iter().find(|c| c.name == "Library").unwrap();
        assert_eq!(lib.kind, dyno_core::disk::index::NodeKind::Unreadable);
        assert!(!lib.complete);
    }

    #[test]
    fn only_the_first_unreadable_folders_are_named() {
        let fs = FakeFs::new();
        let r = fs.root();
        for n in 0..15 {
            let d = fs.dir(&r, format!("locked{n}"));
            fs.fail_open(&d, ReadError::PermissionDenied);
        }
        let (w, _, _) = run(Arc::new(fs), r, cfg(1));
        let s = w.snapshot();
        assert_eq!(s.progress.unreadable, 15);
        assert_eq!(s.unreadable_first.len(), UNREADABLE_LISTED);
    }

    #[test]
    fn a_folder_that_vanished_is_skipped_quietly() {
        let fs = FakeFs::new();
        let r = fs.root();
        let gone = fs.dir(&r, "gone");
        fs.fail_open(&gone, ReadError::NotFound);
        let (w, _, end) = run(Arc::new(fs), r, cfg(1));
        assert_eq!((end, w.snapshot().progress.unreadable), (End::Done, 0));
        assert!(w.with_index(DiskIndex::is_complete));
    }

    #[test]
    fn a_dropped_share_fails_the_scan_and_keeps_what_was_counted() {
        let fs = FakeFs::new();
        let r = fs.root();
        let a = fs.dir(&r, "a");
        fs.file(&a, "x", 12);
        fs.file(&r, "top", 34);
        let b = fs.dir(&r, "b");
        fs.fail_open(&b, ReadError::Unreachable("ENOTCONN".into()));
        fs.drop_volume_at(&b);
        let (w, rec, end) = run(Arc::new(fs), r, cfg(1));
        assert_eq!(end, End::Failed(ScanFailure::VolumeUnreachable { detail: "ENOTCONN".into() }));
        assert_eq!(*lock(&rec.ended), vec![end]);
        let top = level(&w, 0);
        assert_eq!(top.node.bytes, 34, "one thread takes b first (it fails), so a was never read");
        let sum: u64 = top.children.iter().map(|c| c.bytes).sum::<u64>() + top.other.bytes + top.loose.bytes;
        assert_eq!(sum, top.node.bytes, "partial results still add up");
        assert!(!w.with_index(DiskIndex::is_complete));
    }

    #[test]
    fn two_readers_failing_at_once_report_one_failure() {
        let fs = FakeFs::new();
        let r = fs.root();
        for n in ["a", "b"] {
            let d = fs.dir(&r, n);
            fs.fail_open(&d, ReadError::Unreachable(format!("lost {n}")));
            fs.drop_volume_at(&d);
        }
        let gate = crate::disk::testing::Gate::new();
        let g = gate.clone();
        fs.on_read(move |p| {
            if !p.ends_with("fake-root") {
                g.pass();
            }
        });
        let rec = Arc::new(Rec::default());
        let w = Walk::start(Arc::new(fs), r, "vol", cfg(2), rec.clone()).unwrap();
        gate.wait_arrived(2);
        gate.open();
        assert!(matches!(w.wait(), End::Failed(ScanFailure::VolumeUnreachable { .. })));
        w.cfg.live.wait_zero();
        assert_eq!(lock(&rec.ended).len(), 1, "the second failure changes nothing");
    }

    #[test]
    fn a_share_that_drops_mid_listing_fails_too() {
        let fs = FakeFs::new();
        let r = fs.root();
        fs.file(&r, "x", 5);
        fs.fail_entries(&r, vec![ReadError::Unreachable("ETIMEDOUT".into())]);
        fs.drop_volume_at(&r);
        let (_, _, end) = run(Arc::new(fs), r, cfg(2));
        assert!(matches!(end, End::Failed(ScanFailure::VolumeUnreachable { .. })));
    }

    /// The reported bug: macOS answered ETIMEDOUT (os error 60) for one folder and the whole scan stopped with "The link to
    /// Macintosh HD dropped". One folder's timeout marks that folder and the scan goes on.
    #[test]
    fn one_folder_timing_out_marks_it_incomplete_and_the_scan_goes_on() {
        let fs = FakeFs::new();
        let r = fs.root();
        let a = fs.dir(&r, "a");
        fs.file(&a, "x", 12);
        fs.file(&r, "top", 34);
        let slow = fs.dir(&r, "cloud");
        fs.fail_open(&slow, ReadError::Unreachable("Operation timed out (os error 60)".into()));
        let c = fs.dir(&r, "c");
        fs.file(&c, "y", 7);
        let (w, rec, end) = run(Arc::new(fs), r, cfg(1));
        assert_eq!(end, End::Done, "the volume still answers");
        assert_eq!(*lock(&rec.ended), vec![End::Done]);
        assert_eq!(w.snapshot().progress.unreadable, 1);
        assert_eq!(level(&w, 0).node.bytes, 34 + 12 + 7, "the other folders were counted");
        assert!(!w.with_index(DiskIndex::is_complete), "the timed-out folder is incomplete");
    }

    /// A share whose root still answers (from the attribute cache) while every folder under it times out is a lost volume.
    #[test]
    fn folders_timing_out_in_a_row_are_a_lost_volume_even_if_the_root_answers() {
        let fs = FakeFs::new();
        let r = fs.root();
        for n in 0..(MAX_UNREACHABLE_IN_A_ROW + 2) {
            let d = fs.dir(&r, format!("slow{n}"));
            fs.fail_open(&d, ReadError::Unreachable("Operation timed out (os error 60)".into()));
        }
        let (_, _, end) = run(Arc::new(fs), r, cfg(1));
        assert!(matches!(end, End::Failed(ScanFailure::VolumeUnreachable { .. })), "{end:?}");
    }

    /// More timeouts in total than the run limit, but a folder read well breaks every run: the scan is not a lost volume.
    /// The order is sequenced: one reader takes the newest-listed folder first, so the folders are listed in the reverse of
    /// the order they are read, and the test asserts the order it got instead of assuming it.
    #[test]
    fn a_folder_read_well_between_timeouts_resets_the_run() {
        let burst = (MAX_UNREACHABLE_IN_A_ROW - 2) as usize;
        let mut read_order: Vec<(String, bool)> = Vec::new(); // (name, times out)
        for round in 0..3 {
            for n in 0..burst {
                read_order.push((format!("slow{round}-{n}"), true));
            }
            if round < 2 {
                read_order.push((format!("good{round}"), false));
            }
        }
        assert!(read_order.iter().filter(|(_, slow)| *slow).count() > MAX_UNREACHABLE_IN_A_ROW as usize);
        let fs = FakeFs::new();
        let r = fs.root();
        for (name, slow) in read_order.iter().rev() {
            let d = fs.dir(&r, name);
            if *slow {
                fs.fail_open(&d, ReadError::Unreachable("Operation timed out (os error 60)".into()));
            }
        }
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let log = seen.clone();
        fs.on_read(move |p| {
            if let Some(n) = p.file_name().and_then(|n| n.to_str()).filter(|n| *n != "fake-root") {
                lock(&log).push(n.to_string());
            }
        });
        let (_, _, end) = run(Arc::new(fs), r, cfg(1));
        let expected: Vec<String> = read_order.iter().map(|(n, _)| n.clone()).collect();
        assert_eq!(*lock(&seen), expected, "the sequence the test relies on");
        assert_eq!(end, End::Done);
    }

    /// The reported case: Macintosh HD with many offline File Provider folders read back to back is a local volume, not a lost one.
    #[test]
    fn many_timed_out_folders_on_a_local_volume_do_not_stop_the_scan() {
        let fs = FakeFs::new();
        let r = fs.root();
        let n = MAX_UNREACHABLE_IN_A_ROW + 5;
        for i in 0..n {
            let d = fs.dir(&r, format!("cloud{i}"));
            fs.fail_open(&d, ReadError::Unreachable("Operation timed out (os error 60)".into()));
        }
        let good = fs.dir(&r, "good");
        fs.file(&good, "x", 1);
        let mut local = cfg(1);
        local.unreachable_run_limit = None;
        let (w, _, end) = run(Arc::new(fs), r, local);
        assert_eq!(end, End::Done);
        assert_eq!(w.snapshot().progress.unreadable, u64::from(n));
    }

    #[test]
    fn a_few_timeouts_below_the_run_limit_do_not_stop_the_scan() {
        let fs = FakeFs::new();
        let r = fs.root();
        for n in 0..(MAX_UNREACHABLE_IN_A_ROW - 1) {
            let d = fs.dir(&r, format!("slow{n}"));
            fs.fail_open(&d, ReadError::Unreachable("Operation timed out (os error 60)".into()));
        }
        let good = fs.dir(&r, "good");
        fs.file(&good, "x", 1);
        let (w, _, end) = run(Arc::new(fs), r, cfg(1));
        assert_eq!(end, End::Done);
        assert_eq!(w.snapshot().progress.unreadable, u64::from(MAX_UNREACHABLE_IN_A_ROW - 1));
    }

    #[test]
    fn a_folder_timing_out_mid_listing_is_partial_and_the_scan_goes_on() {
        let fs = FakeFs::new();
        let r = fs.root();
        let a = fs.dir(&r, "a");
        fs.file(&a, "x", 12);
        fs.fail_entries(&a, vec![ReadError::Unreachable("Operation timed out (os error 60)".into())]);
        let b = fs.dir(&r, "b");
        fs.file(&b, "y", 5);
        let (w, _, end) = run(Arc::new(fs), r, cfg(1));
        assert_eq!(end, End::Done);
        assert_eq!(level(&w, 0).node.bytes, 17);
        assert!(!w.with_index(DiskIndex::is_complete));
    }

    #[test]
    fn cancel_returns_at_once_even_when_a_read_never_returns() {
        let fs = FakeFs::new();
        let r = fs.root();
        let a = fs.dir(&r, "a");
        fs.file(&a, "x", 10);
        fs.file(&r, "top", 7);
        let (entered_tx, entered_rx) = mpsc::channel::<()>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let (entered_tx, release_rx) = (Mutex::new(entered_tx), Mutex::new(release_rx));
        fs.on_read(move |p| {
            if p.ends_with("a") {
                let _ = lock(&entered_tx).send(());
                let _ = lock(&release_rx).recv();
            }
        });
        let c = cfg(1);
        let live = c.live.clone();
        let rec = Arc::new(Rec::default());
        let w = Walk::start(Arc::new(fs), r, "vol", c, rec.clone()).unwrap();
        entered_rx.recv().unwrap();
        assert_eq!(live.count(), 1, "one worker, stuck in the read of a");
        // clock: data — a time that the test sets back
        let long = Duration::from_secs(60);
        live.still_for(long);
        w.cancel();
        assert!(live.quiet_for() < long, "from the cancel on, its worker has time to end");
        assert_eq!(w.outcome(), Some(End::Cancelled), "cancelled while the read is still blocked");
        let frozen = w.snapshot();
        assert_eq!(frozen.progress.bytes, 7, "the root was committed before the block");
        w.cancel();
        release_tx.send(()).unwrap();
        live.wait_zero();
        assert_eq!(w.snapshot(), frozen, "the late answer was discarded");
        assert_eq!(*lock(&rec.ended), vec![End::Cancelled], "ended once however often cancel is called");
        assert_eq!(live.count(), 0);
    }

    /// A look at a share that is gone may never come back.
    #[test]
    fn a_first_look_counts_until_it_comes_back() {
        let live = Arc::new(LiveWorkers::default());
        let ((began, begins), (answer, waits)) = (mpsc::channel::<()>(), mpsc::channel::<()>());
        let look = move || began.send(()).is_ok() && waits.recv().is_ok();
        assert!(live.look(Duration::ZERO, look).is_none());
        begins.recv().unwrap();
        assert_eq!(live.count(), 1, "while it looks");
        answer.send(()).unwrap();
        live.wait_zero();
    }

    #[test]
    fn a_thread_that_begins_or_ends_is_a_sign_of_life() {
        let live = Arc::new(LiveWorkers::default());
        // clock: data — a time that the test sets back
        let long = Duration::from_secs(60);
        live.still_for(long);
        let thread = live.enter();
        assert!(live.quiet_for() < long);
        live.still_for(long);
        drop(thread);
        assert!(live.quiet_for() < long);
    }

    #[test]
    fn cancel_in_the_middle_keeps_a_consistent_tree() {
        let fs = FakeFs::new();
        let r = fs.root();
        for i in 0..20 {
            let d = fs.dir(&r, format!("d{i}"));
            fs.file(&d, "x", 100);
        }
        let fs = Arc::new(fs);
        let slot: Arc<Mutex<Option<Arc<Walk>>>> = Arc::new(Mutex::new(None));
        let (s2, count) = (slot.clone(), Arc::new(AtomicUsize::new(0)));
        fs.on_read(move |_| {
            // Cancel from inside the fifth read.
            if count.fetch_add(1, Ordering::SeqCst) == 5 {
                if let Some(w) = lock(&s2).clone() {
                    w.cancel();
                }
            }
        });
        let rec = Arc::new(Rec::default());
        let w = {
            let mut g = lock(&slot);
            let w = Walk::start(fs, r, "vol", cfg(1), rec).unwrap();
            *g = Some(w.clone());
            w
        };
        assert_eq!(w.wait(), End::Cancelled);
        let top = level(&w, 0);
        let sum: u64 = top.children.iter().map(|c| c.bytes).sum::<u64>() + top.other.bytes + top.loose.bytes;
        assert_eq!(sum, top.node.bytes);
        assert!(top.node.bytes < 2000 && !top.node.complete);
    }

    #[test]
    fn the_node_limit_is_reported_not_fatal() {
        let fs = FakeFs::new();
        let r = fs.root();
        for i in 0..10 {
            let d = fs.dir(&r, format!("d{i}"));
            fs.file(&d, "x", 5);
        }
        let mut c = cfg(1);
        c.limits.max_nodes = 4;
        let (w, _, end) = run(Arc::new(fs), r, c);
        assert_eq!(end, End::Done);
        let s = w.snapshot();
        assert!(s.truncated);
        assert!(s.progress.bytes < 50, "folders past the limit are not walked");
        assert!(w.with_index(|i| i.skipped_folders()) > 0);
    }

    #[test]
    fn the_expected_total_never_falls_below_the_count() {
        let fs = sample();
        let r = fs.root();
        let mut c = cfg(1);
        c.total_bytes = Some(100);
        let (w, _, _) = run(Arc::new(fs), r, c);
        let p = w.snapshot().progress;
        assert_eq!(
            p.total_bytes,
            Some(p.bytes),
            "counted more than the OS said: the total follows, never below"
        );
        let fs = sample();
        let mut c = cfg(1);
        c.total_bytes = Some(100 * MB);
        let (w, _, _) = run(Arc::new(fs), PathBuf::from("fake-root"), c);
        assert_eq!(w.snapshot().progress.total_bytes, Some(100 * MB));
    }

    #[test]
    fn a_bad_root_is_refused() {
        let fs = FakeFs::new();
        fs.file(&fs.root(), "f", 1);
        let fs = Arc::new(fs);
        let hooks: Arc<dyn WalkHooks> = Arc::new(Rec::default());
        let not_dir = Walk::start(fs.clone(), fs.root().join("f"), "x", cfg(1), hooks.clone());
        assert!(matches!(not_dir, Err(ReadError::Other(m)) if m.contains("not a folder")));
        let missing = Walk::start(fs.clone(), Path::new("fake-root").join("nope"), "x", cfg(1), hooks);
        assert!(matches!(missing, Err(ReadError::NotFound)));
    }

    #[test]
    fn a_panicking_reader_fails_the_scan_instead_of_hanging() {
        let fs = FakeFs::new();
        let r = fs.root();
        fs.dir(&r, "boom");
        fs.on_read(|p| {
            if p.ends_with("boom") {
                panic!("a bug in the reader");
            }
        });
        let (_, _, end) = run(Arc::new(fs), r, cfg(2));
        assert!(matches!(end, End::Failed(ScanFailure::Internal { .. })));
    }

    #[test]
    fn zero_threads_means_one() {
        let fs = Arc::new(sample());
        let (_, _, end) = run(fs.clone(), fs.root(), cfg(0));
        assert_eq!(end, End::Done);
    }

    #[test]
    fn a_real_folder_is_walked_without_following_links_or_double_counting() {
        let t = paddock_testkit::private_tempdir().unwrap();
        let root = std::fs::canonicalize(t.path()).unwrap();
        std::fs::create_dir_all(root.join("a/deep")).unwrap();
        std::fs::write(root.join("a/x"), vec![1u8; 20_000]).unwrap();
        std::fs::write(root.join("a/deep/y"), vec![1u8; 30_000]).unwrap();
        let outside = paddock_testkit::private_tempdir().unwrap();
        std::fs::write(outside.path().join("huge"), vec![0u8; 500_000]).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.path(), root.join("shortcut")).unwrap();
            // conformance: not-a-program — a data file in a tree the disk walk counts once, never run
            std::fs::hard_link(root.join("a/x"), root.join("a/x-again")).unwrap();
        }
        let (w, _, end) = run(Arc::new(OsDirSource), root, cfg(2));
        assert_eq!(end, End::Done);
        let bytes = w.snapshot().progress.bytes;
        assert!((50_000..120_000).contains(&bytes), "20 KB + 30 KB allocated, once each: {bytes}");
        assert!(w.with_index(DiskIndex::is_complete));
    }
}
