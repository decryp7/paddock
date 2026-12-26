//! Bounded sizing and confined removal of files and folders. Plain `std::fs`, no Tauri.
//!
//! - Links (and Windows junctions) are never followed: sizing counts them as nothing, removal removes the link itself and leaves
//!   its target alone.
//! - Sizing stops at an entry budget, a depth limit and a deadline shared by one category, and stays on the volume it started on
//!   (Unix); the result says so (`capped`), and the UI shows the sizes as lower bounds.
//! - Removal reports what it could not delete (in use, read-only) instead of failing, and stops at Cancel.

use crate::model::Skipped;
use crate::run::Run;
use paddock_env::{There, there};
use paddock_jobs::time::{Clock, Deadline};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

/// Entries the measurement of one category inspects at most.
pub const MAX_ENTRIES: u64 = 500_000;
/// How long the measurement of one category may take.
pub const MAX_SCAN_TIME: Duration = Duration::from_secs(10);
/// Folder nesting below which nothing is sized or removed.
pub const MAX_DEPTH: usize = 64;
/// Skipped items one result lists.
pub const MAX_SKIPPED_LISTED: usize = 20;

/// What a scan may still inspect.
pub struct Budget {
    left: u64,
    deadline: Deadline,
}

impl Budget {
    /// `entries` entries and `time` on `clock`.
    pub fn new(entries: u64, time: Duration, clock: Arc<dyn Clock>) -> Budget {
        Budget {
            left: entries,
            deadline: Deadline::after(clock, time),
        }
    }

    /// Spends one entry; false once the budget or the time is used up.
    pub fn take(&mut self) -> bool {
        if self.left == 0 || self.deadline.passed() {
            return false;
        }
        self.left -= 1;
        true
    }
}

/// Bytes and files found. The numbers are lower bounds when the scan stopped early (`capped`) or something could not be read (`unread`).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    /// Bytes in files.
    pub bytes: u64,
    /// Files counted.
    pub files: u64,
    /// The newest modification time among the files and folders seen.
    pub newest: Option<SystemTime>,
    /// The walk stopped early.
    pub capped: bool,
    /// Files and folders that could not be read, or whose modification time is not known.
    pub unread: u64,
}

impl Size {
    /// Counts something that could not be read; the log names the first one of a walk.
    fn not_read(&mut self, path: &Path, why: &std::io::Error) {
        if self.unread == 0 {
            log::warn!("{} can't be measured: {why}", path.display());
        }
        self.unread += 1;
    }
}

#[cfg(unix)]
pub(crate) fn device(meta: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    meta.dev()
}

#[cfg(not(unix))]
pub(crate) fn device(_: &std::fs::Metadata) -> u64 {
    0
}

fn newer(a: Option<SystemTime>, b: Option<SystemTime>) -> Option<SystemTime> {
    a.max(b)
}

/// The size of a file or a folder (recursively), without following links or leaving the volume. Missing paths are empty.
/// `run` is asked for Cancel between entries (a cancelled walk is `capped`).
pub fn size_of(path: &Path, budget: &mut Budget, run: &dyn Run) -> Size {
    let mut size = Size::default();
    if !budget.take() {
        size.capped = true;
        return size;
    }
    let start = match there(std::fs::symlink_metadata(path)) {
        There::Yes(start) => start,
        There::No => return size,
        There::NotKnown(why) => {
            size.not_read(path, &why);
            return size;
        }
    };
    let volume = device(&start);
    let mut stack = vec![(path.to_path_buf(), 0usize)];
    while let Some((p, depth)) = stack.pop() {
        let meta = match there(std::fs::symlink_metadata(&p)) {
            There::Yes(meta) => meta,
            There::No => continue, // removed since it was listed
            There::NotKnown(why) => {
                size.not_read(&p, &why);
                continue;
            }
        };
        let ft = meta.file_type();
        if ft.is_symlink() {
            continue;
        }
        match meta.modified() {
            Ok(modified) => size.newest = newer(size.newest, Some(modified)),
            Err(why) => size.not_read(&p, &why),
        }
        if ft.is_file() {
            size.bytes += meta.len();
            size.files += 1;
            continue;
        }
        if !ft.is_dir() || device(&meta) != volume {
            continue;
        }
        if depth >= MAX_DEPTH {
            size.capped = true;
            continue;
        }
        let entries = match there(std::fs::read_dir(&p)) {
            There::Yes(entries) => entries,
            There::No => continue, // removed since it was looked at
            There::NotKnown(why) => {
                size.not_read(&p, &why);
                continue;
            }
        };
        for entry in entries {
            if run.cancelled() || !budget.take() {
                size.capped = true;
                return size;
            }
            match entry {
                Ok(entry) => stack.push((entry.path(), depth + 1)),
                Err(why) => size.not_read(&p, &why),
            }
        }
    }
    size
}

