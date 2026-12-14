//! One waiter per target for `dev wait` (ER-32's second instance: stacked waiters on one event held the machine's load).
//!
//! A waiter takes a small lock file per target under `<git-common-dir>/paddock/waits/`, holding its pid and start time. A
//! second waiter on the same target exits at once with the first one's pid and the next step. The file is removed when the
//! waiter ends; a file whose process is proven gone (pid and start time, rule 53) is taken over. A holder that cannot be
//! looked at counts as running, so a lock is never taken from a process that might still wait. The takeover itself is guarded
//! by a kernel lock on a second file (rule 105 (2)), never by that file's existence or age.

use paddock_ci_config::settings::PADDOCK_WAIT_STATE;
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
    /// Another waiter holds it (`pid` 0: a lock file that cannot be read yet, or a takeover in progress).
    Held {
        /// Its pid.
        pid: u32,
        /// The lock file, for the hint.
        path: PathBuf,
    },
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

fn older_than(path: &Path, d: Duration) -> bool {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age > d)
}

/// Creates `path` with `content` in one atomic step (write a private file, then hard-link it to `path`), so a reader never sees
/// an empty or half-written lock and two creators never both succeed.
fn create_atomic(path: &Path, content: &str) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    let written = std::fs::write(&tmp, content);
    // conformance: not-a-program — a lock file, published by a link so two creators never both succeed; never run
    let linked = written.and_then(|_| std::fs::hard_link(&tmp, path));
    let _ = std::fs::remove_file(&tmp);
    linked
}

