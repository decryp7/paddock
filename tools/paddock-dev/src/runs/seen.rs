// ci-runs-reader: compares the failed jobs of earlier runs with this one's, for a person; no pass/fail verdict on a commit
//! Whether a failure of a run was seen in a run before it: what tells a new fault from one that comes back (ER-21). Pure: the logs of the
//! failed jobs of earlier runs go in, the runs that failed the same way come out. It says where to look and judges nothing: that a failure came
//! before does not make it a flaky one.

use crate::ci_runs::{client::ListedJob, logfind, step_log::first_error};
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
    /// Its first error without its numbers; empty when none was found.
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

impl Failure {
    /// From a job's log and the failed step in it.
    pub fn of(log: &str, step: Option<&crate::ci_runs::step_log::StepSpan>) -> Failure {
        let found = logfind::read(log);
        let tests = [found.failed, found.vitest_failed, found.flaky];
        let error = first_error(Some(log), step);
        // A line that says only that a command or a test run failed, or that nothing was found, is the same for every fault.
        let general = ["first error not found", "failed (exit ", "error: test run failed"];
        let says_nothing = general.iter().any(|g| error.starts_with(g));
        Failure {
            tests: tests.into_iter().flatten().collect(),
            error: if says_nothing { String::new() } else { without_numbers(&error) },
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
pub fn candidates<'a>(all: &'a [ListedJob], run: u64, name: &str) -> Vec<&'a ListedJob> {
    let mut of: Vec<&ListedJob> = all
        .iter()
        .filter(|j| j.run < run && j.times.conclusion == "failure" && base(&j.times.name) == base(name))
        .collect();
    // A new attempt lists a job that did not run again once more, with its old start.
    of.sort_by_key(|j| std::cmp::Reverse((j.run, j.attempt)));
    let mut had = BTreeSet::new();
    of.retain(|j| had.insert((j.run, j.times.name.as_str(), j.times.started)));
    of.truncate(LOGS);
    of
}

/// The answer in one line: `looked` is how many earlier failed jobs could be compared.
pub fn text(places: &[String], looked: usize) -> String {
    let jobs = if looked == 1 { "failed job" } else { "failed jobs" };
    if places.is_empty() {
        return format!("not seen in the {looked} earlier {jobs} of its name that were read (the newest {LOGS} of {DAYS} days at most)");
    }
    let more = places.len().saturating_sub(NAMED);
    let more = if more > 0 { format!(" and {more} more") } else { String::new() };
    let named = places[..places.len().min(NAMED)].join(", ");
    format!(
        "SEEN BEFORE in {} of {looked} earlier {jobs} of its name: {named}{more}",
        places.len()
    )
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
