//! One waiter per target for `dev wait` (ER-32's second instance: stacked waiters on one event held the machine's load).
//!
//! A waiter takes a small lock file per target under `<git-common-dir>/paddock/waits/`, holding its pid and start time. A
//! second waiter on the same target, of any worktree, queues behind the first and ends with the same event (`wait.rs`,
//! `queue_for_target`). The file is removed when the waiter ends; a file whose process is proven gone (pid and start time, rule 53) is taken over. A holder that cannot be
//! looked at counts as running, so a lock is never taken from a process that might still wait. The takeover itself is guarded
//! by a kernel lock on a second file (rule 105 (2)), never by that file's existence or age.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use paddock_ci_config::settings::PADDOCK_WAIT_STATE;
use paddock_env::{There, there};
use paddock_proc::{Claim, InstanceLock, Presence, ProcessId, StartTime};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Where the locks are and who asks (the seam the tests fake).
pub struct Locks<'a> {
    /// `<git-common-dir>/paddock/waits`.
    pub dir: PathBuf,
    /// This process.
    pub me: ProcessId,
    /// Whether the process a lock file names still runs.
    pub presence: &'a dyn Fn(ProcessId) -> Presence,
}

/// A held lock; dropping it removes the file (only if it still names this process).
#[derive(Debug)]
pub struct WaitLock {
    path: PathBuf,
    mine: String,
}

/// Why a lock was not taken.
#[derive(Debug, PartialEq, Eq)]
pub enum LockError {
    /// Another waiter holds it (`pid` 0: a lock file without a holder in it that is seconds old, or a takeover in progress).
    Held {
        /// Its pid.
        pid: u32,
        /// The lock file, for the hint.
        path: PathBuf,
    },
    /// The lock file or its age cannot be read, so whether somebody holds it is not known: it counts as held. The text names the file and
    /// the cause; [`held_unread`] adds what a person can do.
    NotKnown(String),
    /// The lock folder or file could not be written.
    Io(String),
}

/// An empty lock file older than this was left by a crashed writer and is taken over.
pub const EMPTY_STALE: Duration = Duration::from_secs(5);

/// The lock file name for a target: a hash, so any target text is a safe file name.
pub fn file_name(target: &str) -> String {
    let h = Sha256::digest(target.as_bytes());
    let hex: String = h.iter().take(12).map(|b| format!("{b:02x}")).collect();
    format!("{hex}.lock")
}

fn parse(text: &str) -> Option<ProcessId> {
    let mut it = text.split_whitespace();
    let pid = it.next()?.parse().ok()?;
    let start = it.next()?.parse().ok()?;
    Some(ProcessId::new(pid, StartTime::from_micros(start)))
}

/// Whether `path` was written longer than `d` ago. `Err`: that is not known, also for a time that lies further ahead than `d`.
fn older_than(path: &Path, d: Duration) -> std::io::Result<bool> {
    match std::fs::metadata(path)?.modified()?.elapsed() {
        Ok(age) => Ok(age > d),
        Err(ahead) if ahead.duration() <= d => Ok(false),
        Err(ahead) => Err(std::io::Error::other(format!(
            "its time lies {} s ahead of the clock",
            ahead.duration().as_secs()
        ))),
    }
}

/// Creates `path` with `content` in one atomic step (write a private file, then hard-link it to `path`), so a reader never sees
/// an empty or half-written lock and two creators never both succeed.
fn create_atomic(path: &Path, content: &str) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    let written = std::fs::write(&tmp, content);
    // conformance: not-a-program — a lock file, published by a link so two creators never both succeed; never run
    let linked = written.and_then(|_| std::fs::hard_link(&tmp, path));
    // It changes nothing about the lock, which stands or doesn't.
    if let There::NotKnown(why) = there(std::fs::remove_file(&tmp)) {
        warn(&format!("the temporary file {} stays ({why}); delete it", tmp.display()));
    }
    linked
}

/// Says something that changes nothing about the answer.
fn warn(what: &str) {
    paddock_cli::note(&mut std::io::stderr(), &format!("::warning::wait: {what}."));
}

/// Removes `path` at the end of a wait when it still holds `mine`: another wait may have taken it over. Gives the sentence for a file that stays
/// though it may be this wait's.
fn let_go(path: &Path, mine: &str) -> Option<String> {
    let gone = match there(std::fs::read_to_string(path)) {
        There::Yes(text) if text == mine => there(std::fs::remove_file(path)),
        There::Yes(_) | There::No => return None,
        There::NotKnown(why) => There::NotKnown(why),
    };
    match gone {
        There::NotKnown(why) => Some(format!("{} of this wait stays ({why}); delete it", path.display())),
        There::Yes(()) | There::No => None,
    }
}

/// What a caller that stops at a [`LockError::NotKnown`] says: the lock counts as held, and what a person can do.
pub fn held_unread(why: &str) -> String {
    format!("{why}, so it counts as held; when no `./dev wait` and no clean or prune runs, delete it and try again")
}

/// Takes the lock for `target`, or says who holds it.
///
/// A stale lock (its process proven gone, or an empty file older than [`EMPTY_STALE`]) is taken over under a kernel lock on a
/// second file, `<lock>.take` (`paddock_proc::InstanceLock`, held by the open file and dropped by the kernel when its holder
/// ends, so a paused holder keeps it and a crashed one loses it, whatever the file's age): of two waiters that both found the lock
/// stale only one removes it, and the other reports the lock as held, so a fresh lock is never removed by the loser. The takeover
/// file is never removed: removing it would let a second waiter lock a new file while the first still holds the old one.
///
/// A lock file that is gone when it is looked at was let go or taken over by somebody else: the round starts again, and nothing is removed.
/// One that cannot be read is held ([`LockError::NotKnown`]), whatever its age.
pub fn acquire(locks: &Locks<'_>, target: &str) -> Result<WaitLock, LockError> {
    acquire_reading(locks, target, &|p| std::fs::read_to_string(p))
}

