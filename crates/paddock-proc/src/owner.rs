//! Start, hold, watch, end (ER-51, ADR 0112): the one small trait every owner of a started thing implements, and the rule
//! that says which processes of a table belong to one unit of work.
//!
//! - [`Owned`]: what an owner offers once it holds the handles of what it started: [`Owned::wait`] ends at its bound with an
//!   outcome (never blocks for ever, ER-32), [`Owned::result`] reads what ending reported, [`Owned::end`] ends everything through
//!   the held handles. A test's `Reaper`, the job ledger and the slot holder implement it.
//! - [`Unit`]: what an owner knows about its processes, held by identity ([`ProcessId`]: pid plus start time, rule 53): the roots
//!   it started, the descendants it saw, the groups it made by their leader's identity, a marker its children carry in their
//!   environment, folders it made, and when it began.
//! - [`members`]: the rule over one read of the process table ([`Seen`] rows). It signals no process, and asks only for a group's leader
//!   that the table doesn't show.
//!
//! A process is a member only if it started at or after the unit began (except roots and descendants the owner saw itself), runs
//! as this user, and is a root, a recorded descendant, a member of a live group of the unit, a carrier of its marker, or an
//! orphan (or a child of the owner) whose command line names a folder of the unit. Anything else is left alone, whatever its
//! command line says. A group counts only while its leader is the process seen leading it, or while no process holds the leader's
//! pid (a group keeps its id while it has members). "It can't be read who holds it" isn't "nobody".

use crate::own::{Seen, look};
use crate::tree::{Number, number_now};
use crate::{ProcessId, StartTime};
use std::collections::BTreeSet;
use std::time::Duration;

/// How a [`Owned::wait`] ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Waited {
    /// Everything the owner holds has ended.
    Gone,
    /// The bound passed first; something the owner holds still runs.
    Bound,
    /// The owner's cancel ended the wait first (ADR 0119); what it holds may still run until the owner ends it.
    Cancelled,
}

/// What an owner of started things offers (see the module). The owner holds the handles; nothing here finds a process again by
/// name or search.
pub trait Owned {
    /// What ending reports (for a process owner, which processes it had to end).
    type Ended;

    /// Waits until everything held has ended or `bound` passes, whichever is first.
    fn wait(&mut self, bound: Duration) -> Waited;

    /// What [`Owned::end`] reported, or `None` while it has not run.
    fn result(&self) -> Option<&Self::Ended>;

    /// Ends everything held, through the held handles, and reports it. Ending twice reports the first ending again.
    fn end(&mut self) -> &Self::Ended;
}

/// Why a process is a member of a [`Unit`]: the first reason that holds, in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Why {
    /// The owner started it.
    Root,
    /// The owner saw it below a root while it ran.
    Below,
    /// It is in a process group the unit made or saw.
    Group,
    /// Its environment carries the unit's marker.
    Marker,
    /// An orphan, or a child of the owner, whose command line names a folder of the unit.
    Folder,
}

/// One process of a table that belongs to a unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Member {
    /// Its identity.
    pub id: ProcessId,
    /// Why it belongs.
    pub why: Why,
}

/// What an owner knows about the processes of one unit of work (see the module).
#[derive(Debug, Clone)]
pub struct Unit {
    since: StartTime,
    owner: u32,
    roots: Vec<ProcessId>,
    below: BTreeSet<ProcessId>,
    groups: BTreeSet<ProcessId>,
    marker: Option<(String, String)>,
    folders: Vec<String>,
}

impl Unit {
    /// A unit that began at `since` and is held by the process `owner` (the caller itself: alive, so its pid is its identity;
    /// it is never a member).
    pub fn new(since: StartTime, owner: u32) -> Unit {
        Unit {
            since,
            owner,
            roots: Vec::new(),
            below: BTreeSet::new(),
            groups: BTreeSet::new(),
            marker: None,
            folders: Vec::new(),
        }
    }