/// Why something could not be deleted, in words for the user.
pub fn reason(e: &std::io::Error) -> String {
    reason_on(e, cfg!(windows))
}

fn reason_on(e: &std::io::Error, windows: bool) -> String {
    // ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION: another process has it open.
    if windows && matches!(e.raw_os_error(), Some(32 | 33)) {
        return "in use by a running program".into();
    }
    if e.kind() == std::io::ErrorKind::PermissionDenied {
        return "in use, read-only or not permitted".into();
    }
    e.to_string()
}

/// Whether a link is one to a folder, which Windows removes as a folder.
#[cfg(windows)]
fn is_folder_link(link: std::fs::FileType) -> bool {
    std::os::windows::fs::FileTypeExt::is_symlink_dir(&link)
}

#[cfg(not(windows))]
fn is_folder_link(_: std::fs::FileType) -> bool {
    false
}

/// What a removal left behind.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Removal {
    /// Bytes of the files that were deleted.
    pub freed_bytes: u64,
    /// Files deleted.
    pub removed_files: u64,
    /// The first items left in place (at most [`MAX_SKIPPED_LISTED`]).
    pub skipped: Vec<Skipped>,
    /// All items left in place.
    pub skipped_count: u64,
}

impl Removal {
    /// Records an item left in place.
    pub fn skip(&mut self, path: &Path, reason: impl Into<String>) {
        self.skipped_count += 1;
        if self.skipped.len() < MAX_SKIPPED_LISTED {
            self.skipped.push(Skipped {
                path: path.to_string_lossy().into_owned(),
                reason: reason.into(),
            });
        }
    }
}

/// Removes a file, a link (not its target) or a folder with everything in it. Whatever cannot be deleted is recorded in `out` and
/// left in place, together with the folders that contain it. Returns whether `path` is gone. Stops early (returning false) once
/// `run` reports Cancel.
#[must_use = "false means the path is still there (or the run was cancelled): the caller decides whether that matters"]
pub fn remove(path: &Path, run: &dyn Run, out: &mut Removal) -> bool {
    remove_at(path, run, out, 0)
}

