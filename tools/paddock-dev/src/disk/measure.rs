//! Sizes and the bounded worker pool: a folder's size on disk, measured with a time limit, and the folders measured in
//! parallel (ER-20: a few threads for an SSD, never one thread per folder).

use paddock_env::{There, there};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// A measured size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    /// Bytes on disk (allocated blocks on Unix, file lengths elsewhere; a hard-linked file counts once).
    pub bytes: u64,
    /// The time limit ended the walk, or a part of it could not be read: the real size is larger.
    pub partial: bool,
}

/// The bytes a file takes on the disk.
#[cfg(unix)]
pub(crate) fn disk_bytes(m: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    m.blocks() * 512
}

#[cfg(not(unix))]
pub(crate) fn disk_bytes(m: &std::fs::Metadata) -> u64 {
    m.len()
}

/// What tells the names of one file apart from another file, for a file with several names.
#[cfg(unix)]
pub(crate) fn link_id(m: &std::fs::Metadata) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    (m.nlink() > 1).then(|| (m.dev(), m.ino()))
}

#[cfg(not(unix))]
pub(crate) fn link_id(_: &std::fs::Metadata) -> Option<(u64, u64)> {
    None
}

/// The size of `dir`, not following symlinks, giving up after `limit`.
pub fn folder_size(dir: &Path, limit: Duration) -> Size {
    folder_size_on(dir, limit, 1)
}

/// What the threads of one walk share: the folders nobody has read yet and how many threads are reading one.
struct Walk {
    todo: Vec<PathBuf>,
    reading: usize,
}

/// [`folder_size`] on `threads` threads that share the folders below `dir`: for one large folder that somebody waits for.
pub fn folder_size_on(dir: &Path, limit: Duration, threads: usize) -> Size {
    // clock: matter — the caller's time, and the size then says that it is not whole
    let deadline = Instant::now() + limit;
    let walk = Mutex::new(Walk {
        todo: vec![dir.to_path_buf()],
        reading: 0,
    });
    let more = Condvar::new();
    let seen: Mutex<HashSet<(u64, u64)>> = Mutex::default();
    let (total, late, unread) = (AtomicU64::new(0), AtomicBool::new(false), AtomicBool::new(false));
    std::thread::scope(|s| {
        for _ in 0..threads.max(1) {
            s.spawn(|| {
                loop {
                    let next = {
                        let mut w = walk.lock().unwrap_or_else(PoisonError::into_inner);
                        loop {
                            if let Some(d) = w.todo.pop() {
                                w.reading += 1;
                                break Some(d);
                            }
                            if w.reading == 0 {
                                break None;
                            }
                            w = more.wait(w).unwrap_or_else(PoisonError::into_inner);
                        }
                    };
                    let Some(d) = next else { break };
                    let below = read_folder(&d, deadline, &seen, &total, &late, &unread);
                    let mut w = walk.lock().unwrap_or_else(PoisonError::into_inner);
                    w.reading -= 1;
                    if late.load(Ordering::Relaxed) {
                        w.todo.clear();
                    } else {
                        w.todo.extend(below);
                    }
                    more.notify_all();
                }
            });
        }
    });
    Size {
        bytes: total.into_inner(),
        partial: late.into_inner() || unread.into_inner(),
    }
}

/// Adds what stands directly in `dir` to `total` and returns the folders in it. What is gone by then has no size; what cannot be read is told by
/// `unread`.
fn read_folder(
    dir: &Path,
    deadline: Instant,
    seen: &Mutex<HashSet<(u64, u64)>>,
    total: &AtomicU64,
    late: &AtomicBool,
    unread: &AtomicBool,
) -> Vec<PathBuf> {
    fn seen_there<T>(look: std::io::Result<T>, unread: &AtomicBool) -> Option<T> {
        match there(look) {
            There::Yes(found) => Some(found),
            There::No => None,
            There::NotKnown(_) => {
                unread.store(true, Ordering::Relaxed);
                None
            }
        }
    }
    let mut below = Vec::new();
    let Some(entries) = seen_there(std::fs::read_dir(dir), unread) else {
        return below;
    };
    let mut bytes = 0;
    for (n, entry) in entries.enumerate() {
        if n.is_multiple_of(256) && Instant::now() >= deadline {
            late.store(true, Ordering::Relaxed);
            break;
        }
        // The entry's own answer, which follows no link: on Windows it came with the listing, where a question by path opens every file.
        let Some(entry) = seen_there(entry, unread) else { continue };
        let Some(m) = seen_there(entry.metadata(), unread) else { continue };
        if m.is_dir() {
            below.push(entry.path());
        }
        if let Some(id) = link_id(&m)
            && !seen.lock().unwrap_or_else(PoisonError::into_inner).insert(id)
        {
            continue;
        }
        bytes += disk_bytes(&m);
    }
    total.fetch_add(bytes, Ordering::Relaxed);
    below
}

