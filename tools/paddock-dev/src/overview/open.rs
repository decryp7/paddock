//! Which red runs are still open: pure, from the runs and the landings alone. Every red run is either open or folded with its reason, so none
//! disappears.
//!
//! One question decides: did a later run for the same thing run the same job, and was it green? What is not known never settles anything.

use super::facts::{Job, Landing, LandingEnd, Landings, Part, Place, Run, RunState};
use crate::runs::model::Micros;
use crate::shown::Known;
use paddock_run::safe::Safe;
use std::cmp::Reverse;
use std::collections::BTreeSet;

/// The most open runs whose errors are read; the others are listed without them.
pub const MOST_READ: usize = 20;
/// The workflow whose complete green run a landing needs.
const COMPLETE: &str = "ci.yml";
/// The workflow that runs some named tests. Its job names say nothing of the tests.
const SOME_TESTS: &str = "run-test.yml";

/// The red runs and the cancelled ones, each list with the newest first; the open ones of single tests stand behind the other open ones.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RedRuns<'a> {
    /// Those that somebody still has to look at.
    pub open: Vec<OpenRun<'a>>,
    /// The other red ones, each with the reason.
    pub folded: Vec<(&'a Run, Folded)>,
    /// The runs that were cancelled and have no red job.
    pub cancelled: Vec<&'a Run>,
}

impl<'a> RedRuns<'a> {
    /// The open runs, and behind them the open ones of single tests.
    pub fn groups(&self) -> (&[OpenRun<'a>], &[OpenRun<'a>]) {
        self.open.split_at(self.open.partition_point(|o| !of_single_tests(o.run)))
    }

    /// The open runs whose errors are read.
    pub fn to_read(&self) -> impl Iterator<Item = &'a Run> {
        self.open.iter().take(MOST_READ).map(|o| o.run)
    }
}

/// A red run that is still open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRun<'a> {
    /// The run.
    pub run: &'a Run,
    /// Its red jobs that no later run settled. Empty when its jobs are not known or the server lists no red one.
    pub left: Vec<&'a Safe>,
    /// Those of them that no later run had, as far as the server says: neither green nor red.
    pub not_again: Vec<&'a Safe>,
    /// Its red jobs that were green later, each with the run.
    pub green: Vec<(&'a Safe, u64)>,
    /// What is not known and might settle it.
    pub doubts: Vec<Doubt<'a>>,
}

/// Something that is not known and might settle a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Doubt<'a> {
    /// What it is about.
    pub about: About,
    /// Why it is not known.
    pub why: &'a Safe,
}

/// What a [`Doubt`] is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum About {
    /// The jobs of the red run itself.
    ItsJobs,
    /// This later run.
    Later(u64),
    /// Whether its branch landed.
    TheLanding,
}

/// Why a red run is not open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Folded {
    /// Each of its red jobs was green in one of these later runs for the same thing.
    Green(BTreeSet<u64>),
    /// It ran only some tests, and this later run of its branch was complete and green.
    Complete(u64),
    /// It ran only some tests, and its branch landed then, which needs a complete green run.
    Landed(Micros),
    /// Every red job of it that is left is red in this newer run for the same thing too, and that one is open.
    Again(u64),
    /// Its branch is only for a measurement and never lands.
    Measurement,
}

/// Sorts the red ones of `runs`.
pub fn open_errors<'a>(runs: &'a [Run], landings: &'a Known<Landings>) -> RedRuns<'a> {
    let runs = ended(runs);
    let mut out = RedRuns::default();
    for (i, r) in runs.iter().enumerate() {
        match counts(r) {
            Counts::Not => {}
            Counts::Cancelled => out.cancelled.push(r),
            Counts::Red => match judge(r, &runs[..i], landings, &out.open) {
                Ok(open) => out.open.push(open),
                Err(why) => out.folded.push((r, why)),
            },
        }
    }
    // Nothing tells what they tested, so hardly one of them is ever settled: they must not hide the others or take their place in what is read.
    out.open.sort_by_key(|o| of_single_tests(o.run));
    out
}

fn of_single_tests(r: &Run) -> bool {
    r.workflow.as_str() == SOME_TESTS
}