fn remove_at(path: &Path, run: &dyn Run, out: &mut Removal, depth: usize) -> bool {
    if run.cancelled() {
        return false;
    }
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return true,
        Err(e) => {
            out.skip(path, reason(&e));
            return false;
        }
    };
    let ft = meta.file_type();
    let gone = |r: std::io::Result<()>, out: &mut Removal| match r {
        Ok(()) => true,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
        Err(e) => {
            out.skip(path, reason(&e));
            false
        }
    };
    if ft.is_symlink() {
        // Never what it points to. A link to a folder is a directory entry on Windows (`remove_dir`).
        return gone(
            if is_folder_link(ft) {
                std::fs::remove_dir(path)
            } else {
                std::fs::remove_file(path)
            },
            out,
        );
    }
    if ft.is_dir() {
        if depth >= MAX_DEPTH {
            out.skip(path, "nested too deeply");
            return false;
        }
        let entries = match std::fs::read_dir(path) {
            Ok(it) => it,
            Err(e) => {
                out.skip(path, reason(&e));
                return false;
            }
        };
        let mut all = true;
        for entry in entries {
            match entry {
                Ok(entry) => all &= remove_at(&entry.path(), run, out, depth + 1),
                Err(e) => {
                    out.skip(path, reason(&e));
                    all = false;
                }
            }
        }
        // A folder that still holds something it could not delete (or a cancelled one) stays.
        return all && gone(std::fs::remove_dir(path), out);
    }
    let removed = gone(std::fs::remove_file(path), out);
    if removed {
        out.freed_bytes += meta.len();
        out.removed_files += 1;
    }
    removed
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::run::Recorder;
    use paddock_jobs::time::{FakeClock, SystemClock};

    pub fn write(path: &Path, bytes: usize) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, vec![b'x'; bytes]).unwrap();
    }

    #[allow(dead_code)] // the tests that need links run on Unix; Windows keeps the helper for them
    /// Links `link` to the folder `target`; false when the platform or the rights do not allow it.
    pub fn link_dir(target: &Path, link: &Path) -> bool {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(target, link).is_ok()
        }
        #[cfg(windows)]
        {
            std::os::windows::fs::symlink_dir(target, link).is_ok()
        }
    }

    pub fn standard() -> Budget {
        Budget::new(MAX_ENTRIES, MAX_SCAN_TIME, Arc::new(SystemClock))
    }

    #[test]
    fn sizes_files_and_folders_recursively() {
        let d = tempfile::tempdir().unwrap();
        write(&d.path().join("a.bin"), 10);
        write(&d.path().join("sub/b.bin"), 20);
        write(&d.path().join("sub/deeper/c.bin"), 30);
        let s = size_of(d.path(), &mut standard(), &());
        assert_eq!((s.bytes, s.files, s.capped), (60, 3, false));
        assert!(s.newest.is_some());
        assert_eq!(
            size_of(&d.path().join("a.bin"), &mut standard(), &()).bytes,
            10
        );
        assert_eq!(
            size_of(&d.path().join("missing"), &mut standard(), &()),
            Size::default()
        );
    }

    #[test]
    fn sizing_stops_at_the_entry_budget_the_deadline_and_cancel_and_says_so() {
        let d = tempfile::tempdir().unwrap();
        for i in 0..20 {
            write(&d.path().join(format!("f{i}")), 1);
        }
        let clock: Arc<dyn Clock> = Arc::new(SystemClock);
        let s = size_of(
            d.path(),
            &mut Budget::new(5, Duration::from_secs(60), clock),
            &(),
        );
        assert!(s.capped && s.files < 20);
        // The deadline is on the injected clock: advancing it ends the walk, no sleeping.
        let fake = FakeClock::new();
        let mut b = Budget::new(1_000, Duration::from_secs(10), Arc::new(fake.clone()));
        fake.advance(Duration::from_secs(11));
        let s = size_of(d.path(), &mut b, &());
        assert!(s.capped);
        assert_eq!(s.files, 0);
        // A spent budget caps every later category too.
        let mut spent = Budget::new(0, Duration::from_secs(60), Arc::new(SystemClock));
        assert!(size_of(d.path(), &mut spent, &()).capped);
        // Cancel ends the walk, and the result is a lower bound.
        let cancelled = Recorder::new();
        cancelled.cancel();
        assert!(size_of(d.path(), &mut standard(), &cancelled).capped);
    }

    #[cfg(unix)]
    #[test]
    fn sizing_does_not_follow_links_and_stops_at_the_depth_limit() {
        let d = tempfile::tempdir().unwrap();
        let outside = d.path().join("outside");
        write(&outside.join("big.bin"), 1000);
        let root = d.path().join("root");
        write(&root.join("small.bin"), 1);
        assert!(link_dir(&outside, &root.join("link")));
        assert_eq!(size_of(&root, &mut standard(), &()).bytes, 1);
        let mut deep = d.path().join("deep");
        for _ in 0..MAX_DEPTH + 2 {
            deep = deep.join("d");
        }
        write(&deep.join("f"), 1);
        assert!(size_of(&d.path().join("deep"), &mut standard(), &()).capped);
    }

    #[test]
    fn removal_deletes_everything_and_counts_what_it_freed() {
        let d = tempfile::tempdir().unwrap();
        write(&d.path().join("x/a.bin"), 5);
        write(&d.path().join("x/y/b.bin"), 7);
        let mut out = Removal::default();
        assert!(remove(&d.path().join("x"), &(), &mut out));
        assert!(!d.path().join("x").try_exists().unwrap());
        assert_eq!(
            (out.freed_bytes, out.removed_files, out.skipped_count),
            (12, 2, 0)
        );
        assert!(
            remove(&d.path().join("x"), &(), &mut out),
            "already gone counts as removed"
        );
    }

    #[cfg(unix)]
    #[test]
    fn removal_removes_a_link_but_never_its_target() {
        let d = tempfile::tempdir().unwrap();
        let outside = d.path().join("outside");
        write(&outside.join("keep.bin"), 3);
        let root = d.path().join("root");
        std::fs::create_dir_all(&root).unwrap();
        assert!(
            link_dir(&outside, &root.join("link")),
            "links are available here"
        );
        let mut out = Removal::default();
        assert!(remove(&root, &(), &mut out));
        assert!(!root.try_exists().unwrap());
        assert!(
            paddock_testkit::path::is_file(outside.join("keep.bin")),
            "the link's target must survive"
        );
        assert_eq!(out.freed_bytes, 0);
    }

    #[test]
    fn a_cancelled_removal_stops_and_keeps_the_rest() {
        let d = tempfile::tempdir().unwrap();
        write(&d.path().join("x/a.bin"), 5);
        let cancelled = Recorder::new();
        cancelled.cancel();
        assert!(!remove(
            &d.path().join("x"),
            &cancelled,
            &mut Removal::default()
        ));
        assert!(paddock_testkit::path::is_file(d.path().join("x/a.bin")));
    }

    #[cfg(unix)]
    #[test]
    fn what_cannot_be_deleted_is_listed_with_its_reason_and_its_folder_stays() {
        let d = tempfile::tempdir().unwrap();
        write(&d.path().join("x/locked/a.bin"), 5);
        write(&d.path().join("x/b.bin"), 2);
        let locked = d.path().join("x/locked");
        let shut = paddock_testkit::shut_folder(&locked, 0o555);
        let mut out = Removal::default();
        let root_user = std::fs::remove_file(locked.join("a.bin")).is_ok();
        let gone = remove(&d.path().join("x"), &(), &mut out);
        drop(shut);
        if !root_user {
            assert!(!gone);
            assert!(
                out.skipped_count >= 1 && out.skipped[0].reason.contains("not permitted"),
                "{out:?}"
            );
            assert!(
                !d.path().join("x/b.bin").try_exists().unwrap(),
                "the rest was removed"
            );
            assert!(d.path().join("x/locked").try_exists().unwrap());
        }
    }

    #[test]
    fn skipped_items_are_counted_but_listed_only_up_to_the_cap() {
        let mut r = Removal::default();
        for i in 0..(MAX_SKIPPED_LISTED + 5) {
            r.skip(Path::new(&format!("f{i}")), "in use");
        }
        assert_eq!(r.skipped.len(), MAX_SKIPPED_LISTED);
        assert_eq!(r.skipped_count, MAX_SKIPPED_LISTED as u64 + 5);
    }

    #[test]
    fn reasons_are_in_words() {
        let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert!(reason(&denied).contains("not permitted"));
        assert_eq!(reason(&std::io::Error::other("boom")), "boom");
        let sharing = std::io::Error::from_raw_os_error(32);
        assert_eq!(reason_on(&sharing, true), "in use by a running program");
        assert_ne!(reason_on(&sharing, false), "in use by a running program");
    }

    #[test]
    fn the_newest_time_is_the_later_one_and_nothing_is_older_than_something() {
        let t = SystemTime::UNIX_EPOCH + Duration::from_secs(5);
        assert_eq!(newer(Some(t), None), Some(t));
        assert_eq!(newer(None, Some(t)), Some(t));
        assert_eq!(newer(None, None), None);
        assert_eq!(
            newer(Some(t), Some(t + Duration::from_secs(1))),
            Some(t + Duration::from_secs(1))
        );
    }

    #[test]
    fn a_folder_nested_deeper_than_the_limit_is_left_in_place_with_a_reason() {
        let d = tempfile::tempdir().unwrap();
        let mut deep = d.path().join("deep");
        for _ in 0..MAX_DEPTH + 2 {
            deep = deep.join("d");
        }
        write(&deep.join("f"), 1);
        let mut out = Removal::default();
        assert!(!remove(&d.path().join("deep"), &(), &mut out));
        assert!(out.skipped.iter().any(|s| s.reason == "nested too deeply"));
    }

    #[cfg(unix)]
    #[test]
    fn sockets_and_other_special_files_are_not_sized_and_unreadable_folders_are_skipped_in_words() {
        let d = tempfile::tempdir().unwrap();
        write(&d.path().join("f"), 3);
        let _socket = std::os::unix::net::UnixListener::bind(d.path().join("sock")).unwrap();
        let s = size_of(d.path(), &mut standard(), &());
        assert_eq!(
            (s.bytes, s.files),
            (3, 1),
            "a socket is neither a file nor a folder"
        );
        // A folder nobody may read, and a path behind one.
        let closed = d.path().join("closed");
        write(&closed.join("inner/x"), 1);
        let shut = paddock_testkit::shut_folder(&closed, 0o000);
        let root_user = std::fs::read_dir(&closed).is_ok();
        let unreadable = size_of(&closed, &mut standard(), &());
        let mut out = Removal::default();
        let behind = remove(&closed.join("inner"), &(), &mut out);
        let itself = remove(&closed, &(), &mut out);
        drop(shut);
        if !root_user {
            assert_eq!(unreadable.files, 0);
            assert!(!behind && !itself);
            assert!(out.skipped_count >= 2, "{out:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn what_cannot_be_read_makes_the_size_a_lower_bound() {
        let d = tempfile::tempdir().unwrap();
        write(&d.path().join("f"), 3);
        // A file in the place of a folder: the look fails for an administrator too, and it is not "missing".
        let behind = size_of(&d.path().join("f/x"), &mut standard(), &());
        assert_eq!((behind.files, behind.unread), (0, 1));
        assert_eq!(
            size_of(&d.path().join("missing"), &mut standard(), &()).unread,
            0,
            "what is missing is empty"
        );
        write(&d.path().join("closed/x"), 5);
        let _shut = paddock_testkit::shut_folder(&d.path().join("closed"), 0o300);
        if std::fs::read_dir(d.path().join("closed")).is_ok() {
            paddock_testkit::not_measured!("this user (root) reads what nobody may read");
        }
        let s = size_of(d.path(), &mut standard(), &());
        assert_eq!((s.bytes, s.files, s.unread, s.capped), (3, 1, 1, false));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_that_stays_is_told_with_its_own_reason() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("held")).unwrap();
        let link = d.path().join("held/link");
        assert!(link_dir(d.path(), &link));
        let shut = paddock_testkit::shut_folder(&d.path().join("held"), 0o500);
        let mut out = Removal::default();
        let gone = remove(&link, &(), &mut out);
        drop(shut);
        if gone {
            paddock_testkit::not_measured!(
                "this user (root) deletes in a folder nobody may write to"
            );
        }
        assert!(
            out.skipped[0].reason.contains("not permitted"),
            "{:?}",
            out.skipped
        );
    }
}
