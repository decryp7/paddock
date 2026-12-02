//! One instance per data folder, decided by a held OS lock. The holder keeps an exclusive lock on a file for as long as
//! it runs (`File::try_lock`: `flock` on Unix, `LockFileEx` on Windows); the kernel drops the lock when the process ends,
//! however it ends, so a lock is never stale and nothing reclaims it. This is the authority for "is one running here?"
//! (rule 53: hold the thing itself, never trust a pid read earlier). A discovery file ([`crate::hint`]) only says how to
//! reach the holder.
#![cfg_attr(
    not(test),
    deny(
        clippy::let_underscore_must_use,
        clippy::let_underscore_future,
        clippy::let_underscore_untyped
    )
)]

use crate::start::Pace;
use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A refusal is reported as [`Claim::Held`] only after the lock was seen held on this many consecutive checks. Why: on
/// macOS (measured) any spawn, `posix_spawn` included, gives the child a copy of the descriptor table until it execs, so
/// the lock can look held for a moment after its holder let go. A real holder stays held on every check; a copy goes
/// away within moments (ADR 0031: judged on observations at a pace, not on one reading or on elapsed time).
pub const HELD_CHECKS: u32 = 5;

/// The pace between two checks of a held lock.
pub const HELD_TICK: Duration = Duration::from_millis(100);

/// Waits a tick on the thread (the product's pace; tests give their own).
struct ThreadPace;

impl Pace for ThreadPace {
    fn wait(&mut self, tick: Duration) -> bool {
        std::thread::sleep(tick);
        true
    }
}

/// The held lock: dropping it (or the process ending) frees the folder.
#[derive(Debug)]
pub struct InstanceLock {
    _file: File,
}

/// The result of asking for the lock.
#[derive(Debug)]
pub enum Claim {
    /// This process now holds it.
    Acquired(InstanceLock),
    /// Another process holds it.
    Held,
    /// The file system cannot lock (some network shares). Nothing is known: the caller decides, and says so.
    Unsupported,
}

/// Which check refused a claim. Every guard of [`InstanceLock::claim_private`] refuses with its own value, never with words another
/// guard also uses, so a test (and a support report) can tell which guard fired and a guard that is deleted cannot hide behind
/// another one. Not a list that callers match exhaustively.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Guard {
    /// No guard's verdict: the lock file or its folder could not be opened or locked (the OS error is the cause).
    Io,
    /// The lock file's folder is missing.
    FolderMissing,
    /// The lock file's folder is not a folder.
    FolderKind,
    /// The lock file's folder is a symbolic link (not followed).
    FolderLink,
    /// The lock file's folder belongs to another account.
    FolderOwner,
    /// The lock file's folder is writable by group or others and its mode could not be tightened.
    FolderMode,
    /// The lock file is a symbolic link (not followed).
    FileLink,
    /// The lock file is not a regular file (a named pipe, a device).
    FileKind,
    /// The lock file belongs to another account.
    FileOwner,
    /// The lock file has another name (a hard link): the claim would change the mode of a file that is not ours to change.
    FileLinks,
    /// The lock file was replaced or removed while it was locked.
    FileReplaced,
}

/// The lock file could not be opened or locked.
#[derive(Debug, thiserror::Error)]
#[error("the lock {} could not be taken: {source}", path.display())]
pub struct InstanceError {
    /// The lock file.
    pub path: PathBuf,
    /// What failed.
    #[source]
    pub source: std::io::Error,
    /// Which check refused ([`Guard::Io`] when none did).
    pub guard: Guard,
}

impl InstanceLock {
    /// Takes the lock on `path` (created with its folder if missing, never written or truncated). A lock that looks held
    /// is checked [`HELD_CHECKS`] times, [`HELD_TICK`] apart, before it is reported held (so a refusal takes about
    /// `(HELD_CHECKS - 1) * HELD_TICK`); a free lock is taken at once.
    pub fn claim(path: &Path) -> Result<Claim, InstanceError> {
        Self::claim_paced(path, File::try_lock, &mut ThreadPace)
    }

    /// [`InstanceLock::claim`] with the locking call and the pace given (tests drive both).
    fn claim_paced(
        path: &Path,
        mut lock: impl FnMut(&File) -> Result<(), TryLockError>,
        pace: &mut dyn Pace,
    ) -> Result<Claim, InstanceError> {
        let mut seen = 0;
        loop {
            match Self::claim_once(path, &mut lock)? {
                Claim::Held => {
                    seen += 1;
                    if seen >= HELD_CHECKS || !pace.wait(HELD_TICK) {
                        return Ok(Claim::Held);
                    }
                }
                other => return Ok(other),
            }
        }
    }

    /// One look at the lock.
    fn claim_once(
        path: &Path,
        lock: &mut impl FnMut(&File) -> Result<(), TryLockError>,
    ) -> Result<Claim, InstanceError> {
        let fail = |source| InstanceError {
            path: path.to_path_buf(),
            source,
            guard: Guard::Io,
        };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(fail)?;
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .map_err(fail)?;
        match judge(lock(&file)) {
            Ok(Verdict::Free) => Ok(Claim::Acquired(InstanceLock { _file: file })),
            Ok(Verdict::Held) => Ok(Claim::Held),
            Ok(Verdict::Unsupported) => Ok(Claim::Unsupported),
            Err(e) => Err(fail(e)),
        }
    }
}

