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

/// Every path some other process of this user has open (its current folder, executable, files and mapped libraries), or why that cannot
/// be read: what `disk clean` asks before it deletes. This process is left out: it holds cargo's locks in the folder it asks about. Like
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
    use super::no_unread_person;
    use std::io::ErrorKind;
    use std::path::{Path, PathBuf};

    /// Every process, given to `look`; one it may not read must be no other person's.
    fn each(mut look: impl FnMut(&Path) -> std::io::Result<()>) -> Result<(), String> {
        use std::os::unix::fs::MetadataExt;
        let unread = |e: std::io::Error| format!("cannot read /proc: {e}");
        let mut denied = Vec::new();
        for e in std::fs::read_dir("/proc").map_err(unread)? {
            let e = e.map_err(unread)?;
            let Ok(pid) = e.file_name().to_string_lossy().parse::<u32>() else {
                continue;
            };
            // Any other error is a process that ended meanwhile, or one of the kernel's.
            if look(&e.path()).is_err_and(|e| e.kind() == ErrorKind::PermissionDenied)
                && let Ok(m) = e.metadata()
            {
                denied.push((pid, m.uid()));
            }
        }
        no_unread_person(denied, paddock_proc::effective_uid())
    }

    pub fn process_folders() -> Result<Vec<PathBuf>, String> {
        let mut out = Vec::new();
        each(|p| {
            out.push(std::fs::read_link(p.join("cwd"))?);
            Ok(())
        })?;
        Ok(out)
    }

    pub fn open_paths() -> Result<Vec<PathBuf>, String> {
        let mut out = Vec::new();
        let me = Path::new("/proc").join(std::process::id().to_string());
        each(|p| {
            if p == me {
                return Ok(());
            }
            out.extend(std::fs::read_link(p.join("exe")).ok());
            out.push(std::fs::read_link(p.join("cwd"))?);
            out.extend(
                std::fs::read_dir(p.join("fd"))?
                    .flatten()
                    .filter_map(|f| std::fs::read_link(f.path()).ok()),
            );
            Ok(())
        })?;
        Ok(out)
    }
}

/// The numbers a login system gives people's accounts. 65534 is `nobody` on Linux and -2 is on macOS, so both are above the range.
#[cfg_attr(windows, allow(dead_code))]
const PEOPLE: std::ops::Range<u32> = if cfg!(target_os = "macos") { 501..65_534 } else { 1000..65_534 };

/// Refuses when a process of another person could not be looked at: it may use any folder both can write, so "nobody uses it" is not
/// known. A process of the system is left out, because about 300 of them always run and a normal user can never read them: that would
/// keep every folder for ever. So this does not see a folder that only root or a service uses, such as a `sudo` build or a container.
/// One of your own is left out too, or every folder would stay: `lsof` lists neither a process that has ended and that nobody has waited for nor
/// one that started since (6 and about 25 on this Mac, 25 December 2026; every other was listed). So a program of yours that forbids looking at it isn't seen.
#[cfg_attr(windows, allow(dead_code))]
fn no_unread_person(unread: impl IntoIterator<Item = (u32, u32)>, me: u32) -> Result<(), String> {
    match unread.into_iter().find(|(_, uid)| *uid != me && PEOPLE.contains(uid)) {
        Some((pid, uid)) => Err(format!(
            "process {pid} of another account ({uid}) cannot be looked at; run this when nobody else is logged in"
        )),
        None => Ok(()),
    }
}

/// The paths `lsof -Fn` printed, when `ps` (pid and uid a line) names no other person's process that it left out: without rights,
/// `lsof` leaves out what it may not read and says nothing.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn paths_of(lsof: &str, ps: &str, me: u32) -> Result<Vec<PathBuf>, String> {
    let shown: std::collections::HashSet<u32> = lsof.lines().filter_map(|l| l.strip_prefix('p')?.parse().ok()).collect();
    let mut unread = Vec::new();
    for line in ps.lines().filter(|l| !l.trim().is_empty()) {
        let mut words = line.split_whitespace();
        let (Some(Ok(pid)), Some(uid)) = (words.next().map(str::parse::<u32>), words.next()) else {
            return Err(format!("ps printed a line that is no process: `{line}`"));
        };
        // `ps` writes nobody's -2 so, which is no person.
        if let Ok(uid) = uid.parse::<u32>()
            && !shown.contains(&pid)
        {
            unread.push((pid, uid));
        }
    }
    if shown.is_empty() || ps.trim().is_empty() {
        return Err("the list of processes is empty".into());
    }
    no_unread_person(unread, me)?;
    Ok(lsof.lines().filter_map(|l| l.strip_prefix('n')).map(PathBuf::from).collect())
}

