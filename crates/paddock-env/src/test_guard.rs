//! The guard for tests that clean up, end programs or use what is installed: such a test runs on a CI machine only (ER-14, rule 7).
//!
//! A test says so with `paddock_testkit::only_on_ci!` as its first step. On a person's computer it stops there as "not measured". The
//! computer that also runs CI jobs on macOS is a person's computer, too.
//!
//! What such a test calls asks here before it acts: [`before_sweep`], [`before_removing`] (behind [`remove_tree`]), [`before_ending`] and
//! [`before_installed`]. Without the mark the test's process ends at once with a message and code [`STOPPED`], so a forgotten mark is red and
//! nothing was touched. It ends instead of giving an error, because the caller of a clean-up often only logs one.
//!
//! What a test made itself needs no mark: a folder in the temp folder and a program, both less than an hour old ([`OWN_FOR`]).
//!
//! Outside a test run every question is answered with yes, and a build without debug assertions, as we ship it, never asks.

use crate::{There, there};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

/// How long something counts as made by the test that runs: longer than any test may take (15 minutes), and short enough that what a person
/// has or runs is older.
pub const OWN_FOR: Duration = Duration::from_secs(60 * 60);

/// The exit code of a test process that was stopped here.
pub const STOPPED: i32 = 101;

/// The running test may act (`permit`). One per process: nextest gives every test its own.
static MARKED: AtomicBool = AtomicBool::new(false);

/// Whether the variables `get` are those of a CI job.
pub fn in_ci(get: &dyn Fn(&str) -> Option<OsString>) -> bool {
    ["CI", "GITHUB_ACTIONS", "GITEA_ACTIONS"]
        .iter()
        .any(|name| {
            get(name).is_some_and(|v| {
                !matches!(
                    v.to_string_lossy().trim().to_ascii_lowercase().as_str(),
                    "" | "0" | "false"
                )
            })
        })
}

/// Whether a job with these variables on `os` runs on a machine that is there for CI only. Our macOS runner is a person's computer.
pub fn ci_machine(get: &dyn Fn(&str) -> Option<OsString>, os: &str) -> bool {
    os != "macos" && in_ci(get)
}

fn here_is_a_ci_machine() -> bool {
    ci_machine(&|name| std::env::var_os(name), std::env::consts::OS)
}

/// Lets the running test clean up, end programs and use what is installed. Called by `paddock_testkit::only_on_ci!`, never by a program.
///
/// # Errors
/// This is no CI machine: the reason, for the test's "not measured".
pub fn permit() -> Result<(), &'static str> {
    if !here_is_a_ci_machine() {
        return Err("this is a person's computer");
    }
    MARKED.store(true, Ordering::SeqCst);
    Ok(())
}

/// Whether a program with this path and these variables belongs to a test run: started by nextest, or a test program that somebody started
/// directly.
fn belongs_to_a_test(get: &dyn Fn(&str) -> Option<OsString>, program: Option<&Path>) -> bool {
    get("NEXTEST").is_some()
        || program
            .and_then(Path::parent)
            .and_then(Path::file_name)
            .is_some_and(|folder| folder == "deps")
}

fn asks() -> bool {
    static TEST: OnceLock<bool> = OnceLock::new();
    cfg!(debug_assertions)
        && !MARKED.load(Ordering::SeqCst)
        && *TEST.get_or_init(|| {
            belongs_to_a_test(
                &|name| std::env::var_os(name),
                std::env::current_exe().ok().as_deref(),
            )
        })
}

/// Whether something that came into being at `since` is the running test's own. `None` (the system does not say) counts only where
/// everything is the job's.
fn own(since: Option<SystemTime>, now: SystemTime, ci_machine: bool) -> bool {
    match since {
        Some(since) => now.duration_since(since).is_ok_and(|age| age < OWN_FOR) || since > now,
        None => ci_machine,
    }
}

