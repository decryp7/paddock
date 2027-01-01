//! The list of lanes, as far as it was fetched: in pages, in the order and with the search that the store carries out.
//!
//! Still to come with the page (B2): pinned lanes, which are asked for by their names, and the controls for search and order.

use super::counts::{Lane, Refused};
use super::view::Span;
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::sync::Arc;

/// So many lanes a page has. The store would give ten times as many.
pub const PAGE: u64 = 1_000;
/// So many pages are kept.
const PAGES: usize = 16;
/// So many names get a number. Then the numbers begin again, as with a new rule.
const NAMES: usize = 100_000;

/// The name of a lane, as the rule makes it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LaneKey(pub Arc<str>);

/// In which order the lanes stand. At equal places the name decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LaneOrder {
    /// Those with the most events first.
    #[default]
    Events,
    /// Those with the most errors first.
    Errors,
    /// The one with the newest event first.
    LastSeen,
    /// The one with the oldest event first.
    FirstSeen,
    /// By name.
    Name,
}

/// A lane in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaneHead {
    /// Its name.
    pub key: LaneKey,
    /// Its first event.
    pub first: i64,
    /// Its last event.
    pub last: i64,
    /// All its events.
    pub total: u64,
    /// Its errors.
    pub errors: u64,
}

/// The question for a page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    /// Its number. A newer question has a higher one.
    pub number: u64,
    /// The first place.
    pub from: u64,
    /// How many.
    pub most: u64,
    /// Only lanes whose names hold this.
    pub search: Option<Arc<str>>,
    /// The order.
    pub order: LaneOrder,
}

/// A page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct List {
    /// By which rule the lanes are made.
    pub rule: u64,
    /// The lanes from the place that was asked for.
    pub lanes: Vec<LaneHead>,
    /// How many lanes the search found.
    pub found: u64,
    /// How many there are without a search.
    pub all: u64,
    /// The time of all events.
    pub whole: Span,
}

/// What became of an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Took {
    /// Nobody waited for it any more.
    Nothing,
    /// It is taken in.
    News,
    /// It is taken in, and all numbers of lanes are new: counts from before belong to nobody.
    NewNumbers,
}

#[derive(Debug)]
struct Page {
    lanes: Vec<Lane>,
    /// The change up to which it is right.
    change: u64,
}

/// The list.
#[derive(Debug, Default)]
pub struct Lanes {
    rule: Option<u64>,
    numbers: HashMap<LaneKey, Lane>,
    names: Vec<LaneKey>,
    pages: BTreeMap<u64, Page>,
    found: Option<u64>,
    all: u64,
    search: Option<Arc<str>>,
    order: LaneOrder,
    asked: u64,
    /// The question at work, and the change when it was asked.
    at_work: Option<(Wanted, u64)>,
    failed: Option<String>,
    change: u64,
}

impl Lanes {
    /// How many lanes stand in the list; none as long as nobody knows.
    pub fn found(&self) -> Option<u64> {
        self.found
    }

    /// How many lanes there are without a search.
    pub fn all(&self) -> u64 {
        self.all
    }

    /// By which rule the lanes are made.
    pub fn rule(&self) -> Option<u64> {
        self.rule
    }

    /// The lane at a place. None: its page isn't there yet.
    pub fn at(&self, place: u64) -> Option<Lane> {
        let page = self.pages.get(&(place / PAGE))?;
        page.lanes.get((place % PAGE) as usize).copied()
    }

    /// The name of a lane.
    pub fn name(&self, lane: Lane) -> Option<&LaneKey> {
        self.names.get(lane.0 as usize)
    }

    /// Why there is no list.
    pub fn failed(&self) -> Option<&str> {
        self.failed.as_deref()
    }

    /// "Try again".
    pub fn retry(&mut self) {
        self.failed = None;
    }

    /// The events changed, and with them perhaps the lanes and their order. What is there is shown until the new one comes.
    pub fn changed(&mut self) {
        self.change += 1;
        self.failed = None;
    }

