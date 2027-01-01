//! The list of lanes, as far as it was fetched: in pages, in the order and with the search that the store carries out.
//!
//! Still to come with the page (B2): pinned lanes, which are asked for by their names, and the controls for search and order.

use super::counts::Lane;
use super::view::Span;
use std::collections::{BTreeMap, HashMap};
use std::ops::{Range, RangeInclusive};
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
    /// It goes on with every change.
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

    /// The change that came last. A page that is asked for now knows all up to it.
    pub fn now(&self) -> u64 {
        self.change
    }

    /// The events changed, and with them perhaps the lanes and their order. What is there is shown until the new one comes.
    pub fn outdate(&mut self) {
        self.change += 1;
    }

    /// Only the lanes whose names hold this, and in this order. The counts of the lanes stay. Says whether that is another list.
    pub fn choose(&mut self, search: Option<Arc<str>>, order: LaneOrder) -> bool {
        let other = (&self.search, self.order) != (&search, order);
        if other {
            (self.search, self.order) = (search, order);
            self.pages.clear();
            self.found = None;
        }
        other
    }

    /// The pages of these places. There is always one: without it nobody knows how many places there are.
    pub fn pages(&self, seen: &Range<u64>) -> RangeInclusive<u64> {
        let end = seen.end.min(self.found.unwrap_or(1)).max(seen.start + 1);
        seen.start / PAGE..=(end - 1) / PAGE
    }

    /// The first of these pages that isn't there, or else the first one that is old.
    pub fn lacks(&self, pages: RangeInclusive<u64>) -> Option<u64> {
        let old = |page: &u64| self.pages.get(page).is_none_or(|p| p.change < self.change);
        let missing = pages.clone().find(|page| !self.pages.contains_key(page));
        missing.or_else(|| pages.clone().find(old))
    }

    /// The question for a page.
    pub fn wanted(&self, number: u64, page: u64) -> Wanted {
        Wanted {
            number,
            from: page * PAGE,
            most: PAGE,
            search: self.search.clone(),
            order: self.order,
        }
    }

    /// Takes in the answer to this question, which was asked at this [`Lanes::now`]. Says whether all numbers of lanes are new: then counts from
    /// before belong to nobody. A page that isn't whole is refused, because its last rows would say "loading" for ever.
    pub fn take(&mut self, wanted: &Wanted, asked: u64, list: List) -> Result<bool, String> {
        let (got, due) = (list.lanes.len() as u64, list.found.saturating_sub(wanted.from).min(wanted.most));
        if got != due {
            return Err(format!("The store listed {got} lanes instead of {due}."));
        }
        let new = self.rule != Some(list.rule) || self.names.len() > NAMES;
        if new {
            self.numbers.clear();
            self.names.clear();
            self.pages.clear();
            self.rule = Some(list.rule);
        }
        (self.found, self.all) = (Some(list.found), list.all);
        let lanes = list.lanes.into_iter().map(|head| self.number(head.key)).collect();
        let page = wanted.from / PAGE;
        self.pages.insert(page, Page { lanes, change: asked });
        while self.pages.len() > PAGES {
            let far = self.pages.keys().copied().max_by_key(|other| other.abs_diff(page));
            far.and_then(|far| self.pages.remove(&far));
        }
        Ok(new)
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

    fn list(rule: u64, names: &[&str], found: u64) -> List {
        let head = |name: &&str| LaneHead {
            key: LaneKey((*name).into()),
            first: 0,
            last: 1,
            total: 1,
            errors: 0,
        };
        List {
            rule,
            lanes: names.iter().map(head).collect(),
            found,
            all: 5_000,
            whole: Span::new(0, 1),
        }
    }

    /// Takes in this page, as it is asked for now.
    fn take(lanes: &mut Lanes, page: u64, list: List) -> Result<bool, String> {
        let (wanted, now) = (lanes.wanted(1, page), lanes.now());
        lanes.take(&wanted, now, list)
    }

    fn names(lanes: &Lanes) -> Vec<String> {
        (0..9)
            .filter_map(|place| Some(lanes.name(lanes.at(place)?)?.0.to_string()))
            .collect()
    }

    fn lacks(lanes: &Lanes, seen: Range<u64>) -> Option<u64> {
        lanes.lacks(lanes.pages(&seen))
    }

    #[test]
    fn only_the_page_in_view_is_missing() {
        let mut lanes = Lanes::default();
        assert_eq!(
            lacks(&lanes, 0..50),
            Some(0),
            "nobody knows how many there are, so one page is enough"
        );
        let many: Vec<String> = (0..PAGE).map(|n| n.to_string()).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert_eq!(take(&mut lanes, 0, list(1, &many, 3_000)), Ok(true));
        assert_eq!((lacks(&lanes, 0..50), lanes.found(), lanes.all()), (None, Some(3_000), 5_000));
        assert_eq!(lacks(&lanes, 980..1_030), Some(1), "both are in view, and the second isn't there");
        assert_eq!(lacks(&lanes, 2_500..2_550), Some(2));
        lanes.outdate();
        assert_eq!(lacks(&lanes, 980..1_030), Some(1), "what is missing comes before what is old");
        assert_eq!(lacks(&lanes, 0..50), Some(0));
    }

    #[test]
    fn a_page_that_is_not_whole_is_refused() {
        let mut lanes = Lanes::default();
        let why = take(&mut lanes, 0, list(1, &["a", "b"], 3)).unwrap_err();
        assert_eq!(why, "The store listed 2 lanes instead of 3.");
        assert!(
            take(&mut lanes, 0, list(1, &["a", "b"], 1)).is_err(),
            "nor is one with too many taken"
        );
        assert_eq!(lanes.found(), None);
        assert!(take(&mut lanes, 2, list(1, &[], 3)).is_ok(), "the list got shorter");
    }

    #[test]
    fn another_order_or_search_keeps_the_number_of_a_lane() {
        let mut lanes = Lanes::default();
        take(&mut lanes, 0, list(1, &["a", "b"], 2)).unwrap();
        let (a, b) = (lanes.at(0).unwrap(), lanes.at(1).unwrap());
        assert!(!lanes.choose(None, LaneOrder::Events), "that is the same list");
        assert!(lanes.choose(Some("x".into()), LaneOrder::Name));
        assert_eq!(
            (lanes.at(0), lanes.found()),
            (None, None),
            "the old order isn't shown as the new one"
        );
        let wanted = lanes.wanted(7, 0);
        assert_eq!((wanted.search.as_deref(), wanted.order), (Some("x"), LaneOrder::Name));
        assert_eq!(take(&mut lanes, 0, list(1, &["b", "c", "a"], 3)), Ok(false));
        assert_eq!((lanes.at(0), lanes.at(2)), (Some(b), Some(a)));
        assert!(![a, b].contains(&lanes.at(1).unwrap()));
    }

    #[test]
    fn another_rule_gives_new_numbers_and_says_so() {
        let mut lanes = Lanes::default();
        take(&mut lanes, 0, list(1, &["a", "b"], 2)).unwrap();
        lanes.outdate();
        assert_eq!(names(&lanes), ["a", "b"], "they stay until the new ones come");
        assert_eq!(take(&mut lanes, 0, list(2, &["host-1", "a"], 2)), Ok(true));
        assert_eq!(names(&lanes), ["host-1", "a"]);
        assert_eq!(lanes.rule(), Some(2));
    }

    #[test]
    fn a_page_that_was_asked_for_before_a_change_is_old() {
        let mut lanes = Lanes::default();
        let (wanted, asked) = (lanes.wanted(1, 0), lanes.now());
        lanes.outdate();
        lanes.take(&wanted, asked, list(1, &["a"], 1)).unwrap();
        assert_eq!(lacks(&lanes, 0..9), Some(0));
        take(&mut lanes, 0, list(1, &["a"], 1)).unwrap();
        assert_eq!(lacks(&lanes, 0..9), None);
    }

    #[test]
    fn pages_far_away_go() {
        let mut lanes = Lanes::default();
        for page in 0..40 {
            take(&mut lanes, page, list(1, &["a"], page * PAGE + 1)).unwrap();
        }
        assert_eq!(lanes.pages.len(), PAGES);
        assert!(lanes.at(39 * PAGE).is_some() && lanes.at(0).is_none());
    }
}
