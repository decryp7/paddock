//! The way back and forward through what somebody looked at: one way for events, times and pages.

use crate::timeline::view::Span;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// So many places are kept. Then the oldest goes.
pub const PLACES: usize = 100;
/// Times that follow each other as quickly as this are one place: moving and zooming are many small steps.
pub const JOINED: Duration = Duration::from_millis(1_200);

/// Something that somebody looked at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// An event, by its number.
    Event(u64),
    /// A part of the time, or all of it.
    Time(Option<Span>),
    /// A page, by its name.
    Page(Arc<str>),
}

/// Which way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// To what was seen before.
    Back,
    /// To what was seen after it.
    Forward,
}

/// The places, and which of them is seen.
#[derive(Debug, Clone, Default)]
pub struct History {
    places: Vec<Place>,
    now: usize,
    last: Option<Instant>,
}

impl History {
    /// The place that is seen.
    pub fn now(&self) -> Option<&Place> {
        self.places.get(self.now)
    }

    /// Somebody went to a place. Those that lay ahead are gone. The place that is seen already changes nothing, and the answer is no.
    pub fn record(&mut self, place: Place, at: Instant) -> bool {
        let Some(now) = self.now() else {
            self.places.push(place);
            self.last = Some(at);
            return true;
        };
        if *now == place {
            return false;
        }
        let newest = self.now + 1 == self.places.len();
        let quick = self.last.is_some_and(|last| at.saturating_duration_since(last) <= JOINED);
        let times = matches!((now, &place), (Place::Time(_), Place::Time(_)));
        // A joined time takes the place of the one before it.
        self.places.truncate(if newest && quick && times { self.now } else { self.now + 1 });
        // Somebody who came back to where they were has made no step.
        if self.places.last() != Some(&place) {
            self.places.push(place);
        }
        self.places.drain(..self.places.len().saturating_sub(PLACES));
        self.now = self.places.len() - 1;
        self.last = Some(at);
        true
    }

    /// The nearest place that way which `same` doesn't pass over.
    fn next(&self, way: Way, same: impl Fn(&Place) -> bool) -> Option<usize> {
        let other = |n: &usize| !same(&self.places[*n]);
        match way {
            Way::Back => (0..self.now).rev().find(other),
            Way::Forward => (self.now + 1..self.places.len()).find(other),
        }
    }

    /// Whether a step that way leads anywhere.
    pub fn can(&self, way: Way, same: impl Fn(&Place) -> bool) -> bool {
        self.next(way, same).is_some()
    }

    /// Goes one step. Places where nothing would change are passed over: `same` says which, such as the page that is in front already.
    /// None: there is no such place, and nothing moves.
    pub fn go(&mut self, way: Way, same: impl Fn(&Place) -> bool) -> Option<&Place> {
        self.now = self.next(way, same)?;
        self.now()
    }

    /// Forgets all.
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;

    /// A history, told in short words: "e7" an event, "t3" the time 0 to 3, "all" the whole time, "pgrid" a page, "<" and ">" a step, "<p" and
    /// ">p" a step that passes over the page "grid", "." a pause. Steps without a pause come a millisecond after each other.
    fn told(steps: &str) -> (History, Vec<bool>) {
        let (mut history, mut at, mut did) = (History::default(), Instant::now(), Vec::new());
        let grid = |place: &Place| *place == Place::Page("grid".into());
        for step in steps.split_whitespace() {
            at += Duration::from_millis(1);
            did.push(match step.split_at(1) {
                (".", _) => {
                    at += JOINED;
                    continue;
                }
                ("<", "p") => history.go(Way::Back, grid).is_some(),
                (">", "p") => history.go(Way::Forward, grid).is_some(),
                ("<", _) => history.go(Way::Back, |_| false).is_some(),
                (">", _) => history.go(Way::Forward, |_| false).is_some(),
                _ => history.record(place(step), at),
            });
        }
        (history, did)
    }

    fn place(word: &str) -> Place {
        match word.split_at(1) {
            ("e", n) => Place::Event(n.parse().unwrap()),
            ("t", to) => Place::Time(Some(Span::new(0, to.parse().unwrap()))),
            ("p", name) => Place::Page(name.into()),
            _ => Place::Time(None),
        }
    }

    #[test]
    fn every_step_leads_where_it_should() {
        // What was done, where that leads, how many places there are, and whether it goes on back and forward.
        let cases = [
            ("the first place", "e1", "e1", 1, (false, false)),
            ("the same place again", "e1 e1", "e1", 1, (false, false)),
            ("a second one", "e1 pgrid", "pgrid", 2, (true, false)),
            ("back", "e1 e2 e3 <", "e2", 3, (true, true)),
            ("back to the end and no further", "e1 e2 e3 < < <", "e1", 3, (false, true)),
            ("and forward again", "e1 e2 e3 < < > > >", "e3", 3, (true, false)),
            ("a new place after going back", "e1 e2 e3 < < e9", "e9", 2, (true, false)),
            ("the page tells where it went back to", "e1 e2 < e1", "e1", 2, (false, true)),
            ("moving and zooming is one place", "e1 . t10 t8 t5", "t5", 2, (true, false)),
            ("and so is the whole time", "e1 . t10 all", "all", 2, (true, false)),
            ("after a pause it is another", "t10 . . t5", "t5", 2, (true, false)),
            ("an event is never joined", "t10 e1 t5", "t5", 3, (true, false)),
            ("nor is a time that lies behind", "t10 e1 . t5 < < t2", "t2", 2, (true, false)),
            ("there and back at once is no step", "t10 . . t5 t10", "t10", 1, (false, false)),
            ("the same number as an event and as a time", "e1 t1", "t1", 2, (true, false)),
        ];
        for (name, steps, want, places, goes) in cases {
            let (history, _) = told(steps);
            assert_eq!(history.now(), Some(&place(want)), "{name}");
            assert_eq!(history.places.len(), places, "{name}");
            let can = |way| history.can(way, |_| false);
            assert_eq!((can(Way::Back), can(Way::Forward)), goes, "{name}");
        }
    }

    #[test]
    fn a_step_says_whether_it_did_something() {
        let cases = [
            ("< >", vec![false, false]),
            ("e1 e1 pgrid", vec![true, false, true]),
            ("e1 e2 < < >  >", vec![true, true, true, false, true, false]),
            // One press leads to the event before, over the page that is in front anyway.
            (
                "e1 pgrid e5 e9 <p <p <p >p >p >p",
                vec![true, true, true, true, true, true, false, true, true, false],
            ),
            ("pgrid e1 <p", vec![true, true, false]),
        ];
        for (steps, want) in cases {
            assert_eq!(told(steps).1, want, "{steps}");
        }
        assert_eq!(told("e1 pgrid e5 e9 <p <p").0.now(), Some(&Place::Event(1)));
        assert_eq!(told("pgrid e1 <p").0.now(), Some(&Place::Event(1)), "nothing moved");
    }

    #[test]
    fn the_oldest_place_goes_first_and_all_can_be_forgotten() {
        let steps: String = (0..PLACES + 10).map(|n| format!("e{n} ")).collect();
        let (mut history, _) = told(&steps);
        assert_eq!(history.places.len(), PLACES);
        while history.go(Way::Back, |_| false).is_some() {}
        assert_eq!(history.now(), Some(&Place::Event(10)));
        history.clear();
        assert!(history.now().is_none() && !history.can(Way::Forward, |_| false));
        assert!(history.record(Place::Event(10), Instant::now()));
    }
}