    /// Only the lanes whose names hold this, and in this order. The counts of the lanes stay.
    pub fn choose(&mut self, search: Option<Arc<str>>, order: LaneOrder) {
        if (&self.search, self.order) != (&search, order) {
            (self.search, self.order) = (search, order);
            self.pages.clear();
            (self.found, self.at_work, self.failed) = (None, None, None);
        }
    }

    /// The page to ask for now, when these places are in view.
    pub fn next(&mut self, seen: Range<u64>) -> Option<Wanted> {
        if self.failed.is_some() {
            return None;
        }
        let end = seen.end.min(self.found.unwrap_or(1)).max(seen.start + 1);
        let pages = seen.start / PAGE..=(end - 1) / PAGE;
        if let Some((at, _)) = &self.at_work {
            if pages.contains(&(at.from / PAGE)) {
                return None;
            }
        }
        let old = |page: &u64| self.pages.get(page).is_none_or(|p| p.change < self.change);
        let page = pages
            .clone()
            .find(|page| !self.pages.contains_key(page))
            .or_else(|| pages.clone().find(old))?;
        self.asked += 1;
        let wanted = Wanted {
            number: self.asked,
            from: page * PAGE,
            most: PAGE,
            search: self.search.clone(),
            order: self.order,
        };
        self.at_work = Some((wanted.clone(), self.change));
        Some(wanted)
    }

    /// Takes in the answer to the question with this number. None: it ended without one.
    pub fn answered(&mut self, number: u64, answer: Option<Result<List, Refused>>) -> Took {
        let Some((wanted, change)) = self.at_work.take_if(|(at, _)| at.number == number) else {
            return Took::Nothing;
        };
        let list = match answer {
            Some(Ok(list)) => list,
            // The next answer brings the new rule.
            Some(Err(Refused::RuleChanged)) => {
                self.changed();
                return Took::News;
            }
            Some(Err(Refused::NotKnown(why))) => {
                self.failed = Some(why);
                return Took::News;
            }
            None => {
                self.failed = Some("The store ended without a list of lanes.".into());
                return Took::News;
            }
        };
        let new = self.rule != Some(list.rule) || self.names.len() > NAMES;
        if new {
            self.numbers.clear();
            self.names.clear();
            self.pages.clear();
            self.rule = Some(list.rule);
        }
        (self.found, self.all) = (Some(list.found), list.all);
        let lanes = list
            .lanes
            .into_iter()
            .take(PAGE as usize)
            .map(|head| self.number(head.key))
            .collect();
        let page = wanted.from / PAGE;
        self.pages.insert(page, Page { lanes, change });
        while self.pages.len() > PAGES {
            let far = self.pages.keys().copied().max_by_key(|other| other.abs_diff(page));
            far.and_then(|far| self.pages.remove(&far));
        }
        if new {
            Took::NewNumbers
        } else {
            Took::News
        }
    }