/// Runs `f` over `items` on `jobs` threads, results in the order of `items`.
pub fn par_map<T: Sync, R: Send>(items: &[T], jobs: usize, f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let slots: Vec<Mutex<Option<R>>> = items.iter().map(|_| Mutex::new(None)).collect();
    std::thread::scope(|s| {
        for _ in 0..jobs.clamp(1, items.len().max(1)) {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(i) else { break };
                    let r = f(item);
                    if let Ok(mut slot) = slots[i].lock() {
                        *slot = Some(r);
                    }
                }
            });
        }
    });
    slots.into_iter().filter_map(|m| m.into_inner().ok().flatten()).collect()
}

/// Every folder's size, on `jobs` threads, each limited to `limit`.
pub fn sizes(paths: &[PathBuf], jobs: usize, limit: Duration) -> Vec<Size> {
    par_map(paths, jobs, |p| folder_size(p, limit))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn several_threads_find_the_same_size_and_count_a_hard_link_once() {
        let dir = tempfile::tempdir().unwrap();
        for a in 0..20 {
            let d = dir.path().join(format!("{a}/deep/er"));
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("f"), vec![1u8; 10_000]).unwrap();
        }
        let one = folder_size(dir.path(), Duration::from_secs(60));
        assert!(one.bytes >= 200_000 && !one.partial, "{one:?}");
        assert_eq!(folder_size_on(dir.path(), Duration::from_secs(60), 8), one);
        assert!(folder_size_on(dir.path(), Duration::ZERO, 8).partial);
        #[cfg(unix)]
        {
            // conformance: not-a-program — a data file of this test
            std::fs::hard_link(dir.path().join("0/deep/er/f"), dir.path().join("1/deep/er/again")).unwrap();
            assert_eq!(folder_size_on(dir.path(), Duration::from_secs(60), 8), one);
        }
    }

    #[test]
    fn a_folder_is_the_sum_of_its_files_and_a_symlink_is_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let big = tempfile::tempdir().unwrap();
        std::fs::write(big.path().join("huge"), vec![1u8; 1 << 20]).unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("sub/a"), vec![1u8; 100_000]).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(big.path(), dir.path().join("link")).unwrap();
        let s = folder_size(dir.path(), Duration::from_secs(30));
        assert!(!s.partial);
        assert!(s.bytes >= 100_000 && s.bytes < 400_000, "{}", s.bytes);
    }

    #[cfg(unix)]
    #[test]
    fn a_hard_linked_file_counts_once() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a"), vec![1u8; 200_000]).unwrap();
        // conformance: not-a-program — a data file of a test of how links are counted; never run
        std::fs::hard_link(dir.path().join("a"), dir.path().join("b")).unwrap();
        let s = folder_size(dir.path(), Duration::from_secs(30));
        assert!(s.bytes < 300_000, "{}", s.bytes);
    }

    /// Nothing is there, or nobody could look: 0 bytes is the size of the first only.
    #[test]
    fn a_folder_that_cannot_be_read_is_not_0_bytes_large() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("in-its-place");
        std::fs::write(&file, "").unwrap();
        let limit = Duration::from_secs(60);
        assert!(folder_size(&file, limit).partial);
        assert_eq!(folder_size(&d.path().join("none"), limit), Size { bytes: 0, partial: false });
    }

    #[test]
    fn a_walk_past_its_limit_stops_and_says_partial() {
        let dir = tempfile::tempdir().unwrap();
        for n in 0..600 {
            std::fs::write(dir.path().join(format!("f{n}")), b"x").unwrap();
        }
        let s = folder_size(dir.path(), Duration::ZERO);
        assert!(s.partial);
    }

    #[test]
    fn par_map_keeps_the_order_and_runs_everything_once() {
        let items: Vec<u32> = (0..50).collect();
        let out = par_map(&items, 4, |n| n * 2);
        assert_eq!(out, items.iter().map(|n| n * 2).collect::<Vec<_>>());
        assert!(par_map::<u32, u32>(&[], 4, |n| *n).is_empty());
    }
}
