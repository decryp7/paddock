// ci-runs-reader: reads the pages of earlier runs; it gives no pass/fail verdict on a commit
//! Whether the tests of a run that could not check what they are for could do it before: some never can on our machines, and only a change is
//! news.
//!
//! What could not look in an earlier run stands in that run's own [`report_file`]. A file names the tests that could not look and never those
//! that could, so a test that it does not name could look there, or it did not run there: nobody can tell which.

use super::report::Before;
use super::report_file::{self, Ran};
use crate::ci_runs::client::{Client, RunInfo};
use crate::ci_runs::role::{Role, of_run};
use crate::shown::{Shown, count};

/// So many earlier runs are read at most; the newest one mostly tells.
const BACK: usize = 5;
/// They are looked for among so many green runs of the workflow, for trials and pushes stand between them.
const AMONG: usize = 50;

/// A test that could not look, in a job of the run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    /// Its package and name.
    pub test: Shown,
    /// The job.
    pub job: Shown,
    /// What the job asks of its machine: two jobs that ask for the same run on the same system.
    pub labels: Vec<Shown>,
}

/// An earlier run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Earlier {
    /// Its id on the server.
    pub run: u64,
    /// What its file says; `None` when it has none.
    pub ran: Result<Option<Ran>, String>,
}

/// The runs before `own` that count for the same, the newest first, until each test of `of` has its answer: a scheduled run is looked at beside
/// scheduled ones, every other beside landings.
pub fn read(c: &mut Client<'_>, own: &RunInfo, of: &[Asked]) -> Result<Vec<Earlier>, String> {
    let mut seen = Vec::new();
    if of.is_empty() {
        return Ok(seen);
    }
    // A nightly run is one of main, so its role does not say that it was scheduled.
    let scheduled = |r: &RunInfo| r.event == "schedule";
    let same = |r: &RunInfo| if scheduled(own) { scheduled(r) } else { of_run(r) == Role::Landing };
    let runs = c.green_before(own.workflow(), own.id, AMONG)?;
    // per-item: most often the first one tells, and the server has no request for the files of several runs
    for run in runs.iter().filter(|r| same(r)).take(BACK) {
        if of.iter().all(|t| told(t, &seen).is_some()) {
            break;
        }
        let file = c.run_file(run.id, report_file::NAME, report_file::MOST as u64);
        let ran = file.and_then(|f| f.map(|f| report_file::ran(&String::from_utf8_lossy(&f))).transpose());
        seen.push(Earlier { run: run.id, ran });
    }
    Ok(seen)
}

/// Whether `test` could look before, from what [`read`] found.
pub fn of(test: &Asked, earlier: &Result<Vec<Earlier>, String>) -> Result<Before, String> {
    let seen = earlier.as_ref().map_err(|e| format!("the earlier runs can't be read: {e}"))?;
    told(test, seen).unwrap_or_else(|| Err(nobody(seen)))
}

/// What the newest run says that says something; `None` when none does.
fn told(test: &Asked, seen: &[Earlier]) -> Option<Result<Before, String>> {
    seen.iter().find_map(|e| {
        let ran = e.ran.as_ref().ok()?.as_ref()?;
        let own = whole(test.job.as_str());
        let (same, others): (Vec<_>, Vec<_>) = ran.jobs.iter().partition(|j| whole(j.name.as_str()) == own);
        // A test can move to another job. On another system it is another matter: there it may have looked.
        let near = others.iter().filter(|j| !j.labels.is_empty() && j.labels == test.labels);
        if same.iter().chain(near).any(|j| j.blind.contains(&test.test)) {
            return Some(Ok(Before::Also(e.run)));
        }
        let (run, _) = (e.run, same.first()?);
        Some(if ran.every_log && !same.iter().any(|j| j.maybe_more) {
            Ok(Before::NotNamed(run))
        } else {
            Err(format!("run {run} does not know of all its tests whether they could"))
        })
    })
}

/// Why no run tells.
fn nobody(seen: &[Earlier]) -> String {
    let unread = seen.iter().find_map(|e| Some((e.run, e.ran.as_ref().err()?)));
    let pages = seen.iter().map(|e| e.ran.iter().flatten().count()).sum();
    match (unread, pages) {
        // says-none: the server's list of green runs was read
        _ if seen.is_empty() => "no earlier run that it can be compared with has passed".into(),
        (Some((run, why)), _) => format!("the page of run {run} can't be read: {why}"),
        // says-none: the server was asked for the file of each of them
        (None, 0) => "no earlier run has a page yet".into(),
        // says-none: the jobs of each of them were read
        (None, 1) => "its job did not run in the last run with a page".into(),
        // says-none: the same
        (None, n) => format!("its job did not run in the last {} with a page", count(n, "run", "runs")),
    }
}

/// The name of the whole job, of which `name` may be one part: `crate (ubuntu-latest, 1/3)` is a part of `crate (ubuntu-latest)`.
fn whole(name: &str) -> String {
    let Some((head, inner)) = name.strip_suffix(')').and_then(|n| n.rsplit_once('(')) else {
        return name.into();
    };
    let number = |n: &str| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
    let part = |item: &&str| {
        let last = item.rsplit(' ').next().unwrap_or(item);
        last.split_once('/').is_some_and(|(n, of)| number(n) && number(of))
    };
    let rest: Vec<&str> = inner.split(", ").filter(|item| !part(item)).collect();
    match rest.is_empty() {
        true => head.trim_end().into(),
        false => format!("{head}({})", rest.join(", ")),
    }
}

#[cfg(test)]
#[path = "before_tests.rs"]
mod tests;