#[cfg(unix)]
impl InstanceLock {
    /// [`InstanceLock::claim`] for a lock that decides who may own an endpoint or a service folder (rule 53): the one shared claim
    /// of the socket owners, so no caller keeps a second copy of its checks. Each check refuses with its own [`Guard`].
    ///
    /// - The lock file's folder is opened without following a link (the folder only, never its parent) and judged on that
    ///   descriptor: it must be a folder of this account ([`Guard::FolderOwner`] otherwise). A folder of ours that group or others
    ///   can write to (a umask of 0002 makes every new folder 0775) is made private first, through the same descriptor: the
    ///   write bits of group and others are removed and the claim goes on ([`Guard::FolderMode`] only when that fails). Another
    ///   account's folder is never touched and never accepted.
    /// - The file is created 0600 and opened without following a link; it must be a regular file of this account with one name
    ///   ([`Guard::FileLinks`] otherwise, before any chmod: a hard link may be a file that is not ours). A loose mode on our own
    ///   file is set to 0600 and the claim goes on (a file system that cannot set modes is guarded by the folder). This tightening
    ///   happens BEFORE the caller can judge what is in the folder, so a root service whose folder content is evidence uses
    ///   [`InstanceLock::claim_private_strict`].
    /// - The lock is taken on THAT descriptor, then the path is compared with it: a lock file replaced or removed meanwhile
    ///   refuses the claim ([`Guard::FileReplaced`]).
    /// - A held lock is [`Claim::Held`] after [`HELD_CHECKS`] looks, as in [`InstanceLock::claim`]. Every refusal says what to do.
    ///
    /// Not guaranteed (the caller's job): the folder's parents and ACLs (macOS ACLs are ignored) are not judged, the folder is
    /// re-resolved by path after it was judged, and a lock file unlinked while held lets a second claim succeed. Locks local to one
    /// host (NFS `local_lock`, some SMB mounts) are undetectable. A reader that opened the file while it was loose keeps its shared
    /// lock and makes the claim answer [`Claim::Held`] for good (`flock` is not evicted by a chmod).
    pub fn claim_private(path: &Path) -> Result<Claim, InstanceError> {
        Self::claim_with(path, Some(&chmod_fd))
    }

    /// [`InstanceLock::claim_private`] that never changes a folder: a folder of ours that group or others can write to is refused
    /// by [`Guard::FolderMode`] with what to do. For a folder the caller does not own the policy of (a socket's folder somebody else
    /// chose); a service's own folders use [`InstanceLock::claim_private`].
    pub fn claim_private_strict(path: &Path) -> Result<Claim, InstanceError> {
        Self::claim_with(path, None)
    }

    fn claim_with(path: &Path, tighten: Option<Tighten<'_>>) -> Result<Claim, InstanceError> {
        let me = effective_uid();
        Self::claim_private_hooked(
            path,
            &mut Seams {
                after_lock: &mut || {},
                chmod_file: &chmod_fd,
                pace: &mut ThreadPace,
                tighten,
                folder_uid: me,
                file_uid: me,
                lock: &File::try_lock,
            },
        )
    }

    /// [`InstanceLock::claim_private`] with its seams given (tests drive them).
    fn claim_private_hooked(path: &Path, seams: &mut Seams) -> Result<Claim, InstanceError> {
        let fail = |guard, source| InstanceError {
            path: path.to_path_buf(),
            source,
            guard,
        };
        let file = open_private(path, seams).map_err(|(guard, e)| fail(guard, e))?;
        let mut seen = 0;
        loop {
            match judge((seams.lock)(&file))
                .map_err(|e| fail(Guard::Io, with_next_step(e, path)))?
            {
                Verdict::Free => {
                    (seams.after_lock)();
                    same_file(path, &file).map_err(|e| fail(Guard::FileReplaced, e))?;
                    return Ok(Claim::Acquired(InstanceLock { _file: file }));
                }
                Verdict::Held => {
                    seen += 1;
                    if seen >= HELD_CHECKS {
                        return Ok(Claim::Held);
                    }
                    if !seams.pace.wait(HELD_TICK) {
                        return Ok(Claim::Held);
                    }
                }
                Verdict::Unsupported => return Ok(Claim::Unsupported),
            }
        }
    }
}

/// The call that tightens a loose folder through its open descriptor (`fchmod`).
#[cfg(unix)]
type Tighten<'a> = &'a dyn Fn(&File, u32) -> std::io::Result<()>;

/// What a test may replace in the private claim: a step between taking the lock and comparing the path (the file is replaced
/// there), the call that tightens a loose folder (made to fail), and the account the folder and the file must belong to (each
/// half of the uid check is shown separately).
#[cfg(unix)]
struct Seams<'a> {
    after_lock: &'a mut dyn FnMut(),
    /// Sets the mode of the lock file (a test makes it fail: a file system that cannot set modes).
    chmod_file: &'a dyn Fn(&File, u32) -> std::io::Result<()>,
    /// The wait between two looks at a held lock.
    pace: &'a mut dyn Pace,
    /// `None`: a loose folder is refused, never changed.
    tighten: Option<Tighten<'a>>,
    folder_uid: u32,
    file_uid: u32,
    /// The locking call (a test makes it answer "unsupported").
    lock: &'a dyn Fn(&File) -> Result<(), TryLockError>,
}

/// The account this process runs as.
#[cfg(unix)]
#[allow(unsafe_code)]
fn effective_uid() -> u32 {
    // SAFETY: `geteuid` has no arguments and cannot fail.
    unsafe { libc::geteuid() }
}

/// Sets the permission bits of the open folder `dir` (`fchmod`, so the folder cannot be swapped for another object meanwhile).
#[cfg(unix)]
fn chmod_fd(dir: &File, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    dir.set_permissions(std::fs::Permissions::from_mode(mode))
}

/// A refusal: the guard and the words (what is wrong and what to do).
#[cfg(unix)]
type Refused = (Guard, std::io::Error);

#[cfg(unix)]
fn refuse(guard: Guard, kind: std::io::ErrorKind, words: String) -> Refused {
    (guard, std::io::Error::new(kind, words))
}

