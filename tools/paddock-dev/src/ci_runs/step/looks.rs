//! Which tests of a test step could not look (roadmap 1826). nextest counts such a test as passed; the test says so in the file that
//! [`not_measured::VAR`] names ([`paddock_env::not_measured`]). `ci step --kind test`, a phase of `ci run` and `ci guardian-as-user` name a
//! file of their own, read it when the tests have ended and print them. With `--must-look` a step whose tests did not all look is not measured, never passed (ER-33).

use super::StepArgs;
use crate::ci_runs::green::step_ended;
use crate::ci_runs::job_record::{LogShows, log_shows};
use crate::log_text::error_line;
use crate::nextest_log::{self, Bound};
use paddock_env::not_measured::{self, Read};
use paddock_env::{There, there};
use paddock_run::programs::Work;
use regex::Regex;
use std::collections::BTreeSet;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;

/// How the line begins that says a step's tests did not all look; [`said_in`] finds it in a job's log.
const SAID: &str = "not measured: ";

/// How that line ends when the step passes all the same.
const COUNTS: &str = "; such a test counts as passed here";

const NOT_MEASURED: i32 = paddock_cli::Exit::NotMeasured as i32;

/// A test of a step that must look which may say that it could not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MayNot {
    /// Its name inside its package.
    test: String,
    /// Why the machine can't show what it checks.
    why: String,
}

impl MayNot {
    /// Reads `TEST=WHY`.
    ///
    /// # Errors
    /// One of the two is missing.
    pub fn read(text: &str) -> Result<MayNot, String> {
        match text.split_once('=').map(|(test, why)| (test.trim(), why.trim())) {
            Some((test, why)) if !test.is_empty() && !why.is_empty() => Ok(MayNot {
                test: test.into(),
                why: why.into(),
            }),
            _ => Err("give the test and the reason: <TEST>=<WHY>".into()),
        }
    }
}

/// The file in which the step's tests say that they could not look.
pub(super) struct Looks {
    file: PathBuf,
    /// This step made the file, so a missing one was taken away; else the job named it, and no file is no test that said so.
    ours: bool,
    must: bool,
    /// Of a step that must look: the tests that may say that they could not.
    may_not: Vec<MayNot>,
}

