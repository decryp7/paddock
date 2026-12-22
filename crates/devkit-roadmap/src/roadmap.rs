//! All entries together: finding, counting and judging them.

use crate::entry::{Entry, Kind, State};
use crate::settings::Settings;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// The most characters a note may have; longer text goes into the notes folder.
pub const NOTE_MAX: usize = 500;

/// Why a change was not made, and what to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// Why.
    pub why: String,
    /// What to do.
    pub next: String,
}

impl Refusal {
    pub(crate) fn new(why: impl Into<String>, next: impl Into<String>) -> Refusal {
        Refusal {
            why: why.into(),
            next: next.into(),
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}. {}", self.why, self.next)
    }
}

/// A rule an entry breaks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Fault {
    pub id: u32,
    pub why: String,
    pub next: String,
}

/// The open entries in the order of work, and the finished ones.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Roadmap {
    open: Vec<Entry>,
    finished: Vec<Entry>,
}

impl Roadmap {
    /// The entries of the two files. One whose state belongs into the other file (a hand edit) is taken there.
    pub fn new(open: Vec<Entry>, finished: Vec<Entry>) -> Roadmap {
        let mut map = Roadmap { open, finished };
        map.sort_out();
        map
    }

    /// Every entry stands in the list its state belongs to; one that changes lists goes to the end.
    pub(crate) fn sort_out(&mut self) {
        let ended: Vec<Entry> = self.open.extract_if(.., |e| e.state.finished()).collect();
        let reopened: Vec<Entry> = self
            .finished
            .extract_if(.., |e| !e.state.finished())
            .collect();
        self.finished.extend(ended);
        self.open.extend(reopened);
    }

    /// The open entries, in the order of work.
    pub fn open(&self) -> &[Entry] {
        &self.open
    }

    /// The finished entries, the newest last.
    pub fn finished(&self) -> &[Entry] {
        &self.finished
    }

    /// Every entry.
    pub fn all(&self) -> impl Iterator<Item = &Entry> {
        self.open.iter().chain(&self.finished)
    }

    /// The entry `id`.
    pub fn get(&self, id: u32) -> Option<&Entry> {
        self.all().find(|e| e.id == id)
    }

    /// The entry `id`, or the refusal that it does not exist.
    pub(crate) fn wanted(&self, id: u32) -> Result<&Entry, Refusal> {
        self.get(id).ok_or_else(|| no_entry(id))
    }

    pub(crate) fn wanted_mut(&mut self, id: u32) -> Result<&mut Entry, Refusal> {
        self.open
            .iter_mut()
            .chain(&mut self.finished)
            .find(|e| e.id == id)
            .ok_or_else(|| no_entry(id))
    }

    pub(crate) fn open_mut(&mut self) -> &mut Vec<Entry> {
        &mut self.open
    }

    /// The number the next new entry gets: numbers are never used twice.
    pub fn next_id(&self) -> u32 {
        self.all()
            .map(|e| e.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1)
    }

    /// The entry that `branch` belongs to: an active one before one that waits. `None` when no unfinished entry names it.
    ///
    /// # Errors
    ///
    /// Several entries that wait name it, so someone must say which one is meant.
    pub fn by_branch(&self, branch: &str) -> Result<Option<u32>, Refusal> {
        let named: Vec<&Entry> = self
            .open
            .iter()
            .filter(|e| !e.state.finished() && e.branch.iter().any(|b| b == branch))
            .collect();
        let active: Vec<&&Entry> = named.iter().filter(|e| e.state.active()).collect();
        match (active.as_slice(), named.as_slice()) {
            ([one], _) | ([], [one]) => Ok(Some(one.id)),
            (_, []) => Ok(None),
            (_, several) => Err(Refusal::new(
                format!("entries {} all name {branch}", numbers(several)),
                "Start the one you mean by its number, or take the branch out of the others.",
            )),
        }
    }

    /// The entries that serve `id`.
    pub fn serving(&self, id: u32) -> impl Iterator<Item = &Entry> {
        self.all().filter(move |e| e.serves.contains(&id))
    }

    /// The entries `id` needs that are not finished.
    pub fn waits_for(&self, entry: &Entry) -> Vec<u32> {
        entry
            .needs
            .iter()
            .copied()
            .filter(|n| self.get(*n).is_some_and(|e| !e.state.finished()))
            .collect()
    }

    /// The decisions whose whole work is finished while they are not: a person judges them.
    pub fn to_judge(&self) -> Vec<&Entry> {
        self.open
            .iter()
            .filter(|e| e.kind == Kind::Decision && e.state != State::Parked)
            .filter(|e| {
                let mut work = self.serving(e.id).peekable();
                work.peek().is_some() && work.all(|w| w.state.finished())
            })
            .collect()
    }

    /// The entries that take a place in `state`: with a branch and without a reason to pass the limit.
    pub fn holding(&self, state: State) -> Vec<&Entry> {
        self.open
            .iter()
            .filter(|e| e.state == state && counts(e))
            .collect()
    }

