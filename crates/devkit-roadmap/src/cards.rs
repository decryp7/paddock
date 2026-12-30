//! Every entry as a card, as plain data: in which list of the board it stands, and the entries around it. Drawing it is the board's work.

use crate::entry::{Entry, Kind, State};
use crate::roadmap::Roadmap;
use crate::settings::Settings;
use crate::sight::Seen;
use crate::time::{Now, seconds};
use crate::view::Filter;
use crate::ways::Stand;
use std::collections::BTreeMap;

/// The long notes of the entries by their number. The outer reason: the folder can't be read, so which entries have one is not known. The
/// inner one: this note is there and can't be read.
pub type LongNotes = Seen<BTreeMap<u32, Seen<String>>>;

/// A list of the board. Every entry stands in exactly one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Place {
    /// What only the person of the settings can do or answer now.
    ForYou,
    /// Someone works on it.
    Building,
    /// Under review.
    Review,
    /// Its landing is to come.
    Landing,
    /// Wanted, in the order of work.
    Next,
    /// Not looked at yet.
    Inbox,
    /// What a person decided, whatever became of it, the newest first. One that somebody works on stands under its work.
    Decisions,
    /// Done, the newest first.
    Finished,
    /// Put aside, and what will not be done.
    Aside,
}

impl Place {
    /// Every list, in the order of the board.
    pub const ALL: [Place; 9] = [
        Place::ForYou,
        Place::Building,
        Place::Review,
        Place::Landing,
        Place::Next,
        Place::Inbox,
        Place::Decisions,
        Place::Finished,
        Place::Aside,
    ];
}

/// The long note of an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LongNote<'a> {
    /// There is none.
    None,
    /// Its text.
    Text(&'a str),
    /// Whether there is one, or what it says, is not known, and why.
    NotKnown(&'a str),
}

/// A number in `serves` or `needs`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Link<'a> {
    /// The number.
    pub id: u32,
    /// The entry; `None` when no entry has this number.
    pub to: Option<&'a Entry>,
}

/// An entry with what stands around it.
#[derive(Debug, Clone, PartialEq)]
pub struct Card<'a> {
    /// The entry.
    pub entry: &'a Entry,
    /// The list it stands in.
    pub place: Place,
    /// Where it stands, finer than its state.
    pub stand: Stand,
    /// The entries it is for.
    pub serves: Vec<Link<'a>>,
    /// The entries it needs.
    pub needs: Vec<Link<'a>>,
    /// The entries that serve it.
    pub served_by: Vec<&'a Entry>,
    /// Those of `needs` that are not finished yet.
    pub waits_for: Vec<u32>,
    /// Its long note.
    pub long: LongNote<'a>,
}

/// For how many days what is finished stands on the board with its details, and in the table of its times.
pub(crate) const RECENT_DAYS: i64 = 60;

/// When a finished entry ended: the moment it was moved, else the day it was written down, for it can't have ended before.
pub(crate) fn ended(e: &Entry, now: &Now) -> Option<i64> {
    let at = e.moved.as_ref().and_then(|at| seconds(at, now.offset));
    at.or_else(|| seconds(&e.added, now.offset))
}

impl Roadmap {
    /// The list of the board in which `e` stands.
    pub fn list_of(&self, settings: &Settings, e: &Entry) -> Place {
        if self.is_for_you(settings, e) {
            return Place::ForYou;
        }
        match e.state {
            State::Building => Place::Building,
            State::Review => Place::Review,
            State::Landing => Place::Landing,
            _ if e.kind == Kind::Decision => Place::Decisions,
            State::Next => Place::Next,
            State::Inbox => Place::Inbox,
            State::Done => Place::Finished,
            State::Parked | State::Dropped => Place::Aside,
        }
    }

    /// Every entry that `filter` takes, list by list and in the order of each list.
    pub fn cards<'a>(
        &'a self,
        settings: &Settings,
        filter: &Filter,
        long: &'a LongNotes,
    ) -> Vec<Card<'a>> {
        let known: BTreeMap<u32, &Entry> = self.all().map(|e| (e.id, e)).collect();
        let mut served: BTreeMap<u32, Vec<&Entry>> = BTreeMap::new();
        for e in self.all() {
            for id in &e.serves {
                served.entry(*id).or_default().push(e);
            }
        }
        let links = |ids: &[u32]| -> Vec<Link<'a>> {
            let link = |id: &u32| Link {
                id: *id,
                to: known.get(id).copied(),
            };
            ids.iter().map(link).collect()
        };
        let mut cards: Vec<Card<'a>> = self
            .all()
            .filter(|e| filter.takes(e))
            .map(|e| Card {
                entry: e,
                place: self.list_of(settings, e),
                stand: self.stand(e),
                serves: links(&e.serves),
                needs: links(&e.needs),
                served_by: served.get(&e.id).cloned().unwrap_or_default(),
                waits_for: self.waits_for(e),
                long: match long {
                    Err(why) => LongNote::NotKnown(why),
                    Ok(notes) => match notes.get(&e.id) {
                        None => LongNote::None,
                        Some(Ok(text)) => LongNote::Text(text),
                        Some(Err(why)) => LongNote::NotKnown(why),
                    },
                },
            })
            .collect();
        // Open work keeps the order of the file, which is the order of work; what is behind us begins with the newest.
        let age = |c: &Card<'_>| {
            let e = c.entry;
            let at = match c.place {
                Place::Decisions => &e.added,
                Place::Finished | Place::Aside => e.moved.as_ref().unwrap_or(&e.added),
                _ => return (0, 0),
            };
            let at = seconds(at, 0).unwrap_or(i64::MIN + 1);
            (-at, -i64::from(e.id))
        };
        cards.sort_by_key(|c| (c.place, age(c)));
        cards
    }
}
