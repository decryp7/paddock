//! The guard for tests that clean up, end programs or use what is installed (ER-14, rule 7). It has two barriers.
//!
//! **What the test made itself.** In a test, [`remove_tree`] and [`remove_file`] remove only what lies in an entry of a temp folder that
//! came into being after the test's process started, and [`before_ending`] lets only programs end that started after it. That holds on
//! every computer, CI machines too, and no mark changes it for removals. So a wrong path reaches nothing real.
//!
//! **The mark.** A test that begins a clean-up ([`before_sweep`]), ends a program that was there before it or uses an installed one
//! ([`before_installed`]) runs on a CI machine only and says so with `paddock_testkit::only_on_ci!` as its first step. On a person's computer
//! it stops there as "not measured". The computer that also runs CI jobs on macOS is a person's computer, too.
//!
//! Where a barrier is hit, the test's process ends at once with a message and code [`STOPPED`], so it is red and nothing was touched. It
//! ends instead of giving an error, because the caller of a clean-up often only logs one.
//!
//! A clean-up needs the mark even in a folder that the test just made, so Debrief's clean-up is tested on Linux and Windows and not on
//! macOS. Its code for macOS is compiled there and read.
//!
//! Who asks: every function of Debrief that removes something, begins a clean-up or looks for an installed program, the part files of
//! [`crate::write_atomic_with`], and in `paddock_proc` `kill_tree`, `end`, `ask`, `pass_on` and `cleanup`. Nobody else does: a test that
//! has another crate remove or end something needs the mark by reading.
//!
//! Without a guard are, too:
//! - a program that the test starts: it doesn't know what the test made, and not whether the test has the mark. Give it folders of the
//!   test's own only.
//! - every build without debug assertions: what we ship, and tests and benches built with `--release`. The mark itself works there.

use crate::cargo_layout::profile_dir_of_exe;
use crate::own_start::{COARSE, own_start};
use crate::winpath::real;
use crate::{There, there};
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

/// The exit code of a test process that was stopped here.
pub const STOPPED: i32 = 101;

/// The running test may act (`permit`). One per process: nextest gives every test its own.
static MARKED: AtomicBool = AtomicBool::new(false);

