//! The step's contract: a fake test runner that records a not-measured test makes the step not measured (6), an empty file is a pass, a
//! file that is gone or cannot be read is not measured, a failed run stays failed, and the file is the run's own unless a step named it.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;

#[cfg(unix)]
fn record(test: &str, package: &str) -> String {
    use paddock_env::not_measured::Record;
    Record {
        test: test.into(),
        package: package.into(),
        reason: "no pinned browser".into(),
        next: "install the test browser".into(),
    }
    .line()
}

/// A fake test runner (a shell script) in `dir`: appends `lines` to the file named in the variable, then runs `tail`, then exits `code`.
#[cfg(unix)]
fn fake_runner(dir: &Path, lines: &[String], tail: &str, code: i32) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let mut body = String::from("#!/bin/sh\n");
    for l in lines {
        body.push_str(&format!("printf '%s\\n' '{l}' >> \"${}\"\n", not_measured::VAR));
    }
    body.push_str(tail);
    body.push_str(&format!("\nexit {code}\n"));
    let path = dir.join("fake-nextest.sh");
    std::fs::write(&path, body).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn args(file: Option<PathBuf>, program: &Path) -> NotMeasuredArgs {
    NotMeasuredArgs {
        file,
        max_secs: 60,
        command: vec![program.to_string_lossy().into_owned()],
    }
}

fn step(a: &NotMeasuredArgs) -> (i32, String) {
    let scratch = tempfile::tempdir().unwrap();
    let mut out: Vec<u8> = Vec::new();
    let code = run_with(a, Some(scratch.path()), &Arc::new(AtomicBool::new(false)), &mut out);
    (code, String::from_utf8(out).unwrap())
}

/// A fake nextest that records one not-measured test: the step is not measured (6), never green, and says which test and what to do.
#[cfg(unix)]
#[test]
fn a_fake_nextest_that_records_one_not_measured_test_makes_the_step_not_measured() {
    let d = tempfile::tempdir().unwrap();
    let fake = fake_runner(d.path(), &[record("real_browser::opens", "chromium-driver")], "", 0);
    let (code, out) = step(&args(None, &fake));
    assert_eq!(code, Exit::NotMeasured as i32, "{out}");
    assert!(
        out.contains("::error::not measured: 1 tests (chromium-driver real_browser::opens)"),
        "{out}"
    );
    assert!(out.contains("Next step: install the test browser"), "{out}");
    assert!(out.contains("  chromium-driver real_browser::opens: no pinned browser"), "{out}");
}

/// An empty file is a normal pass: a run in which every test looked.
#[cfg(unix)]
#[test]
fn an_empty_file_is_a_normal_pass() {
    let d = tempfile::tempdir().unwrap();
    let fake = fake_runner(d.path(), &[], "", 0);
    let (code, out) = step(&args(None, &fake));
    assert_eq!((code, out.as_str()), (0, ""), "a clean pass prints nothing of its own");
}

/// The variable was set and the file is gone afterwards: nothing is known, so not measured (ER-33), whatever the tests said.
#[cfg(unix)]
#[test]
fn a_missing_file_when_the_variable_was_set_is_not_measured() {
    let d = tempfile::tempdir().unwrap();
    let fake = fake_runner(d.path(), &[], &format!("rm -f \"${}\"", not_measured::VAR), 0);
    let (code, out) = step(&args(None, &fake));
    assert_eq!(code, Exit::NotMeasured as i32, "{out}");
    assert!(
        out.contains("::error::not measured: the not-measured file") && out.contains("is gone"),
        "{out}"
    );
}

/// A file that exists and cannot be read (a folder where it should be) is not measured too.
#[cfg(unix)]
#[test]
fn a_file_that_cannot_be_read_is_not_measured() {
    let d = tempfile::tempdir().unwrap();
    let fake = fake_runner(d.path(), &[], &format!("rm -f \"${v}\"; mkdir \"${v}\"", v = not_measured::VAR), 0);
    let (code, out) = step(&args(None, &fake));
    assert_eq!(code, Exit::NotMeasured as i32, "{out}");
    assert!(out.contains("cannot be read"), "{out}");
}

