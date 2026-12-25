//! Which red runs are still open: pure, from the runs alone. Every red run is either open or folded with its reason, so none disappears.

use super::facts::{Part, Run, RunState};
use crate::ci_runs::role::Role;
use std::collections::BTreeMap;

/// The most open runs whose errors are read; the others are listed without them.
pub const MOST_READ: usize = 20;

/// The red runs, each list with the newest first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RedRuns<'a> {
    /// Those that somebody still has to look at.
    pub open: Vec<OpenRun<'a>>,
    /// The others, each with the reason.
    pub folded: Vec<(&'a Run, Folded)>,
}

impl<'a> RedRuns<'a> {
    /// The open runs whose errors are read.
    pub fn to_read(&self) -> impl Iterator<Item = &'a Run> {
        self.open.iter().take(MOST_READ).map(|o| o.run)
    }
}

/// A red run that is still open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenRun<'a> {
    /// The run. When its [`Run::on_main`] is not known, the page says so: it might have been folded.
    pub run: &'a Run,
    /// A newer run did only the failed jobs again and is green: the full run is missing.
    pub again: Option<Again>,
}

/// A green run of only the failed jobs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Again {
    /// The green run.
    pub green: u64,
    /// The run whose failed jobs it did.
    pub of: u64,
}

/// Why a red run is not open any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Folded {
    /// A newer full run of the same workflow and branch is green.
    Green(u64),
    /// A newer run of the same workflow and branch is red: that one is judged in its place.
    Red(u64),
    /// Only a newer run of named tests or jobs is green. Whether they are the ones that failed is not known.
    SomeGreen(u64),
    /// Its branch is only for a measurement.
    Measurement,
    /// It is the trial of an installer (rule 54).
    InstallerTrial,
    /// It ran on a branch, and its commit is on main now.
    OnMain,
}

/// Sorts the red ones of `runs`. The runs are taken in groups of one workflow, one branch and "by the schedule or not". Only a run that ended
/// and measured something answers for its group: one that is going, was cancelled or was left out does not.
pub fn open_errors(runs: &[Run]) -> RedRuns<'_> {
    let mut groups: BTreeMap<(&str, &str, bool), Vec<&Run>> = BTreeMap::new();
    for r in runs.iter().filter(|r| is_red(r) || r.state == RunState::Green) {
        groups
            .entry((r.workflow.as_str(), r.branch.as_str(), r.scheduled))
            .or_default()
            .push(r);
    }
    let mut out = RedRuns::default();
    for mut group in groups.into_values() {
        group.sort_by_key(|r| std::cmp::Reverse((r.made, r.id)));
        let Some(first) = group.iter().position(|r| is_red(r)) else {
            continue;
        };
        let (greens, rest) = group.split_at(first);
        let newest = rest[0];
        match judge(newest, greens) {
            Ok(again) => out.open.push(OpenRun { run: newest, again }),
            Err(why) => out.folded.push((newest, why)),
        }
        for (i, r) in rest.iter().enumerate().skip(1).filter(|(_, r)| is_red(r)) {
            out.folded.push((r, followed(&rest[..i], newest)));
        }
    }
    out.open.sort_by_key(|o| std::cmp::Reverse((o.run.made, o.run.id)));
    out.folded.sort_by_key(|(r, _)| std::cmp::Reverse((r.made, r.id)));
    out
}

/// Whether a run counts as red: a word that nobody knows is no green.
pub fn is_red(r: &Run) -> bool {
    matches!(r.state, RunState::Red | RunState::Unknown(_))
}

/// Why `r`, the newest red run of its group, is not open, or that it is. `greens` are the runs after it, the newest first.
fn judge(r: &Run, greens: &[&Run]) -> Result<Option<Again>, Folded> {
    if let Some(full) = greens.iter().find(|g| g.part == Part::Full) {
        return Err(Folded::Green(full.id));
    }
    if r.measurement {
        return Err(Folded::Measurement);
    }
    if r.role == Role::Rule54 {
        return Err(Folded::InstallerTrial);
    }
    // A run of main itself, of the schedule or of a tag is about a commit that was on main already: that excuses nothing.
    let of_a_branch = !r.scheduled && !matches!(r.role, Role::Main | Role::Scheduled) && !r.branch.as_str().is_empty();
    if of_a_branch && r.on_main == Ok(true) {
        return Err(Folded::OnMain);
    }
    let again = greens.iter().find_map(|g| match g.part {
        Part::Since(of) => Some(Again { green: g.id, of }),
        _ => None,
    });
    match (again, greens.first()) {
        (None, Some(some)) => Err(Folded::SomeGreen(some.id)),
        _ => Ok(again),
    }
}

/// What followed an older red run: a full green one, when there is one, else the newest red one of the group.
fn followed(after: &[&Run], newest: &Run) -> Folded {
    after
        .iter()
        .find(|g| g.state == RunState::Green && g.part == Part::Full)
        .map_or(Folded::Red(newest.id), |g| Folded::Green(g.id))
}

#[cfg(test)]
#[path = "open_tests.rs"]
mod tests;