    /// The number of a name; a new name gets the next one.
    fn number(&mut self, key: LaneKey) -> Lane {
        let names = &mut self.names;
        *self.numbers.entry(key).or_insert_with_key(|key| {
            names.push(key.clone());
            // `NAMES` and one page are far below what 32 bits hold.
            Lane(names.len() as u32 - 1)
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;

    fn list(rule: u64, names: &[&str], found: u64) -> Option<Result<List, Refused>> {
        let head = |name: &&str| LaneHead {
            key: LaneKey((*name).into()),
            first: 0,
            last: 1,
            total: 1,
            errors: 0,
        };
        Some(Ok(List {
            rule,
            lanes: names.iter().map(head).collect(),
            found,
            all: 5_000,
            whole: Span::new(0, 1),
        }))
    }

    fn names(lanes: &Lanes, places: Range<u64>) -> Vec<String> {
        places
            .filter_map(|place| Some(lanes.name(lanes.at(place)?)?.0.to_string()))
            .collect()
    }

    #[test]
    fn only_the_page_in_view_is_asked_for_and_only_once() {
        let mut lanes = Lanes::default();
        let first = lanes.next(0..50).unwrap();
        assert_eq!((first.from, first.most), (0, PAGE));
        assert_eq!(lanes.next(0..50), None, "it is at work");
        assert_eq!(lanes.answered(first.number, list(1, &["a", "b"], 3_000)), Took::NewNumbers);
        assert_eq!((lanes.next(0..50), lanes.found(), lanes.all()), (None, Some(3_000), 5_000));
        // Both pages are in view, and the second isn't there.
        assert_eq!(lanes.next(980..1_030).unwrap().from, PAGE);
        // Another place: that page is no use any more.
        let last = lanes.next(2_500..2_550).unwrap();
        assert_eq!(last.from, 2 * PAGE);
        assert_eq!(lanes.answered(last.number - 1, list(1, &["z"], 3_000)), Took::Nothing);
        assert_eq!(lanes.at(PAGE), None);
    }

    #[test]
    fn another_order_or_search_keeps_the_number_of_a_lane() {
        let mut lanes = Lanes::default();
        let first = lanes.next(0..9).unwrap();
        lanes.answered(first.number, list(1, &["a", "b"], 2));
        let (a, b) = (lanes.at(0).unwrap(), lanes.at(1).unwrap());
        lanes.choose(Some("x".into()), LaneOrder::Name);
        assert_eq!(
            (lanes.at(0), lanes.found()),
            (None, None),
            "the old order isn't shown as the new one"
        );
        let asked = lanes.next(0..9).unwrap();
        assert_eq!((asked.search.as_deref(), asked.order), (Some("x"), LaneOrder::Name));
        assert_eq!(lanes.answered(asked.number, list(1, &["b", "c", "a"], 3)), Took::News);
        assert_eq!((lanes.at(0), lanes.at(2)), (Some(b), Some(a)));
        assert!(![a, b].contains(&lanes.at(1).unwrap()));
    }

    #[test]
    fn another_rule_gives_new_numbers_and_says_so() {
        let mut lanes = Lanes::default();
        let first = lanes.next(0..9).unwrap();
        lanes.answered(first.number, list(1, &["a", "b"], 2));
        lanes.changed();
        assert_eq!(names(&lanes, 0..9), ["a", "b"], "they stay until the new ones come");
        let again = lanes.next(0..9).unwrap();
        assert_eq!(lanes.answered(again.number, list(2, &["host-1", "a"], 2)), Took::NewNumbers);
        assert_eq!(names(&lanes, 0..9), ["host-1", "a"]);
        assert_eq!(lanes.rule(), Some(2));
    }

    #[test]
    fn a_change_while_a_page_is_on_its_way_asks_for_it_once_more() {
        let mut lanes = Lanes::default();
        let first = lanes.next(0..9).unwrap();
        lanes.changed();
        lanes.answered(first.number, list(1, &["a"], 1));
        let again = lanes.next(0..9).unwrap();
        lanes.answered(again.number, list(1, &["a"], 1));
        assert_eq!(lanes.next(0..9), None);
    }

    #[test]
    fn a_failure_is_told_and_asked_again_only_when_somebody_wants_it() {
        let mut lanes = Lanes::default();
        let first = lanes.next(0..9).unwrap();
        lanes.answered(first.number, Some(Err(Refused::NotKnown("The disk is full.".into()))));
        assert_eq!(lanes.failed(), Some("The disk is full."));
        assert_eq!(lanes.next(0..9), None, "it doesn't ask in a circle");
        lanes.retry();
        let again = lanes.next(0..9).unwrap();
        lanes.answered(again.number, None);
        assert!(lanes.failed().is_some(), "an end without an answer is a failure");
    }

    #[test]
    fn pages_far_away_go() {
        let mut lanes = Lanes::default();
        let all = PAGE * 40;
        for page in 0..40 {
            let asked = lanes.next(page * PAGE..page * PAGE + 50).unwrap();
            lanes.answered(asked.number, list(1, &["a"], all));
        }
        assert_eq!(lanes.pages.len(), PAGES);
        assert!(lanes.at(39 * PAGE).is_some() && lanes.at(0).is_none());
    }
}
