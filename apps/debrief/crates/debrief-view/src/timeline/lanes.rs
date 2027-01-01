//! The list of lanes, as far as it was fetched: in pages, in the order and with the search that the store carries out.
//!
//! Still to come with the page (B2): pinned lanes, which are asked for by their names, and the controls for search and order.

use super::counts::Lane;
use super::hold::Hand;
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
    /// The state of the data. Pages of two states can have two orders.
    pub version: u64,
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
    /// The state of the data that it shows.
    version: u64,
    /// A newer order came for it while the hand was there.
    waits: bool,
    /// Something newer came for it, if only the number of lanes: it is asked for again when the hand is gone.
    behind: bool,
}

/// The list.
#[derive(Debug, Default)]
pub struct Lanes {
    rule: Option<u64>,
    numbers: HashMap<LaneKey, Lane>,
    names: Vec<LaneKey>,
    pages: BTreeMap<u64, Page>,
    /// The state that came last.
    version: u64,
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

    /// The place of a lane. None: no page that is there has it.
    pub fn place(&self, key: &LaneKey) -> Option<u64> {
        let lane = self.numbers.get(key)?;
        let on = |(page, p): (&u64, &Page)| Some(page * PAGE + p.lanes.iter().position(|other| other == lane)? as u64);
        self.pages.iter().find_map(on)
    }