/// The folders in which tests make their own.
fn temp_folders() -> Vec<PathBuf> {
    let named = ["PADDOCK_SOCKET_BASE", "XDG_RUNTIME_DIR"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from);
    #[allow(
        clippy::disallowed_methods,
        reason = "the guard asks where tests put their folders; it makes nothing there"
    )]
    let temp = std::env::temp_dir();
    let mut all = vec![temp];
    if cfg!(unix) {
        all.push("/tmp".into());
    }
    all.extend(named);
    all
}

/// The entry of a temp folder in which `target` lies, or which it is; `None` when it lies in none. Links before its last name are followed.
fn temp_entry(target: &Path, temp_folders: &[PathBuf]) -> Option<PathBuf> {
    let real = std::fs::canonicalize(target.parent()?)
        .ok()?
        .join(target.file_name()?);
    temp_folders.iter().find_map(|folder| {
        let folder = std::fs::canonicalize(folder).ok()?;
        let first = real.strip_prefix(&folder).ok()?.components().next()?;
        Some(folder.join(first))
    })
}

/// Whether the test that runs may remove `target`: it isn't there, or it is in a folder of the test's own.
fn may_remove(target: &Path, temp_folders: &[PathBuf], now: SystemTime, ci_machine: bool) -> bool {
    matches!(there(target.symlink_metadata()), There::No)
        || temp_entry(target, temp_folders).is_some_and(|entry| {
            entry
                .symlink_metadata()
                .is_ok_and(|found| own(found.created().ok(), now, ci_machine))
        })
}

fn stop(what: &str) -> ! {
    eprintln!(
        "test guard: {what}, and this test has no mark for that. Nothing was done. Next step: make `paddock_testkit::only_on_ci!` the first \
         line of the test; it then runs on a CI machine only."
    );
    std::process::exit(STOPPED)
}

/// Asked by every function that looks through a folder for what is left over and removes it, before it looks. Without the folder there is
/// nothing to clean up, and the question is answered with yes.
pub fn before_sweep(folder: &Path) {
    if asks() && !matches!(there(folder.symlink_metadata()), There::No) {
        stop(&format!("a clean-up of {} begins here", folder.display()));
    }
}

/// Asked before something is removed for good.
pub fn before_removing(target: &Path) {
    if asks()
        && !may_remove(
            target,
            &temp_folders(),
            SystemTime::now(),
            here_is_a_ci_machine(),
        )
    {
        stop(&format!(
            "{} would be removed, which is in no folder of this test",
            target.display()
        ));
    }
}

/// Asked before a program is ended that started at `since`.
pub fn before_ending(program: &dyn std::fmt::Display, since: SystemTime) {
    if asks() && !own(Some(since), SystemTime::now(), false) {
        stop(&format!(
            "{program} would be ended, which ran before this test"
        ));
    }
}

/// Asked before a program is looked for that the person may have installed.
pub fn before_installed(program: &str) {
    if asks() {
        stop(&format!("an installed {program} would be used"));
    }
}