/// Takes the lock for `target`, or says who holds it.
///
/// A stale lock (its process proven gone, or an empty file older than [`EMPTY_STALE`]) is taken over under a kernel lock on a
/// second file, `<lock>.take` (`paddock_proc::InstanceLock`, held by the open file and dropped by the kernel when its holder
/// ends, so a paused holder keeps it and a crashed one loses it, whatever the file's age): of two waiters that both found the lock
/// stale only one removes it, and the other reports the lock as held, so a fresh lock is never removed by the loser. The takeover
/// file is never removed: removing it would let a second waiter lock a new file while the first still holds the old one.
pub fn acquire(locks: &Locks<'_>, target: &str) -> Result<WaitLock, LockError> {
    std::fs::create_dir_all(&locks.dir).map_err(|e| LockError::Io(format!("{}: {e}", locks.dir.display())))?;
    let path = locks.dir.join(file_name(target));
    let mine = format!("{} {}\n{target}\n", locks.me.pid(), locks.me.started().as_micros());
    let held = |pid| LockError::Held { pid, path: path.clone() };
    for _ in 0..2 {
        match create_atomic(&path, &mine) {
            Ok(()) => return Ok(WaitLock { path, mine }),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(LockError::Io(format!("{}: {e}", path.display()))),
        }
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        match parse(&text) {
            Some(id) if (locks.presence)(id) != Presence::Gone => return Err(held(id.pid())),
            // Nothing readable in it: a writer of an older version may be mid-write; after EMPTY_STALE it was left behind.
            None if !older_than(&path, EMPTY_STALE) => return Err(held(0)),
            _ => {}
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
        let again = std::fs::read_to_string(&path).unwrap_or_default();
        if again != text {
            return Err(held(0));
        }
        let _ = std::fs::remove_file(&path);
    }
    Err(held(0))
}

impl Drop for WaitLock {
    fn drop(&mut self) {
        if std::fs::read_to_string(&self.path).is_ok_and(|t| t == self.mine) {
            let _ = std::fs::remove_file(&self.path);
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
    /// Who asks, as the caller declares itself (`PADDOCK_AGENT_ID`; empty: the coordinator). A wait from the owner a running holder
    /// already has supersedes it; one from any other owner is refused (user decision 403).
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
    /// Where a newer wait of the same owner leaves its request (`<lock>.supersede`).
    request: PathBuf,
}

/// Why the worktree's lock was not taken.
#[derive(Debug, PartialEq, Eq)]
pub enum WorktreeError {
    /// Another waiter in this worktree holds it. `holder` is what it wrote about itself; `None` when that is not readable yet
    /// (it has just taken the lock) or names a process that is gone.
    Held {
        /// The running waiter, if known.
        holder: Option<Holder>,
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
    let folder = l.dir.join("worktrees");
    let path = folder.join(file_name(&l.root.display().to_string()));
    let info = path.with_extension("info");
    let held = match InstanceLock::claim(&path) {
        Ok(Claim::Acquired(h)) => h,
        Ok(Claim::Held) => {
            let holder = std::fs::read_to_string(&info)
                .ok()
                .and_then(|t| Holder::parse(&t))
                .filter(|h| (l.presence)(h.id) != Presence::Gone);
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
    // A request left for an earlier holder (its asker gave up, or it ended another way) must not end this wait.
    let _ = std::fs::remove_file(path.with_extension("supersede"));
    // Written whole and renamed in (`paddock_env::write_atomic`, C169), so a reader sees the old holder's text or this one's, never half of it.
    if let Err(e) = paddock_env::write_atomic(&info, mine.as_bytes(), false) {
        return Err(WorktreeError::Io(format!("{}: {e}", info.display())));
    }
    let request = path.with_extension("supersede");
    Ok(WorktreeLock {
        _held: held,
        info,
        mine,
        request,
    })
}

impl WorktreeLock {
    /// The target of the newer wait of the same owner that asked this one to end, if one did (user decision 403). Read by the holder's
    /// poll loop; a holder that sees it ends as "superseded" and drops the lock, which lets the asker take it.
    pub fn superseded_by(&self) -> Option<String> {
        let text = std::fs::read_to_string(&self.request).ok()?;
        text.lines().next().map(str::to_string)
    }
}

/// How long a wait that asked the holder to end pauses between two looks, and how many looks it makes (each look also waits a moment for
/// the kernel lock, so about a minute in all: a holder looks at its probe every poll interval, 15 s at most, so this is a hang detector with
/// a wide margin, not a speed limit; ER-12).
pub const SUPERSEDE_LOOK: Duration = Duration::from_millis(100);
/// See [`SUPERSEDE_LOOK`].
pub const SUPERSEDE_LOOKS: u32 = 120;

/// What [`acquire_worktree_superseding`] did.
#[derive(Debug)]
pub struct Taken {
    /// The lock.
    pub lock: WorktreeLock,
    /// The wait of the same owner this one ended, if it had to.
    pub superseded: Option<Holder>,
}

/// Leaves the request that the running wait `holder` end: the target of the newer wait, in `<lock>.supersede`.
fn request_supersede(l: &WorktreeLocks<'_>, target: &str) -> std::io::Result<()> {
    let path = l
        .dir
        .join("worktrees")
        .join(file_name(&l.root.display().to_string()))
        .with_extension("supersede");
    paddock_env::write_atomic(&path, format!("{target}\n").as_bytes(), false).map_err(std::io::Error::other)
}

/// [`acquire_worktree`], except that a running holder of the same owner is asked to end and its slot is then taken: the older wait
/// prints "superseded by <target>" and exits not-measured (user decision 403). A holder of another owner is refused as before, and a
/// holder that is gone, or one that cannot be named, is never asked anything. `pause` runs between two looks at the lock (the
/// caller's clock sleeps there); after `looks` ([`SUPERSEDE_LOOKS`] in a real wait) looks the holder is reported as holding it, so the wait never hangs.
pub fn acquire_worktree_superseding(
    l: &WorktreeLocks<'_>,
    target: &str,
    max_secs: u64,
    looks: u32,
    pause: &mut dyn FnMut(Duration),
) -> Result<Taken, WorktreeError> {
    let mut asked: Option<Holder> = None;
    for _ in 0..looks {
        match acquire_worktree(l, target, max_secs) {
            Ok(lock) => return Ok(Taken { lock, superseded: asked }),
            Err(WorktreeError::Held { holder: Some(h), .. }) if h.owner == l.owner => {
                if asked.is_none() {
                    request_supersede(l, target).map_err(|e| WorktreeError::Io(e.to_string()))?;
                    asked = Some(h);
                }
                pause(SUPERSEDE_LOOK);
            }
            Err(e) => return Err(e),
        }
    }
    acquire_worktree(l, target, max_secs).map(|lock| Taken { lock, superseded: asked })
}

impl Drop for WorktreeLock {
    fn drop(&mut self) {
        // Only this waiter's own description is removed; the lock file stays (removing it would split the lock in two).
        if std::fs::read_to_string(&self.info).is_ok_and(|t| t == self.mine) {
            let _ = std::fs::remove_file(&self.info);
        }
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
        let first = acquire(&a, "plock:x").unwrap();
        assert_eq!(
            acquire(&b, "plock:x").unwrap_err(),
            LockError::Held {
                pid: 10,
                path: d.path().join(file_name("plock:x"))
            }
        );
        assert!(acquire(&b, "plock:y").is_ok(), "another target is free");
        drop(first);
        assert!(acquire(&b, "plock:x").is_ok(), "released on exit");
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
        assert!(!d.path().join(file_name("t")).exists());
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
        assert!(d.path().join(file_name("t")).exists());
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
        assert!(take.exists(), "the paused taker's takeover file stays");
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
        assert!(!a.dir.join(file_name("t")).exists(), "no half-written lock");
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
            let WorktreeError::Held { holder: Some(h), .. } = acquire_worktree(&later, "pid:8", 60).unwrap_err() else {
                panic!("the second wait names the first");
            };
            assert_eq!((h.id, h.target.as_str(), h.max_secs, h.began_unix), (me(10), "pid:7", 300, 1_000));
            assert_eq!(h.left_secs(1_100), 200);
        }
        assert!(first.info.is_file(), "the first one is untouched by the refusals");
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
        assert!(matches!(err, WorktreeError::Held { holder: None, .. }), "{err:?}");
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

    #[test]
    fn the_worktree_lock_is_released_when_the_holder_is_dropped() {
        let d = tempfile::tempdir().unwrap();
        let running = |_: ProcessId| Presence::Running;
        let l = acquire_worktree(&wt(d.path(), "/w/one", 10, &running), "t", 60).unwrap();
        let info = l.info.clone();
        drop(l);
        assert!(!info.exists(), "its description goes with it");
        assert!(acquire_worktree(&wt(d.path(), "/w/one", 11, &running), "t", 60).is_ok());
    }

    /// User decision 403: a new wait of the same owner ends the older one and takes its slot.
    #[test]
    fn a_wait_of_the_same_owner_supersedes_the_running_one_and_takes_the_slot() {
        let d = tempfile::tempdir().unwrap();
        let running = |_: ProcessId| Presence::Running;
        let mut first = Some(acquire_worktree(&owned(d.path(), "/w/one", 10, "agent-a", &running), "pid:7", 300).unwrap());
        let mut seen = None;
        let mut pause = |_: Duration| {
            // The older wait sees the request in its poll loop, ends and drops its lock.
            if let Some(f) = &first {
                seen = f.superseded_by();
            }
            if seen.is_some() {
                first = None;
            }
        };
        let taken = acquire_worktree_superseding(
            &owned(d.path(), "/w/one", 11, "agent-a", &running),
            "pid:8",
            60,
            SUPERSEDE_LOOKS,
            &mut pause,
        )
        .unwrap();
        assert_eq!(seen.as_deref(), Some("pid:8"), "the older wait was told what superseded it");
        assert_eq!(taken.superseded.map(|h| (h.id, h.target)), Some((me(10), "pid:7".to_string())));
        assert_eq!(
            taken.lock.superseded_by(),
            None,
            "the request ends with the old holder, not the new one"
        );
        assert!(std::fs::read_to_string(&taken.lock.info).unwrap().starts_with("11 "));
    }

    #[test]
    fn a_wait_of_another_owner_is_refused_and_the_running_one_is_not_asked_to_end() {
        let d = tempfile::tempdir().unwrap();
        let running = |_: ProcessId| Presence::Running;
        let first = acquire_worktree(&owned(d.path(), "/w/one", 10, "agent-a", &running), "pid:7", 300).unwrap();
        let mut paused = 0;
        let err = acquire_worktree_superseding(
            &owned(d.path(), "/w/one", 11, "agent-b", &running),
            "pid:8",
            60,
            SUPERSEDE_LOOKS,
            &mut |_| paused += 1,
        )
        .unwrap_err();
        let WorktreeError::Held { holder: Some(h), .. } = err else {
            panic!("another owner is refused naming the holder: {err:?}");
        };
        assert_eq!((h.id, h.owner.as_str()), (me(10), "agent-a"));
        assert_eq!(paused, 0, "no waiting for a holder that is not ours");
        assert_eq!(first.superseded_by(), None, "and no request was left");
    }

    #[test]
    fn the_coordinator_without_an_id_supersedes_only_its_own_waits() {
        let d = tempfile::tempdir().unwrap();
        let running = |_: ProcessId| Presence::Running;
        let first = acquire_worktree(&owned(d.path(), "/w/one", 10, "", &running), "pid:7", 300).unwrap();
        let other = acquire_worktree_superseding(
            &owned(d.path(), "/w/one", 11, "agent-a", &running),
            "pid:8",
            60,
            SUPERSEDE_LOOKS,
            &mut |_| {},
        );
        assert!(matches!(other, Err(WorktreeError::Held { .. })));
        assert_eq!(first.superseded_by(), None);
    }

    #[test]
    fn a_holder_that_never_ends_is_reported_after_the_bound_not_waited_for_ever() {
        let d = tempfile::tempdir().unwrap();
        let running = |_: ProcessId| Presence::Running;
        let first = acquire_worktree(&owned(d.path(), "/w/one", 10, "agent-a", &running), "pid:7", 300).unwrap();
        let mut pauses = 0u32;
        let err = acquire_worktree_superseding(&owned(d.path(), "/w/one", 11, "agent-a", &running), "pid:8", 60, 3, &mut |_| {
            pauses += 1
        });
        assert!(matches!(err, Err(WorktreeError::Held { .. })));
        assert_eq!(pauses, 3);
        assert_eq!(first.superseded_by().as_deref(), Some("pid:8"));
    }

    #[test]
    fn a_gone_holder_of_the_same_owner_is_taken_over_without_asking_or_waiting() {
        let e = tempfile::tempdir().unwrap();
        let gone = |_: ProcessId| Presence::Gone;
        let running = |_: ProcessId| Presence::Running;
        // The description a dead waiter left behind; nobody holds the kernel lock.
        let dead = acquire_worktree(&owned(e.path(), "/w/one", 10, "agent-a", &running), "old", 60).unwrap();
        let left = std::fs::read_to_string(&dead.info).unwrap();
        let info = dead.info.clone();
        drop(dead);
        std::fs::write(&info, left).unwrap();
        let taken = acquire_worktree_superseding(&owned(e.path(), "/w/one", 12, "agent-a", &gone), "new", 60, 3, &mut |_| {
            panic!("a gone holder is not waited for")
        })
        .unwrap();
        assert!(taken.superseded.is_none());
        assert!(std::fs::read_to_string(&taken.lock.info).unwrap().starts_with("12 "));
    }

    #[test]
    fn a_request_left_for_an_earlier_holder_does_not_end_the_next_wait() {
        let d = tempfile::tempdir().unwrap();
        let running = |_: ProcessId| Presence::Running;
        let l = owned(d.path(), "/w/one", 10, "agent-a", &running);
        std::fs::create_dir_all(d.path().join("worktrees")).unwrap();
        request_supersede(&l, "pid:stale").unwrap();
        let fresh = acquire_worktree(&l, "pid:7", 60).unwrap();
        assert_eq!(fresh.superseded_by(), None);
    }
}