/// Opens the lock file's folder without following a link and judges it on the descriptor: ours, then private (a loose mode of our
/// own folder is tightened with `tighten`). The folder stays open for the caller only as long as this takes.
#[cfg(unix)]
fn check_folder(folder: &Path, me: u32, tighten: Option<Tighten<'_>>) -> Result<(), Refused> {
    use std::io::ErrorKind;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(folder)
        .map_err(|e| match e.raw_os_error() {
            // Linux answers a link with ELOOP or ENOTDIR (O_DIRECTORY first), macOS with ENOTDIR: the entry itself tells them apart.
            Some(libc::ELOOP | libc::ENOTDIR) if std::fs::symlink_metadata(folder).is_ok_and(|m| m.file_type().is_symlink()) => refuse(
                Guard::FolderLink,
                ErrorKind::InvalidInput,
                format!(
                    "{} is a symbolic link; use the folder it points to (a per-user service resolves it first), or remove the link",
                    folder.display()
                ),
            ),
            Some(libc::ENOTDIR) => refuse(
                Guard::FolderKind,
                ErrorKind::InvalidInput,
                format!("{} is not a folder; remove it and start again", folder.display()),
            ),
            Some(libc::ENOENT) => refuse(
                Guard::FolderMissing,
                ErrorKind::NotFound,
                format!("{} does not exist; create it (private, mode 0700) or reinstall", folder.display()),
            ),
            _ => (Guard::Io, e),
        })?;
    let meta = dir.metadata().map_err(|e| (Guard::Io, e))?;
    if meta.uid() != me {
        return Err(refuse(
            Guard::FolderOwner,
            ErrorKind::PermissionDenied,
            format!(
                "{} belongs to another account (uid {}), not the one that runs this program (uid {me}); fix its owner or choose another folder",
                folder.display(),
                meta.uid()
            ),
        ));
    }
    let loose = |m: &std::fs::Metadata| m.mode() & 0o022 != 0;
    if loose(&meta) {
        let tight = meta.mode() & 0o7777 & !0o022;
        let still_loose =
            || match tighten {
                None => Some("this caller never changes a folder".to_string()),
                Some(tighten) => tighten(&dir, tight)
                    .err()
                    .map(|e| e.to_string())
                    .or_else(|| match dir.metadata() {
                        Ok(m) if loose(&m) => Some("the mode did not change".into()),
                        Ok(_) => None,
                        Err(e) => Some(e.to_string()),
                    }),
            };
        if let Some(why) = still_loose() {
            return Err(refuse(
                Guard::FolderMode,
                ErrorKind::PermissionDenied,
                format!(
                    "{} is writable by group or others and its mode could not be tightened ({why}); fix its mode (for example `chmod go-w`), or choose another folder",
                    folder.display()
                ),
            ));
        }
        log::warn!(folder:% = folder.display(), mode:% = format!("{:o}", meta.mode() & 0o7777); "InstanceLock: the folder was writable by group or others; its write bits were removed");
    }
    Ok(())
}

/// Opens (creating it 0600) the lock file after the checks of [`InstanceLock::claim_private`].
#[cfg(unix)]
fn open_private(path: &Path, seams: &Seams) -> Result<File, Refused> {
    use std::io::ErrorKind;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let folder = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    check_folder(folder, seams.folder_uid, seams.tighten)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|e| match e.raw_os_error() {
            Some(libc::ELOOP) => refuse(
                Guard::FileLink,
                ErrorKind::InvalidInput,
                format!("{} is a symbolic link; remove it and start again", path.display()),
            ),
            // Another account's 0600 file cannot be opened by us: the entry itself says whose it is, so the refusal names the owner
            // instead of a bare "Permission denied".
            Some(libc::EACCES) if std::fs::symlink_metadata(path).is_ok_and(|m| m.uid() != seams.file_uid) => refuse(
                Guard::FileOwner,
                ErrorKind::PermissionDenied,
                format!(
                    "{} belongs to another account, not the one that runs this program; remove it and start again",
                    path.display()
                ),
            ),
            _ => (Guard::Io, with_next_step(e, path)),
        })?;
    let m = file.metadata().map_err(|e| (Guard::Io, e))?;
    if !m.is_file() {
        return Err(refuse(
            Guard::FileKind,
            ErrorKind::PermissionDenied,
            format!(
                "{} must be a regular file; remove it and start again",
                path.display()
            ),
        ));
    }
    if m.uid() != seams.file_uid {
        return Err(refuse(
            Guard::FileOwner,
            ErrorKind::PermissionDenied,
            format!(
                "{} belongs to another account, not the one that runs this program; remove it and start again",
                path.display()
            ),
        ));
    }
    // Before any chmod: a second name means the file may be someone else's file (a planted hard link), and the chmod below would change
    // its mode through ours. A lock file made by this claim has one name.
    if has_other_names(m.nlink()) {
        return Err(refuse(
            Guard::FileLinks,
            ErrorKind::PermissionDenied,
            format!(
                "{} has {} names (a hard link), so it may be another file; remove it and start again",
                path.display(),
                m.nlink()
            ),
        ));
    }
    if m.mode() & 0o077 != 0 {
        // Our own file with a loose mode: made private, then used. A file system that cannot set modes is guarded by the folder.
        if let Err(e) = (seams.chmod_file)(&file, 0o600) {
            log::warn!(path:% = path.display(), error:% = e; "InstanceLock: the lock file's mode could not be set to 0600; the folder check stands in");
        }
    }
    Ok(file)
}

/// Whether a lock file with `links` names has one that is not ours. Only MORE than one does: a file unlinked between the open and the
/// look has none (it is judged by the path comparison after the lock), and a file system that reports 0 must not be refused for ever.
#[cfg(unix)]
fn has_other_names(links: u64) -> bool {
    links > 1
}

/// What to do about an OS error that no guard judged, added to its words so a refusal always says what to do: a lock service that is
/// down or full (`ENOLCK`), a read-only file system (`EROFS`), a folder or a device where the file should be (`EISDIR`, `ENXIO`).
/// Any other error keeps the OS's words.
#[cfg(unix)]
fn with_next_step(e: std::io::Error, path: &Path) -> std::io::Error {
    let step = match e.raw_os_error() {
        Some(libc::ENOLCK) => {
            "the lock service of this file system is down or full; start it, or use a local folder"
        }
        Some(libc::EROFS) => "the file system is read-only; use a folder that can be written",
        Some(libc::EISDIR) => "a folder is where the lock file should be; remove it",
        Some(libc::ENXIO) => "a device is where the lock file should be; remove it",
        _ => return e,
    };
    std::io::Error::new(e.kind(), format!("{} ({e}); {step}", path.display()))
}

/// The path still names the file we hold (the lock file was not replaced or removed while it was taken).
#[cfg(unix)]
fn same_file(path: &Path, held: &File) -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let (h, p) = (held.metadata()?, std::fs::symlink_metadata(path));
    match p {
        Ok(p) if (p.dev(), p.ino()) == (h.dev(), h.ino()) => Ok(()),
        _ => Err(std::io::Error::other(format!(
            "{} was replaced or removed while it was locked; start again (and find what removes it)",
            path.display()
        ))),
    }
}

/// What `try_lock` said, apart from the file.
#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    Free,
    Held,
    Unsupported,
}

/// Reads the answer of `File::try_lock`.
fn judge(answer: Result<(), TryLockError>) -> std::io::Result<Verdict> {
    match answer {
        Ok(()) => Ok(Verdict::Free),
        Err(TryLockError::WouldBlock) => Ok(Verdict::Held),
        Err(TryLockError::Error(e)) if e.kind() == std::io::ErrorKind::Unsupported => {
            Ok(Verdict::Unsupported)
        }
        Err(TryLockError::Error(e)) => Err(e),
    }
}