    /// Whether a newer order waits until the hand is gone.
    pub fn waits(&self) -> bool {
        self.pages.values().any(|page| page.waits)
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

    /// The first of these pages that isn't there, or else the first one that is old. One for which something newer came is old as soon as the hand is gone.
    pub fn lacks(&self, pages: RangeInclusive<u64>, hand: Hand) -> Option<u64> {
        let is_old = |p: &Page| p.change < self.change || p.version != self.version || p.behind && !hand.is_there();
        let old = |page: &u64| self.pages.get(page).is_none_or(is_old);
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
    ///
    /// While the hand is there, a page that is shown keeps its lanes, and the new order waits. A page that isn't there yet is taken, and then the
    /// pages of another state go: two orders never stand below each other for longer than a question takes.
    pub fn take(&mut self, wanted: &Wanted, asked: u64, list: List, hand: Hand) -> Result<bool, String> {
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
        let lanes: Vec<Lane> = list.lanes.into_iter().map(|head| self.number(head.key)).collect();
        let page = wanted.from / PAGE;
        let others = self.pages.len() > 1;
        match self.pages.get_mut(&page) {
            Some(old) if hand.is_there() && old.version == self.version && (old.lanes != lanes || others) => {
                // The same lanes need no wait, but with the new order taken in here the other pages would have to follow at once.
                old.change = asked;
                old.waits = old.lanes != lanes;
                old.behind = old.waits || (self.found, self.all, self.version) != (Some(list.found), list.all, list.version);
                return Ok(new);
            }
            Some(_) => {}
            None => self.pages.retain(|_, other| other.version == list.version),
        }
        (self.found, self.all, self.version) = (Some(list.found), list.all, list.version);
        let taken = Page {
            lanes,
            change: asked,
            version: list.version,
            waits: false,
            behind: false,
        };
        self.pages.insert(page, taken);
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
            version: 0,
            lanes: names.iter().map(head).collect(),
            found,
            all: 5_000,
            whole: Span::new(0, 1),
        }
    }

    /// Takes in this page, as it is asked for now.
    fn take(lanes: &mut Lanes, page: u64, list: List) -> Result<bool, String> {
        let (wanted, now) = (lanes.wanted(1, page), lanes.now());
        lanes.take(&wanted, now, list, Hand::default())
    }

    fn names(lanes: &Lanes) -> Vec<String> {
        (0..9)
            .filter_map(|place| Some(lanes.name(lanes.at(place)?)?.0.to_string()))
            .collect()
    }

    fn lacks(lanes: &Lanes, seen: Range<u64>) -> Option<u64> {
        lanes.lacks(lanes.pages(&seen), Hand::default())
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
        lanes.take(&wanted, asked, list(1, &["a"], 1), Hand::default()).unwrap();
        assert_eq!(lacks(&lanes, 0..9), Some(0));
        take(&mut lanes, 0, list(1, &["a"], 1)).unwrap();
        assert_eq!(lacks(&lanes, 0..9), None);
    }

    #[test]
    fn a_new_order_waits_for_the_hand() {
        let hands = [(false, false), (true, false), (false, true), (true, true)];
        for hand in hands.map(|(over, held)| Hand { over, held }) {
            let waits = hand != Hand::default();
            let mut lanes = Lanes::default();
            let new = |version, names: &[&str]| List {
                version,
                ..list(1, names, 2)
            };
            let take = |lanes: &mut Lanes, list, hand| {
                let (wanted, now) = (lanes.wanted(1, 0), lanes.now());
                lanes.take(&wanted, now, list, hand).unwrap()
            };
            take(&mut lanes, new(1, &["a", "b"]), hand);
            assert_eq!(names(&lanes), ["a", "b"], "nothing was there yet");
            lanes.outdate();
            take(&mut lanes, new(2, &["a", "b"]), hand);
            assert!(!lanes.waits(), "the same order needs no wait");
            lanes.outdate();
            take(&mut lanes, new(3, &["b", "a"]), hand);
            assert_eq!(names(&lanes), if waits { ["a", "b"] } else { ["b", "a"] }, "{hand:?}");
            assert_eq!(lanes.waits(), waits);
            let pages = lanes.pages(&(0..9));
            assert_eq!(lanes.lacks(pages.clone(), hand), None, "it isn't asked again and again");
            assert_eq!(lanes.lacks(pages, Hand::default()), waits.then_some(0), "the hand is gone");
            take(&mut lanes, new(3, &["b", "a"]), Hand::default());
            assert_eq!((names(&lanes), lanes.waits()), (vec!["b".into(), "a".into()], false));
            // Another search or another order is the person's own wish.
            lanes.choose(None, LaneOrder::Name);
            take(&mut lanes, new(4, &["a", "b"]), hand);
            assert_eq!(names(&lanes), ["a", "b"], "{hand:?}");
            // And lanes by another rule are others.
            lanes.outdate();
            take(
                &mut lanes,
                List {
                    rule: 2,
                    ..new(5, &["b", "a"])
                },
                hand,
            );
            assert_eq!(names(&lanes), ["b", "a"], "{hand:?}");
        }
    }

    #[test]
    fn two_orders_do_not_stand_below_each_other() {
        let hand = Hand { over: true, held: false };
        let all: Vec<String> = (0..PAGE).map(|n| n.to_string()).collect();
        let all: Vec<&str> = all.iter().map(String::as_str).collect();
        let first = |version| List {
            version,
            ..list(1, &all, PAGE + 1)
        };
        let second = |version, name| List {
            version,
            ..list(1, &[name], PAGE + 1)
        };
        let ask = |lanes: &mut Lanes, page, list| {
            let (wanted, now) = (lanes.wanted(1, page), lanes.now());
            lanes.take(&wanted, now, list, hand).unwrap();
        };
        let mut lanes = Lanes::default();
        ask(&mut lanes, 0, first(1));
        // The person scrolls on, and new rows came meanwhile: the page that is there has the old order.
        ask(&mut lanes, 1, second(2, "x"));
        assert_eq!((lanes.at(0), lanes.at(PAGE).is_some()), (None, true));
        assert_eq!(lanes.lacks(0..=1, hand), Some(0));
        ask(&mut lanes, 0, first(2));
        assert_eq!(lanes.lacks(0..=1, hand), None);
        assert_eq!(lanes.place(&LaneKey("x".into())), Some(PAGE));
        assert_eq!(lanes.place(&LaneKey("y".into())), None);
        // Without a hand the first page comes in, and the second is asked for at once. The hand that is there by then can't keep it back.
        let (wanted, now) = (lanes.wanted(1, 0), lanes.now());
        lanes.take(&wanted, now, first(3), Hand::default()).unwrap();
        assert!(lanes.at(PAGE).is_some(), "it is shown until then");
        assert_eq!(lanes.lacks(0..=1, hand), Some(1));
        ask(&mut lanes, 1, second(3, "y"));
        assert_eq!(lanes.place(&LaneKey("y".into())), Some(PAGE));
    }

    #[test]
    fn how_many_there_are_is_asked_again_when_the_hand_is_gone() {
        let all: Vec<String> = (0..PAGE).map(|n| n.to_string()).collect();
        let all: Vec<&str> = all.iter().map(String::as_str).collect();
        let first = |found| list(1, &all, found);
        let mut lanes = Lanes::default();
        take(&mut lanes, 0, first(PAGE + 1)).unwrap();
        take(&mut lanes, 1, list(1, &["a"], PAGE + 1)).unwrap();
        lanes.outdate();
        let hand = Hand { over: true, held: false };
        let (wanted, now) = (lanes.wanted(1, 0), lanes.now());
        lanes.take(&wanted, now, first(PAGE + 2), hand).unwrap();
        assert!(!lanes.waits(), "no lane changes its place");
        assert_eq!(lanes.lacks(0..=0, hand), None);
        assert_eq!(lanes.lacks(0..=0, Hand::default()), Some(0));
        take(&mut lanes, 0, first(PAGE + 2)).unwrap();
        assert_eq!((lanes.found(), lanes.lacks(0..=0, Hand::default())), (Some(PAGE + 2), None));
    }

    #[test]
    fn a_page_alone_takes_in_how_many_there_are_under_the_hand_too() {
        let all: Vec<String> = (0..PAGE).map(|n| n.to_string()).collect();
        let all: Vec<&str> = all.iter().map(String::as_str).collect();
        let mut lanes = Lanes::default();
        for (version, found) in [(1, PAGE), (2, PAGE + 5)] {
            let (wanted, now) = (lanes.wanted(1, 0), lanes.now());
            let list = List {
                version,
                ..list(1, &all, found)
            };
            lanes.take(&wanted, now, list, Hand { over: true, held: false }).unwrap();
            assert_eq!(lanes.found(), Some(found));
            lanes.outdate();
        }
    }

    #[test]
    fn of_two_pages_in_view_none_changes_under_the_hand() {
        let hand = Hand { over: true, held: false };
        let all: Vec<String> = (0..PAGE).map(|n| n.to_string()).collect();
        let all: Vec<&str> = all.iter().map(String::as_str).collect();
        let page = |version, page, names: &[&str]| List {
            version,
            ..list(1, if page == 0 { &all } else { names }, PAGE + 2)
        };
        let mut lanes = Lanes::default();
        for n in [0, 1] {
            take(&mut lanes, n, page(1, n, &["a", "b"])).unwrap();
        }
        let again = |lanes: &mut Lanes, names: &[&str]| {
            lanes.outdate();
            for n in [0, 1] {
                let (wanted, now) = (lanes.wanted(1, n), lanes.now());
                lanes.take(&wanted, now, page(2, n, names), hand).unwrap();
            }
        };
        again(&mut lanes, &["a", "b"]);
        assert!(!lanes.waits(), "nothing changes its place, so nobody is told to wait");
        again(&mut lanes, &["b", "a"]);
        let at = |lanes: &Lanes| ["a", "b"].map(|name| lanes.place(&LaneKey(name.into())));
        assert_eq!(
            at(&lanes),
            [Some(PAGE), Some(PAGE + 1)],
            "the first page is the same, and the second waits"
        );
        assert!(lanes.waits());
        assert_eq!(lanes.lacks(0..=1, hand), None);
        // The hand is gone: both are asked for, one after the other, and then nothing is missing.
        for _ in 0..2 {
            let Some(n) = lanes.lacks(0..=1, Hand::default()) else { break };
            take(&mut lanes, n, page(2, n, &["b", "a"])).unwrap();
        }
        assert_eq!((at(&lanes), lanes.waits()), ([Some(PAGE + 1), Some(PAGE)], false));
        assert_eq!(lanes.lacks(0..=1, hand), None);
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