/// The runs of which it decides something whether they were complete: `open_errors` asks it of no other.
pub fn needs_complete(runs: &[Run], landings: &Known<Landings>) -> BTreeSet<u64> {
    let all = ended(runs);
    let open = open_errors(runs, landings).open;
    let some = open.iter().map(|o| o.run).filter(|r| of_single_tests(r));
    some.filter_map(|r| newest_full_green(r, all.iter().copied().take_while(|l| l.id != r.id)))
        .map(|l| l.id)
        .collect()
}

/// The branch that a run is about.
pub fn branch(place: &Place) -> Option<&Safe> {
    match place {
        Place::Branch(b) | Place::Trial(b) => Some(b),
        Place::Tag(_) | Place::NotKnown(_) => None,
    }
}

/// The runs that are over, the newest first.
fn ended(runs: &[Run]) -> Vec<&Run> {
    let mut runs: Vec<&Run> = runs.iter().filter(|r| r.state != RunState::Going).collect();
    runs.sort_by_key(|r| Reverse((r.made, r.id)));
    runs
}

/// What a run counts as.
enum Counts {
    /// It is red. A word that nobody knows is no green, and a cancelled run is red when a job of it is, or when its jobs are not known.
    Red,
    Cancelled,
    /// It is green, or everything in it was left out.
    Not,
}

fn counts(r: &Run) -> Counts {
    match (&r.state, &r.jobs) {
        (RunState::Cancelled, Ok(jobs)) if jobs.iter().all(|j| j.red == 0) => Counts::Cancelled,
        (RunState::Red | RunState::Unknown(_) | RunState::Cancelled, _) => Counts::Red,
        (RunState::Going | RunState::Green | RunState::Skipped, _) => Counts::Not,
    }
}

/// Why `r` is folded, or how it is open. `later` are the runs after it; `open` are the ones of them that are open.
fn judge<'a>(r: &'a Run, later: &[&'a Run], landings: &'a Known<Landings>, open: &[OpenRun<'a>]) -> Result<OpenRun<'a>, Folded> {
    if r.measurement {
        return Err(Folded::Measurement);
    }
    let mut out = OpenRun {
        run: r,
        left: Vec::new(),
        not_again: Vec::new(),
        green: Vec::new(),
        doubts: Vec::new(),
    };
    match &r.jobs {
        Ok(jobs) => by_job(jobs, later, &mut out)?,
        Err(why) => out.doubts.push(Doubt {
            about: About::ItsJobs,
            why,
        }),
    }
    if of_single_tests(r) {
        by_branch(later, landings, &mut out)?;
    }
    let again = |o: &&OpenRun<'_>| settles(o.run, r) == Settles::Yes && out.left.iter().all(|name| o.left.contains(name));
    match open.iter().find(again) {
        Some(o) if !out.left.is_empty() => Err(Folded::Again(o.run.id)),
        _ => Ok(out),
    }
}

/// Looks for each red job in the later runs, the oldest first: the first green one settles it.
fn by_job<'a>(jobs: &'a [Job], later: &[&'a Run], out: &mut OpenRun<'a>) -> Result<(), Folded> {
    let r = out.run;
    let later: Vec<(&Run, Settles<'a>)> = later.iter().rev().map(|l| (*l, settles(l, r))).collect();
    let was_green = |l: &Run, jobs: &[Job], red: &Job| {
        // A round of only the failed jobs leaves out the green ones of the name; any other run has to have them all.
        let all = if l.part == Part::Since(r.id) {
            red.red
        } else {
            red.red + red.green
        };
        jobs.iter().any(|j| j.name == red.name && j.red == 0 && j.green >= all)
    };
    let mut left = Vec::new();
    for red in jobs.iter().filter(|j| j.red > 0) {
        let has_it_green =
            |(l, same): &&(&Run, Settles<'_>)| *same == Settles::Yes && l.jobs.as_ref().is_ok_and(|jobs| was_green(l, jobs, red));
        match later.iter().find(has_it_green) {
            Some((l, _)) => out.green.push((&red.name, l.id)),
            None => left.push(red),
        }
    }
    if left.is_empty() && !out.green.is_empty() {
        return Err(Folded::Green(out.green.iter().map(|(_, id)| *id).collect()));
    }
    let had = |l: &Run, red: &Job| l.jobs.as_ref().map_or(true, |jobs| jobs.iter().any(|j| j.name == red.name));
    let never = left
        .iter()
        .filter(|red| !later.iter().any(|(l, same)| *same != Settles::No && had(l, red)));
    out.not_again = never.map(|red| &red.name).collect();
    for (l, same) in later {
        let might = l.jobs.as_ref().map(|jobs| left.iter().any(|red| was_green(l, jobs, red)));
        let why = match (same, might) {
            (Settles::No, _) | (_, Ok(false)) | (Settles::Yes, Ok(true)) => continue,
            (Settles::NotKnown(why), _) | (Settles::Yes, Err(why)) => why,
        };
        out.doubts.push(Doubt {
            about: About::Later(l.id),
            why,
        });
    }
    out.left = left.into_iter().map(|j| &j.name).collect();
    Ok(())
}

/// A run of some tests is also settled by a complete green run of its branch, or by a landing of the branch after it, which needs one.
///
/// Known limit: neither has to run the tests of an app that it doesn't switch on, and nothing here shows that the red run was of such a test.
fn by_branch<'a>(later: &[&'a Run], landings: &'a Known<Landings>, out: &mut OpenRun<'a>) -> Result<(), Folded> {
    let r = out.run;
    // A name can be used again: only a landing after the run is one of its branch.
    let landed = |l: &&Landing| l.end == LandingEnd::Landed && l.at > r.made && branch(&r.place) == Some(&l.branch);
    match landings.as_ref().map(|all| all.ended.iter().filter(landed).map(|l| l.at).min()) {
        Ok(Some(at)) => return Err(Folded::Landed(at)),
        Ok(None) => {}
        Err(why) => out.doubts.push(Doubt {
            about: About::TheLanding,
            why,
        }),
    }
    if let Some(l) = newest_full_green(r, later.iter().copied()) {
        match &l.complete {
            Ok(true) => return Err(Folded::Complete(l.id)),
            Ok(false) => {}
            Err(why) => out.doubts.push(Doubt {
                about: About::Later(l.id),
                why,
            }),
        }
    }
    Ok(())
}

/// The first of `later` that is green and was asked to run everything for the branch of `r`.
fn newest_full_green<'a>(r: &Run, mut later: impl Iterator<Item = &'a Run>) -> Option<&'a Run> {
    let of = branch(&r.place)?;
    later.find(|l| {
        let place = l.place == r.place || matches!(&l.place, Place::Branch(b) if b == of);
        l.workflow.as_str() == COMPLETE && l.state == RunState::Green && l.part == Part::Full && place
    })
}

