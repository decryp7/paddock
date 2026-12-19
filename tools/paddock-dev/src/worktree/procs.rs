//! Which folders have a process inside them: the "not in use" half of `clean` (a hint, never proof; ADR 0083 §1).
//!
//! Linux reads `/proc/<pid>/cwd`; macOS asks `lsof -a -d cwd`. Elsewhere the answer is "not available", and `clean`
//! then keeps every worktree rather than guess.

use std::path::{Path, PathBuf};

/// The current folders of the processes this user can see, or why they cannot be read: the one scan every caller uses
/// (`safe_remove`, `worktree clean`, `disk clean`). In this crate's own unit tests it answers an empty list at once: the real
/// scan is `lsof` on macOS, which took 60 s and more on a loaded machine and made tests that only delete a folder slow and flaky
/// (train 16: the slot test, `a_download_that_does_not_match_its_pin...`). A test that needs the real scan says so by name
/// ([`real_process_folders`]) with a reasoned exemption comment; the audit `no_source_file_calls_the_real_process_scan_in_a_test`
/// checks that.
/// Only where a scan exists (Linux, macOS): elsewhere the platform's own answer stays, which on Windows is the immediate "not
/// implemented on this OS" refusal that `disk clean` and its Windows test rely on (an empty list there would read as "no folder in use";
/// CI run 8346, windows-latest).
pub fn process_folders() -> Result<Vec<PathBuf>, String> {
    #[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
    {
        Ok(Vec::new())
    }
    #[cfg(not(all(test, any(target_os = "linux", target_os = "macos"))))]
    {
        imp::process_folders()
    }
}

/// The real scan, whatever the build: production's and the one test of the scan itself.
pub fn real_process_folders() -> Result<Vec<PathBuf>, String> {
    imp::process_folders()
}

/// Every path some process of this user has open (its current folder, executable, files and mapped libraries), or why that cannot be
/// read: the stricter half of "not in use" that `disk clean` asks of an orphan folder it has no owner record for. Like
/// [`process_folders`] it answers an empty list at once in this crate's own unit tests.
pub fn open_paths() -> Result<Vec<PathBuf>, String> {
    #[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
    {
        Ok(Vec::new())
    }
    #[cfg(not(all(test, any(target_os = "linux", target_os = "macos"))))]
    {
        imp::open_paths()
    }
}

/// The real scan of [`open_paths`], whatever the build.
pub fn real_open_paths() -> Result<Vec<PathBuf>, String> {
    imp::open_paths()
}

/// Some process has its current folder at or below `dir`.
pub fn any_inside(folders: &[PathBuf], dir: &Path) -> bool {
    folders.iter().any(|f| f.starts_with(dir))
}

#[cfg(target_os = "linux")]
mod imp {
    use std::path::PathBuf;

    pub fn process_folders() -> Result<Vec<PathBuf>, String> {
        let entries = std::fs::read_dir("/proc").map_err(|e| format!("cannot read /proc: {e}"))?;
        Ok(entries
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit()))
            .filter_map(|e| std::fs::read_link(e.path().join("cwd")).ok())
            .collect())
    }

    pub fn open_paths() -> Result<Vec<PathBuf>, String> {
        let entries = std::fs::read_dir("/proc").map_err(|e| format!("cannot read /proc: {e}"))?;
        let mut out = Vec::new();
        for e in entries.flatten() {
            if !e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            for link in ["cwd", "exe"] {
                out.extend(std::fs::read_link(e.path().join(link)).ok());
            }
            if let Ok(fds) = std::fs::read_dir(e.path().join("fd")) {
                out.extend(fds.flatten().filter_map(|f| std::fs::read_link(f.path()).ok()));
            }
        }
        Ok(out)
    }
}

/// The limits of an `lsof` scan: no wall clock (user decisions 699 and 711). A loaded Mac runner's scan outlived a 60 s limit and
/// was ended with nothing printed ("lsof printed nothing: ", CI run 10472, job 74022); only a tree that stops moving or spins ends it.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn lsof_limits(cap: usize) -> paddock_proc::Limits {
    paddock_proc::Limits::hang_guarded().max_output(cap)
}

#[cfg(target_os = "macos")]
mod imp {
    use super::lsof_limits;
    use paddock_proc::{Outcome, command, run_bounded};
    use std::path::PathBuf;

    pub fn process_folders() -> Result<Vec<PathBuf>, String> {
        let mut cmd = command("lsof");
        cmd.args(["-w", "-a", "-d", "cwd", "-Fn"]);
        let out = run_bounded(cmd, lsof_limits(1 << 26)).map_err(|e| e.to_string())?;
        if let Outcome::TimedOut | Outcome::OutputCap = out.outcome {
            return Err(format!(
                "lsof was ended before it finished ({:?}): {}",
                out.outcome,
                out.stderr_text().trim()
            ));
        }
        // lsof exits 1 when nothing matched some filter; any output at all means it ran.
        if out.stdout.is_empty() && !out.success() {
            return Err(format!("lsof printed nothing: {}", out.stderr_text().trim()));
        }
        Ok(out
            .stdout_text()
            .lines()
            .filter_map(|l| l.strip_prefix('n'))
            .map(PathBuf::from)
            .collect())
    }

    pub fn open_paths() -> Result<Vec<PathBuf>, String> {
        let mut cmd = command("lsof");
        cmd.args(["-w", "-n", "-P", "-Fn"]);
        let out = run_bounded(cmd, lsof_limits(1 << 28)).map_err(|e| e.to_string())?;
        if let Outcome::TimedOut | Outcome::OutputCap = out.outcome {
            return Err(format!(
                "lsof was ended before it finished ({:?}): {}",
                out.outcome,
                out.stderr_text().trim()
            ));
        }
        if out.stdout.is_empty() && !out.success() {
            return Err(format!("lsof printed nothing: {}", out.stderr_text().trim()));
        }
        Ok(out
            .stdout_text()
            .lines()
            .filter_map(|l| l.strip_prefix('n'))
            .map(PathBuf::from)
            .collect())
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod imp {
    use std::path::PathBuf;

    pub fn process_folders() -> Result<Vec<PathBuf>, String> {
        Err("reading other processes' folders is not implemented on this OS".to_string())
    }

    pub fn open_paths() -> Result<Vec<PathBuf>, String> {
        Err("reading other processes' open files is not implemented on this OS".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_in_use_when_a_process_is_at_or_below_it() {
        let folders = vec![PathBuf::from("/w/a/src"), PathBuf::from("/w/b")];
        assert!(any_inside(&folders, Path::new("/w/a")));
        assert!(any_inside(&folders, Path::new("/w/b")));
        assert!(!any_inside(&folders, Path::new("/w/ab")));
        assert!(!any_inside(&folders, Path::new("/w/c")));
    }

    /// Regression (CI run 10472, job 74022): the scan's `lsof` was ended by a 60 s clock on a loaded Mac runner.
    #[test]
    fn an_lsof_scan_is_ended_by_no_clock() {
        let l = lsof_limits(1);
        assert_eq!(l.timeout, std::time::Duration::MAX, "a wall clock ends the scan");
        assert!(l.stall.is_some() && l.spin.is_some(), "the scan has no hang guard: {l:?}");
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn this_process_is_found_in_its_own_folder() {
        let here = paddock_env::winpath::real(&std::env::current_dir().unwrap()).unwrap();
        // conformance: real-scan — this test is the scan's own: it must find this very process through the real lsof or /proc
        let folders = real_process_folders().unwrap();
        assert!(any_inside(&folders, &here), "{here:?} not among {} folders", folders.len());
    }
}
