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

/// What `cargo xwin <command>` sets for its child that is left out of the prepared environment, so the compile cache's key stays the one
/// of `cargo xwin clippy` (the clippy rows run nothing under wine, and the debug level of wine is no part of a compile).
const LEFT_OUT: [&str; 2] = ["CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUNNER", "WINEDEBUG"];

/// The exports of `cargo xwin env` that a row applies: [`LEFT_OUT`] removed. An EMPTY export means "the variable is not set":
/// `cargo xwin clippy` removes `RUSTFLAGS` from its child, and `env` can only print that as `RUSTFLAGS=""`, which cargo would read as
/// "no flags at all" and ignore `CARGO_TARGET_*_RUSTFLAGS` and `.cargo/config.toml` (measured: `+crt-static` was lost).
pub fn applied(exports: Vec<(String, String)>) -> Vec<(String, String)> {
    exports.into_iter().filter(|(k, _)| !LEFT_OUT.contains(&k.as_str())).collect()
}

/// `call` with the prepared environment on it: a value is set, an empty value removes the variable, and the PATH keeps the row's own with
/// the directories `cargo xwin env` added (for its clang) in front.
pub fn apply(mut call: crate::ci_tool::ToolCall, prepared: &[(String, String)], own_path: &str) -> crate::ci_tool::ToolCall {
    for (k, v) in prepared {
        call = if k == "PATH" {
            call.env("PATH", path_with_added(own_path, v))
        } else if v.is_empty() {
            call.without(k.as_str())
        } else {
            call.env(k.as_str(), v.as_str())
        };
    }
    call
}

