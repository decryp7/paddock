// ci-runs-reader: compares the failed jobs of earlier runs with this one's, for a person; no pass/fail verdict on a commit
//! Whether a failure of a run was seen in a run before it: what tells a new fault from one that comes back (ER-21). Pure: the logs of the
//! failed jobs of earlier runs go in, the runs that failed the same way come out. It says where to look and judges nothing: that a failure came
//! before does not make it a flaky one.

use crate::ci_runs::client::ListedJob;
use crate::ci_runs::logfind;
use crate::ci_runs::step_log::{FirstError, StepSpan, first_error, placed_error, step_lines};
use crate::looked::Looked;
use std::collections::BTreeSet;

/// How far back is looked, in days.
pub const DAYS: i64 = 7;
/// How many earlier failed jobs of one name are read: each is one whole log.
pub const LOGS: usize = 12;
/// How many places are named.
const NAMED: usize = 5;

/// How a job failed, so that two can be compared.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Failure {
    /// The tests that failed or passed only at another try.
    pub tests: BTreeSet<String>,
    /// Its first error without its numbers; empty when none says why.
    pub error: String,
}

/// A text without its numbers, so that two that differ only in a time, a port or a line are the same.
pub fn without_numbers(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            c if !c.is_ascii_digit() => out.push(c),
            _ if out.ends_with('#') => {}
            _ => out.push('#'),
        }
    }
    out
}

/// The first error of a step with its place, with the file and without the numbers: the line that says how many errors there were is the same
/// for all of them.
fn placed(log: &str, step: &StepSpan) -> Option<String> {
    let lines = step_lines(log, step)?;
    let (error, place) = placed_error(&lines)?;
    Some(without_numbers(&format!("{error} at {}", place.replace('\\', "/"))))
}

impl Failure {
    /// From a job's log and the failed step in it.
    pub fn of(log: &str, step: Option<&StepSpan>) -> Failure {
        let found = logfind::read_so_far(log);
        let tests = [found.failed, found.vitest_failed, found.flaky];
        // Two steps did not fail the same way because both say that they failed, or because both ended with the same line.
        let first = || match first_error(Some(log), step) {
            FirstError::Cause(e) => Some(without_numbers(&e)),
            FirstError::Failed(_) | FirstError::NotFound(_) => None,
        };
        Failure {
            tests: tests.into_iter().flatten().collect(),
            error: step.and_then(|s| placed(log, s)).or_else(first).unwrap_or_default(),
        }
    }

    /// Whether `before` is the same failure: a test in both, or, when no test failed here, the same first error.
    pub fn same(&self, before: &Failure) -> bool {
        if self.tests.is_empty() {
            return before.tests.is_empty() && !self.error.is_empty() && self.error == before.error;
        }
        !self.tests.is_disjoint(&before.tests)
    }
}

/// A job's name without what its matrix adds: a failure on one system is the same as on another.
fn base(name: &str) -> &str {
    name.split(" (").next().unwrap_or(name)
}

/// The failed jobs of earlier runs to compare the job `name` with, the newest first.
pub fn candidates<'a>(all: impl IntoIterator<Item = &'a ListedJob>, run: u64, name: &str) -> Vec<&'a ListedJob> {
    let mut of: Vec<&ListedJob> = all
        .into_iter()
        .filter(|j| j.run < run && j.times.conclusion == "failure" && base(&j.times.name) == base(name))
        .collect();
    // A new attempt lists a job that did not run again once more, with its old start.
    of.sort_by_key(|j| std::cmp::Reverse((j.run, j.attempt)));
    let mut had = BTreeSet::new();
    of.retain(|j| had.insert((j.run, j.times.name.as_str(), j.times.started)));
    of.truncate(LOGS);
    of
}

/// The answer in one line: `looked` is the earlier failed jobs that could be compared ([`compared`]).
pub fn text(places: &[String], looked: &Looked) -> String {
    if places.is_empty() {
        let bound = format!("(the newest {LOGS} of {DAYS} days at most)");
        return format!("seen before: {} {bound}", looked.none("failure like it"));
    }
    let more = places.len().saturating_sub(NAMED);
    let more = if more > 0 { format!(" and {more} more") } else { String::new() };
    let named = places[..places.len().min(NAMED)].join(", ");
    format!("SEEN BEFORE in {named}{more}: {} of {}", places.len(), looked.those())
}