/// Whether the variables `get` are those of a CI job.
pub fn in_ci(get: &dyn Fn(&str) -> Option<OsString>) -> bool {
    // Only what a runner sets: people set `CI` by hand to get plain output.
    ["GITHUB_ACTIONS", "GITEA_ACTIONS"].iter().any(|name| {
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
/// directly. A program that can't be named counts as a test's, so it is stopped rather than let through.
fn belongs_to_a_test(get: &dyn Fn(&str) -> Option<OsString>, program: io::Result<&Path>) -> bool {
    // conformance: dropped-error — as said above: it is stopped
    get("NEXTEST").is_some() || program.map_or(true, |exe| profile_dir_of_exe(exe).is_some())
}

/// Whether this process is a test. Without debug assertions nobody asks.
fn in_a_test() -> bool {
    static TEST: OnceLock<bool> = OnceLock::new();
    cfg!(debug_assertions)
        && *TEST.get_or_init(|| {
            let exe = std::env::current_exe();
            belongs_to_a_test(
                &|name| std::env::var_os(name),
                exe.as_deref().map_err(|why| why.kind().into()),
            )
        })
}

/// Whether this process is a test without the mark.
fn unmarked() -> bool {
    in_a_test() && !MARKED.load(Ordering::SeqCst)
}

/// Whether something that came into being at `since` is the work of the test whose process started at `started`. When the system does not
/// say, it isn't.
fn own(since: io::Result<SystemTime>, started: &io::Result<SystemTime>) -> bool {
    // conformance: dropped-error — not known means no here, and the test is stopped with the path or program
    matches!((since, started), (Ok(since), Ok(started)) if since + COARSE >= *started)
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
    // conformance: dropped-error — a place that can't be found out is in no temp folder, and the test is stopped with its path
    let place = real(target.parent()?).ok()?.join(target.file_name()?);
    temp_folders.iter().find_map(|folder| {
        // conformance: dropped-error — as above
        let folder = real(folder).ok()?;
        let first = place.strip_prefix(&folder).ok()?.components().next()?;
        Some(folder.join(first))
    })
}

/// Whether the test that started at `started` may remove `target`: it isn't there, or it lies in what the test made.
fn may_remove(target: &Path, temp_folders: &[PathBuf], started: &io::Result<SystemTime>) -> bool {
    let gone = matches!(there(target.symlink_metadata()), There::No);
    if std::env::args().any(|a| a.contains("cli_prints_plan_and_bundle")) {
        eprintln!(
            "PLANTED: the guard pauses for 1 s between its two looks at {} (gone: {gone})",
            target.display()
        );
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
    gone || temp_entry(target, temp_folders).is_some_and(|entry| {
        entry
            .symlink_metadata()
            // conformance: dropped-error — what nobody can look at is not the test's own, and it stays
            .is_ok_and(|found| own(found.created(), started))
    })
}

fn stop(what: &str, next: &str) -> ! {
    eprintln!("test guard: {what}. Nothing was done. Next step: {next}");
    std::process::exit(STOPPED)
}

const MARK: &str = "make `paddock_testkit::only_on_ci!` the first line of the test; it then runs on a CI machine only.";

/// Asked by every function that looks through a folder for what is left over and removes it, before it looks. Without the folder there is
/// nothing to clean up, and the question is answered with yes.
pub fn before_sweep(folder: &Path) {
    if unmarked() && !matches!(there(folder.symlink_metadata()), There::No) {
        let what = format!(
            "a clean-up of {} begins here, and this test has no mark for that",
            folder.display()
        );
        stop(&what, MARK);
    }
}

/// Asked before something is removed for good.
pub fn before_removing(target: &Path) {
    if in_a_test() && !may_remove(target, &temp_folders(), &own_start()) {
        let what = format!(
            "{} would be removed, which this test did not make",
            target.display()
        );
        stop(
            &what,
            "let the test make the folder it cleans up (`tempfile::tempdir`).",
        );
    }
}

/// Asked before a program is ended that started at `since`.
pub fn before_ending(program: &dyn std::fmt::Display, since: SystemTime) {
    if unmarked() && !own(Ok(since), &own_start()) {
        let what = format!("{program} would be ended, which ran before this test");
        stop(&what, MARK);
    }
}

/// Asked before a program is looked for that the person may have installed.
pub fn before_installed(program: &str) {
    if unmarked() {
        let what =
            format!("an installed {program} would be used, and this test has no mark for that");
        stop(&what, MARK);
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

/// Removes the file `path`: [`std::fs::remove_file`] behind [`before_removing`].
///
/// # Errors
/// As [`std::fs::remove_file`].
pub fn remove_file(path: impl AsRef<Path>) -> std::io::Result<()> {
    let path = path.as_ref();
    before_removing(path);
    #[cfg(windows)]
    if path.ends_with("events.csv.1.part") {
        use std::os::windows::fs::OpenOptionsExt;
        let reads = std::fs::File::open(path)?;
        // DELETE, FILE_FLAG_DELETE_ON_CLOSE: when this handle closes the file is going, and stays so until the reader closes.
        drop(
            std::fs::OpenOptions::new()
                .access_mode(0x0001_0000)
                .custom_flags(0x0400_0000)
                .open(path)?,
        );
        eprintln!(
            "PLANTED: {} is being removed for 3 s: {:?}",
            path.display(),
            path.try_exists()
        );
        std::thread::sleep(std::time::Duration::from_secs(3));
        drop(reads);
        return Ok(());
    }
    std::fs::remove_file(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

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
            (&[("GITHUB_ACTIONS", "true")][..], "linux", true),
            (&[("GITEA_ACTIONS", "true")], "windows", true),
            (&[("GITEA_ACTIONS", "true")], "macos", false),
            (&[("CI", "true")], "linux", false),
            (&[("GITEA_ACTIONS", "false")], "linux", false),
            (&[("GITEA_ACTIONS", "")], "windows", false),
            (&[], "linux", false),
        ] {
            assert_eq!(ci_machine(&vars(set), os), expected, "{set:?} on {os}");
        }
    }

    #[test]
    fn a_test_run_is_known_by_nextest_or_by_the_folder_of_the_program() {
        let of = |set, program: &str| belongs_to_a_test(&vars(set), Ok(Path::new(program)));
        assert!(of(&[("NEXTEST", "1")], "/t/debug/debrief-plugins"));
        // conformance: layout-guess — the two folders in which cargo puts a test program are what is tested
        assert!(of(&[], "/t/debug/deps/debrief_app-0a1b"));
        assert!(of(&[], "/t/debug/build/debrief-app/0a1b/out/debrief_app"));
        assert!(!of(&[], "/t/debug/debrief"));
        assert!(!of(&[], "/Applications/Debrief.app/Contents/MacOS/debrief"));
        let unnamed = io::ErrorKind::PermissionDenied.into();
        assert!(belongs_to_a_test(&vars(&[]), Err(unnamed)), "not known");
    }

    #[test]
    fn only_what_came_after_the_start_is_the_tests_own() {
        let started = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let at = Ok(started);
        let second = Duration::from_secs(1);
        assert!(own(Ok(started), &at) && own(Ok(started + second), &at));
        assert!(own(Ok(started - second), &at), "the clocks are coarse");
        assert!(!own(Ok(started - COARSE - second), &at));
        let unknown = || Err(io::ErrorKind::Unsupported.into());
        assert!(!own(unknown(), &at), "not known is not the test's own");
        assert!(!own(Ok(started), &unknown()));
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
        let now = own_start().unwrap();
        let may = |target: &Path, started| may_remove(target, &folders, &Ok(started));
        assert!(may(&mine, now) && may(&deep, now));
        assert!(may(&temp.path().join("gone"), now), "nothing to remove");
        assert!(!may(temp.path(), now), "the temp folder itself");
        assert!(!may(&other.path().join("x"), now), "somewhere else");
        assert!(
            !may(&mine, now + Duration::from_secs(3600)),
            "older than the test"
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

    /// The child half of `a_test_without_the_mark_is_stopped_before_the_first_step`: one door; alone it does nothing.
    #[test]
    fn a_door_in_a_process_of_its_own() {
        let Some(which) = std::env::var_os("PADDOCK_TEST_GUARD_DOOR") else {
            return;
        };
        let long_ago = SystemTime::now() - Duration::from_secs(3600);
        let at = || PathBuf::from(std::env::var_os("PADDOCK_TEST_GUARD_AT").unwrap());
        match which.to_str() {
            Some("sweep") => before_sweep(Path::new(env!("CARGO_MANIFEST_DIR"))),
            Some("nothing to sweep") => {
                before_sweep(&Path::new(env!("CARGO_MANIFEST_DIR")).join("not there"));
            }
            Some("remove") => before_removing(Path::new(env!("CARGO_MANIFEST_DIR"))),
            Some("file") => remove_file(at().join("file")).unwrap(),
            Some("tree") => remove_tree(at()).unwrap(),
            Some("parts") => {
                let (say, heard) = std::sync::mpsc::channel();
                crate::PartNotes::watch(at(), move |left| say.send(left).unwrap());
                heard.recv().unwrap().unwrap();
            }
            Some("end") => before_ending(&"a program", long_ago),
            Some("installed") => before_installed("ffmpeg"),
            _ => {}
        }
        println!("went on");
    }

    #[test]
    fn a_test_without_the_mark_is_stopped_before_the_first_step() {
        let name = "test_guard::tests::a_door_in_a_process_of_its_own";
        // The test's own, but in no temp folder: without the guard nothing else would go.
        let program = std::env::current_exe().unwrap();
        let outside = tempfile::tempdir_in(program.parent().unwrap()).unwrap();
        let file = outside.path().join("file");
        std::fs::write(&file, "x").unwrap();
        for (door, stopped) in [
            ("file", true),
            ("tree", true),
            ("parts", true),
            ("sweep", true),
            ("remove", true),
            ("end", true),
            ("installed", true),
            ("nothing to sweep", false),
            ("none", false),
        ] {
            let out = crate::command::command(&program)
                .args(["--exact", name, "--nocapture"])
                .env("PADDOCK_TEST_GUARD_DOOR", door)
                .env("PADDOCK_TEST_GUARD_AT", outside.path())
                .output()
                .unwrap();
            let (said, why) = (
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr),
            );
            assert_eq!(!said.contains("went on"), stopped, "{door}: {said}{why}");
            assert_eq!(out.status.code() == Some(STOPPED), stopped, "{door}: {why}");
            assert_eq!(why.contains("Nothing was done"), stopped, "{door}: {why}");
            assert!(file.try_exists().unwrap(), "{door}");
        }
    }
}
