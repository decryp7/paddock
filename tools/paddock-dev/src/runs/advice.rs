//! What would have made a run shorter, and what it did more than once: only what the facts of this run carry, each with the time it could have
//! saved or why that is not known. Pure.
//!
//! Two things are looked at: work that jobs did or waited for and that could have been there before the run began, and waits for a place on a
//! machine that had room for one more job. What it saves is worked out by playing the run again without it ([`schedule::what_if`]), never by
//! adding up the times of the jobs: only what shortens the way to the end counts.

use super::model::Micros;
use super::programs::JobPrograms;
use super::report::{Curve, JobAt, Share};
use super::reused;
use super::schedule::{self, Change, Waits, what_if};
use crate::shown::{Known, Shown, length};
use paddock_cli::outcome::Measured;
use std::collections::{BTreeMap, BTreeSet};

/// Less than this is no advice.
const LEAST: Micros = 60_000_000;
/// A machine whose processors were busier than this, in hundredths, had no room for one more job.
const ROOM: u64 = 75;

/// What the run says of its own speed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Advice {
    /// What would have made it shorter, the most first; `None` for a run that did not pass: it is to become green first.
    pub faster: Option<Known<Vec<Tip>>>,
    /// The logs that were looked at for it.
    pub logs: Share,
    /// The work that it did more than once with the same input, the most expensive first.
    pub again: Vec<Again>,
    /// The records that were compared for it.
    pub records: Share,
}

/// Something that would have made the run shorter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tip {
    /// What.
    pub what: What,
    /// The jobs that it is about.
    pub jobs: Vec<JobAt>,
    /// How much earlier the run would have ended.
    pub saves: Known<Saving>,
}

/// What would have made it shorter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum What {
    /// Had this work been over before the run began, in the words of the log: `building ...`. That it could have been is not said: nobody can
    /// build beforehand what this commit itself changed.
    Before(Shown),
    /// Had this machine, which had room, taken one more job at a time.
    Place(Shown),
    /// The same of a machine of which nobody knows whether it had room all that time.
    PlaceNotKnown(Shown),
}

/// How much, at least and at most.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Saving {
    /// At least.
    pub least: Micros,
    /// At most.
    pub most: Micros,
}

/// Work that was done more than once with the same input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Again {
    /// What it was.
    pub what: Shown,
    /// Who did it, each as often as it did.
    pub jobs: Vec<Shown>,
    /// What all but the longest took.
    pub cost: Known<Micros>,
}

/// A job did this work, or waited for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Spent {
    /// The job.
    pub job: usize,
    /// The work, in the words of the log.
    pub what: String,
    /// How long.
    pub took: Micros,
    /// The log says when it was over; else it took at most so long.
    pub said: bool,
}

/// A job of the chain waited for a place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct NoPlace {
    /// The job.
    pub job: usize,
    /// Whether the machine had room for one more job in all that time.
    pub room: Known<bool>,
}