    /// Records a process the owner started.
    pub fn add_root(&mut self, id: ProcessId) {
        if !self.roots.contains(&id) {
            self.roots.push(id);
        }
    }

    /// Records processes the owner saw below a root.
    pub fn add_below(&mut self, ids: impl IntoIterator<Item = ProcessId>) {
        self.below.extend(ids);
    }

    /// Records a process group by the identity of its leader.
    pub fn add_group(&mut self, leader: ProcessId) {
        self.groups.insert(leader);
    }

    /// Records a folder the unit made; an orphan whose command line names it is a member.
    pub fn add_folder(&mut self, folder: &str) {
        self.folders.push(folder.to_owned());
    }

    /// Sets the `NAME=value` the unit's children carry in their environment.
    pub fn set_marker(&mut self, name: &str, value: &str) {
        self.marker = Some((name.to_owned(), value.to_owned()));
    }

    /// When the unit began: only a process that started at or after it can be a member.
    pub fn since(&self) -> StartTime {
        self.since
    }

    /// The identities of the recorded roots, descendants and groups, for an owner that waits on them.
    pub fn roots(&self) -> &[ProcessId] {
        &self.roots
    }

    /// The recorded descendants.
    pub fn below(&self) -> &BTreeSet<ProcessId> {
        &self.below
    }

    /// The recorded group leaders.
    pub fn groups(&self) -> &BTreeSet<ProcessId> {
        &self.groups
    }

    /// One read of the process table with this unit's marker and folders, the input of [`members`]. `None`: not known,
    /// because the table could not be read.
    pub fn look(&self) -> Option<Vec<Seen>> {
        let names: Vec<&str> = self.folders.iter().map(String::as_str).collect();
        look(
            self.marker.as_ref().map(|(k, v)| (k.as_str(), v.as_str())),
            &names,
        )
    }
}

/// What [`members`] found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    /// The unit's processes, each once, with the first reason that holds.
    pub members: Vec<Member>,
    /// The leaders of groups in which somebody runs, and it isn't known whether the group is still the unit's: who has the leader's number
    /// now can't be read. Nobody is in `members` for being in one of them (rule 53). "Everything has ended" can't be said then.
    pub not_known: Vec<ProcessId>,
}

/// The rows of `table` that belong to `unit`. No process is signalled.
///
/// A table leaves out whoever can't be read, so a leader that isn't in it is asked for again (`number_now`).
pub fn members(table: &[Seen], unit: &Unit) -> Found {
    chosen(table, unit, |leader| number_now(leader).0)
}