/// [`acquire`] with the reader of the lock file given (a test's own one fails).
fn acquire_reading(locks: &Locks<'_>, target: &str, read: &dyn Fn(&Path) -> std::io::Result<String>) -> Result<WaitLock, LockError> {
    std::fs::create_dir_all(&locks.dir).map_err(|e| LockError::Io(format!("{}: {e}", locks.dir.display())))?;
    let path = locks.dir.join(file_name(target));
    let mine = format!("{} {}\n{target}\n", locks.me.pid(), locks.me.started().as_micros());
    let held = |pid| LockError::Held { pid, path: path.clone() };
    // `None`: the file is gone.
    fn seen<T>(path: &Path, look: std::io::Result<T>) -> Result<Option<T>, LockError> {
        match there(look) {
            There::Yes(t) => Ok(Some(t)),
            There::No => Ok(None),
            There::NotKnown(e) => Err(LockError::NotKnown(format!(
                "whether somebody holds the lock {} is not known, it cannot be read ({e})",
                path.display()
            ))),
        }
    }
    for _ in 0..2 {
        match create_atomic(&path, &mine) {
            Ok(()) => return Ok(WaitLock { path, mine }),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(LockError::Io(format!("{}: {e}", path.display()))),
        }
        let Some(text) = seen(&path, read(&path))? else { continue };
        match parse(&text) {
            Some(id) if (locks.presence)(id) != Presence::Gone => return Err(held(id.pid())),
            // No holder in it: a writer of an older version may be mid-write; after EMPTY_STALE it was left behind.
            None => match seen(&path, older_than(&path, EMPTY_STALE))? {
                Some(true) => {}
                Some(false) => return Err(held(0)),
                None => continue,
            },
            Some(_) => {}
        }
        // Stale: take it over under the takeover lock, held until the stale file is removed.
        let take = path.with_extension("take");
        let _takeover = match InstanceLock::claim(&take) {
            Ok(Claim::Acquired(l)) => l,
            Ok(Claim::Held) => return Err(held(0)),
            Ok(Claim::Unsupported) => {
                return Err(LockError::Io(format!(
                    "{}: file locking is not supported on this file system",
                    take.display()
                )));
            }
            Err(e) => return Err(LockError::Io(e.to_string())),
        };
        match seen(&path, read(&path))? {
            Some(again) if again == text => {}
            Some(_) => return Err(held(0)),
            None => continue,
        }
        if let There::NotKnown(why) = there(std::fs::remove_file(&path)) {
            return Err(LockError::Io(format!(
                "the process that held {} is gone, but the file can't be removed: {why}",
                path.display()
            )));
        }
    }
    Err(held(0))
}

impl Drop for WaitLock {
    fn drop(&mut self) {
        if let Some(stays) = let_go(&self.path, &self.mine) {
            warn(&stays);
        }
    }
}

/// Where the one-wait-per-worktree lock is, which worktree it is for, and who asks (the seam the tests fake).
pub struct WorktreeLocks<'a> {
    /// The folder `dir_for` names; the lock files go in its `worktrees` subfolder.
    pub dir: PathBuf,
    /// The worktree root (`git rev-parse --show-toplevel`, canonical): the key.
    pub root: PathBuf,
    /// This process.
    pub me: ProcessId,
    /// Seconds since the Unix epoch now (the refusal's "time left").
    pub now_unix: u64,
    /// Who asks, as the caller declares itself (`PADDOCK_AGENT_ID`; empty: the coordinator). Only shown: a wait never ends another, of
    /// any owner (user decision 738 replaced decision 403's "supersede").
    pub owner: String,
    /// Whether the process an info file names still runs.
    pub presence: &'a dyn Fn(ProcessId) -> Presence,
}

/// What a waiter says about itself while it holds the worktree's lock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Holder {
    /// Its pid and start time.
    pub id: ProcessId,
    /// What it waits for.
    pub target: String,
    /// Its `--max`, in seconds.
    pub max_secs: u64,
    /// When it began, seconds since the Unix epoch.
    pub began_unix: u64,
    /// The owner it declared ([`WorktreeLocks::owner`]).
    pub owner: String,
}

impl Holder {
    /// Seconds until its `--max` passes, as of `now_unix`.
    pub fn left_secs(&self, now_unix: u64) -> u64 {
        (self.began_unix + self.max_secs).saturating_sub(now_unix)
    }

    fn render(&self) -> String {
        format!(
            "{} {}\n{} {}\n{}\n{}\n",
            self.id.pid(),
            self.id.started().as_micros(),
            self.began_unix,
            self.max_secs,
            self.target,
            self.owner
        )
    }

    fn parse(text: &str) -> Option<Holder> {
        let mut lines = text.lines();
        let id = parse(lines.next()?)?;
        let mut times = lines.next()?.split_whitespace();
        let began_unix = times.next()?.parse().ok()?;
        let max_secs = times.next()?.parse().ok()?;
        let target = lines.next()?.to_string();
        // A description without an owner line (an older waiter) has the coordinator's empty owner.
        let owner = lines.next().unwrap_or_default().to_string();
        Some(Holder {
            id,
            target,
            max_secs,
            began_unix,
            owner,
        })
    }
}

/// A held worktree lock: the kernel lock lives as long as this value (and the process), so a crash or a signal frees it.
#[derive(Debug)]
pub struct WorktreeLock {
    _held: InstanceLock,
    info: PathBuf,
    mine: String,
    /// Where this wait leaves its result for the waits that joined it (`<lock>.result`).
    result: PathBuf,
}

/// Why the worktree's lock was not taken.
#[derive(Debug, PartialEq, Eq)]
pub enum WorktreeError {
    /// Another waiter in this worktree holds it. `holder` is what it wrote about itself; `None` when that is not there yet
    /// (it has just taken the lock), or names a process that is gone; an error when it can't be read.
    Held {
        /// The running waiter, if known.
        holder: Result<Option<Holder>, String>,
        /// The lock file, for the hint.
        path: PathBuf,
    },
    /// The lock could not be taken (no folder, no file locking here).
    Io(String),
}