/// Whether some process holds the lock on `path`, settled: held on every one of [`HELD_CHECKS`] checks, so a held lock
/// costs about `(HELD_CHECKS - 1) * HELD_TICK` of waiting on the thread. A free lock is taken and dropped at once to find
/// out, so an instance starting at that very instant may be refused (it exits; the caller finds one on its next pass).
/// Anything that is not a clear "held" (unsupported, an error) is `false`.
///
/// Which check to use: for a one-shot decision on a reading (act now or not), use [`InstanceLock::claim`] or this settled
/// check. Never call it inside a loop that looks again at its own pace: the wait slows every look (CI run 7257); that loop
/// uses [`is_held_now`].
pub fn is_held_settled(path: &Path) -> bool {
    matches!(InstanceLock::claim(path), Ok(Claim::Held))
}

/// Whether some process holds the lock on `path` at this one check: no re-check and no wait, so it answers at once. A held
/// reading may be only a spawning child's copy of the descriptor (see [`HELD_CHECKS`]), so a free lock can read held for a
/// moment. A free lock is taken and dropped at once, as in [`is_held_settled`]; anything that is not a clear "held" is
/// `false`.
///
/// Which check to use: only where a held reading leads to waiting and looking again (a supervisor judging the lock over
/// its own repeated looks at its own pace), so a false "held" only delays; never where a held reading leads to a one-shot
/// action. For a one-shot decision use [`InstanceLock::claim`] or [`is_held_settled`].
pub fn is_held_now(path: &Path) -> bool {
    held_at_one_check(path, File::try_lock)
}

/// [`is_held_now`] with the locking call given.
fn held_at_one_check(path: &Path, mut lock: impl FnMut(&File) -> Result<(), TryLockError>) -> bool {
    matches!(InstanceLock::claim_once(path, &mut lock), Ok(Claim::Held))
}

/// What a look at the lock on `path` found: [`is_held_settled`] with the third answer kept apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeldState {
    /// Some process holds it.
    Held,
    /// Nobody holds it.
    Free,
    /// It could not be told (the lock file cannot be opened, or locking is unsupported here).
    Unknown,
}