/// [`members`] with `number` for whose the number of a leader is that isn't in `table`.
fn chosen(table: &[Seen], unit: &Unit, number: impl Fn(ProcessId) -> Number) -> Found {
    let has_members = |group: u32| table.iter().any(|r| r.group == Some(group));
    let (mut groups, mut not_known) = (BTreeSet::new(), Vec::new());
    for leader in unit.groups.iter().filter(|l| has_members(l.pid())) {
        let whose = match table.iter().find(|r| r.id.pid() == leader.pid()) {
            Some(r) if r.id == *leader => Number::Its,
            Some(_) => Number::Others,
            None => number(*leader),
        };
        match whose {
            Number::Its => {
                groups.insert(leader.pid());
            }
            Number::Others => {}
            Number::NotKnown => not_known.push(*leader),
        }
    }
    let mut out = Vec::new();
    for row in table
        .iter()
        .filter(|r| !r.zombie && r.id.pid() != unit.owner)
    {
        let since = row.id.started() >= unit.since;
        let ours = row.same_user || cfg!(windows);
        let orphan_or_owned = row.parent.is_some_and(|p| p == 1 || p == unit.owner);
        let why = if unit.roots.contains(&row.id) {
            Some(Why::Root)
        } else if unit.below.contains(&row.id) {
            Some(Why::Below)
        } else if !ours || !since {
            None
        } else if row.group.is_some_and(|g| groups.contains(&g)) {
            Some(Why::Group)
        } else if row.carries {
            Some(Why::Marker)
        } else if row.names && orphan_or_owned {
            Some(Why::Folder)
        } else {
            None
        };
        if let Some(why) = why {
            out.push(Member { id: row.id, why });
        }
    }
    Found {
        members: out,
        not_known,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A unit that recorded `leader`'s group, and one of that group, started later by this user.
    fn a_group_without_its_leader(leader: ProcessId) -> (Unit, Seen) {
        let mut unit = Unit::new(StartTime::from_micros(1_000), 42);
        unit.add_group(leader);
        let member = Seen {
            id: ProcessId::new(12, StartTime::from_micros(3_000)),
            parent: Some(500),
            group: Some(leader.pid()),
            same_user: true,
            zombie: false,
            carries: false,
            names: false,
        };
        (unit, member)
    }

    /// Rule 53: the table leaves out who can't be read, so "the leader isn't in it" doesn't say that nobody has its number. In a group
    /// that may be a stranger's nobody is chosen.
    #[test]
    fn a_group_whose_number_somebody_unknown_has_is_not_the_units() {
        let leader = ProcessId::new(10, StartTime::from_micros(2_000));
        let (unit, member) = a_group_without_its_leader(leader);
        for (whose, ours, not_known) in [
            (Number::Its, true, vec![]),
            (Number::Others, false, vec![]),
            (Number::NotKnown, false, vec![leader]),
        ] {
            let found = chosen(std::slice::from_ref(&member), &unit, |_| whose);
            assert_eq!(!found.members.is_empty(), ours, "{whose:?}: {found:?}");
            assert_eq!(found.not_known, not_known, "{whose:?}");
        }
    }

    /// The question is asked: this very process has the leader's number, and the table doesn't show it.
    #[test]
    fn a_leader_that_the_table_leaves_out_is_looked_for() {
        let leader = ProcessId::new(std::process::id(), StartTime::from_micros(2_000));
        let (unit, member) = a_group_without_its_leader(leader);
        assert_eq!(members(&[member], &unit), Found::default());
    }

    /// The same for somebody whose start can't be read: Windows' system process ("not known", never "nobody").
    #[cfg(windows)]
    #[test]
    fn a_group_with_the_number_of_the_system_process_is_not_the_units() {
        const SYSTEM: u32 = 4;
        if crate::sys::start_time(SYSTEM).is_some() {
            paddock_testkit::not_measured!(
                "the start of Windows' system process can be read, so it doesn't stand for one whose start can't",
                "run the test without an administrator's rights"
            );
        }
        let leader = ProcessId::new(SYSTEM, StartTime::from_micros(2_000));
        let (unit, member) = a_group_without_its_leader(leader);
        let found = members(&[member], &unit);
        assert_eq!((found.members, found.not_known), (vec![], vec![leader]));
    }

    /// A leader that has ended and isn't collected still has its number, and its start can be read: its group stays the unit's, or what it
    /// left behind would never be ended.
    #[cfg(unix)]
    #[test]
    fn an_ended_leader_that_is_not_collected_keeps_its_group() {
        let mut started = crate::command(std::env::current_exe().unwrap());
        started
            .args(["--exact", "no test has this name"])
            .stdout(std::process::Stdio::null());
        crate::own::own_group(&mut started);
        let mut child = started.spawn().unwrap();
        let leader = ProcessId::of(child.id()).unwrap();
        paddock_testkit::wait_for("the leader's end", || {
            crate::own::has_ended(leader).then_some(())
        });
        let (unit, member) = a_group_without_its_leader(leader);
        let found = members(&[member], &unit).members;
        child.wait().unwrap();
        assert_eq!(found.len(), 1, "{found:?}");
    }
}