/// Takes the one-wait-per-worktree lock for `waiter`, or says who holds it.
///
/// The lock is a kernel lock on `<dir>/worktrees/<hash of the root>.lock` ([`InstanceLock`], rule 105 (2)): held by the open
/// file for the whole wait, dropped by the kernel when the holder ends however it ends, so there is no stale lock to judge. The
/// holder's description sits beside it (`.info`, written after the claim) and is only read to name the holder in a refusal; one
/// naming a process that is gone (rule 53: pid and start time) is not shown as running.
pub fn acquire_worktree(l: &WorktreeLocks<'_>, target: &str, max_secs: u64) -> Result<WorktreeLock, WorktreeError> {
    let path = worktree_lock(&l.dir, &l.root);
    let info = path.with_extension("info");
    let held = match InstanceLock::claim(&path) {
        Ok(Claim::Acquired(h)) => h,
        Ok(Claim::Held) => {
            let holder = match there(std::fs::read_to_string(&info)) {
                There::Yes(text) => Ok(Holder::parse(&text).filter(|h| (l.presence)(h.id) != Presence::Gone)),
                There::No => Ok(None),
                There::NotKnown(why) => Err(why.to_string()),
            };
            return Err(WorktreeError::Held { holder, path });
        }
        Ok(Claim::Unsupported) => {
            return Err(WorktreeError::Io(format!(
                "{}: file locking is not supported on this file system",
                path.display()
            )));
        }
        Err(e) => return Err(WorktreeError::Io(e.to_string())),
    };
    let mine = Holder {
        id: l.me,
        target: target.to_string(),
        max_secs,
        began_unix: l.now_unix,
        owner: l.owner.clone(),
    }
    .render();
    // Written whole and renamed in (`paddock_env::write_atomic`, C169), so a reader sees the old holder's text or this one's, never half of it.
    if let Err(e) = paddock_env::write_atomic(&info, mine.as_bytes(), false) {
        return Err(WorktreeError::Io(format!("{}: {e}", info.display())));
    }
    Ok(WorktreeLock {
        _held: held,
        info,
        mine,
        result: path.with_extension("result"),
    })
}

/// The end of a wait, as it is shared with the waits that joined it (user decision 738): only a wait that saw its event end, well or
/// not, shares it; one that reached its own `--max`, broke or measured nothing shares nothing, and a joined wait then looks itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shared {
    /// The event ended well (`done`) or not (`failed`).
    pub ok: bool,
    /// What the holder's probe saw.
    pub detail: String,
    /// Where a line wait saw its event: the byte offset just after the matching line (`None`: the event has no place in a file, a
    /// process that ended or a run that finished). A joined wait takes a `done` only when that place is after its own start.
    pub position: Option<u64>,
}

impl WorktreeLock {
    /// Leaves this wait's result for the waits of the same target that joined it; written whole (C169) before the lock is dropped, so a
    /// joined wait that sees the lock free also sees the result. Keyed by this holder's pid and start time and its target.
    pub fn share(&self, result: &Shared) -> std::io::Result<()> {
        let head = self.mine.lines().next().unwrap_or_default();
        let target = self.mine.lines().nth(2).unwrap_or_default();
        let status = if result.ok { "done" } else { "failed" };
        let position = result.position.map_or_else(|| "-".to_string(), |p| p.to_string());
        let text = format!("{head}\n{target}\n{status}\n{position}\n{}\n", result.detail.replace('\n', " "));
        paddock_env::write_atomic(&self.result, text.as_bytes(), false).map_err(std::io::Error::other)
    }
}

/// The result `holder` shared for `target`, if it did (a result of another holder or target is not this one's).
///
/// # Errors
/// The file that would hold it can't be read.
fn shared_by(result: &Path, holder: &Holder, target: &str) -> std::io::Result<Option<Shared>> {
    match there(std::fs::read_to_string(result)) {
        There::Yes(text) => Ok(parse_shared(&text, holder, target)),
        There::No => Ok(None),
        There::NotKnown(why) => Err(why),
    }
}

fn parse_shared(text: &str, holder: &Holder, target: &str) -> Option<Shared> {
    let mut lines = text.lines();
    if parse(lines.next()?)? != holder.id || lines.next()? != target {
        return None;
    }
    let ok = match lines.next()? {
        "done" => true,
        "failed" => false,
        _ => return None,
    };
    let position = match lines.next()? {
        "-" => None,
        p => Some(p.parse().ok()?),
    };
    Some(Shared {
        ok,
        position,
        detail: lines.next().unwrap_or_default().to_string(),
    })
}

/// How long a wait that waits for the worktree's running wait pauses between two looks at its lock. Each look at a held lock costs about
/// 0.4 s of the kernel lock's settling (`paddock_proc::instance::HELD_CHECKS`), so a look every 5 s keeps a waiting wait cheap; a joined wait
/// also reads the holder's result at every look.
pub const LOCK_LOOK: Duration = Duration::from_secs(5);