/// The earlier jobs a failure was compared with, each with its name and what it failed of: one whose log is gone, or names no failure, is no
/// job in which this one was "not seen".
pub fn compared(jobs: &[(String, Option<&Failure>)]) -> Looked {
    let empty = Failure::default();
    let (read, without): (Vec<_>, Vec<_>) = jobs.iter().partition(|(_, f)| f.is_some_and(|f| *f != empty));
    let why = |(name, f): &(String, Option<&Failure>)| match f {
        Some(_) => format!("{name}: its log names neither a test nor an error"),
        None => format!("{name}: its log cannot be read"),
    };
    Looked::at(read, "earlier failed job of its name", "earlier failed jobs of its name").without(without.into_iter().map(why))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tests(names: &[&str]) -> Failure {
        Failure {
            tests: names.iter().map(|n| (*n).to_string()).collect(),
            error: "exit code #".into(),
        }
    }

    #[test]
    fn the_same_test_or_the_same_error_is_the_same_failure() {
        assert!(tests(&["a", "b"]).same(&tests(&["b"])));
        assert!(!tests(&["a"]).same(&tests(&["b"])), "the same exit code says nothing about tests");
        assert!(tests(&[]).same(&tests(&[])));
        assert!(!tests(&[]).same(&tests(&["a"])));
        assert!(
            !Failure::default().same(&Failure::default()),
            "nothing found is not the same as nothing found"
        );
        let clippy = "2026-12-09T01:00:02.0Z ::error::failed (exit 101): cargo clippy\n2026-12-09T01:00:03.0Z ##[error]Process completed with exit code 1.\n";
        let step = crate::ci_runs::step_log::StepSpan {
            name: "Gates".into(),
            started: Some("2026-12-09T01:00:00Z".into()),
            completed: Some("2026-12-09T01:00:09Z".into()),
        };
        assert_eq!(
            Failure::of(clippy, Some(&step)),
            Failure::default(),
            "that clippy failed is not why"
        );
        let unnamed = clippy.replace("::error::failed (exit 101): cargo clippy", "error: test run failed");
        assert_eq!(Failure::of(&unnamed, Some(&step)), Failure::default(), "nor is that some test did");
        assert_eq!(without_numbers("port 4501 after 7s"), "port # after #s");
    }

    fn lint(error: &str, place: &str) -> Failure {
        let at = "2026-12-09T01:00:02.0Z";
        let log = format!(
            "{at} error: {error}\n{at}   --> {place}\n{at} error: could not compile `x` (lib) due to 1 previous error\n{at} ::error::failed (exit 101): cargo clippy\n"
        );
        let step = StepSpan {
            name: "Gates".into(),
            started: Some("2026-12-09T01:00:00Z".into()),
            completed: Some("2026-12-09T01:00:09Z".into()),
        };
        Failure::of(&log, Some(&step))
    }

    #[test]
    fn two_errors_of_a_compiler_are_the_same_only_with_the_same_words_in_the_same_file() {
        let one = lint("redundant clone", "src/a.rs:3:5");
        assert!(one.same(&lint("redundant clone", "src\\a.rs:90:1")), "another line, another system");
        assert!(!one.same(&lint("this loop never loops", "src/a.rs:3:5")));
        assert!(!one.same(&lint("redundant clone", "src/b.rs:3:5")));
    }

    /// An error without a place: two builds that a linker ended are not the same failure because both "could not compile".
    #[test]
    fn two_errors_without_a_place_are_not_the_same_for_the_line_that_every_build_ends_with() {
        let of = |error: &str| {
            let step = StepSpan {
                name: "Gates".into(),
                started: Some("2026-12-09T01:00:00Z".into()),
                completed: Some("2026-12-09T01:00:09Z".into()),
            };
            let at = "2026-12-09T01:00:02.0Z";
            Failure::of(
                &format!(
                    "{at} {error}\n{at} error: could not compile `x` (bin) due to 1 previous error\n{at} ##[error]Process completed with exit code 101.\n"
                ),
                Some(&step),
            )
        };
        assert!(!of("  = note: ld: library 'duckdb' not found").same(&of("  = note: Undefined symbols for architecture arm64")));
        // Not even with the same linker's line, which is the same whatever it missed.
        let linker = "error: linking with `cc` failed: exit status: 1";
        assert!(!of(linker).same(&of(linker)), "{:?}", of(linker));
        // Nor two that end with the same line of cargo and name no error at all.
        let last = |log: &str| {
            let step = StepSpan {
                name: "Gates".into(),
                started: Some("2026-12-09T01:00:00Z".into()),
                completed: Some("2026-12-09T01:00:09Z".into()),
            };
            Failure::of(
                &format!("2026-12-09T01:00:02.0Z {log}\n2026-12-09T01:00:02.0Z ##[error]Process completed with exit code 1.\n"),
                Some(&step),
            )
        };
        let cargo = "warning: `x` (manifest) generated 1 warning";
        assert_eq!(last(cargo), Failure::default());
        assert!(!last(cargo).same(&last(cargo)));
        // Two faults of npm 11, two steps that hung, and the same command of `./dev ci run` (runs 11855, 11921 and 12411).
        let npm = |package: &str, said: &str| {
            last(
                &[
                    &format!("{said} is wrong"),
                    "npm error Lifecycle script `test` failed with error:",
                    "npm error code 1",
                    &format!("npm error path /a/{package}"),
                    &format!("npm error workspace {package}@1.0.0"),
                    &format!("npm error location /a/{package}"),
                    "npm error command failed",
                    &format!("npm error command sh -c echo {said} is wrong && exit 1"),
                ]
                .join("\n2026-12-09T01:00:02.0Z "),
            )
        };
        assert!(!npm("cart", "the cart").same(&npm("lamp", "the lamp")));
        let hung = |secs: u32| {
            last(&format!(
                "launcher: stuck? nothing printed, no processor time, nothing read or written for {secs} s; the step is ended with everything it started"
            ))
        };
        assert!(!hung(900).same(&hung(901)));
        let command =
            last("::error::command failed (exit 1): npm run test:scripts (in ui) Next step: run `npm run test:scripts` in ui to reproduce");
        assert!(!command.same(&command), "{command:?}");
        // The control: an error that says what is wrong is recognised.
        let what = "error[E0463]: can't find crate for `duckdb`";
        assert!(of(what).same(&of(what)));
    }

    #[test]
    fn a_job_that_could_not_be_compared_is_named_and_not_counted_as_one_without_the_failure() {
        let (known, empty) = (tests(&["a"]), Failure::default());
        let jobs = |of: &[Option<&Failure>]| -> Looked {
            let named: Vec<(String, Option<&Failure>)> = of.iter().enumerate().map(|(n, f)| (format!("{n} crate"), *f)).collect();
            compared(&named)
        };
        let some = text(&[], &jobs(&[Some(&known), Some(&empty), None]));
        assert!(some.starts_with("seen before: no failure like it in the 1 earlier failed job of its name that was read; not read: 2 ("));
        assert!(
            some.contains("1 crate: its log names neither a test nor an error; 2 crate: its log cannot be read"),
            "{some}"
        );
        assert!(text(&[], &jobs(&[None])).contains("not measured whether there is any failure like it"));
        assert!(text(&[], &jobs(&[])).contains("not measured whether there is any failure like it"));
        assert!(
            text(&["4 crate".into()], &jobs(&[Some(&known), None]))
                .starts_with("SEEN BEFORE in 4 crate: 1 of the 1 earlier failed job of its name that was read; not read: 1 (1 crate")
        );
    }

    #[test]
    fn only_earlier_failed_jobs_of_the_same_name_are_compared_the_newest_first() {
        let job = |run: u64, attempt: u64, name: &str, conclusion: &str| ListedJob {
            run,
            attempt,
            times: crate::ci_runs::client::JobTimes {
                name: name.into(),
                conclusion: conclusion.into(),
                started: Some(1),
                ..Default::default()
            },
        };
        let all = [
            job(1, 1, "crate (linux)", "failure"),
            job(2, 1, "crate (macos)", "failure"),
            job(2, 2, "crate (macos)", "failure"),
            job(3, 1, "crate (linux)", "success"),
            job(4, 1, "crates", "failure"),
            job(5, 1, "crate (linux)", "failure"),
        ];
        let runs: Vec<(u64, u64)> = candidates(&all, 5, "crate (linux)").iter().map(|j| (j.run, j.attempt)).collect();
        assert_eq!(runs, [(2, 2), (1, 1)]);
    }
}
