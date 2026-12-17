//! The Windows cross-compile environment, prepared once per gate run under one cross-process lock (ER-51).
//!
//! `cargo xwin <command>` removes and recreates links in one cache folder of the user (`~/Library/Caches/cargo-xwin/clang-cl/...`) every
//! time it starts. Several gate rows start at the same moment now (no number of rows at once, user decision 652), and two starts at once
//! failed with "failed to symlink file ...: File exists". The cause is a shared resource, not a machine number: this module asks
//! `cargo xwin env` once, while holding a file lock that every gate run of the repository's worktrees takes first (the checkout's own state folder; another clone of the repository has its own), and the rows run plain
//! `cargo <command> --target ...` with the environment it printed (the very variables `cargo xwin <command>` sets for its child), so no
//! row starts `cargo xwin` again and no row touches the cache folder.

use std::path::Path;
use std::sync::OnceLock;

/// The `export NAME="value";` lines `cargo xwin env` prints, as pairs. A line that is not an export is left out.
pub fn parse_exports(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| {
            let rest = l.trim().strip_prefix("export ")?;
            let (name, value) = rest.split_once('=')?;
            let value = value.trim_end_matches(';').trim();
            let value = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(value);
            Some((name.trim().to_string(), value.to_string()))
        })
        .collect()
}

/// Runs `prepare` (the call of `cargo xwin env`) while holding the lock file `lock`, which every gate run of the repository's worktrees takes: the
/// set-up of the shared cache never runs twice at once, however many rows or runs start together. The wait is for the lock's own release
/// (the kernel frees it when its holder ends, so a dead holder never holds it); a lock file that cannot be opened is said and `prepare`
/// runs without it, as the build-folder locks do.
pub fn prepare_locked<T>(lock: &Path, prepare: impl FnOnce() -> T) -> T {
    if let Some(parent) = lock.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let held = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(lock)
        .ok()
        .filter(|f| f.lock().is_ok());
    if held.is_none() {
        eprintln!(
            "pre-push: no lock for the xwin cache ({}): its set-up runs without it",
            lock.display()
        );
    }
    let out = prepare();
    drop(held);
    out
}

/// The environment of `cargo xwin env` for the Windows target, once per process, read under [`prepare_locked`] with `run` (which returns
/// the command's standard output, or why it failed).
pub fn environment(lock: &Path, run: impl FnOnce() -> Result<String, String>) -> &'static Result<Vec<(String, String)>, String> {
    static PREPARED: OnceLock<Result<Vec<(String, String)>, String>> = OnceLock::new();
    PREPARED.get_or_init(|| prepare_locked(lock, run).map(|text| parse_exports(&text)))
}

/// `args` of a `cargo xwin <command> ...` call without the `xwin` word (the plain cargo call the prepared environment makes), or `None`
/// when it is not one.
pub fn plain_cargo_args(args: &[String]) -> Option<Vec<String>> {
    (args.first().is_some_and(|a| a == "xwin")).then(|| args[1..].to_vec())
}

/// A PATH value for `after` with the directories `cargo xwin env` added (for its clang) put in front of `before`, the PATH the row has.
pub fn path_with_added(before: &str, after: &str) -> String {
    let have: Vec<std::path::PathBuf> = std::env::split_paths(before).collect();
    let mut dirs: Vec<std::path::PathBuf> = std::env::split_paths(after)
        .filter(|d| !d.as_os_str().is_empty() && !have.contains(d))
        .collect();
    dirs.extend(have);
    std::env::join_paths(dirs).map_or_else(|_| before.to_string(), |p| p.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Condvar, Mutex};
    use std::time::Duration;

    #[test]
    fn the_exports_of_cargo_xwin_env_are_read_as_pairs() {
        let text = "export AR_x86_64_pc_windows_msvc=\"llvm-lib\";\nexport LIB=\"/c/a;/c/b\";\nexport RUSTFLAGS=\"\";\nnot an export\n";
        assert_eq!(
            parse_exports(text),
            [
                ("AR_x86_64_pc_windows_msvc".to_string(), "llvm-lib".to_string()),
                ("LIB".to_string(), "/c/a;/c/b".to_string()),
                ("RUSTFLAGS".to_string(), String::new()),
            ]
        );
    }

    #[test]
    fn a_cargo_xwin_call_becomes_the_plain_cargo_call_and_nothing_else_does() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            plain_cargo_args(&v(&["xwin", "clippy", "--target", "t"])),
            Some(v(&["clippy", "--target", "t"]))
        );
        assert_eq!(plain_cargo_args(&v(&["clippy", "xwin"])), None);
        assert_eq!(plain_cargo_args(&[]), None);
        let (a, b) = (
            std::env::join_paths(["a", "b"]).unwrap(),
            std::env::join_paths(["llvm", "a", "b"]).unwrap(),
        );
        let want = std::env::join_paths(["llvm", "a", "b"]).unwrap();
        assert_eq!(path_with_added(&a.to_string_lossy(), &b.to_string_lossy()), want.to_string_lossy());
    }

    /// The shared cache folder of a stand-in `cargo xwin`: its set-up removes and recreates a link, so two set-ups at the same moment fail
    /// ("File exists"). A set-up waits for a second one to show up (an event, bounded only as a hang detector) so that, without a lock,
    /// the overlap is certain and not a matter of timing under load (ER-12).
    struct SharedCache {
        inside: AtomicUsize,
        clashes: AtomicUsize,
        seen: Mutex<usize>,
        changed: Condvar,
    }

    impl SharedCache {
        fn setup(&self) -> Result<String, String> {
            if self.inside.fetch_add(1, Ordering::SeqCst) > 0 {
                self.clashes.fetch_add(1, Ordering::SeqCst);
            }
            let mut n = self.seen.lock().unwrap();
            *n += 1;
            self.changed.notify_all();
            let _ = self.changed.wait_timeout_while(n, Duration::from_millis(300), |n| *n < 2).unwrap();
            if self.inside.load(Ordering::SeqCst) > 1 {
                self.clashes.fetch_add(1, Ordering::SeqCst);
            }
            self.inside.fetch_sub(1, Ordering::SeqCst);
            Ok("export CC=\"clang-cl\";\n".to_string())
        }
    }

    fn cache() -> SharedCache {
        SharedCache {
            inside: AtomicUsize::new(0),
            clashes: AtomicUsize::new(0),
            seen: Mutex::new(0),
            changed: Condvar::new(),
        }
    }

    /// Several starts at once against one scratch cache folder: with the lock no two set-ups overlap.
    #[test]
    fn starts_at_once_never_set_the_shared_cache_up_at_once() {
        let d = tempfile::tempdir().unwrap();
        let lock = d.path().join("locks").join("xwin-cache.lock");
        let c = cache();
        std::thread::scope(|s| {
            for _ in 0..6 {
                s.spawn(|| prepare_locked(&lock, || c.setup()).unwrap());
            }
        });
        assert_eq!(c.clashes.load(Ordering::SeqCst), 0, "two set-ups of the shared cache overlapped");
    }

    /// Control: the same starts without the lock do overlap, so the test above can see the clash it guards.
    #[test]
    fn without_the_lock_the_same_starts_do_overlap() {
        let c = cache();
        std::thread::scope(|s| {
            for _ in 0..6 {
                s.spawn(|| c.setup().unwrap());
            }
        });
        assert!(c.clashes.load(Ordering::SeqCst) > 0, "the stand-in cache cannot see a clash");
    }
}