impl Looks {
    /// What the step asks its tests. `None`: nothing, because it runs no tests or because the job named a file that a later step reads.
    /// A step with `--must-look` reads a named file whole: inside a phase of `ci run` it would answer for the lines before it too, and both
    /// would name its tests. No contract has such a line.
    ///
    /// # Errors
    /// The file cannot be made.
    pub(super) fn of(args: &StepArgs, get: &dyn Fn(&str) -> Option<String>) -> Result<Option<Looks>, String> {
        if args.kind != Work::Test && !args.must() {
            return Ok(None);
        }
        let (must, may_not) = (args.must(), args.may_not_look.clone());
        if let Some(named) = get(not_measured::VAR).filter(|v| !v.is_empty()) {
            let file = PathBuf::from(named);
            return Ok(must.then_some(Looks {
                file,
                ours: false,
                must,
                may_not,
            }));
        }
        // The folder goes with the job, and the file with it. Two steps of one job never share a file.
        let temp = super::var(get, "RUNNER_TEMP")?;
        let file = Path::new(&temp).join(format!("step-{}-{}", std::process::id(), not_measured::FILE_NAME));
        File::create(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        Ok(Some(Looks {
            file,
            ours: true,
            must,
            may_not,
        }))
    }

    /// Tells the command where its tests say it.
    pub(super) fn tell(&self, command: &mut Command) {
        command.env(not_measured::VAR, &self.file);
    }

    /// Prints which tests could not look, and gives the step's exit code: `code`, or "not measured" for a success that must have looked.
    pub(super) fn after(&self, code: i32) -> i32 {
        let (lines, code) = judged(self.read(), code, self.must, &self.may_not);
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

/// The line of a step with `--must-look` whose tests did not all look, from a job's log. Such a job is not measured, whatever else its tests
/// say: a FLAKY test in it must not make it a job that may land. Its limit: such a line that a test printed counts too. It is asked only about a
/// job that failed, so that can hold back a landing and never let one through.
pub(crate) fn said_in(log: &str) -> Option<String> {
    crate::plan_since::errors(log).into_iter().find(|line| line.starts_with(SAID))
}

/// A test that could not look, as the closing lines of its step name it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Blind {
    /// Its package and its name.
    pub test: String,
    /// Why, and what to do, in the words of its line.
    pub why: String,
}

/// What a job's log says about tests that could not look.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Blinds {
    /// The tests, in the order of the log.
    pub tests: Vec<Blind>,
    /// Why it is not known whether there are more.
    pub not_known: Vec<String>,
}

/// The tests that could not look, of all steps of a job's log. Only the step's own words count: behind the sum of its tests, or as the last
/// words of a step that ran none and left as "not measured" (`ci run-test` collects in a step of its own). nextest shows what a failed test
/// printed a second time behind the sum, so the place alone does not tell; [`Blinds::take`] asks for the lines that only the step writes.
/// Its limit: a failed test that prints `::group::Run ` is shown again there, too, and ends the step for this reader. A closing line behind it is
/// then not counted, and nothing says so.
pub(crate) fn blinds(log: &str) -> Blinds {
    #[derive(PartialEq)]
    enum At {
        Outside,
        Running,
        Behind,
    }
    const NO_SUM: &str = "a test run of it has no end in its log";
    let left = format!("##[error]Process completed with exit code {NOT_MEASURED}.");
    let mut out = Blinds::default();
    let mut at = At::Outside;
    // The lines of the step that can name a test, and the closing line that was the last one.
    let (mut named, mut last): (Vec<String>, Option<String>) = (Vec::new(), None);
    for line in log.lines().map(crate::log_text::plain) {
        let before = last.take();
        let bound = nextest_log::bound(&line);
        if at == At::Running && (bound == Some(Bound::Begins) || line.starts_with("::group::Run ")) {
            out.not_known.push(NO_SUM.into());
        }
        if let Some(bound) = bound {
            at = if bound == Bound::Begins { At::Running } else { At::Behind };
            named.clear();
        } else if line.starts_with("::group::Run ") {
            at = At::Outside;
            named.clear();
        } else if NAMES.iter().any(|n| line.starts_with(n)) {
            named.push(line);
        } else if let Some(said) = said_at(&line, "::error::").or_else(|| said_at(&line, "::warning::")) {
            if at == At::Behind {
                out.take(said, &named);
            } else {
                last = Some(said.into());
            }
        } else if let Some(said) = before.filter(|_| line.trim_end() == left) {
            out.take(&said, &named);
        }
    }
    let whole = log_shows(Some(log)) == LogShows::Passed || step_ended(log);
    match (at, whole) {
        (At::Outside, true) | (At::Behind, true) => {}
        (At::Outside, false) => out.not_known.push("its log stops before the end of the job".into()),
        (_, false) => out.not_known.push("its log stops before the end of its test step".into()),
        (At::Running, true) => out.not_known.push(NO_SUM.into()),
    }
    out
}

/// How the lines begin that name one test each: those of [`judged`], and those of the step in which `ci run-test` collects.
const NAMES: [&str; 2] = ["could not look: ", "test-results: "];

/// Whether [`blinds`] reads `line` (ANSI codes and time removed): what a recording of a log must keep.
pub(crate) fn reads(line: &str) -> bool {
    NAMES.iter().any(|n| line.starts_with(n)) || said_at(line, "::warning::").is_some()
}

/// Whether `line` (ANSI codes and time removed) is the warning of a step whose tests did not all look.
pub(crate) fn warns(line: &str) -> bool {
    said_at(line, "::warning::").is_some_and(|said| said.ends_with(COUNTS))
}

/// What a closing line says behind its marker.
fn said_at<'a>(line: &'a str, marker: &str) -> Option<&'a str> {
    line.strip_prefix(marker).filter(|said| said.starts_with(SAID))
}

impl Blinds {
    /// Takes the tests of the closing line `said`. The step counts them, names them, and writes a line of its own for each, which is in `named`.
    /// The runner takes the indent of a test's output only from a command (`::error::`), so a test cannot write such a line. Where a test has
    /// none, somebody else wrote the closing line, or a part of the log is missing: then it is not known.
    fn take(&mut self, said: &str, named: &[String]) {
        // The form is `not_measured::Read::summary`'s.
        static CLOSING: LazyLock<Regex> = LazyLock::new(|| {
            #[allow(clippy::expect_used)] // a literal, which every test here compiles
            Regex::new(r"^not measured: (\d+) tests \(([^()]*)\)(; \d+ line\(s\))?").expect("a valid pattern")
        });
        let Some(c) = CLOSING.captures(said) else {
            return self.not_known.push(said.into());
        };
        let names: Vec<&str> = c[2].split(", ").filter(|n| !n.is_empty()).collect();
        if c.get(3).is_some() {
            self.not_known.push("a test was ended while it said that it could not look".into());
        }
        if c[1].parse() != Ok(names.len()) {
            self.not_known
                .push(format!("its closing line counts {} tests and names {}", &c[1], names.len()));
        }
        for test in names {
            let own = named
                .iter()
                .find_map(|l| NAMES.iter().find_map(|n| l.strip_prefix(n)?.strip_prefix(test)?.strip_prefix(": ")));
            match own {
                Some(why) => self.tests.push(Blind {
                    test: test.into(),
                    why: why.into(),
                }),
                None => self.not_known.push(format!(
                    "a line names {test} as one that could not look, but not the way a step does"
                )),
            }
        }
    }
}

