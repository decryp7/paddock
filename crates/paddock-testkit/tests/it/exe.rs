//! `exe`: a program the test wrote is whole and ready to run, and on Unix a start that meets `ETXTBSY` is retried. The program written is the kit's stand-in binary with its script beside it ([`program`]).

#[cfg(unix)]
use paddock_testkit::StandIn;
use paddock_testkit::exe;
#[cfg(unix)]
use std::path::Path;

/// Writes the stand-in binary to `path` through `exe::write_program` (the function under test) and its script, which prints
/// `said` and exits with `code`, beside it: a program that runs the same on every OS, with no shell script planted.
#[cfg(unix)]
fn program(path: &Path, said: Option<&str>, code: i32) {
    let src = paddock_testkit::tempdir();
    let name = path.file_name().and_then(|n| n.to_str()).unwrap();
    let mut spec = StandIn::new(src.path(), name).exit(code);
    if let Some(line) = said {
        spec = spec.stdout(line);
    }
    let installed = spec.install().unwrap();
    exe::write_program(path, std::fs::read(installed.program()).unwrap()).unwrap();
    std::fs::copy(
        src.path().join(format!("{name}.stand-in.json")),
        path.with_file_name(format!("{name}.stand-in.json")),
    )
    .unwrap();
}

/// Tells the thread that looks that it is over, also when the test ends early: `scope` waits for that thread.
pub(crate) struct Over<'a>(pub(crate) &'a std::sync::atomic::AtomicBool);

impl Drop for Over<'_> {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Whoever looks at the path while the program is replaced sees the old one or the new one, whole and with the right to run.
#[test]
fn a_program_that_is_being_replaced_is_never_seen_half_made() {
    use std::sync::atomic::{AtomicBool, Ordering};
    const LEAST: usize = 8 * 1024 * 1024;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("prog");
    exe::write_program(&path, vec![0; LEAST]).unwrap();
    let over = AtomicBool::new(false);
    std::thread::scope(|threads| {
        let looks = threads.spawn(|| {
            while !over.load(Ordering::Relaxed) {
                let seen = std::fs::metadata(&path).map_err(|e| format!("it is gone: {e}"))?;
                if seen.len() < LEAST as u64 {
                    return Err(format!("{} bytes of it are there", seen.len()));
                }
                #[cfg(unix)]
                if std::os::unix::fs::PermissionsExt::mode(&seen.permissions()) & 0o777 != 0o755 {
                    return Err("it may not run yet".to_string());
                }
            }
            Ok(())
        });
        let ended = Over(&over);
        for more in 1..=20 {
            exe::write_program(&path, vec![0; LEAST + more]).unwrap();
            let now = std::fs::metadata(&path).unwrap().len();
            assert_eq!(now, (LEAST + more) as u64);
        }
        drop(ended);
        assert_eq!(looks.join().unwrap(), Ok(()));
    });
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

/// Windows lets nobody replace a program that runs: the call says so, and the old program is there whole.
#[cfg(windows)]
#[test]
fn a_program_that_runs_is_not_replaced_and_stays_whole() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("prog.exe");
    std::fs::copy(r"C:\Windows\System32\ping.exe", &path).unwrap();
    let before = std::fs::read(&path).unwrap();
    let mut child = paddock_env::command::command(&path)
        .args(["-n", "50", "127.0.0.1"])
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let refused = exe::write_program(&path, b"new");
    let after = std::fs::read(&path);
    let names = std::fs::read_dir(dir.path()).unwrap().count();
    child.kill().unwrap();
    child.wait().unwrap();
    let why = refused.unwrap_err();
    assert!(why.to_string().contains("prog.exe"), "{why}");
    assert!(after.unwrap() == before && names == 1, "{names} names");
}

#[cfg(unix)]
#[test]
fn a_written_program_is_executable_and_runs() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("prog");
    program(&path, Some("hi"), 0);
    let out = exe::output(&mut paddock_env::command::command(&path)).unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "hi");
    // Written again over itself (the file exists, the mode stays right).
    program(&path, None, 3);
    assert_eq!(
        exe::status(&mut paddock_env::command::command(&path))
            .unwrap()
            .code(),
        Some(3)
    );
    assert!(
        exe::spawn(&mut paddock_env::command::command(&path))
            .unwrap()
            .wait()
            .is_ok()
    );
}

/// While a handle opened for writing is held, a plain start is refused; `exe::status` waits it out (the handle is let go when
/// the first attempt has failed, which a flag set from inside the retried start proves).
#[cfg(target_os = "linux")]
#[test]
fn a_start_refused_because_the_file_is_held_open_for_writing_succeeds_after_it_is_let_go() {
    use paddock_env::text_busy::{is_text_busy, retries_for};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("prog");
    program(&path, None, 0);
    let writer = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
    let raw = paddock_env::command::command(&path).status();
    assert!(
        raw.as_ref().is_err_and(is_text_busy),
        "precondition: {raw:?}"
    );
    let label = format!("run {}", path.display());
    // The writer is let go inside the retry itself, after the first failed try and before the pause: the retry is shown by the
    // hook, never by a clock.
    paddock_env::text_busy::before_pause_for(&label, move || drop(writer));
    let status = exe::status(&mut paddock_env::command::command(&path)).unwrap();
    assert!(retries_for(&label) >= 1, "the start was retried");
    assert!(status.success());
}

/// The parent never holds the program's write handle, so a child another thread forks cannot inherit it, and a program that runs
/// is replaced (a new file), not written to. The running program is a copy of `sleep`: only a binary that the kernel maps (not a
/// script, which the shell reads) makes its file busy.
#[cfg(target_os = "linux")]
#[test]
fn the_program_is_written_by_another_process_and_a_running_one_is_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("prog");
    program(&path, None, 0);
    let held: Vec<_> = std::fs::read_dir("/proc/self/fd")
        .unwrap()
        .flatten()
        .filter(|e| std::fs::read_link(e.path()).is_ok_and(|t| t == path))
        .collect();
    assert!(
        held.is_empty(),
        "this process holds {} handle(s) on the program it wrote",
        held.len()
    );
    // A running binary at the path.
    std::fs::remove_file(&path).unwrap();
    std::fs::copy("/bin/sleep", &path).unwrap();
    let mut child = exe::spawn(paddock_env::command::command(&path).arg("600")).unwrap();
    // The precondition (ER-33): a plain write to the running program is refused.
    let plain = std::fs::OpenOptions::new().write(true).open(&path);
    assert!(
        plain
            .as_ref()
            .is_err_and(paddock_env::text_busy::is_text_busy),
        "a running program must refuse a plain write: {plain:?}"
    );
    // Replaced while the copy of `sleep` runs: the stand-in binary and its script, exiting 7 (the script is written first, the
    // program is the file `write_program` replaces).
    program(&path, None, 7);
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(
        exe::status(&mut paddock_env::command::command(&path))
            .unwrap()
            .code(),
        Some(7)
    );
}