/// Whether a green job of one run settles the same job of another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Settles<'a> {
    Yes,
    No,
    /// It may; why nobody knows.
    NotKnown(&'a Safe),
}

/// Whether `l` is for the same thing as the red run `r` before it: the same workflow at the same place, and nobody gave either of them an
/// input of its own.
///
/// Of a red run of `ci.yml` the inputs are not asked: those of a trial are never known as a whole. Known limit: one that somebody started
/// with more tests than usual (`os_full`) can be settled by a run whose job of that name ran fewer. The page says so where it matters.
fn settles<'a>(l: &'a Run, r: &'a Run) -> Settles<'a> {
    // The schedule can test more than a push does under the same job names.
    if l.workflow != r.workflow || (r.scheduled && !l.scheduled) {
        return Settles::No;
    }
    let of_ci = l.workflow.as_str() == COMPLETE;
    match (&l.place, &r.place) {
        (Place::NotKnown(why), _) | (_, Place::NotKnown(why)) => return Settles::NotKnown(why),
        (Place::Branch(of), Place::Trial(tried)) if of_ci && of == tried => {}
        (l, r) if l != r => return Settles::No,
        _ => {}
    }
    // A trial that is known to have run a part ran those jobs for the whole change of its branch; how many there were is compared.
    let known_part = of_ci && matches!(l.place, Place::Trial(_)) && l.part != Part::Full;
    match (&l.plain, &r.plain) {
        (Err(why), _) if !known_part => Settles::NotKnown(why),
        (_, Err(why)) if !of_ci => Settles::NotKnown(why),
        _ => Settles::Yes,
    }
}

#[cfg(test)]
#[path = "open_tests.rs"]
mod tests;