/// What [`acquire_worktree_waiting`] tells its caller to say (the caller words it: the times are its to format).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Said<'h> {
    /// The running wait has the same target: this one joins it (`None`: it could not be named yet).
    Joining(&'h Holder),
    /// The running wait has another target: this one waits for the lock first.
    Waiting(&'h Holder),
    /// The running wait cannot be named, with why its description can't be read when that is so: this one waits for the lock first.
    WaitingForSomebody(Option<&'h str>),
    /// The joined wait ended with nothing to share: this one looks itself.
    NothingShared(&'h Holder),
    /// The joined wait ended and what it shared can't be read, and why: this one looks itself.
    ResultUnread(&'h Holder, &'h str),
    /// The joined wait ended on an event from before this wait began (the caller's `accepts` refused its result): this one looks itself.
    OldEvent(&'h Holder),
}

/// What [`acquire_worktree_waiting`] got.
#[derive(Debug)]
pub enum Slot {
    /// The worktree's lock: this wait runs. `waited_for` is the running wait it waited for first, if any.
    Taken {
        /// The lock.
        lock: WorktreeLock,
        /// The wait it waited for (or joined, when that one ended with nothing to share).
        waited_for: Option<Holder>,
    },
    /// The running wait had the same target and ended with this result: this wait shares it and runs nothing itself.
    Joined {
        /// The wait it joined.
        holder: Holder,
        /// Its result.
        result: Shared,
    },
}

/// Why [`acquire_worktree_waiting`] did not get a slot.
#[derive(Debug, PartialEq, Eq)]
pub enum WaitingError {
    /// `pause` said this wait's own `--max` passed while the worktree's running wait (if it could be named) still held the lock.
    GaveUp {
        /// The running wait.
        holder: Option<Holder>,
        /// The lock file, for the hint.
        path: PathBuf,
    },
    /// The lock could not be taken (no folder, no file locking here).
    Io(String),
}

/// [`acquire_worktree`] for a wait that never refuses and never ends another (user decision 738, ER-32): while the worktree's lock is
/// held, a wait for the same target JOINS the running one (it ends with that one's [`Shared`] result, read at each look) and a wait for
/// another target waits for the lock. `say` gets one line when the waiting begins, naming the running wait. `pause` sleeps between two
/// looks and returns `false` once this wait's own `--max` has passed: the waiting then ends as [`WaitingError::GaveUp`], so there is
/// never an unbounded second wait. A joined wait whose holder ended with nothing to share takes the lock and looks itself, and so does
/// one whose holder's result `accepts` refuses (an event from before this wait began: it is no answer to this wait).
pub fn acquire_worktree_waiting(
    l: &WorktreeLocks<'_>,
    target: &str,
    max_secs: u64,
    accepts: &dyn Fn(&Shared) -> bool,
    pause: &mut dyn FnMut(Duration) -> bool,
    say: &mut dyn FnMut(Said<'_>),
) -> Result<Slot, WaitingError> {
    let path = worktree_lock(&l.dir, &l.root);
    let result = path.with_extension("result");
    let mut waited_for: Option<Holder> = None;
    let mut joined = false;
    let mut said = false;
    let mut refused = false;
    loop {
        // Read at every look, and once more after the lock is free: the joined wait may have ended in between.
        let mut unread = None;
        let mut look = |refused: &mut bool| -> Option<Slot> {
            let h = waited_for.as_ref().filter(|_| joined && !*refused)?;
            unread = None;
            match shared_by(&result, h, target) {
                Ok(Some(r)) if accepts(&r) => {
                    return Some(Slot::Joined {
                        holder: h.clone(),
                        result: r,
                    });
                }
                Ok(Some(_)) => *refused = true,
                Ok(None) => {}
                Err(why) => unread = Some(why.to_string()),
            }
            None
        };
        if let Some(slot) = look(&mut refused) {
            return Ok(slot);
        }
        match acquire_worktree(l, target, max_secs) {
            Ok(lock) => {
                if let Some(slot) = look(&mut refused) {
                    return Ok(slot);
                }
                if joined && let Some(h) = &waited_for {
                    say(match &unread {
                        _ if refused => Said::OldEvent(h),
                        Some(why) => Said::ResultUnread(h, why),
                        None => Said::NothingShared(h),
                    });
                }
                return Ok(Slot::Taken { lock, waited_for });
            }
            Err(WorktreeError::Held { holder, path: held }) => {
                let (holder, unread) = match holder {
                    Ok(holder) => (holder, None),
                    Err(why) => (None, Some(why)),
                };
                if !said {
                    said = true;
                    joined = holder.as_ref().is_some_and(|h| h.target == target);
                    say(match &holder {
                        Some(h) if joined => Said::Joining(h),
                        Some(h) => Said::Waiting(h),
                        None => Said::WaitingForSomebody(unread.as_deref()),
                    });
                    waited_for = holder;
                }
                if !pause(LOCK_LOOK) {
                    return Err(WaitingError::GaveUp {
                        holder: waited_for,
                        path: held,
                    });
                }
            }
            Err(WorktreeError::Io(e)) => return Err(WaitingError::Io(e)),
        }
    }
}

impl Drop for WorktreeLock {
    fn drop(&mut self) {
        // Only this waiter's own description is removed; the lock file stays (removing it would split the lock in two).
        if let Some(stays) = let_go(&self.info, &self.mine) {
            warn(&stays);
        }
    }
}

/// The lock file of the waits in the worktree at `root`.
pub(crate) fn worktree_lock(dir: &Path, root: &Path) -> PathBuf {
    dir.join("worktrees").join(file_name(&root.display().to_string()))
}

/// Whether a `./dev wait` runs in the worktree at `root` (its real path), with the locks in `dir`.
pub fn waits_in(dir: &Path, root: &Path) -> std::io::Result<bool> {
    match std::fs::OpenOptions::new().read(true).write(true).open(worktree_lock(dir, root)) {
        Ok(file) => paddock_env::held_lock::is_held(file, paddock_env::held_lock::Mode::Exclusive),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// The lock folder of the repository the current folder is in, if any.
pub fn dir_for(common_dir: &Path) -> PathBuf {
    crate::git::state_override(PADDOCK_WAIT_STATE.name).unwrap_or_else(|| common_dir.join("paddock").join("waits"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn me(pid: u32) -> ProcessId {
        ProcessId::new(pid, StartTime::from_micros(1_000 + pid as u64))
    }

    #[test]
    fn a_second_waiter_on_the_same_target_is_refused_with_the_first_ones_pid() {
        let d = tempfile::tempdir().unwrap();
        let running = |_: ProcessId| Presence::Running;
        let a = Locks {
            dir: d.path().into(),
            me: me(10),
            presence: &running,
        };
        let b = Locks {
            dir: d.path().into(),
            me: me(11),
            presence: &running,
        };
        let first = acquire(&a, "file:x").unwrap();
        assert_eq!(
            acquire(&b, "file:x").unwrap_err(),
            LockError::Held {
                pid: 10,
                path: d.path().join(file_name("file:x"))
            }
        );
        assert!(acquire(&b, "file:y").is_ok(), "another target is free");
        drop(first);
        assert!(acquire(&b, "file:x").is_ok(), "released on exit");
    }

    #[test]
    fn a_lock_of_a_dead_process_is_taken_over_and_an_unknown_one_is_kept() {
        let d = tempfile::tempdir().unwrap();
        let gone = |_: ProcessId| Presence::Gone;
        let unknown = |_: ProcessId| Presence::Unknown;
        let a = Locks {
            dir: d.path().into(),
            me: me(10),
            presence: &gone,
        };
        std::mem::forget(acquire(&a, "t").unwrap());
        let b = Locks {
            dir: d.path().into(),
            me: me(11),
            presence: &unknown,
        };
        assert!(matches!(acquire(&b, "t").unwrap_err(), LockError::Held { pid: 10, .. }));
        let c = Locks {
            dir: d.path().into(),
            me: me(12),
            presence: &gone,
        };
        let l = acquire(&c, "t").unwrap();
        let text = std::fs::read_to_string(d.path().join(file_name("t"))).unwrap();
        assert!(text.starts_with("12 "), "{text}");
        drop(l);
        assert!(!d.path().join(file_name("t")).try_exists().unwrap());
    }

    #[test]
    fn dropping_a_lock_never_removes_a_file_another_waiter_now_owns() {
        let d = tempfile::tempdir().unwrap();
        let running = |_: ProcessId| Presence::Running;
        let a = Locks {
            dir: d.path().into(),
            me: me(10),
            presence: &running,
        };
        let l = acquire(&a, "t").unwrap();
        std::fs::write(d.path().join(file_name("t")), "99 5\nt\n").unwrap();
        drop(l);
        assert!(d.path().join(file_name("t")).try_exists().unwrap());
    }

    fn set_age(path: &std::path::Path, secs: u64) {
        let f = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        f.set_modified(std::time::SystemTime::now() - Duration::from_secs(secs)).unwrap();
    }

    #[test]
    fn an_empty_lock_file_is_held_while_fresh_and_taken_over_after_five_seconds() {
        let d = tempfile::tempdir().unwrap();
        let running = |_: ProcessId| Presence::Running;
        let a = Locks {
            dir: d.path().into(),
            me: me(10),
            presence: &running,
        };
        let file = d.path().join(file_name("t"));
        std::fs::write(&file, "").unwrap();
        let e = acquire(&a, "t").unwrap_err();
        assert_eq!(
            e,
            LockError::Held {
                pid: 0,
                path: file.clone()
            },
            "the error carries the lock path"
        );
        set_age(&file, 30);
        let l = acquire(&a, "t").unwrap();
        assert!(std::fs::read_to_string(&file).unwrap().starts_with("10 "));
        drop(l);
    }

    /// A lock file that cannot be read is held, however old it is, at the first look and at the one right before it is removed. The reader is the
    /// test's own, so it fails on every system and for root too. The way out that the text names works.
    #[test]
    fn a_lock_file_that_cannot_be_read_is_held_and_says_what_to_do() {
        for fails_at in [1, 2] {
            let d = tempfile::tempdir().unwrap();
            let running = |_: ProcessId| Presence::Running;
            let a = Locks {
                dir: d.path().into(),
                me: me(10),
                presence: &running,
            };
            let file = d.path().join(file_name("t"));
            std::fs::write(&file, "").unwrap();
            set_age(&file, 30);
            let looks = std::cell::Cell::new(0);
            let read = |p: &Path| {
                looks.set(looks.get() + 1);
                match looks.get() == fails_at {
                    true => Err(std::io::Error::other("the disk is slow")),
                    false => std::fs::read_to_string(p),
                }
            };
            let Err(LockError::NotKnown(why)) = acquire_reading(&a, "t", &read) else {
                panic!("look {fails_at}: it is not held");
            };
            for part in [&*file.to_string_lossy(), "the disk is slow", "is not known"] {
                assert!(why.contains(part), "{part}: {why}");
            }
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "", "look {fails_at}: the file stays");
            std::fs::remove_file(&file).unwrap();
            assert!(acquire(&a, "t").is_ok(), "look {fails_at}");
        }
    }

    /// Two waiters find one old empty lock. The first takes it over and makes its own while the second is about to look again: the second finds the
    /// file gone, starts again and is told who holds the lock. The fresh lock stays.
    #[test]
    fn a_lock_that_is_gone_at_the_second_look_is_not_an_empty_one() {
        let d = tempfile::tempdir().unwrap();
        let running = |_: ProcessId| Presence::Running;
        let locks = |pid| Locks {
            dir: d.path().into(),
            me: me(pid),
            presence: &running,
        };
        let file = d.path().join(file_name("t"));
        std::fs::write(&file, "").unwrap();
        set_age(&file, 30);
        let (looks, first) = (std::cell::Cell::new(0), std::cell::RefCell::new(None));
        let read = |p: &Path| {
            looks.set(looks.get() + 1);
            if looks.get() != 2 {
                return std::fs::read_to_string(p);
            }
            std::fs::remove_file(p)?;
            let gone = std::fs::read_to_string(p);
            *first.borrow_mut() = Some(acquire(&locks(10), "t").unwrap());
            gone
        };
        let second = acquire_reading(&locks(20), "t", &read);
        assert!(matches!(second, Err(LockError::Held { pid: 10, .. })), "{second:?}");
        assert!(std::fs::read_to_string(&file).unwrap().starts_with("10 "), "the fresh lock stays");
    }

    /// The holder is gone and its file can't be removed: that is said with the reason, and the lock is not taken.
    #[test]
    fn a_stale_lock_that_cannot_be_removed_is_not_taken_and_says_why() {
        let d = tempfile::tempdir().unwrap();
        let gone = |_: ProcessId| Presence::Gone;
        let locks = Locks {
            dir: d.path().into(),
            me: me(20),
            presence: &gone,
        };
        let file = d.path().join(file_name("t"));
        std::fs::write(&file, "10 1\nt\n").unwrap();
        // After the last look a folder takes its place, which no removal of a file takes away.
        let looks = std::cell::Cell::new(0);
        let read = |p: &Path| {
            looks.set(looks.get() + 1);
            let text = std::fs::read_to_string(p);
            if looks.get() == 2 {
                std::fs::remove_file(p)?;
                std::fs::create_dir(p)?;
            }
            text
        };
        let taken = acquire_reading(&locks, "t", &read);
        assert!(
            matches!(&taken, Err(LockError::Io(why)) if why.contains("is gone, but the file can't be removed")),
            "{taken:?}"
        );
        assert_eq!(looks.get(), 2);
    }

    /// A lock that its holder lets go before the first look is free.
    #[test]
    fn a_lock_that_is_gone_at_the_first_look_is_free() {
        let d = tempfile::tempdir().unwrap();
        let running = |_: ProcessId| Presence::Running;
        let a = Locks {
            dir: d.path().into(),
            me: me(10),
            presence: &running,
        };
        let file = d.path().join(file_name("t"));
        std::fs::write(&file, "").unwrap();
        let read = |p: &Path| {
            std::fs::remove_file(p)?;
            std::fs::read_to_string(p)
        };
        assert!(acquire_reading(&a, "t", &read).is_ok());
    }

    /// An empty lock whose time lies ahead of the clock has no age: that is said, and a few seconds ahead count as fresh.
    #[test]
    fn an_empty_lock_from_the_future_is_not_known_and_one_just_ahead_is_fresh() {
        let d = tempfile::tempdir().unwrap();
        let running = |_: ProcessId| Presence::Running;
        let a = Locks {
            dir: d.path().into(),
            me: me(10),
            presence: &running,
        };
        let file = d.path().join(file_name("t"));
        for (ahead, known) in [(3600, false), (4, true)] {
            std::fs::write(&file, "").unwrap();
            let f = std::fs::OpenOptions::new().write(true).open(&file).unwrap();
            f.set_modified(std::time::SystemTime::now() + Duration::from_secs(ahead)).unwrap();
            match acquire(&a, "t") {
                Err(LockError::Held { pid: 0, .. }) if known => {}
                Err(LockError::NotKnown(why)) if !known => assert!(why.contains("ahead of the clock"), "{why}"),
                other => panic!("{ahead} s ahead: {other:?}"),
            }
        }
    }

    /// The same through the real reader: an old file that is no text.
    #[test]
    fn an_old_lock_file_that_is_no_text_is_not_taken() {
        let d = tempfile::tempdir().unwrap();
        let running = |_: ProcessId| Presence::Running;
        let a = Locks {
            dir: d.path().into(),
            me: me(10),
            presence: &running,
        };
        let file = d.path().join(file_name("t"));
        std::fs::write(&file, b"\xff").unwrap();
        set_age(&file, 30);
        assert!(matches!(acquire(&a, "t"), Err(LockError::NotKnown(_))));
        assert_eq!(std::fs::read(&file).unwrap(), b"\xff");
    }

    /// A taker that is only paused (a sleeping laptop, a stopped process) still holds its takeover: another waiter must not take
    /// the takeover file over for its age, or both remove the lock (rule 105 (2); C187). The takeover is a kernel lock,
    /// held by the open file, so an old file whose holder lives is held.
    #[test]
    fn a_paused_taker_keeps_its_takeover_however_old_its_file_is() {
        let d = tempfile::tempdir().unwrap();
        let gone = |_: ProcessId| Presence::Gone;
        let a = Locks {
            dir: d.path().into(),
            me: me(10),
            presence: &gone,
        };
        std::mem::forget(acquire(&a, "t").unwrap());
        let file = d.path().join(file_name("t"));
        let take = file.with_extension("take");
        let paused = match paddock_proc::InstanceLock::claim(&take).unwrap() {
            paddock_proc::Claim::Acquired(l) => l,
            other => panic!("{other:?}"),
        };
        set_age(&take, 30);
        let b = Locks {
            dir: d.path().into(),
            me: me(11),
            presence: &gone,
        };
        assert!(matches!(acquire(&b, "t").unwrap_err(), LockError::Held { .. }));
        assert!(take.try_exists().unwrap(), "the paused taker's takeover file stays");
        assert!(
            std::fs::read_to_string(&file).unwrap().starts_with("10 "),
            "and the lock is untouched"
        );
        drop(paused);
        assert!(acquire(&b, "t").is_ok(), "once its holder ends the takeover is free");
    }

    /// A takeover file left by a crashed taker holds nothing: the kernel dropped its lock with the process, so the next waiter takes
    /// over at once, not after an age.
    #[test]
    fn a_takeover_file_left_by_a_crashed_taker_does_not_block() {
        let d = tempfile::tempdir().unwrap();
        let gone = |_: ProcessId| Presence::Gone;
        let a = Locks {
            dir: d.path().into(),
            me: me(10),
            presence: &gone,
        };
        std::mem::forget(acquire(&a, "t").unwrap());
        let file = d.path().join(file_name("t"));
        std::fs::write(file.with_extension("take"), "").unwrap();
        let b = Locks {
            dir: d.path().into(),
            me: me(11),
            presence: &gone,
        };
        let l = acquire(&b, "t").unwrap();
        assert!(std::fs::read_to_string(&file).unwrap().starts_with("11 "));
        drop(l);
    }

    #[test]
    fn a_failed_write_leaves_no_lock_file_behind() {
        let d = tempfile::tempdir().unwrap();
        let running = |_: ProcessId| Presence::Running;
        let a = Locks {
            dir: d.path().join("sub"),
            me: me(10),
            presence: &running,
        };
        std::fs::create_dir_all(&a.dir).unwrap();
        // A directory where the private file goes makes the write fail.
        let tmp = a.dir.join(file_name("t")).with_extension(format!("tmp{}", std::process::id()));
        std::fs::create_dir(&tmp).unwrap();
        assert!(matches!(acquire(&a, "t"), Err(LockError::Io(_))));
        assert!(!a.dir.join(file_name("t")).try_exists().unwrap(), "no half-written lock");
    }

    fn wt<'a>(dir: &Path, root: &str, pid: u32, presence: &'a dyn Fn(ProcessId) -> Presence) -> WorktreeLocks<'a> {
        WorktreeLocks {
            dir: dir.into(),
            root: PathBuf::from(root),
            me: me(pid),
            now_unix: 1_000,
            owner: String::new(),
            presence,
        }
    }

    fn owned<'a>(dir: &Path, root: &str, pid: u32, owner: &str, presence: &'a dyn Fn(ProcessId) -> Presence) -> WorktreeLocks<'a> {
        WorktreeLocks {
            owner: owner.into(),
            ..wt(dir, root, pid, presence)
        }
    }

    #[test]
    fn a_second_wait_in_one_worktree_is_refused_naming_the_first_and_the_first_is_unaffected() {
        let d = tempfile::tempdir().unwrap();
        let running = |_: ProcessId| Presence::Running;
        let first = acquire_worktree(&wt(d.path(), "/w/one", 10, &running), "pid:7", 300).unwrap();
        let later = WorktreeLocks {
            now_unix: 1_100,
            ..wt(d.path(), "/w/one", 11, &running)
        };
        for _ in 0..2 {
            let WorktreeError::Held { holder: Ok(Some(h)), .. } = acquire_worktree(&later, "pid:8", 60).unwrap_err() else {
                panic!("the second wait names the first");
            };
            assert_eq!((h.id, h.target.as_str(), h.max_secs, h.began_unix), (me(10), "pid:7", 300, 1_000));
            assert_eq!(h.left_secs(1_100), 200);
        }
        assert!(
            paddock_testkit::path::is_file(&first.info),
            "the first one is untouched by the refusals"
        );
        assert_eq!(std::fs::read_to_string(&first.info).unwrap(), first.mine);
    }

    #[test]
    fn waits_in_different_worktrees_both_run() {
        let d = tempfile::tempdir().unwrap();
        let running = |_: ProcessId| Presence::Running;
        let _a = acquire_worktree(&wt(d.path(), "/w/one", 10, &running), "t", 60).unwrap();
        assert!(acquire_worktree(&wt(d.path(), "/w/two", 11, &running), "t", 60).is_ok());
    }

    #[test]
    fn the_lock_of_a_dead_holder_is_taken_over_and_a_gone_description_is_never_shown_as_running() {
        let d = tempfile::tempdir().unwrap();
        let gone = |_: ProcessId| Presence::Gone;
        let running = |_: ProcessId| Presence::Running;
        // A holder that died (or was killed): its description is left behind, the kernel lock is not.
        let dead = acquire_worktree(&wt(d.path(), "/w/one", 10, &running), "old", 60).unwrap();
        let info = dead.info.clone();
        std::mem::forget(dead);
        let left = std::fs::read_to_string(&info).unwrap();
        // The kernel lock above is still held by this test process, so the taker is refused, but a description naming a gone
        // process is not reported as a running waiter.
        let err = acquire_worktree(&wt(d.path(), "/w/one", 11, &gone), "new", 60).unwrap_err();
        assert!(matches!(err, WorktreeError::Held { holder: Ok(None), .. }), "{err:?}");
        assert_eq!(std::fs::read_to_string(&info).unwrap(), left);
        // Another worktree's lock folder, with only the left-behind description (nobody holds the lock): taken over.
        let e = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(e.path().join("worktrees")).unwrap();
        let path = e.path().join("worktrees").join(file_name("/w/one")).with_extension("info");
        std::fs::write(&path, &left).unwrap();
        let taken = acquire_worktree(&wt(e.path(), "/w/one", 12, &gone), "new", 60).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), taken.mine);
        assert!(taken.mine.starts_with("12 "), "{}", taken.mine);
    }

    /// A folder where the file belongs can't be read, on any system and for any user.
    fn unreadable(file: &Path) {
        std::fs::remove_file(file).unwrap();
        std::fs::create_dir(file).unwrap();
    }

    #[test]
    fn a_running_wait_whose_description_cannot_be_read_is_not_one_that_has_said_nothing_yet() {
        let d = tempfile::tempdir().unwrap();
        let running = |_: ProcessId| Presence::Running;
        let first = acquire_worktree(&wt(d.path(), "/w/one", 10, &running), "t", 60).unwrap();
        unreadable(&first.info);
        let (end, said) = waiting(&wt(d.path(), "/w/one", 11, &running), "t", &mut |_| false);
        assert!(matches!(end, Err(WaitingError::GaveUp { holder: None, .. })), "{end:?}");
        assert!(said[0].starts_with("waiting for somebody: Some("), "{said:?}");
        let stays = let_go(&first.info, &first.mine).unwrap();
        assert!(
            stays.contains(&first.info.display().to_string()) && stays.ends_with("delete it"),
            "{stays}"
        );
        // The controls: nothing written yet, and a file of another wait.
        crate::safe_remove::delete_folder(&first.info).unwrap();
        let (_, said) = waiting(&wt(d.path(), "/w/one", 11, &running), "t", &mut |_| false);
        assert_eq!(said, ["waiting for somebody: None"]);
        std::fs::write(&first.info, "another wait's").unwrap();
        assert_eq!(let_go(&first.info, &first.mine), None);
        assert!(paddock_testkit::path::is_file(&first.info), "it is not this wait's to remove");
    }

    #[test]
    fn a_joined_wait_whose_result_cannot_be_read_says_so_and_looks_itself() {
        let d = tempfile::tempdir().unwrap();
        let running = |_: ProcessId| Presence::Running;
        let mut first = Some(acquire_worktree(&wt(d.path(), "/w/one", 10, &running), "t", 60).unwrap());
        let (end, said) = waiting(&wt(d.path(), "/w/one", 11, &running), "t", &mut |_| {
            if let Some(first) = first.take() {
                std::fs::create_dir(&first.result).unwrap();
            }
            true
        });
        assert!(matches!(end, Ok(Slot::Taken { .. })), "{end:?}");
        assert!(said[1].starts_with("the result of pid 10 can't be read"), "{said:?}");
    }

    #[test]
    fn the_worktree_lock_is_released_when_the_holder_is_dropped() {
        let d = tempfile::tempdir().unwrap();
        let running = |_: ProcessId| Presence::Running;
        let l = acquire_worktree(&wt(d.path(), "/w/one", 10, &running), "t", 60).unwrap();
        let info = l.info.clone();
        drop(l);
        assert!(!info.try_exists().unwrap(), "its description goes with it");
        assert!(acquire_worktree(&wt(d.path(), "/w/one", 11, &running), "t", 60).is_ok());
    }

    fn waiting(l: &WorktreeLocks<'_>, target: &str, pause: &mut dyn FnMut(Duration) -> bool) -> (Result<Slot, WaitingError>, Vec<String>) {
        waiting_accepting(l, target, &|_| true, pause)
    }

    fn waiting_accepting(
        l: &WorktreeLocks<'_>,
        target: &str,
        accepts: &dyn Fn(&Shared) -> bool,
        pause: &mut dyn FnMut(Duration) -> bool,
    ) -> (Result<Slot, WaitingError>, Vec<String>) {
        let mut said = Vec::new();
        let r = acquire_worktree_waiting(l, target, 60, accepts, pause, &mut |s| {
            said.push(match s {
                Said::Joining(h) => format!("joining pid {}", h.id.pid()),
                Said::Waiting(h) => format!("waiting for this worktree's running wait: pid {}", h.id.pid()),
                Said::WaitingForSomebody(why) => format!("waiting for somebody: {why:?}"),
                Said::ResultUnread(h, why) => format!("the result of pid {} can't be read: {why}", h.id.pid()),
                Said::NothingShared(h) => format!("no result to share from pid {}", h.id.pid()),
                Said::OldEvent(h) => format!("old event from pid {}", h.id.pid()),
            })
        });
        (r, said)
    }

    /// User decision 738: a wait for the target the running wait has joins it and ends with its result; it takes no slot of its own.
    #[test]
    fn a_wait_for_the_same_target_joins_the_running_one_and_ends_with_its_result() {
        let d = tempfile::tempdir().unwrap();
        let running = |_: ProcessId| Presence::Running;
        let mut first = Some(acquire_worktree(&owned(d.path(), "/w/one", 10, "agent-a", &running), "pid:7", 300).unwrap());
        let mut looks = 0;
        let mut pause = |_: Duration| {
            looks += 1;
            if looks == 2
                && let Some(f) = first.take()
            {
                f.share(&Shared {
                    ok: true,
                    detail: "pid 7 exited".into(),
                    position: None,
                })
                .unwrap();
            }
            true
        };
        let (r, said) = waiting(&owned(d.path(), "/w/one", 11, "agent-b", &running), "pid:7", &mut pause);
        let Ok(Slot::Joined { holder, result }) = r else {
            panic!("joined: {r:?}");
        };
        assert_eq!((holder.id, result.ok, result.detail.as_str()), (me(10), true, "pid 7 exited"));
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].contains("joining") && said[0].contains("pid 10"), "{said:?}");
    }

    /// A holder's result that the joined wait refuses (an event from before it began) is no answer: it takes the lock and looks itself, and
    /// says why; the same result accepted ends it as before.
    #[test]
    fn a_joined_wait_refuses_a_result_that_is_older_than_itself_and_looks_itself() {
        for (position, taken) in [(Some(5), true), (Some(50), false), (None, false)] {
            let d = tempfile::tempdir().unwrap();
            let running = |_: ProcessId| Presence::Running;
            let mut first = Some(acquire_worktree(&owned(d.path(), "/w/one", 10, "agent-a", &running), "file:x", 300).unwrap());
            let mut pause = |_: Duration| {
                if let Some(f) = first.take() {
                    f.share(&Shared {
                        ok: true,
                        detail: "line matched: ready".into(),
                        position,
                    })
                    .unwrap();
                }
                true
            };
            // The joined wait began at byte 20: an event ending at byte 5 is old, one ending at 50 is its own.
            let accepts = |r: &Shared| r.position.is_none_or(|end| end > 20);
            let (r, said) = waiting_accepting(&owned(d.path(), "/w/one", 11, "agent-b", &running), "file:x", &accepts, &mut pause);
            if taken {
                assert!(matches!(r, Ok(Slot::Taken { .. })), "{r:?}");
                assert!(said.iter().any(|s| s.contains("old event from pid 10")), "{said:?}");
            } else {
                assert!(matches!(r, Ok(Slot::Joined { .. })), "{position:?}: {r:?}");
            }
        }
    }

    /// A joined wait whose holder ended with nothing to share (its own --max, a stop) takes the slot and looks itself; a result another
    /// holder left (a stale file) is never read as the joined one's.
    #[test]
    fn a_joined_wait_whose_holder_shared_nothing_takes_the_slot_and_a_stale_result_is_not_its() {
        let d = tempfile::tempdir().unwrap();
        let running = |_: ProcessId| Presence::Running;
        let earlier = acquire_worktree(&owned(d.path(), "/w/one", 9, "", &running), "pid:7", 300).unwrap();
        earlier
            .share(&Shared {
                ok: false,
                detail: "old".into(),
                position: None,
            })
            .unwrap();
        drop(earlier);
        let mut first = Some(acquire_worktree(&owned(d.path(), "/w/one", 10, "", &running), "pid:7", 300).unwrap());
        let mut pause = |_: Duration| {
            first = None;
            true
        };
        let (r, said) = waiting(&owned(d.path(), "/w/one", 11, "", &running), "pid:7", &mut pause);
        let Ok(Slot::Taken { lock, waited_for }) = r else {
            panic!("taken: {r:?}");
        };
        assert_eq!(waited_for.map(|h| h.id), Some(me(10)));
        assert!(lock.mine.starts_with("11 "));
        assert!(said.iter().any(|s| s.contains("no result to share")), "{said:?}");
    }

    /// A wait for another target waits for the lock, saying so once, and gives up when its own --max passes (ER-32: never unbounded);
    /// the running wait is never asked to end.
    #[test]
    fn a_wait_for_another_target_waits_naming_the_holder_once_and_gives_up_at_its_max() {
        let d = tempfile::tempdir().unwrap();
        let running = |_: ProcessId| Presence::Running;
        let first = acquire_worktree(&owned(d.path(), "/w/one", 10, "agent-a", &running), "pid:7", 300).unwrap();
        let mut looks = 0;
        let (r, said) = waiting(&owned(d.path(), "/w/one", 11, "agent-a", &running), "pid:8", &mut |_| {
            looks += 1;
            looks < 3
        });
        let Err(WaitingError::GaveUp { holder: Some(h), .. }) = r else {
            panic!("gave up: {r:?}");
        };
        assert_eq!((h.id, h.target.as_str()), (me(10), "pid:7"));
        assert_eq!(said.len(), 1, "one line for the whole wait: {said:?}");
        assert!(said[0].contains("waiting for this worktree's running wait") && said[0].contains("pid 10"));
        assert_eq!(
            std::fs::read_to_string(&first.info).unwrap(),
            first.mine,
            "the running wait is untouched"
        );
    }

    #[test]
    fn a_gone_holder_is_taken_over_without_waiting() {
        let e = tempfile::tempdir().unwrap();
        let gone = |_: ProcessId| Presence::Gone;
        let running = |_: ProcessId| Presence::Running;
        // The description a dead waiter left behind; nobody holds the kernel lock.
        let dead = acquire_worktree(&owned(e.path(), "/w/one", 10, "agent-a", &running), "old", 60).unwrap();
        let left = std::fs::read_to_string(&dead.info).unwrap();
        let info = dead.info.clone();
        drop(dead);
        std::fs::write(&info, left).unwrap();
        let (r, said) = waiting(&owned(e.path(), "/w/one", 12, "agent-a", &gone), "new", &mut |_| {
            panic!("a gone holder is not waited for")
        });
        let Ok(Slot::Taken { lock, waited_for: None }) = r else {
            panic!("taken: {r:?}");
        };
        assert!(said.is_empty());
        assert!(std::fs::read_to_string(&lock.info).unwrap().starts_with("12 "));
    }
}