/// Runs `prepare` (the call of `cargo xwin env`) while holding the lock file `lock`, which every gate run of the repository's worktrees
/// takes first: the set-up of the shared cache never runs twice at once, however many rows or runs start together. While another holds
/// it, one line says so (`say`); the wait ends at `bound` or when `stop` is set (Cancel), as an `Err` that says which. The kernel frees
/// the lock when its holder ends, so a dead holder never holds it. A lock file that cannot be opened is an `Err` too: no fallback into
/// the race.
pub fn prepare_locked<T>(
    lock: &Path,
    bound: std::time::Duration,
    stop: &std::sync::atomic::AtomicBool,
    say: &dyn Fn(&str),
    prepare: impl FnOnce() -> T,
) -> Result<T, String> {
    if let Some(parent) = lock.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(lock)
        .map_err(|e| format!("the lock of the xwin cache {} cannot be opened ({e})", lock.display()))?;
    let began = std::time::Instant::now();
    let mut said = false;
    let mut file = file;
    let held = loop {
        use paddock_env::held_lock::{Attempt, HeldLock, Mode};
        match HeldLock::attempt(file, Mode::Exclusive) {
            Ok(Attempt::Held(held)) => break held,
            Ok(Attempt::Busy(back)) => file = back,
            Err(e) => {
                return Err(format!("the lock of the xwin cache {} cannot be taken ({e})", lock.display()));
            }
        }
        if stop.load(std::sync::atomic::Ordering::SeqCst) {
            return Err("the push was stopped while waiting for the xwin cache's set-up lock".to_string());
        }
        if began.elapsed() >= bound {
            return Err(format!(
                "the xwin cache's set-up lock was not free after {} s (another gate run holds it)",
                bound.as_secs()
            ));
        }
        if !said {
            said = true;
            say("pre-push: waiting for another run to finish setting up the shared xwin cache (it holds the lock for a moment)");
        }
        // The lock has no event to wait on: it is looked at again after a short pause.
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    let out = prepare();
    drop(held);
    Ok(out)
}

/// The environment of `cargo xwin env` for the Windows target, once per process, read under [`prepare_locked`] with `run` (which returns
/// the command's standard output, or why it failed). A failure is kept for the rest of the run: the Windows rows are not measured with it.
pub fn environment(
    lock: &Path,
    bound: std::time::Duration,
    stop: &std::sync::atomic::AtomicBool,
    say: &dyn Fn(&str),
    run: impl FnOnce() -> Result<String, String>,
) -> &'static Result<Vec<(String, String)>, String> {
    static PREPARED: OnceLock<Result<Vec<(String, String)>, String>> = OnceLock::new();
    PREPARED.get_or_init(|| {
        prepare_locked(lock, bound, stop, say, run)
            .and_then(|r| r)
            .map(|text| applied(parse_exports(&text)))
    })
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
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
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
        /// How long a set-up waits for a second one to show up (an event; the limit only ends a wait that nobody joins).
        hang: Duration,
    }

    impl SharedCache {
        fn setup(&self) -> Result<String, String> {
            if self.inside.fetch_add(1, Ordering::SeqCst) > 0 {
                self.clashes.fetch_add(1, Ordering::SeqCst);
            }
            let mut n = self.seen.lock().unwrap();
            *n += 1;
            self.changed.notify_all();
            let _ = self.changed.wait_timeout_while(n, self.hang, |n| *n < 2).unwrap();
            if self.inside.load(Ordering::SeqCst) > 1 {
                self.clashes.fetch_add(1, Ordering::SeqCst);
            }
            self.inside.fetch_sub(1, Ordering::SeqCst);
            Ok("export CC=\"clang-cl\";\n".to_string())
        }
    }

    fn cache(hang: Duration) -> SharedCache {
        SharedCache {
            hang,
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
        let c = cache(Duration::from_millis(200));
        std::thread::scope(|s| {
            for _ in 0..6 {
                s.spawn(|| {
                    prepare_locked(&lock, Duration::from_secs(60), &AtomicBool::new(false), &|_| {}, || c.setup())
                        .unwrap()
                        .unwrap()
                });
            }
        });
        assert_eq!(c.clashes.load(Ordering::SeqCst), 0, "two set-ups of the shared cache overlapped");
    }

    /// Control: the same starts without the lock do overlap, so the test above can see the clash it guards.
    #[test]
    fn without_the_lock_the_same_starts_do_overlap() {
        // A wide hang limit: the wait ends the moment a second set-up is inside, so a loaded machine cannot hide the clash.
        let c = cache(Duration::from_secs(30));
        std::thread::scope(|s| {
            for _ in 0..6 {
                s.spawn(|| c.setup().unwrap());
            }
        });
        assert!(c.clashes.load(Ordering::SeqCst) > 0, "the stand-in cache cannot see a clash");
    }

    /// The lock is bounded and honours Cancel: held by someone else, the preparation is an Err (the rows are not measured), never a
    /// fallback into the race.
    #[test]
    fn a_held_lock_ends_at_the_bound_or_at_cancel_and_the_preparation_does_not_run() {
        let d = tempfile::tempdir().unwrap();
        let lock = d.path().join("xwin-cache.lock");
        let holder = prepare_locked(&lock, Duration::from_secs(5), &AtomicBool::new(false), &|_| {}, || {
            let ran = AtomicBool::new(false);
            let said = Mutex::new(Vec::<String>::new());
            let late = prepare_locked(
                &lock,
                Duration::from_millis(150),
                &AtomicBool::new(false),
                &|l| said.lock().unwrap().push(l.into()),
                || ran.store(true, Ordering::SeqCst),
            );
            let cancelled = prepare_locked(&lock, Duration::from_secs(30), &AtomicBool::new(true), &|_| {}, || {
                ran.store(true, Ordering::SeqCst)
            });
            (late, cancelled, ran.load(Ordering::SeqCst), said.into_inner().unwrap())
        })
        .unwrap();
        let (late, cancelled, ran, said) = holder;
        assert!(late.unwrap_err().contains("was not free after"), "the bound");
        assert!(cancelled.unwrap_err().contains("was stopped"), "Cancel");
        assert!(!ran, "the preparation ran without the lock");
        assert_eq!(said.len(), 1, "one line while waiting: {said:?}");
    }

    /// The applied environment: an empty export removes the variable (`RUSTFLAGS`), the runner and the wine debug level are left out, and
    /// the PATH keeps the row's own with xwin's directories in front. Bypassing `apply` leaves the child with xwin's clang off its PATH.
    #[test]
    fn the_prepared_environment_removes_rustflags_leaves_out_the_runner_and_keeps_the_path() {
        let text = "export CC=\"clang-cl\";\nexport RUSTFLAGS=\"\";\nexport WINEDEBUG=\"-all\";\nexport CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUNNER=\"wine\";\nexport CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS=\"-C linker-flavor=lld-link\";\nexport PATH=\"/llvm/bin:/a\";\n";
        let prepared = applied(parse_exports(text));
        assert!(
            prepared.iter().all(|(k, _)| k != "WINEDEBUG" && !k.ends_with("_RUNNER")),
            "{prepared:?}"
        );
        let parent: std::collections::HashMap<String, String> = [("PATH", "/a"), ("RUSTFLAGS", "-D warnings")]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let call = apply(crate::ci_tool::ToolCall::new("cargo").pass(["PATH", "RUSTFLAGS"]), &prepared, "/a");
        let env = call.child_env(&parent);
        assert!(
            !env.iter().any(|(k, _)| k == "RUSTFLAGS"),
            "an empty RUSTFLAGS export removes it: {env:?}"
        );
        assert!(env.contains(&("CC".into(), "clang-cl".into())), "{env:?}");
        assert!(
            env.iter()
                .any(|(k, v)| k == "CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS" && v.contains("lld-link")),
            "the target flags stay: {env:?}"
        );
        let path = env.iter().rfind(|(k, _)| k == "PATH").map(|(_, v)| v.clone()).unwrap();
        assert!(path.starts_with("/llvm/bin") && path.ends_with("/a"), "{path}");
        // Control: the call without `apply` has neither the clang directory nor the removal.
        let bare = crate::ci_tool::ToolCall::new("cargo")
            .pass(["PATH", "RUSTFLAGS"])
            .child_env(&parent);
        assert!(
            bare.iter().any(|(k, _)| k == "RUSTFLAGS") && !bare.iter().any(|(k, v)| k == "PATH" && v.contains("llvm")),
            "{bare:?}"
        );
    }
}
