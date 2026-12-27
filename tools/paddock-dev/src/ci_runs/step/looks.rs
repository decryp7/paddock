//! Which tests of a test step could not look (roadmap 1826). nextest counts such a test as passed; the test says so in the file that
//! [`not_measured::VAR`] names ([`paddock_env::not_measured`]). `ci step --kind test` names a file of its own, reads it when the command has
//! ended and prints the tests. With `--must-look` a step whose tests did not all look is not measured, never passed (ER-33).

use super::StepArgs;
use crate::log_text::error_line;
use paddock_env::not_measured::{self, Read};
use paddock_env::{There, there};
use paddock_run::programs::Work;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

const NOT_MEASURED: i32 = paddock_cli::Exit::NotMeasured as i32;

/// The file in which the step's tests say that they could not look.
pub(super) struct Looks {
    file: PathBuf,
    /// This step made the file, so a missing one was taken away; else the job named it, and no file is no test that said so.
    ours: bool,
    must: bool,
}

impl Looks {
    /// What the step asks its tests. `None`: nothing, because it runs no tests or because the job named a file that a later step reads.
    ///
    /// # Errors
    /// The file cannot be made.
    pub(super) fn of(args: &StepArgs, get: &dyn Fn(&str) -> Option<String>) -> Result<Option<Looks>, String> {
        if args.kind != Work::Test && !args.must_look {
            return Ok(None);
        }
        let must = args.must_look;
        if let Some(named) = get(not_measured::VAR).filter(|v| !v.is_empty()) {
            let file = PathBuf::from(named);
            return Ok(must.then_some(Looks { file, ours: false, must }));
        }
        // The folder goes with the job, and the file with it. Two steps of one job never share a file.
        let temp = super::var(get, "RUNNER_TEMP")?;
        let file = Path::new(&temp).join(format!("step-{}-{}", std::process::id(), not_measured::FILE_NAME));
        File::create(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        Ok(Some(Looks { file, ours: true, must }))
    }

    /// Tells the command where its tests say it.
    pub(super) fn tell(&self, command: &mut Command) {
        command.env(not_measured::VAR, &self.file);
    }

    /// Prints which tests could not look, and gives the step's exit code: `code`, or "not measured" for a success that must have looked.
    pub(super) fn after(&self, code: i32) -> i32 {
        let (lines, code) = judged(self.read(), code, self.must);
        print(&lines);
        code
    }

    fn read(&self) -> Result<Read, String> {
        let said = |e: &dyn std::fmt::Display| format!("{}: {e}", self.file.display());
        if self.ours && matches!(there(self.file.metadata()), There::No) {
            return Err(said(&"it is gone"));
        }
        not_measured::read(&self.file).map_err(|e| said(&e))
    }
}

/// What a step says when it cannot ask its tests; the exit code, when it then must not run.
pub(super) fn cannot_ask(why: &str, must: bool) -> Option<i32> {
    let (lines, code) = judged(Err(why.to_string()), 0, must);
    print(&lines);
    (code != 0).then_some(code)
}

/// Prints the lines as they are, because the runner reads `::error::` only at the start of one. Where the errors are closed, nobody listens any
/// more, and the exit code says it.
fn print(lines: &[String]) {
    let mut err = std::io::stderr().lock();
    for line in lines {
        let _ = writeln!(err, "{line}");
    }
}

/// The lines about the tests that could not look, and the step's exit code. A command that failed keeps its own code: that is the first thing
/// to repair.
fn judged(read: Result<Read, String>, code: i32, must: bool) -> (Vec<String>, i32) {
    let mut lines = Vec::new();
    let (what, next) = match read {
        Ok(read) if read.is_clean() => return (lines, code),
        Ok(read) => {
            for test in crate::ci_runs::run_test::one_each(&read) {
                lines.push(format!(
                    "could not look: {} {}: {}. Next: {}",
                    test.package, test.test, test.reason, test.next
                ));
            }
            (read.summary(), "give the machine what each test names above, so that it can look")
        }
        Err(why) => (
            format!("which tests could not look is not known ({why})"),
            "read why above; then run the step again",
        ),
    };
    if must && code == 0 {
        lines.push(error_line(&format!("{what}."), next));
        return (lines, NOT_MEASURED);
    }
    lines.push(format!("::warning::{what}; such a test counts as passed here"));
    (lines, code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_env::not_measured::Record;

    fn blind() -> Read {
        let test = |name: &str| Record {
            test: name.into(),
            package: "parts".into(),
            reason: "no gauge here".into(),
            next: "install one".into(),
            group: String::new(),
        };
        // An iteration more is the same test.
        Read {
            records: vec![test("a"), test("b"), test("a")],
            unreadable: 0,
        }
    }

    #[test]
    fn only_a_success_that_must_have_looked_becomes_not_measured() {
        let torn = Read {
            records: Vec::new(),
            unreadable: 1,
        };
        for (read, code, must, want) in [
            (Ok(Read::default()), 0, true, 0),
            (Ok(blind()), 0, true, 6),
            (Ok(torn), 0, true, 6),
            (Err("gone".to_string()), 0, true, 6),
            (Ok(blind()), 100, true, 100),
            (Ok(blind()), 0, false, 0),
            (Err("gone".to_string()), 0, false, 0),
        ] {
            assert_eq!(judged(read.clone(), code, must).1, want, "{read:?} {code} {must}");
        }
    }

    #[test]
    fn each_blind_test_is_named_once_with_its_reason() {
        assert!(judged(Ok(Read::default()), 0, true).0.is_empty());
        let (lines, _) = judged(Ok(blind()), 0, true);
        assert_eq!(lines[0], "could not look: parts a: no gauge here. Next: install one");
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(
            lines[2].starts_with("::error::not measured: 2 tests (parts a, parts b)."),
            "{lines:?}"
        );
        let (lines, _) = judged(Ok(blind()), 0, false);
        assert!(lines[2].starts_with("::warning::not measured: 2 tests"), "{lines:?}");
    }
}