    /// The rules every entry must keep, over the whole roadmap: what breaks one, in the order of the files.
    pub(crate) fn check(&self, settings: &Settings) -> Vec<Fault> {
        let mut faults = Vec::new();
        let mut seen = BTreeSet::new();
        let ids: BTreeSet<u32> = self.all().map(|e| e.id).collect();
        let mut urgent: Option<u32> = None;
        for e in self.all() {
            let mut fault = |why: String, next: &str| {
                faults.push(Fault {
                    id: e.id,
                    why,
                    next: next.into(),
                });
            };
            if e.id == 0 {
                fault(
                    "0 is no number for an entry".into(),
                    "Give it a free number.",
                );
            }
            if !seen.insert(e.id) {
                fault(
                    format!("the number {} is there twice", e.id),
                    "Give one of them a free number; if a write was interrupted, take back both files with git.",
                );
            }
            if e.title.trim().is_empty() || e.title.contains('\n') {
                fault(
                    "its title is not one line of text".into(),
                    "Write the title on one line.",
                );
            }
            for tag in e.tags.iter().filter(|t| !settings.tags.contains(t)) {
                fault(
                    format!("the tag `{tag}` is unknown"),
                    "Add it to `tags` in settings.toml, or use one that is there.",
                );
            }
            for (key, links) in [("serves", &e.serves), ("needs", &e.needs)] {
                for link in links {
                    if *link == e.id {
                        fault(format!("its `{key}` names itself"), "Take the number out.");
                    } else if !ids.contains(link) {
                        fault(
                            format!("its `{key}` names {link}, which does not exist"),
                            "Correct the number, or add that entry first.",
                        );
                    }
                }
            }
            if e.kind == Kind::Decision && blank(e.source.as_ref()) {
                fault(
                    "a decision without its `source`".into(),
                    "Write whose words they are and when.",
                );
            }
            if e.note
                .as_ref()
                .is_some_and(|n| n.chars().count() > NOTE_MAX)
            {
                fault(
                    format!("its note is over {NOTE_MAX} characters"),
                    "Keep the next step in the note and put the rest into its file in the notes folder.",
                );
            }
            if e.hours.is_some_and(|h| !h.is_finite() || h < 0.0) {
                fault(
                    "its `hours` is no length of work".into(),
                    "Write a number from 0 up.",
                );
            }
            if e.state == State::Landing && e.cleared.is_none() {
                fault(
                    "it is in landing without a cleared commit".into(),
                    "Set its state back to `review` and use the command `cleared`.",
                );
            }
            if e.cleared.as_ref().is_some_and(|c| !is_commit(&c.head)) {
                fault(
                    "its cleared `head` is no commit".into(),
                    "Write 7 to 64 hex digits.",
                );
            }
            if e.ready && e.state != State::Building {
                fault(
                    "`ready` belongs to an entry in building".into(),
                    "Take it out.",
                );
            }
            if e.urgent.is_some() && e.state.active() {
                match urgent {
                    Some(other) => fault(
                        format!("{other} is urgent already, and there is one urgent entry in all"),
                        "Take `urgent` out of one of them.",
                    ),
                    None => urgent = Some(e.id),
                }
            }
        }
        if let Some(circle) = self.circle() {
            faults.push(Fault {
                id: circle[0],
                why: format!("`needs` goes in a circle: {}", arrows(&circle)),
                next: "Take out the one that is wrong.".into(),
            });
        }
        faults
    }

    /// One circle in `needs`, first and last the same, when there is one.
    fn circle(&self) -> Option<Vec<u32>> {
        let needs: BTreeMap<u32, &[u32]> = self.all().map(|e| (e.id, e.needs.as_slice())).collect();
        let mut cleared: BTreeSet<u32> = BTreeSet::new();
        for start in needs.keys() {
            // The path from `start`, each step with the links of it that are still to be followed. No recursion: a file can be deep.
            let mut path: Vec<(u32, &[u32])> = vec![(*start, needs[start])];
            while let Some((id, left)) = path.last_mut() {
                let Some((next, rest)) = left.split_first() else {
                    cleared.insert(*id);
                    path.pop();
                    continue;
                };
                *left = rest;
                if let Some(from) = path.iter().position(|(id, _)| id == next) {
                    let mut circle: Vec<u32> = path[from..].iter().map(|(id, _)| *id).collect();
                    circle.push(*next);
                    return Some(circle);
                }
                if let Some(links) = needs.get(next).filter(|_| !cleared.contains(next)) {
                    path.push((*next, links));
                }
            }
        }
        None
    }
}

/// Whether an entry in building or review takes a place there.
pub(crate) fn counts(e: &Entry) -> bool {
    !e.branch.is_empty() && e.urgent.is_none()
}

pub(crate) fn is_commit(head: &str) -> bool {
    (7..=64).contains(&head.len()) && head.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(crate) fn numbers(entries: &[&Entry]) -> String {
    let ids: Vec<String> = entries.iter().map(|e| e.id.to_string()).collect();
    ids.join(", ")
}

fn arrows(ids: &[u32]) -> String {
    let ids: Vec<String> = ids.iter().map(u32::to_string).collect();
    ids.join(" -> ")
}

pub(crate) fn blank(text: Option<&String>) -> bool {
    text.is_none_or(|t| t.trim().is_empty())
}

fn no_entry(id: u32) -> Refusal {
    Refusal::new(
        format!("There is no entry {id}"),
        "Look at the overview for its number.",
    )
}