/// [`is_held_settled`] that says "unknown" instead of "free" when the lock could not be looked at.
pub fn held_state(path: &Path) -> HeldState {
    match InstanceLock::claim(path) {
        Ok(Claim::Held) => HeldState::Held,
        Ok(Claim::Acquired(_)) => HeldState::Free,
        Ok(Claim::Unsupported) | Err(_) => HeldState::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pace that counts its waits and says "cancelled" once it has waited `limit` times.
    struct Ticks {
        waited: usize,
        limit: usize,
    }

    impl Ticks {
        fn new(limit: usize) -> Ticks {
            Ticks { waited: 0, limit }
        }
    }

    impl Pace for Ticks {
        fn wait(&mut self, tick: Duration) -> bool {
            assert_eq!(tick, HELD_TICK);
            self.waited += 1;
            self.waited < self.limit
        }
    }

    /// Answers "held" `n` times, then "free".
    fn held_times(n: usize) -> impl FnMut(&File) -> Result<(), TryLockError> {
        let mut left = n;
        move |_| {
            if left == 0 {
                Ok(())
            } else {
                left -= 1;
                Err(TryLockError::WouldBlock)
            }
        }
    }

    #[test]
    fn a_lock_that_looks_held_for_a_moment_is_taken_when_it_clears() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a.lock");
        let mut pace = Ticks::new(usize::MAX);
        let got = InstanceLock::claim_paced(&path, held_times(HELD_CHECKS as usize - 1), &mut pace);
        assert!(matches!(got, Ok(Claim::Acquired(_))));
        assert_eq!(
            pace.waited,
            HELD_CHECKS as usize - 1,
            "one tick between two checks"
        );
    }

    #[test]
    fn a_lock_held_on_every_check_is_held() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a.lock");
        let mut pace = Ticks::new(usize::MAX);
        let got = InstanceLock::claim_paced(&path, held_times(usize::MAX), &mut pace);
        assert!(matches!(got, Ok(Claim::Held)));
        assert_eq!(pace.waited, HELD_CHECKS as usize - 1);
    }

    /// Regression (CI run 7257): Dyno's supervisor probed the lock with the settled check on every look, so a held lock cost each
    /// look the re-check's wait (about 400 ms) and the supervisor's looks stopped following its pace. The one-check probe
    /// asks the lock once and never waits.
    #[test]
    fn the_one_check_probe_asks_the_lock_once_and_never_waits() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a.lock");
        let mut calls = 0;
        let mut answer = held_times(usize::MAX);
        assert!(held_at_one_check(&path, |f: &File| {
            calls += 1;
            answer(f)
        }));
        assert_eq!(calls, 1, "a held lock was checked again");
        let mut calls = 0;
        assert!(!held_at_one_check(&path, |_: &File| {
            calls += 1;
            Ok(())
        }));
        assert_eq!(calls, 1);
        assert!(
            !held_at_one_check(&path, |_: &File| Err(TryLockError::Error(
                std::io::Error::from(std::io::ErrorKind::Unsupported)
            ))),
            "unsupported is not a holder"
        );
        let held = InstanceLock::claim(&path).unwrap();
        paddock_testkit::lock::await_held("a real holder is held at one check", || {
            is_held_now(&path)
        });
        drop(held);
    }

    #[test]
    fn a_cancelled_wait_reports_what_was_seen() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a.lock");
        let mut pace = Ticks::new(1);
        let got = InstanceLock::claim_paced(&path, held_times(usize::MAX), &mut pace);
        assert!(matches!(got, Ok(Claim::Held)));
        assert_eq!(pace.waited, 1);
    }

    /// Regression (CI run 7230): a spawn gives the child a copy of the descriptor table until it execs (macOS, `posix_spawn`
    /// too), so a lock just released looked held to the next claim. One thread spawns programs in a loop while another
    /// takes and drops the lock: every claim must succeed, and a real holder stays held (see the tests above).
    #[test]
    fn a_lock_just_released_is_free_while_programs_are_being_spawned() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        /// Overlap that must have happened before the test may end, on a machine of any speed.
        const MIN_SPAWNS: usize = 50;
        const MIN_ROUNDS: usize = 200;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a.lock");
        let stop = Arc::new(AtomicBool::new(false));
        let spawned = Arc::new(AtomicUsize::new(0));
        let spawner = {
            let (stop, spawned) = (stop.clone(), spawned.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    let _ = crate::command("true").status();
                    spawned.fetch_add(1, Ordering::SeqCst);
                }
            })
        };
        // Takes and drops the lock until both sides did enough, so the two overlap for a minimum number of rounds.
        let mut round = 0;
        while round < MIN_ROUNDS || spawned.load(Ordering::SeqCst) < MIN_SPAWNS {
            round += 1;
            match InstanceLock::claim(&path).unwrap() {
                Claim::Acquired(lock) => drop(lock),
                other => panic!("round {round}: a released lock was reported {other:?}"),
            }
        }
        stop.store(true, Ordering::SeqCst);
        spawner.join().unwrap();
    }

    /// Waits for `cond`: a child forked by a parallel test holds a copy of every descriptor open at that moment (also the
    /// lock's) until it execs, so a lock can look held for a moment after its holder let go. Bounded only as a safety net.
    fn until(cond: impl Fn() -> bool) {
        let t = std::time::Instant::now();
        while t.elapsed() < std::time::Duration::from_secs(30) {
            if cond() {
                return;
            }
            std::thread::yield_now();
        }
        panic!("the condition never held");
    }

    #[test]
    fn one_holder_per_file_and_the_lock_ends_with_its_holder() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("data").join("a.lock");
        until(|| !is_held_now(&path));
        let held = std::cell::RefCell::new(None);
        until(|| {
            *held.borrow_mut() = match InstanceLock::claim(&path) {
                Ok(Claim::Acquired(l)) => Some(l),
                _ => None,
            };
            held.borrow().is_some()
        });
        let first = held.take();
        paddock_testkit::lock::await_held("the claimed lock is held", || is_held_settled(&path));
        assert!(matches!(InstanceLock::claim(&path).unwrap(), Claim::Held));
        let other = tmp.path().join("b.lock");
        until(|| matches!(InstanceLock::claim(&other), Ok(Claim::Acquired(_))));
        drop(first);
        until(|| !is_held_now(&path));
        until(|| matches!(InstanceLock::claim(&path), Ok(Claim::Acquired(_))));
    }

    #[test]
    fn a_claim_follows_what_the_lock_call_answers() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a.lock");
        let kind = |k| Err(TryLockError::Error(std::io::Error::from(k)));
        assert!(matches!(
            InstanceLock::claim_paced(&path, |_| Ok(()), &mut Ticks::new(usize::MAX)),
            Ok(Claim::Acquired(_))
        ));
        assert!(matches!(
            InstanceLock::claim_paced(
                &path,
                |_| Err(TryLockError::WouldBlock),
                &mut Ticks::new(usize::MAX)
            ),
            Ok(Claim::Held)
        ));
        assert!(matches!(
            InstanceLock::claim_paced(
                &path,
                |_| kind(std::io::ErrorKind::Unsupported),
                &mut Ticks::new(usize::MAX)
            ),
            Ok(Claim::Unsupported)
        ));
        let e = InstanceLock::claim_paced(
            &path,
            |_| kind(std::io::ErrorKind::PermissionDenied),
            &mut Ticks::new(usize::MAX),
        )
        .unwrap_err();
        assert_eq!(e.source.kind(), std::io::ErrorKind::PermissionDenied);
        assert_eq!(e.path, path);
    }

    #[test]
    fn the_answers_of_try_lock_are_told_apart() {
        let io = |k| TryLockError::Error(std::io::Error::from(k));
        assert_eq!(judge(Ok(())).unwrap(), Verdict::Free);
        assert_eq!(judge(Err(TryLockError::WouldBlock)).unwrap(), Verdict::Held);
        assert_eq!(
            judge(Err(io(std::io::ErrorKind::Unsupported))).unwrap(),
            Verdict::Unsupported
        );
        assert_eq!(
            judge(Err(io(std::io::ErrorKind::PermissionDenied)))
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn a_path_that_cannot_hold_a_lock_file_says_where() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("not-a-folder");
        std::fs::write(&file, b"x").unwrap();
        let err = InstanceLock::claim(&file.join("a.lock")).unwrap_err();
        assert!(err.to_string().contains("a.lock"), "{err}");
        paddock_testkit::lock::await_free("an error is not a holder", || {
            is_held_settled(&file.join("a.lock"))
        });
        // A folder where the lock file should be cannot be opened as one.
        let folder = tmp.path().join("folder.lock");
        std::fs::create_dir(&folder).unwrap();
        assert!(
            InstanceLock::claim(&folder)
                .unwrap_err()
                .to_string()
                .contains("folder.lock")
        );
    }

    #[test]
    fn a_lock_that_cannot_be_looked_at_is_unknown_not_free() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let file = dir.join("plain");
        std::fs::write(&file, "x").unwrap();
        // a path below a regular file cannot be opened
        assert_eq!(held_state(&file.join("agent.lock")), HeldState::Unknown);
        paddock_testkit::lock::await_free(
            "is_held_settled keeps its old answer for other callers",
            || is_held_settled(&file.join("agent.lock")),
        );
        let lock = dir.join("agent.lock");
        assert_eq!(held_state(&lock), HeldState::Free);
        let Ok(Claim::Acquired(_held)) = InstanceLock::claim(&lock) else {
            panic!("the test takes the lock")
        };
        assert_eq!(held_state(&lock), HeldState::Held);
    }

    /// The checks of the private claim, each from an open file system object (rule 53). Every refusal test asserts WHICH guard
    /// refused ([`Guard`]), so a guard that is deleted fails its own test and cannot hide behind another one.
    #[cfg(unix)]
    mod private {
        use super::*;
        use std::os::unix::fs::{PermissionsExt, symlink};

        fn folder() -> tempfile::TempDir {
            tempfile::tempdir().unwrap()
        }

        fn mode(p: &Path) -> u32 {
            std::fs::metadata(p).unwrap().permissions().mode() & 0o777
        }

        /// The guard that refused (panics when the claim did not fail).
        fn refused(r: Result<Claim, InstanceError>) -> InstanceError {
            r.expect_err("the claim was not refused")
        }

        /// A claim with the account checks pointed at `folder_uid` and `file_uid`.
        fn claim_as(p: &Path, folder_uid: u32, file_uid: u32) -> Result<Claim, InstanceError> {
            InstanceLock::claim_private_hooked(
                p,
                &mut Seams {
                    after_lock: &mut || {},
                    chmod_file: &chmod_fd,
                    pace: &mut Ticks::new(usize::MAX),
                    tighten: Some(&chmod_fd),
                    folder_uid,
                    file_uid,
                    lock: &File::try_lock,
                },
            )
        }

        #[test]
        fn a_private_claim_makes_a_0600_file_holds_it_and_frees_it_with_the_holder() {
            let d = folder();
            let p = d.path().join("l");
            let Claim::Acquired(held) = InstanceLock::claim_private(&p).unwrap() else {
                panic!("not acquired")
            };
            assert_eq!(mode(&p), 0o600);
            assert!(matches!(
                InstanceLock::claim_private(&p).unwrap(),
                Claim::Held
            ));
            drop(held);
            assert!(matches!(
                InstanceLock::claim_private(&p).unwrap(),
                Claim::Acquired(_)
            ));
        }

        #[test]
        fn a_lock_file_that_is_a_link_is_refused_by_the_file_link_guard() {
            let d = folder();
            let p = d.path().join("l");
            let target = d.path().join("t");
            std::fs::write(&target, b"").unwrap();
            symlink(&target, &p).unwrap();
            let e = refused(InstanceLock::claim_private(&p));
            assert_eq!(e.guard, Guard::FileLink, "{e}");
            assert_eq!(e.source.kind(), std::io::ErrorKind::InvalidInput);
        }

        /// A directory in the lock's place cannot be opened as a file: no guard's verdict, the OS's (`Guard::Io`).
        #[test]
        fn a_directory_in_the_lock_files_place_is_an_io_error_not_a_guard() {
            let d = folder();
            let p = d.path().join("l");
            std::fs::create_dir(&p).unwrap();
            let e = refused(InstanceLock::claim_private(&p));
            assert_eq!(e.guard, Guard::Io);
            assert!(e.source.to_string().contains("remove it"), "{e}");
        }

        /// A named pipe (not a regular file) in the lock's place is refused: opened read-write it would otherwise be "locked".
        #[test]
        fn a_file_that_is_not_regular_is_refused_by_the_file_kind_guard() {
            use std::os::unix::ffi::OsStrExt;
            let d = folder();
            let p = d.path().join("l");
            let c = std::ffi::CString::new(p.as_os_str().as_bytes()).unwrap();
            // SAFETY: `c` is a valid NUL-terminated path that outlives the call.
            #[allow(unsafe_code)]
            let made = unsafe { libc::mkfifo(c.as_ptr(), 0o600) };
            assert_eq!(made, 0, "mkfifo failed");
            let e = refused(InstanceLock::claim_private(&p));
            assert_eq!(e.guard, Guard::FileKind, "{e}");
            assert!(e.source.to_string().contains("regular file"), "{e}");
        }

        /// The uid half of the file check: a lock file of another account is refused by its own guard (the account is stood in by
        /// a uid that is not ours, since a test is not root).
        #[test]
        fn a_lock_file_of_another_account_is_refused_by_the_file_owner_guard() {
            let d = folder();
            let p = d.path().join("l");
            let me = effective_uid();
            let e = refused(claim_as(&p, me, me + 1));
            assert_eq!(e.guard, Guard::FileOwner, "{e}");
            assert!(matches!(claim_as(&p, me, me), Ok(Claim::Acquired(_))));
        }

        /// The uid half of the folder check, and nothing is created in such a folder.
        #[test]
        fn a_folder_of_another_account_is_refused_by_the_folder_owner_guard_and_left_alone() {
            let d = folder();
            let p = d.path().join("l");
            let before = mode(d.path());
            let me = effective_uid();
            let e = refused(claim_as(&p, me + 1, me));
            assert_eq!(e.guard, Guard::FolderOwner, "{e}");
            assert!(!p.exists(), "a file was made in another account's folder");
            assert_eq!(
                mode(d.path()),
                before,
                "another account's folder was changed"
            );
        }

        #[test]
        fn a_folder_that_is_a_link_is_refused_by_the_folder_link_guard_and_nothing_is_made_through_it()
         {
            let d = folder();
            let real = d.path().join("real");
            std::fs::create_dir(&real).unwrap();
            let link = d.path().join("link");
            symlink(&real, &link).unwrap();
            let e = refused(InstanceLock::claim_private(&link.join("l")));
            assert_eq!(e.guard, Guard::FolderLink, "{e}");
            assert!(
                !real.join("l").exists(),
                "a lock was made through a folder link"
            );
        }

        #[test]
        fn a_folder_that_is_a_file_is_refused_by_the_folder_kind_guard() {
            let d = folder();
            let file = d.path().join("plain");
            std::fs::write(&file, b"").unwrap();
            let e = refused(InstanceLock::claim_private(&file.join("l")));
            assert_eq!(e.guard, Guard::FolderKind, "{e}");
        }

        #[test]
        fn a_missing_folder_is_refused_by_the_folder_missing_guard() {
            let d = folder();
            let e = refused(InstanceLock::claim_private(
                &d.path().join("none").join("l"),
            ));
            assert_eq!(e.guard, Guard::FolderMissing, "{e}");
            assert!(!d.path().join("none").exists(), "the claim made the folder");
        }

        /// Regression (review 2, finding 1): a folder of ours that group or others can write to (a umask of 0002 makes every new folder
        /// 0775) was refused for good. It is made private through the open folder and the claim goes on; the file is 0600.
        #[test]
        fn our_own_folder_that_others_can_write_is_made_private_and_used() {
            let d = folder();
            let p = d.path().join("l");
            for loose in [0o775, 0o777, 0o770, 0o707, 0o757] {
                std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(loose)).unwrap();
                assert!(
                    matches!(InstanceLock::claim_private(&p).unwrap(), Claim::Acquired(_)),
                    "{loose:o}"
                );
                assert_eq!(
                    mode(d.path()) & 0o022,
                    0,
                    "{loose:o}: the folder is still writable by others"
                );
                assert_eq!(
                    mode(d.path()) & !0o022,
                    loose & !0o022,
                    "{loose:o}: only the write bits of group and others go"
                );
                assert_eq!(mode(&p), 0o600);
            }
        }

        /// When the folder's mode cannot be tightened the claim is refused by the folder-mode guard, and no lock file is made.
        #[test]
        fn a_loose_folder_whose_mode_cannot_be_tightened_is_refused_by_the_folder_mode_guard() {
            let d = folder();
            std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o777)).unwrap();
            let p = d.path().join("l");
            let me = effective_uid();
            for tighten in [
                (&|_: &File, _| Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied)))
                    as &dyn Fn(&File, u32) -> std::io::Result<()>,
                // A file system that reports success and keeps the mode.
                &|_: &File, _| Ok(()),
            ] {
                let e = refused(InstanceLock::claim_private_hooked(
                    &p,
                    &mut Seams {
                        after_lock: &mut || {},
                        chmod_file: &chmod_fd,
                        pace: &mut Ticks::new(usize::MAX),
                        tighten: Some(tighten),
                        folder_uid: me,
                        file_uid: me,
                        lock: &File::try_lock,
                    },
                ));
                assert_eq!(e.guard, Guard::FolderMode, "{e}");
                assert!(e.source.to_string().contains("chmod go-w"), "{e}");
                assert!(!p.exists());
            }
        }

        #[test]
        fn our_own_file_with_a_loose_mode_is_made_private_and_used() {
            let d = folder();
            let p = d.path().join("l");
            std::fs::write(&p, b"").unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o666)).unwrap();
            assert!(matches!(
                InstanceLock::claim_private(&p).unwrap(),
                Claim::Acquired(_)
            ));
            assert_eq!(mode(&p), 0o600);
        }

        #[test]
        fn a_lock_file_replaced_while_it_is_taken_is_refused_by_the_replaced_guard() {
            let d = folder();
            let p = d.path().join("l");
            let me = effective_uid();
            let mut replace = || {
                std::fs::remove_file(&p).unwrap();
                std::fs::write(&p, b"").unwrap();
            };
            let e = refused(InstanceLock::claim_private_hooked(
                &p,
                &mut Seams {
                    after_lock: &mut replace,
                    chmod_file: &chmod_fd,
                    pace: &mut Ticks::new(usize::MAX),
                    tighten: Some(&chmod_fd),
                    folder_uid: me,
                    file_uid: me,
                    lock: &File::try_lock,
                },
            ));
            assert_eq!(e.guard, Guard::FileReplaced, "{e}");
            assert!(e.source.to_string().contains("replaced or removed"), "{e}");
            assert!(matches!(
                InstanceLock::claim_private(&p).unwrap(),
                Claim::Acquired(_)
            ));
        }

        /// A claim with the lock call, the pace and the file-mode call given (the other seams are the product's).
        fn claim_seamed(
            p: &Path,
            lock: &dyn Fn(&File) -> Result<(), TryLockError>,
            pace: &mut dyn Pace,
            chmod_file: &dyn Fn(&File, u32) -> std::io::Result<()>,
        ) -> Result<Claim, InstanceError> {
            let me = effective_uid();
            InstanceLock::claim_private_hooked(
                p,
                &mut Seams {
                    after_lock: &mut || {},
                    chmod_file,
                    pace,
                    tighten: Some(&chmod_fd),
                    folder_uid: me,
                    file_uid: me,
                    lock,
                },
            )
        }

        /// Review 4, N5: only MORE than one name is a hard link. None (a file unlinked between the open and the look, or a file system
        /// that reports 0) is not refused; one name is the file this claim made.
        #[test]
        fn only_more_than_one_name_is_a_hard_link() {
            assert!(
                !has_other_names(0),
                "a file with no name was refused as a hard link"
            );
            assert!(!has_other_names(1));
            assert!(has_other_names(2));
        }

        /// Review 3, finding 1: a lock file with a second name may be another file (a planted hard link), and the chmod after the open
        /// would change ITS mode. It is refused by its own guard, before any chmod, and the other name is left as it was.
        #[test]
        fn a_lock_file_with_a_second_name_is_refused_by_the_file_links_guard_before_any_chmod() {
            let d = folder();
            let victim = d.path().join("victim");
            std::fs::write(&victim, b"x").unwrap();
            std::fs::set_permissions(&victim, std::fs::Permissions::from_mode(0o644)).unwrap();
            let p = d.path().join("l");
            std::fs::hard_link(&victim, &p).unwrap();
            for claim in [
                InstanceLock::claim_private,
                InstanceLock::claim_private_strict,
            ] {
                let e = refused(claim(&p));
                assert_eq!(e.guard, Guard::FileLinks, "{e}");
                assert!(e.source.to_string().contains("remove it"), "{e}");
                assert_eq!(mode(&victim), 0o644, "the other name's mode was changed");
            }
            // One name again: the same file is claimed (and made 0600).
            std::fs::remove_file(&victim).unwrap();
            assert!(matches!(
                InstanceLock::claim_private(&p).unwrap(),
                Claim::Acquired(_)
            ));
        }

        /// Review 3, finding 1c: a reader that opened the lock file while the folder was loose keeps its shared lock, so a tightening
        /// claim answers `Held` for good, with the folder changed on the way. The strict claim refuses the loose folder first and changes
        /// nothing: the file keeps its mode and its reader.
        #[test]
        fn a_reader_of_a_lock_in_a_loose_folder_is_met_by_the_strict_claim_before_it_changes_anything()
         {
            let d = folder();
            let p = d.path().join("l");
            std::fs::write(&p, b"").unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
            std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o777)).unwrap();
            let reader = File::open(&p).unwrap();
            reader.lock_shared().unwrap();
            let e = refused(InstanceLock::claim_private_strict(&p));
            assert_eq!(e.guard, Guard::FolderMode, "{e}");
            assert_eq!(
                (mode(d.path()), mode(&p)),
                (0o777, 0o644),
                "the strict claim changed what it refused"
            );
            // The tightening claim cannot evict the reader: its limit, stated in its contract.
            assert!(matches!(
                InstanceLock::claim_private(&p).unwrap(),
                Claim::Held
            ));
            drop(reader);
        }

        /// The private claim looks again at a held lock, as `claim` does: held on three looks and then free is acquired (a spawn's copy
        /// of the descriptor goes away within moments), and held on every look is `Held` after exactly five looks.
        #[test]
        fn the_private_claim_looks_again_at_a_held_lock_and_reports_it_held_after_five_looks() {
            let d = folder();
            let p = d.path().join("l");
            let left = std::cell::Cell::new(3_u32);
            let held_three_times = |_: &File| {
                if left.get() == 0 {
                    return Ok(());
                }
                left.set(left.get() - 1);
                Err(TryLockError::WouldBlock)
            };
            let mut pace = Ticks::new(usize::MAX);
            let got = claim_seamed(&p, &held_three_times, &mut pace, &chmod_fd);
            assert!(matches!(got, Ok(Claim::Acquired(_))), "{got:?}");
            assert_eq!(pace.waited, 3, "one wait between two looks");
            let mut pace = Ticks::new(usize::MAX);
            let got = claim_seamed(
                &p,
                &|_: &File| Err(TryLockError::WouldBlock),
                &mut pace,
                &chmod_fd,
            );
            assert!(matches!(got, Ok(Claim::Held)), "{got:?}");
            assert_eq!(pace.waited, 4, "five looks, four waits");
            // A cancelled wait reports what was seen.
            let mut pace = Ticks::new(1);
            let got = claim_seamed(
                &p,
                &|_: &File| Err(TryLockError::WouldBlock),
                &mut pace,
                &chmod_fd,
            );
            assert!(matches!(got, Ok(Claim::Held)), "{got:?}");
            assert_eq!(pace.waited, 1);
        }

        /// A lock file REMOVED (not replaced) while it was taken is refused too: the path then names nothing, and a second claim
        /// would make a second file and take it.
        #[test]
        fn a_lock_file_removed_while_it_is_taken_is_refused_by_the_replaced_guard() {
            let d = folder();
            let p = d.path().join("l");
            let me = effective_uid();
            let mut remove = || std::fs::remove_file(&p).unwrap();
            let e = refused(InstanceLock::claim_private_hooked(
                &p,
                &mut Seams {
                    after_lock: &mut remove,
                    chmod_file: &chmod_fd,
                    pace: &mut Ticks::new(usize::MAX),
                    tighten: Some(&chmod_fd),
                    folder_uid: me,
                    file_uid: me,
                    lock: &File::try_lock,
                },
            ));
            assert_eq!(e.guard, Guard::FileReplaced, "{e}");
        }

        /// The lock file is CREATED 0600: a chmod afterwards (which a file system may refuse) would leave a window in which a reader
        /// could hold a shared lock. The mode call is made to fail here, so only the creation mode can make the file 0600.
        #[test]
        fn a_new_lock_file_is_created_0600_not_made_so_afterwards() {
            let d = folder();
            let p = d.path().join("l");
            let refusing =
                |_: &File, _| Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
            let got = claim_seamed(&p, &File::try_lock, &mut Ticks::new(usize::MAX), &refusing);
            assert!(matches!(got, Ok(Claim::Acquired(_))), "{got:?}");
            assert_eq!(mode(&p), 0o600);
        }

        /// Review 3, finding 4: another account's 0600 file cannot be opened by us (EACCES before any uid check), and the refusal still
        /// names its guard and says what to do. Our own unreadable file stays an I/O error. A test is not root.
        #[test]
        fn a_lock_file_we_cannot_open_is_the_file_owner_guard_when_it_is_not_ours() {
            if effective_uid() == 0 {
                return; // root opens any file: nothing to refuse
            }
            let d = folder();
            let p = d.path().join("l");
            std::fs::write(&p, b"").unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o000)).unwrap();
            let me = effective_uid();
            let e = refused(claim_as(&p, me, me + 1));
            assert_eq!(e.guard, Guard::FileOwner, "{e}");
            assert!(e.source.to_string().contains("another account"), "{e}");
            let e = refused(claim_as(&p, me, me));
            assert_eq!(
                e.guard,
                Guard::Io,
                "an unreadable file of ours is no owner refusal: {e}"
            );
        }

        /// Review 3, finding 4: an OS error no guard judged says what to do when the OS knows the cause.
        #[test]
        fn an_io_error_without_a_guard_says_what_to_do() {
            let p = Path::new("a.lock");
            for (errno, words) in [
                (libc::ENOLCK, "lock service"),
                (libc::EROFS, "read-only"),
                (libc::EISDIR, "remove it"),
                (libc::ENXIO, "remove it"),
            ] {
                let e = with_next_step(std::io::Error::from_raw_os_error(errno), p);
                assert!(e.to_string().contains(words), "{errno}: {e}");
                assert!(e.to_string().contains("a.lock"), "{e}");
            }
            let other = with_next_step(std::io::Error::from_raw_os_error(libc::EIO), p);
            assert_eq!(
                other.raw_os_error(),
                Some(libc::EIO),
                "an unknown cause keeps the OS's error"
            );
            // Through the claim: the lock call's ENOLCK carries its next step, and the guard is Io.
            let d = folder();
            let nolck = |_: &File| {
                Err(TryLockError::Error(std::io::Error::from_raw_os_error(
                    libc::ENOLCK,
                )))
            };
            let e = refused(claim_seamed(
                &d.path().join("l"),
                &nolck,
                &mut Ticks::new(usize::MAX),
                &chmod_fd,
            ));
            assert_eq!(e.guard, Guard::Io);
            assert!(e.source.to_string().contains("lock service"), "{e}");
        }

        /// The strict claim never changes a folder: a loose one of ours is refused by the folder-mode guard, with what to do, and
        /// left exactly as it was.
        #[test]
        fn the_strict_claim_refuses_a_loose_folder_and_leaves_it_alone() {
            let d = folder();
            let p = d.path().join("l");
            for loose in [0o777, 0o770, 0o707] {
                std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(loose)).unwrap();
                let e = refused(InstanceLock::claim_private_strict(&p));
                assert_eq!(e.guard, Guard::FolderMode, "{loose:o}: {e}");
                assert!(e.source.to_string().contains("chmod go-w"), "{e}");
                assert_eq!(mode(d.path()), loose, "the strict claim changed the folder");
                assert!(!p.exists());
            }
            std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
            assert!(matches!(
                InstanceLock::claim_private_strict(&p).unwrap(),
                Claim::Acquired(_)
            ));
        }

        /// A file system that cannot lock is `Claim::Unsupported` (fail closed for the callers), not held and not acquired.
        #[test]
        fn a_file_system_that_cannot_lock_is_unsupported_not_held_and_not_acquired() {
            let d = folder();
            let p = d.path().join("l");
            let me = effective_uid();
            let unsupported = |_: &File| {
                Err(TryLockError::Error(std::io::Error::from(
                    std::io::ErrorKind::Unsupported,
                )))
            };
            let got = InstanceLock::claim_private_hooked(
                &p,
                &mut Seams {
                    after_lock: &mut || {},
                    chmod_file: &chmod_fd,
                    pace: &mut Ticks::new(usize::MAX),
                    tighten: Some(&chmod_fd),
                    folder_uid: me,
                    file_uid: me,
                    lock: &unsupported,
                },
            );
            assert!(matches!(got, Ok(Claim::Unsupported)), "{got:?}");
        }
    }
}