/// The limits of an `lsof` scan: no wall clock (user decisions 699 and 711). A loaded Mac runner's scan outlived a 60 s limit and
/// was ended with nothing printed ("lsof printed nothing: ", CI run 10472, job 74022); only a tree that stops moving or spins ends it.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn lsof_limits(cap: usize) -> paddock_proc::Limits {
    paddock_proc::Limits::hang_guarded().max_output(cap)
}

#[cfg(target_os = "macos")]
mod imp {
    use super::{lsof_limits, paths_of};
    use paddock_proc::{Outcome, command, run_bounded};
    use std::path::PathBuf;

    fn text_of(program: &str, args: &[&str], cap: usize) -> Result<String, String> {
        let mut cmd = command(program);
        cmd.args(args);
        let out = run_bounded(cmd, lsof_limits(cap)).map_err(|e| e.to_string())?;
        if let Outcome::TimedOut | Outcome::OutputCap = out.outcome {
            return Err(format!(
                "{program} was ended before it finished ({:?}): {}",
                out.outcome,
                out.stderr_text().trim()
            ));
        }
        // lsof exits 1 when nothing matched some filter; any output at all means it ran.
        if out.stdout.is_empty() && !out.success() {
            return Err(format!("{program} printed nothing: {}", out.stderr_text().trim()));
        }
        Ok(out.stdout_text())
    }

    fn scan(args: &[&str], cap: usize) -> Result<Vec<PathBuf>, String> {
        let lsof = text_of("lsof", args, cap)?;
        let ps = text_of("ps", &["-axo", "pid=,uid="], 1 << 24)?;
        paths_of(&lsof, &ps, paddock_proc::effective_uid())
    }

    pub fn process_folders() -> Result<Vec<PathBuf>, String> {
        scan(&["-w", "-a", "-d", "cwd", "-Fn"], 1 << 26)
    }

    pub fn open_paths() -> Result<Vec<PathBuf>, String> {
        scan(&["-w", "-n", "-P", "-Fn", "-p", &format!("^{}", std::process::id())], 1 << 28)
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

    /// lsof leaves out what it may not read and says nothing: another person's process may use any folder, a system's is always there.
    #[test]
    fn a_process_of_another_person_that_cannot_be_read_is_not_known() {
        let me = PEOPLE.start;
        let other = me + 1;
        let lsof = "p10\nfcwd\nn/w/a\n";
        let ps = |more: &str| format!("  10 {me}\n{more}");
        for (what, more, known) in [
            ("only mine", String::new(), true),
            ("one of mine that ended", format!("   11 {me}\n"), true),
            (
                "root and services",
                "    1     0\n   88    88\n   99    -2\n   98 4294967294\n   97 65534\n".to_string(),
                true,
            ),
            ("another person's", format!("   12 {other}\n"), false),
            ("a line that is none", "PID UID\n".to_string(), false),
        ] {
            let got = paths_of(lsof, &ps(&more), me);
            assert_eq!(got.is_ok(), known, "{what}: {got:?}");
        }
        assert_eq!(format!("{:?}", paths_of(lsof, &ps(""), me)), r#"Ok(["/w/a"])"#);
        // One that was shown is looked at like mine, and a list with nothing in it is no list.
        assert!(paths_of(&format!("{lsof}p12\nfcwd\nn/w/b\n"), &ps(&format!("12 {other}\n")), me).is_ok());
        assert!(paths_of("", &ps(""), me).is_err() && paths_of(lsof, "", me).is_err());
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