/// A line the reader cannot understand is not a clean file.
#[cfg(unix)]
#[test]
fn a_line_that_cannot_be_read_is_not_measured_and_counted() {
    let d = tempfile::tempdir().unwrap();
    let fake = fake_runner(d.path(), &["not a record".to_string()], "", 0);
    let (code, out) = step(&args(None, &fake));
    assert_eq!(code, Exit::NotMeasured as i32, "{out}");
    assert!(out.contains("1 line(s) of the not-measured file could not be read"), "{out}");
}

/// A failed run stays failed with its own code; the not-measured tests are only a warning beside it.
#[cfg(unix)]
#[test]
fn a_failed_run_keeps_its_own_exit_code_and_notes_the_not_measured_tests() {
    let d = tempfile::tempdir().unwrap();
    let fake = fake_runner(d.path(), &[record("t", "p")], "", 100);
    let (code, out) = step(&args(None, &fake));
    assert_eq!(code, 100, "{out}");
    assert!(
        out.contains("::warning::the run also failed (exit 100); not measured: 1 tests (p t)"),
        "{out}"
    );
    assert!(!out.contains("::error::"), "{out}");
}

/// Positive control (ER-33): the same fake with the signal hidden from the reader (the run's file is not the one it writes) passes
/// clean; the check goes red only because the file it reads is the one the child was told. A fake that records once is red, and one
/// that records nothing is green, so the verdict is the file's and nothing else.
#[cfg(unix)]
#[test]
fn the_verdict_is_the_named_files_and_nothing_else() {
    let d = tempfile::tempdir().unwrap();
    let elsewhere = d.path().join("elsewhere.jsonl");
    let fake = fake_runner(
        d.path(),
        &[],
        &format!("printf '%s\\n' '{}' >> '{}'", record("t", "p"), elsewhere.display()),
        0,
    );
    assert_eq!(
        step(&args(None, &fake)).0,
        0,
        "a record written where the step does not look is not seen"
    );
    let fake = fake_runner(d.path(), &[record("t", "p")], "", 0);
    assert_eq!(
        step(&args(None, &fake)).0,
        Exit::NotMeasured as i32,
        "the same record in the named file is"
    );
}

/// A file a step names is emptied first (a stale file of an earlier attempt is not read) and kept for the step that reads it later; the
/// run's own file is removed.
#[cfg(unix)]
#[test]
fn a_named_file_is_emptied_first_and_kept_and_an_own_file_is_removed() {
    let d = tempfile::tempdir().unwrap();
    let named = d.path().join("sub").join("not-measured.jsonl");
    std::fs::create_dir_all(named.parent().unwrap()).unwrap();
    std::fs::write(&named, format!("{}\n", record("stale", "p"))).unwrap();
    let fake = fake_runner(d.path(), &[], "", 0);
    assert_eq!(
        step(&args(Some(named.clone()), &fake)).0,
        0,
        "the stale record of an earlier attempt is not read"
    );
    assert_eq!(std::fs::read_to_string(&named).unwrap(), "", "kept, and empty");
    let fake = fake_runner(d.path(), &[record("t", "p")], "", 0);
    assert_eq!(step(&args(Some(named.clone()), &fake)).0, Exit::NotMeasured as i32);
    assert!(
        std::fs::read_to_string(&named).unwrap().contains("\"test\":\"t\""),
        "the step that reads it later finds the record"
    );
    let c = Channel::open(None, Some(d.path())).unwrap();
    let own = c.file().to_path_buf();
    assert!(own.exists());
    c.close();
    assert!(!own.exists(), "the run's own file is removed");
}

/// A command that cannot be started is 127 with its cause, never a pass.
#[test]
fn a_command_that_cannot_start_is_127() {
    let d = tempfile::tempdir().unwrap();
    let (code, out) = step(&args(None, &d.path().join("no-such-program")));
    assert_eq!(code, 127, "{out}");
    assert!(out.contains("was not started"), "{out}");
}

/// `finish` over every pair of code and verdict.
#[test]
fn finish_maps_code_and_verdict() {
    let nm = Verdict::NotMeasured {
        detail: vec!["  p t: why".into()],
        error: "::error::not measured: 1 tests (p t). Next step: x".into(),
    };
    let mut out = Vec::new();
    assert_eq!(finish(0, &Verdict::Measured, &mut out), 0);
    assert_eq!(finish(100, &Verdict::Measured, &mut out), 100);
    assert!(out.is_empty());
    assert_eq!(finish(0, &nm, &mut out), 6);
    assert_eq!(finish(3, &nm, &mut out), 3);
}