/// What a step says when it cannot ask its tests; the exit code, when it then must not run.
pub(super) fn cannot_ask(why: &str, must: bool) -> Option<i32> {
    let (lines, code) = judged(Err(why.to_string()), 0, must, &[]);
    print(&lines);
    (code != 0).then_some(code)
}

/// Prints the lines as they are, because the runner reads `::error::` only at the start of one. Where the errors are closed, nobody listens any
/// more, and the exit code says it.
fn print(lines: &[String]) {
    lines.iter().for_each(|line| crate::log_text::eline(line));
}

/// The lines about the tests that could not look, and the step's exit code. A command that failed keeps its own code: that is the first thing
/// to repair. `may_not`: the tests that may say it in a step that must look.
fn judged(read: Result<Read, String>, code: i32, must: bool, may_not: &[MayNot]) -> (Vec<String>, i32) {
    let mut lines = Vec::new();
    let listed = |test: &str| may_not.iter().any(|m| m.test == test);
    let may = |r: &Read| r.unreadable == 0 && r.records.iter().all(|t| listed(&t.test));
    let must = must && !read.as_ref().is_ok_and(may);
    // After a failure a test that says nothing may have failed or not run.
    if let Ok(read) = &read
        && code == 0
        && read.unreadable == 0
    {
        for m in may_not.iter().filter(|m| read.records.iter().all(|t| t.test != m.test)) {
            lines.push(format!(
                "::notice::{} may say that it could not look ({}), and it did not: it looked, or it did not run under this name. Next: when it \
                 looked, take its --may-not-look out of the step; else give it the test's name of today",
                m.test, m.why
            ));
        }
    }
    let (what, next) = match read {
        Ok(read) if read.is_clean() => return (lines, code),
        Ok(read) => {
            for test in crate::ci_runs::run_test::one_each(&read) {
                lines.push(format!(
                    "could not look: {} {}: {}. Next: {}",
                    test.package, test.test, test.reason, test.next
                ));
            }
            let others = read.records.iter().filter(|t| !listed(&t.test));
            let others: BTreeSet<&str> = others.map(|t| t.test.as_str()).collect();
            let who = if may_not.is_empty() || others.is_empty() {
                "each test".into()
            } else {
                Vec::from_iter(others).join(" and ")
            };
            let next = format!("give the machine what {who} names above, so that it can look");
            (read.summary(), next)
        }
        Err(why) => (
            format!("{SAID}which tests could not look is not known ({why})"),
            "read why above; then run the step again".into(),
        ),
    };
    if must {
        lines.push(error_line(&format!("{what}."), &next));
        return (lines, if code == 0 { NOT_MEASURED } else { code });
    }
    lines.push(format!("::warning::{what}{COUNTS}"));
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

    /// Another job on the machine may have had the same process id.
    #[test]
    fn what_an_earlier_step_left_in_the_file_is_not_read() {
        let temp = tempfile::tempdir().unwrap();
        let args = StepArgs {
            name: None,
            kind: Work::Test,
            made: Vec::new(),
            must_look: true,
            may_not_look: Vec::new(),
            obey_file_rights: false,
            beside: None,
            command: Vec::new(),
        };
        let get = |name: &str| (name == "RUNNER_TEMP").then(|| temp.path().display().to_string());
        let ask = || Looks::of(&args, &get).unwrap().unwrap();
        let earlier = ask();
        std::fs::write(&earlier.file, "a line of a test\n").unwrap();
        assert_eq!(earlier.after(0), NOT_MEASURED);
        let now = ask();
        assert_eq!(now.file, earlier.file);
        assert_eq!(now.after(0), 0);
    }

    /// A job's log: one step per list of lines, whole or without its end.
    fn log(steps: &[&[&str]], end: &str) -> String {
        let mut lines: Vec<&str> = Vec::new();
        for step in steps {
            lines.push("::group::Run a step");
            lines.extend(*step);
        }
        lines.push(end);
        lines.iter().map(|l| format!("2026-12-26T09:16:44.0000000Z {l}\n")).collect()
    }

    const STARTS: &str = "    Starting 3 tests across 1 binary";
    const SUM: &str = "     Summary [   0.100s] 3 tests run: 3 passed, 0 skipped";
    const WHOLE: &str = "Cleaning up container for job x";

    /// What the writer prints is what the reader finds, whether the step must look or not.
    #[test]
    fn the_tests_that_a_step_names_are_read_again() {
        for must in [false, true] {
            let (lines, _) = judged(Ok(blind()), 0, must, &[]);
            let step: Vec<&str> = [STARTS, SUM].into_iter().chain(lines.iter().map(String::as_str)).collect();
            let test = |test: &str| Blind {
                test: test.into(),
                why: "no gauge here. Next: install one".into(),
            };
            let want = Blinds {
                tests: vec![test("parts a"), test("parts b")],
                not_known: Vec::new(),
            };
            assert_eq!(blinds(&log(&[&step, &["more"]], WHOLE)), want, "{must}");
        }
        let (lines, _) = judged(Err("gone".into()), 0, false, &[]);
        let read = blinds(&log(&[&[STARTS, SUM, &lines[0]]], WHOLE));
        assert!(read.tests.is_empty());
        assert_eq!(read.not_known.len(), 1, "{read:?}");
        assert!(
            read.not_known[0].contains("which tests could not look is not known (gone)"),
            "{read:?}"
        );
    }

    /// The runner takes the indent from a command, so a line that a test printed looks like the step's own; only its place tells.
    #[test]
    fn a_closing_line_that_a_test_printed_is_not_the_steps() {
        let (closing, _) = judged(Ok(blind()), 0, true, &[]);
        let closing: Vec<&str> = closing.iter().map(String::as_str).collect();
        let inside = [&[STARTS][..], &closing, &[SUM]].concat();
        assert_eq!(blinds(&log(&[&inside], WHOLE)), Blinds::default());
        // A test that runs nextest itself prints its first line and its sum, four places further in.
        let nested = [
            STARTS,
            "        Starting 3 tests across 1 binary",
            "         Summary [   0.100s] 3 tests run: 3 passed, 0 skipped",
        ];
        let nested = [&nested[..], &closing, &[SUM]].concat();
        assert_eq!(blinds(&log(&[&nested], WHOLE)), Blinds::default());
        // nextest shows a failed test's output again behind the sum, four places in; the runner takes the indent from the command only.
        let again: Vec<String> = closing
            .iter()
            .map(|l| if l.starts_with("::") { (*l).into() } else { format!("    {l}") })
            .collect();
        let behind: Vec<&str> = [STARTS, SUM].into_iter().chain(again.iter().map(String::as_str)).collect();
        let read = blinds(&log(&[&behind], WHOLE));
        assert!(read.tests.is_empty(), "{read:?}");
        assert!(read.not_known[0].contains("not the way a step does"), "{read:?}");
        // Nor is one that a program printed in a step without tests, unless the step ended with it, and as "not measured".
        let exit = |code: i32| format!("##[error]Process completed with exit code {code}.");
        for (end, tests) in [("more", 0), (&*exit(6), 2), (&*exit(1), 0)] {
            let step = [&closing[..], &[end]].concat();
            assert_eq!(blinds(&log(&[&step], WHOLE)).tests.len(), tests, "{end}");
        }
    }

    #[test]
    fn what_a_log_does_not_say_whole_is_not_known() {
        let why = |steps: &[&[&str]], end: &str| blinds(&log(steps, end)).not_known.join("; ");
        assert_eq!(
            why(&[&[STARTS, "        PASS"]], "        PASS"),
            "its log stops before the end of its test step"
        );
        assert_eq!(why(&[&[STARTS, SUM]], SUM), "its log stops before the end of its test step");
        assert_eq!(why(&[&["fine"]], "fine"), "its log stops before the end of the job");
        assert_eq!(why(&[&[STARTS], &["fine"]], WHOLE), "a test run of it has no end in its log");
        assert_eq!(why(&[&[STARTS]], WHOLE), "a test run of it has no end in its log");
        assert_eq!(why(&[&[STARTS, SUM]], WHOLE), "");
        let odd = |said: &str| {
            let read = blinds(&log(&[&[STARTS, SUM, "could not look: parts a: no gauge", said]], WHOLE));
            (read.tests.len(), read.not_known.join("; "))
        };
        assert_eq!(
            odd("::warning::not measured: 2 tests (parts a); such"),
            (1, "its closing line counts 2 tests and names 1".into())
        );
        assert_eq!(
            odd("::warning::not measured: 1 tests (parts a); 2 line(s) of the not-measured file could not be read; such"),
            (1, "a test was ended while it said that it could not look".into())
        );
        let unnamed = blinds(&log(&[&[STARTS, SUM, "::warning::not measured: 1 tests (parts a); such"]], WHOLE));
        assert!(unnamed.tests.is_empty());
        assert_eq!(
            unnamed.not_known,
            ["a line names parts a as one that could not look, but not the way a step does"]
        );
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
            assert_eq!(judged(read.clone(), code, must, &[]).1, want, "{read:?} {code} {must}");
        }
    }

    /// Only the tests that the job names may say it, and nobody may be unread.
    #[test]
    fn a_step_that_must_look_passes_with_the_tests_that_may_not() {
        let may = ["a=no gauge", "b=no gauge"].map(|m| MayNot::read(m).unwrap());
        let (lines, code) = judged(Ok(blind()), 0, true, &may);
        assert_eq!((code, said_in(&lines.join("\n"))), (0, None));
        let step: Vec<&str> = [STARTS, SUM].into_iter().chain(lines.iter().map(String::as_str)).collect();
        assert_eq!(blinds(&log(&[&step], WHOLE)).tests.len(), 2, "whoever reads the log finds them");
        let (lines, code) = judged(Ok(blind()), 0, true, &may[..1]);
        assert_eq!(code, NOT_MEASURED);
        assert!(lines[2].contains("give the machine what b names above"), "{lines:?}");
        let torn = Read { unreadable: 1, ..blind() };
        assert_eq!(judged(Ok(torn), 0, true, &may).1, NOT_MEASURED);
        assert_eq!(judged(Err("gone".into()), 0, true, &may).1, NOT_MEASURED);
        assert_eq!(judged(Ok(blind()), 100, true, &may).1, 100);
    }

    /// The list of the tests that may not look can only shrink when somebody hears that one of them did.
    #[test]
    fn a_listed_test_that_does_not_say_it_could_not_look_gives_a_note() {
        let may = ["a=no gauge", "b=no gauge", "c=no lamp here"].map(|m| MayNot::read(m).unwrap());
        let noted = |read, code| {
            let (lines, end) = judged(read, code, true, &may);
            let notes = lines
                .into_iter()
                .filter_map(|l| Some(l.strip_prefix("::notice::")?.split(',').next()?.to_string()));
            (notes.collect::<Vec<_>>(), end)
        };
        let of = |test: &str, why: &str| format!("{test} may say that it could not look ({why})");
        assert_eq!(noted(Ok(blind()), 0), (vec![of("c", "no lamp here")], 0));
        let all = vec![of("a", "no gauge"), of("b", "no gauge"), of("c", "no lamp here")];
        assert_eq!(noted(Ok(Read::default()), 0), (all, 0));
        assert_eq!(noted(Ok(blind()), 100).0, [""; 0], "after a failure nobody knows");
        assert_eq!(noted(Ok(Read { unreadable: 1, ..blind() }), 0).0, [""; 0]);
        assert_eq!(noted(Err("gone".into()), 0).0, [""; 0]);
    }

    #[test]
    fn a_test_that_may_not_look_has_a_reason() {
        assert_eq!(
            MayNot::read("m::t = the token = none"),
            Ok(MayNot {
                test: "m::t".into(),
                why: "the token = none".into()
            })
        );
        for bad in ["m::t", "m::t=", "=why", "", " = "] {
            assert!(MayNot::read(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn each_blind_test_is_named_once_with_its_reason() {
        assert!(judged(Ok(Read::default()), 0, true, &[]).0.is_empty());
        let (lines, _) = judged(Ok(blind()), 0, true, &[]);
        assert_eq!(lines[0], "could not look: parts a: no gauge here. Next: install one");
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(
            lines[2].starts_with("::error::not measured: 2 tests (parts a, parts b)."),
            "{lines:?}"
        );
        let (lines, _) = judged(Ok(blind()), 0, false, &[]);
        assert_eq!(said_in(&lines.join("\n")), None, "a step that need not look");
        assert!(lines[2].starts_with("::warning::not measured: 2 tests"), "{lines:?}");
    }

    /// A run with a FLAKY test ends with nextest's own code, and the job's log must still say that a test could not look.
    #[test]
    fn a_step_that_must_look_says_so_in_the_log_whatever_its_code() {
        for (read, code) in [(Ok(blind()), 0), (Ok(blind()), 100), (Err("gone".to_string()), 100)] {
            let (lines, _) = judged(read, code, true, &[]);
            assert!(said_in(&lines.join("\n")).is_some(), "{code}: {lines:?}");
        }
        assert_eq!(said_in("::error::failed (exit 1): cargo clippy"), None);
    }
}
