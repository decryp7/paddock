// ci-runs-reader: reads the pages of earlier runs; it gives no pass/fail verdict on a commit
//! Whether the tests of a run that could not check what they are for could do it before: some never can on our machines, and only a change is
//! news.
//!
//! What could not look in an earlier run stands in that run's own [`report_file`], each test with its reason and with the places in which that
//! run did it. A test that could look everywhere is not in the file, so one that it does not name could look there, or it did not run there:
//! nobody can tell which.

use super::report::{Before, Places};
use super::report_file::{self, Ran, RanBlind, RanJob};
use crate::ci_runs::client::{Client, RunInfo};
use crate::ci_runs::role::{CI_WORKFLOW, Role, of_run};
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
    /// Why it could not.
    pub why: Shown,
    /// Where the run did it on this system.
    pub places: Places,
    /// A log of the run could not be read, so it may have looked in one more place.
    pub unread: bool,
}

/// An earlier run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Earlier {
    /// Its id on the server.
    pub run: u64,
    /// What its file says; `None` when it has none.
    pub ran: Result<Option<Ran>, String>,
}

/// Whether `r`, an earlier green run of the same workflow file, is the measure for `own`: scheduled runs for a scheduled one, landings for
/// every other of the file that landings run, and for a file without landings the runs of main, whatever started them. A run of a branch is
/// never the measure.
fn measures(own: &RunInfo, r: &RunInfo) -> bool {
    // A nightly run is one of main, so its role does not say that it was scheduled.
    let scheduled = |r: &RunInfo| r.event == "schedule";
    if scheduled(own) {
        scheduled(r)
    } else if own.workflow() == CI_WORKFLOW {
        of_run(r) == Role::Landing
    } else {
        of_run(r) == Role::Main
    }
}

/// The earlier runs that are the measure for `own`, the newest first, until each test of `of` has its answer.
pub fn read(c: &mut Client<'_>, own: &RunInfo, of: &[Asked]) -> Result<Vec<Earlier>, String> {
    let mut seen = Vec::new();
    if of.is_empty() {
        return Ok(seen);
    }
    let runs = c.green_before(own.workflow(), own.id, AMONG)?;
    // per-item: most often the first one tells, and the server has no request for the files of several runs
    for run in runs.iter().filter(|r| measures(own, r)).take(BACK) {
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

/// What the newest run says that says something; `None` when none does. A run without a page and one without the job are passed over; a page
/// that can't be read is not, for it may be the one that knows better.
fn told(test: &Asked, seen: &[Earlier]) -> Option<Result<Before, String>> {
    seen.iter().find_map(|e| {
        let run = e.run;
        let ran = match &e.ran {
            Ok(ran) => ran.as_ref()?,
            Err(why) => return Some(Err(format!("the page of run {run} can't be read: {why}"))),
        };
        let own = |j: &&RanJob| whole(j.name.as_str()) == whole(test.job.as_str());
        // A test can move to another job. On another system it is another matter: there it may have looked.
        let near = ran
            .jobs
            .iter()
            .filter(|j| one_system((&j.name, &j.labels), (&test.job, &test.labels)));
        let named: Vec<&RanBlind> = near.flat_map(|j| &j.blind).filter(|t| t.test == test.test).collect();
        let Some(looked) = named.iter().map(|t| t.places.looked).max() else {
            ran.jobs.iter().find(own)?;
            let unsure = !ran.every_log || ran.jobs.iter().filter(own).any(|j| j.maybe_more);
            return Some(if unsure {
                Err(format!("run {run} does not know of all its tests whether they could"))
            } else {
                Ok(Before::NotNamed(run))
            });
        };
        // The place where it looked may be in the log that is missing.
        if !ran.every_log {
            return Some(Err(format!("run {run} could not read all its logs")));
        }
        let there = Places {
            looked,
            blind: named.len(),
        };
        Some(if there.looked > test.places.looked && test.unread {
            Err(format!("it looked in more places in run {run}, and a log of this run is missing"))
        } else if there.looked > test.places.looked || there.blind < test.places.blind {
            Ok(Before::Better((run, there)))
        } else if named.iter().any(|t| same_reason(&t.why, &test.why)) {
            Ok(Before::Also(run))
        } else {
            Ok(Before::OtherReason((run, named[0].why.clone())))
        })
    })
}

/// Two reasons that differ only in their numbers are one.
fn same_reason(a: &Shown, b: &Shown) -> bool {
    let words = |t: &Shown| t.as_str().chars().filter(|c| !c.is_ascii_digit()).collect::<String>();
    words(a) == words(b)
}

/// Whether two jobs, each by its name and what it asks of its machine, run on the same system.
pub fn one_system(a: (&Shown, &[Shown]), b: (&Shown, &[Shown])) -> bool {
    whole(a.0.as_str()) == whole(b.0.as_str()) || (!a.1.is_empty() && a.1 == b.1)
}

/// Why no run tells.
fn nobody(seen: &[Earlier]) -> String {
    // A page that can't be read has told its reason already
    match seen.iter().map(|e| e.ran.iter().flatten().count()).sum() {
        // says-none: the server's list of green runs was read
        _ if seen.is_empty() => "no earlier run that it can be compared with has passed".into(),
        // says-none: the server was asked for the file of each of them
        0 => "no earlier run has a page yet".into(),
        // says-none: the jobs of each of them were read
        1 => "its job did not run in the last run with a page".into(),
        // says-none: the same
        n => format!("its job did not run in the last {} with a page", count(n, "run", "runs")),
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