/// Removes the folder `path` with everything in it: [`std::fs::remove_dir_all`] behind [`before_removing`].
///
/// # Errors
/// As [`std::fs::remove_dir_all`].
pub fn remove_tree(path: impl AsRef<Path>) -> std::io::Result<()> {
    let path = path.as_ref();
    before_removing(path);
    std::fs::remove_dir_all(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars<'a>(set: &'a [(&str, &str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        |name| {
            set.iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| (*v).into())
        }
    }

    #[test]
    fn a_job_on_macos_runs_on_a_persons_computer() {
        for (set, os, expected) in [
            (&[("CI", "true")][..], "linux", true),
            (&[("GITEA_ACTIONS", "true")], "windows", true),
            (&[("CI", "true"), ("GITEA_ACTIONS", "true")], "macos", false),
            (&[("CI", "false")], "linux", false),
            (&[("CI", "")], "windows", false),
            (&[], "linux", false),
        ] {
            assert_eq!(ci_machine(&vars(set), os), expected, "{set:?} on {os}");
        }
    }

    #[test]
    fn a_test_run_is_known_by_nextest_or_by_the_folder_of_the_program() {
        let of = |set, program: &str| belongs_to_a_test(&vars(set), Some(Path::new(program)));
        assert!(of(&[("NEXTEST", "1")], "/t/debug/debrief-plugins"));
        assert!(of(&[], "/t/debug/deps/debrief_app-0a1b"));
        assert!(!of(&[], "/Applications/Debrief.app/Contents/MacOS/debrief"));
        assert!(!belongs_to_a_test(&vars(&[]), None));
    }

    #[test]
    fn only_what_is_young_is_the_tests_own() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let ago = |s| Some(now - Duration::from_secs(s));
        assert!(own(ago(0), now, false) && own(ago(3599), now, false));
        assert!(!own(ago(3600), now, false) && !own(ago(3600), now, true));
        assert!(own(Some(now + Duration::from_secs(5)), now, false));
        assert!(!own(None, now, false), "not known is not the test's own");
        assert!(own(None, now, true));
    }

    #[test]
    fn a_test_may_remove_what_lies_in_its_own_folder_only() {
        let temp = tempfile::tempdir().unwrap();
        let mine = temp.path().join("mine");
        let deep = mine.join("a/b");
        std::fs::create_dir_all(&deep).unwrap();
        let other = tempfile::tempdir().unwrap();
        std::fs::create_dir(other.path().join("x")).unwrap();
        let folders = [temp.path().to_path_buf()];
        let now = SystemTime::now();
        let may = |target: &Path, now| may_remove(target, &folders, now, false);
        assert!(may(&mine, now) && may(&deep, now));
        assert!(may(&temp.path().join("gone"), now), "nothing to remove");
        assert!(!may(temp.path(), now), "the temp folder itself");
        assert!(!may(&other.path().join("x"), now), "somewhere else");
        assert!(
            !may(&mine, now + OWN_FOR + Duration::from_secs(60)),
            "older than any test"
        );
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(other.path(), mine.join("out")).unwrap();
            assert!(
                !may(&mine.join("out/x"), now),
                "through a link to another folder"
            );
        }
    }

    /// What `a_test_without_the_mark_is_stopped_before_the_first_step` starts; alone it does nothing.
    #[test]
    fn a_door_in_a_process_of_its_own() {
        let Some(which) = std::env::var_os("PADDOCK_TEST_GUARD_DOOR") else {
            return;
        };
        let long_ago = SystemTime::now() - OWN_FOR - OWN_FOR;
        match which.to_str() {
            Some("sweep") => before_sweep(Path::new(env!("CARGO_MANIFEST_DIR"))),
            Some("nothing to sweep") => before_sweep(Path::new("/nowhere/at/all")),
            Some("remove") => before_removing(Path::new(env!("CARGO_MANIFEST_DIR"))),
            Some("end") => before_ending(&"a program", long_ago),
            Some("installed") => before_installed("ffmpeg"),
            _ => {}
        }
        println!("went on");
    }

    #[test]
    fn a_test_without_the_mark_is_stopped_before_the_first_step() {
        let name = "test_guard::tests::a_door_in_a_process_of_its_own";
        for (door, stopped) in [
            ("sweep", true),
            ("remove", true),
            ("end", true),
            ("installed", true),
            ("nothing to sweep", false),
            ("none", false),
        ] {
            let out = crate::command::command(std::env::current_exe().unwrap())
                .args(["--exact", name, "--nocapture"])
                .env("PADDOCK_TEST_GUARD_DOOR", door)
                .output()
                .unwrap();
            let (said, why) = (
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr),
            );
            assert_eq!(!said.contains("went on"), stopped, "{door}: {said}{why}");
            assert_eq!(out.status.code() == Some(STOPPED), stopped, "{door}: {why}");
            assert_eq!(why.contains("only_on_ci!"), stopped, "{door}: {why}");
        }
    }
}