/// What would have made `run` shorter. `jobs` are its jobs by their places, then the others around it.
///
/// # Errors
///
/// Nothing was found, and the run played again is so far from the real one that this says nothing: it waited for something that no job shows.
pub(super) fn faster(
    jobs: &[schedule::Job],
    run: u64,
    spent: &[Spent],
    places: &[NoPlace],
    show: impl Fn(&str) -> Shown,
) -> Known<Vec<Tip>> {
    let slots = schedule::seen_at_once(jobs);
    let end = |slots: &BTreeMap<String, usize>, change: &Change, waits| what_if(jobs, slots, change, waits).run_end(jobs, run);
    let real = schedule::of_run(jobs, run).map(|i| jobs[i].end).max();
    let (Some(real), Some(replayed)) = (real, end(&slots, &Change::default(), Waits::Replayed)) else {
        return Err("its jobs can't be played again".into());
    };
    // A run that is played again without a change does not end as the real one did. Less than that is nothing that playing could tell.
    let off = (real - replayed).abs();
    let far = || format!("worked out again, this run ends {} from its real end", length(off));
    let tip = |what, jobs, saving: Saving| {
        let saves = if off < saving.most {
            Ok(saving)
        } else {
            Err(show(&format!("{}, and this would save no more than that", far())))
        };
        (saving.most >= LEAST).then_some((saving.most, Tip { what, jobs, saves }))
    };
    let mut tips = Vec::new();
    let works: BTreeSet<&str> = spent.iter().map(|s| s.what.as_str()).collect();
    for what in works {
        let of = || spent.iter().filter(|s| s.what == what);
        let mut shorter: BTreeMap<usize, Micros> = BTreeMap::new();
        for s in of() {
            *shorter.entry(s.job).or_default() += s.took;
        }
        let about = shorter.keys().map(|i| JobAt(*i)).collect();
        let change = Change {
            shorter,
            ..Change::default()
        };
        let saved = |waits, real: Micros| end(&slots, &change, waits).map_or(0, |with| (real - with).max(0));
        let (a, b) = (saved(Waits::AsSeen, real), saved(Waits::Replayed, replayed));
        let least = if of().all(|s| s.said) { a.min(b) } else { 0 };
        tips.extend(tip(What::Before(show(what)), about, Saving { least, most: a.max(b) }));
    }
    let machines: BTreeSet<&str> = places.iter().map(|p| jobs[p.job].pool.as_str()).collect();
    for machine in machines {
        let of = || places.iter().filter(|p| jobs[p.job].pool == machine);
        if of().any(|p| p.room == Ok(false)) {
            continue;
        }
        let mut one_more = slots.clone();
        *one_more.entry(machine.to_string()).or_default() += 1;
        let most = end(&one_more, &Change::default(), Waits::Replayed).map_or(0, |with| (replayed - with).max(0));
        // One more job at a time makes the others slower, and by how much nobody can say.
        let unread = of().find_map(|p| p.room.as_ref().err());
        let what = if unread.is_some() { What::PlaceNotKnown } else { What::Place }(show(machine));
        let found = tip(what, of().map(|p| JobAt(p.job)).collect(), Saving { least: 0, most });
        tips.extend(found.map(|(most, tip)| {
            let saves = unread.map_or(tip.saves.clone(), |why| Err(why.clone()));
            (most, Tip { saves, ..tip })
        }));
    }
    if tips.is_empty() && off >= LEAST {
        return Err(show(&far()));
    }
    tips.sort_by_key(|(most, _)| std::cmp::Reverse(*most));
    Ok(tips.into_iter().map(|(_, tip)| tip).collect())
}

/// Whether a machine had room for one more job at each moment from `from` to `to`, by its curve. One moment without room is enough for a no.
pub(super) fn had_room(curve: &Curve, from: Micros, to: Micros) -> Known<bool> {
    let all = curve.all.clone()?.max(1);
    let begins = (0..).map(|n| curve.from + n * curve.every);
    let then = curve.busy.iter().zip(begins).filter(|(_, at)| *at < to && at + curve.every > from);
    let then: Vec<Option<u64>> = then.map(|(busy, _)| *busy).collect();
    if then.iter().flatten().any(|busy| busy * 100 / all > ROOM) {
        return Ok(false);
    }
    if then.is_empty() || then.contains(&None) {
        return Err("nobody looked the whole time".into());
    }
    Ok(true)
}

/// The work that was done more than once with the same input, from the records of the jobs.
pub(super) fn again(records: &[(&str, &JobPrograms)], show: impl Fn(&str) -> Shown) -> Vec<Again> {
    let one = |a: reused::Again| Again {
        what: show(&a.what),
        jobs: a.jobs.iter().map(|j| show(j)).collect(),
        cost: match a.ms {
            Some(Measured::Value(ms)) => Ok(Micros::try_from(ms).unwrap_or(Micros::MAX / 1000) * 1000),
            Some(Measured::Not(why)) => Err(show(why.as_str())),
            None => Err("no tool says how long one result took".into()),
        },
    };
    reused::again(records).into_iter().map(one).collect()
}

impl Saving {
    /// In words that go on from "it would have ended".
    pub fn words(&self) -> String {
        match self {
            s if s.least < LEAST => format!("up to {} earlier", length(s.most)),
            s if length(s.least) == length(s.most) => format!("about {} earlier", length(s.most)),
            s => format!("{} to {} earlier", length(s.least), length(s.most)),
        }
    }
}

#[cfg(test)]
#[path = "advice_tests.rs"]
mod tests;
