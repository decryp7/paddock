//! The rows around the view, as one piece without a gap. The list itself can have 50 million; nobody holds them all.
//!
//! One question is on its way at a time, and its answer either joins the piece or takes its place. So there are never rows of two states below each
//! other, and no answer moves the view for a reason that is over (Debrief ADR 0072).

use crate::number::Number;
use std::collections::VecDeque;
use std::fmt::Debug;

/// So many rows a question asks for. The store would give 512 for a screen.
pub const PAGE: u32 = 500;
/// So many on each side of a place.
const SIDE: u32 = PAGE / 2;
/// More rows are asked for when fewer than these are left beside the view. It is less than `SIDE`, so that one question is enough after a jump.
const NEAR: u64 = SIDE as u64 / 2;
/// So many rows are kept.
const KEPT: usize = 10 * PAGE as usize;

/// A row, known by its key wherever it stands.
pub trait Row {
    /// What gives it its place in the order.
    type Key: Clone + PartialEq + Debug;
    /// Its key.
    fn key(&self) -> Self::Key;
}

/// Where a question begins.
#[derive(Debug, Clone, PartialEq)]
pub enum From<K> {
    /// At the first row.
    Start,
    /// At the last row.
    End,
    /// At this row, which is sent too.
    Row(K),
    /// Beside this key, which isn't sent.
    Beside(K),
    /// At the row that stands at this place.
    Place(u64),
    /// At the first row from this time on, in milliseconds.
    Time(i64),
}

/// A question for rows: so many above the beginning and so many below it, as they stand on the screen.
#[derive(Debug, Clone, PartialEq)]
pub struct Ask<K> {
    /// Its number. A newer question has a higher one.
    pub number: u64,
    /// Where it begins.
    pub from: From<K>,
    /// So many rows above it.
    pub before: u32,
    /// So many rows below it.
    pub after: u32,
}

/// What the store knows about the length of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Extent {
    /// Every place is known, and there are so many rows.
    Places(u64),
    /// Only the number of rows is known, and with `least` there can be more.
    Number {
        /// How many.
        rows: u64,
        /// There can be more.
        least: bool,
    },
    /// The store is still looking: it found so many in the part that it looked at.
    Looking {
        /// Rows found.
        found: u64,
        /// Rows looked at.
        looked: u64,
        /// Of so many.
        of: u64,
    },
}

impl Extent {
    /// How many rows the list has, for its head.
    pub fn number(self) -> Number {
        match self {
            Self::Places(rows) | Self::Number { rows, least: false } => Number::exact(rows),
            Self::Number { rows, least: true } => Number::at_least(rows, "the list goes on"),
            Self::Looking { found, .. } => Number::at_least(found, "the store is still looking"),
        }
    }
}

/// Where the row stands that a question began at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anchored {
    /// It is the row with this number in the answer.
    Found(u32),
    /// The filters hide it. The first row below its place has this number.
    Hidden(u32),
}

/// The answer.
#[derive(Debug, Clone)]
pub struct Answer<R: Row> {
    /// The rows, as they stand on the screen.
    pub rows: Vec<R>,
    /// The place of the first one, when places are known.
    pub first: Option<u64>,
    /// Where the row stands that the question began at.
    pub anchor: Option<Anchored>,
    /// Here the store stopped looking above and below, because its time was over.
    pub stopped: (Option<R::Key>, Option<R::Key>),
    /// What it knows about the length.
    pub extent: Extent,
    /// The state of the data.
    pub version: u64,
}

/// Why there is no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The row that the question began at doesn't exist any more.
    Gone,
    /// Nobody knows the places now.
    NoPlaces,
    /// Something else, in words.
    Other(String),
}

/// What an answer brought.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Taken {
    /// Nothing: somebody wants something else by now.
    Late,
    /// Rows. The view stays at the rows that it shows.
    Rows,
    /// Rows, and the view goes to this place.
    Show {
        /// The place.
        place: u64,
        /// The row itself is hidden by the filters. This is the one beside it.
        hidden: bool,
    },
    /// It failed: [`Block::failure`] says why.
    Failed,
}

/// Whether there is more on a side.
#[derive(Debug, Clone, PartialEq)]
enum Side<K> {
    /// No.
    Done,
    /// Perhaps, beside the outer row.
    More,
    /// Perhaps, beside this key: up to there the store has looked.
    Beside(K),
}

/// What a question is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum For {
    /// Somebody goes there.
    Goal,
    /// To have rows where the view is.
    View,
    /// To have more rows on a side.
    More,
}

/// The rows around the view.
#[derive(Debug)]
pub struct Block<R: Row> {
    rows: VecDeque<R>,
    first: Option<u64>,
    above: Side<R::Key>,
    below: Side<R::Key>,
    extent: Option<Extent>,
    version: u64,
    goal: Option<From<R::Key>>,
    /// The row that the view stood at is gone, so the question goes to the rows beside it.
    gone: Option<R::Key>,
    on_its_way: Option<(Ask<R::Key>, For)>,
    number: u64,
    old: bool,
    failure: Option<String>,
}

impl<R: Row> Default for Block<R> {
    fn default() -> Self {
        Self {
            rows: VecDeque::new(),
            first: None,
            above: Side::More,
            below: Side::More,
            extent: None,
            version: 0,
            goal: None,
            gone: None,
            on_its_way: None,
            number: 0,
            old: false,
            failure: None,
        }
    }
}

impl<R: Row> Block<R> {
    /// The places of the table: all rows when places are known, else those that are here.
    pub fn count(&self) -> u64 {
        match (self.first, self.extent) {
            (Some(_), Some(Extent::Places(all))) => all,
            _ => self.rows.len() as u64,
        }
    }

    /// The row at a place. None: it isn't here yet.
    pub fn at(&self, place: u64) -> Option<&R> {
        self.rows.get(usize::try_from(place.checked_sub(self.first.unwrap_or(0))?).ok()?)
    }

    /// Where a row stands. None: it isn't here.
    pub fn place(&self, key: &R::Key) -> Option<u64> {
        let n = self.rows.iter().position(|row| row.key() == *key)?;
        Some(self.first.unwrap_or(0) + n as u64)
    }

    /// The rows that are here.
    pub fn rows(&self) -> impl Iterator<Item = &R> {
        self.rows.iter()
    }

    /// What is known about the length. None: nothing came yet.
    pub fn extent(&self) -> Option<Extent> {
        self.extent
    }

    /// Whether the list has no rows at all. While the store is still looking, nobody knows.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty() && self.extent.is_some() && self.above == Side::Done && self.below == Side::Done
    }

    /// Why the last question failed. Nothing more is asked until somebody tries again.
    pub fn failure(&self) -> Option<&str> {
        self.failure.as_deref()
    }

    /// Another question or another order: all rows go.
    pub fn restart(&mut self, from: From<R::Key>) {
        *self = Self {
            number: self.number,
            goal: Some(from),
            ..Self::default()
        };
    }

    /// Goes to a place. The rows that are here stay until the others come.
    pub fn go(&mut self, to: From<R::Key>) {
        self.failure = None;
        // The same question on its way is let through, and then it is asked once more. Without this an answer would never come while new rows come fast.
        if self.on_its_way.as_ref().is_some_and(|(ask, _)| ask.from != to) {
            self.on_its_way = None;
        }
        self.goal = Some(to);
    }

    /// The person moved the view away. A question for the first or the last row would pull it back, so it is forgotten.
    pub fn let_go(&mut self) {
        let pulls = |from: &From<R::Key>| matches!(from, From::Start | From::End);
        if self.rows.is_empty() {
            return;
        }
        if self.goal.as_ref().is_some_and(pulls) {
            (self.goal, self.old) = (None, true);
        }
        if self.on_its_way.as_ref().is_some_and(|(ask, _)| pulls(&ask.from)) {
            (self.on_its_way, self.old) = (None, true);
        }
    }

    /// The data changed. What is here is shown until the new rows come.
    pub fn outdate(&mut self) {
        (self.old, self.failure) = (true, None);
    }

    /// "Try again" was clicked.
    pub fn retry(&mut self) {
        self.failure = None;
    }

    /// The question that is due now, when these places are in view. None: nothing is missing, or an answer is on its way. After [`Taken::Show`] the
    /// view goes there first, else this asks for the place that it just left.
    pub fn ask(&mut self, seen: std::ops::Range<u64>) -> Option<Ask<R::Key>> {
        if let Some((ask, _)) = &self.on_its_way {
            // Somebody drags the bar over places that nobody needs any more.
            let passed = matches!(ask.from, From::Place(n) if n + u64::from(SIDE) < seen.start || n > seen.end + u64::from(SIDE));
            let other = self.goal.as_ref().is_some_and(|goal| *goal != ask.from);
            if !passed && !other {
                return None;
            }
        }
        self.on_its_way = None;
        let (from, before, after, reason) = self.due(seen)?;
        match reason {
            For::Goal => (self.goal, self.old) = (None, false),
            For::View => self.old = false,
            For::More => {}
        }
        self.number += 1;
        let ask = Ask {
            number: self.number,
            from,
            before,
            after,
        };
        self.on_its_way = Some((ask.clone(), reason));
        Some(ask)
    }

    fn due(&self, seen: std::ops::Range<u64>) -> Option<(From<R::Key>, u32, u32, For)> {
        if self.failure.is_some() {
            return None;
        }
        if let Some(goal) = self.goal.clone() {
            let (before, after) = match goal {
                From::Start => (0, PAGE),
                From::End => (PAGE, 0),
                _ => (SIDE, SIDE),
            };
            return Some((goal, before, after, For::Goal));
        }
        let above = |key| Some((From::Beside(key), PAGE, 0, For::More));
        let below = |key| Some((From::Beside(key), 0, PAGE, For::More));
        let (Some(top), Some(end)) = (self.rows.front(), self.rows.back()) else {
            return match (&self.below, &self.above) {
                _ if self.extent.is_none() || self.old => Some((From::Start, 0, PAGE, For::View)),
                // Nothing found yet: it goes on where it stopped.
                (Side::Beside(key), _) => below(key.clone()),
                (_, Side::Beside(key)) => above(key.clone()),
                _ => None,
            };
        };
        // Nobody sees anything: a window without height, or a table that wasn't drawn yet.
        if seen.is_empty() {
            return None;
        }
        let here = self.first.unwrap_or(0)..self.first.unwrap_or(0) + self.rows.len() as u64;
        if self.first.is_some() && (seen.end <= here.start || here.end <= seen.start) && seen.start < self.count() {
            let middle = seen.start.midpoint(seen.end).min(self.count() - 1);
            return Some((From::Place(middle), SIDE, SIDE, For::View));
        }
        if let Some(key) = self.gone.clone() {
            return Some((From::Beside(key), SIDE, SIDE, For::View));
        }
        if self.old {
            let row = self.at(seen.start.clamp(here.start, here.end - 1)).unwrap_or(top);
            return Some((From::Row(row.key()), SIDE, SIDE, For::View));
        }
        // So many rows are left above the view, and below it.
        let left = (seen.start.saturating_sub(here.start), here.end.saturating_sub(seen.end));
        let beside = |side: &Side<R::Key>, outer: &R| match side {
            Side::Done => None,
            Side::More => Some(outer.key()),
            Side::Beside(key) => Some(key.clone()),
        };
        let more_above = beside(&self.above, top).filter(|_| left.0 < NEAR);
        let more_below = beside(&self.below, end).filter(|_| left.1 < NEAR);
        match (more_above, more_below) {
            (Some(key), None) => above(key),
            (Some(key), Some(_)) if left.0 < left.1 => above(key),
            (_, Some(key)) => below(key),
            (None, None) => None,
        }
    }

    /// Takes in the answer to the question with this number.
    pub fn take(&mut self, number: u64, answer: Result<Answer<R>, Failure>) -> Taken {
        let Some((ask, reason)) = self.on_its_way.take_if(|(ask, _)| ask.number == number) else {
            return Taken::Late;
        };
        let answer = match answer {
            Ok(answer) => answer,
            Err(why) => return self.failed(ask, reason, why),
        };
        let most = ask.before + ask.after + u32::from(!matches!(ask.from, From::Beside(_)));
        if answer.rows.len() > most as usize {
            let why = format!("The store sent {} rows instead of at most {most}.", answer.rows.len());
            return self.failed(ask, reason, Failure::Other(why));
        }
        if reason == For::More {
            return self.join(ask, answer);
        }
        self.gone = None;
        self.replace(&ask, reason, answer)
    }

    fn failed(&mut self, ask: Ask<R::Key>, reason: For, why: Failure) -> Taken {
        match (why, ask.from, reason) {
            // The view stood at a row that is gone. Its key still has a place.
            (Failure::Gone, From::Row(key), For::View) => {
                self.gone = Some(key);
                Taken::Rows
            }
            // From now on the rows that are here are the whole table, until others are there.
            (Failure::NoPlaces, From::Place(_), _) => {
                (self.first, self.extent, self.old) = (None, None, true);
                Taken::Rows
            }
            (why, from, reason) => {
                if reason == For::Goal {
                    self.goal = Some(from);
                }
                self.old |= reason != For::More;
                self.failure = Some(match why {
                    Failure::Gone => "This event is no longer there.".into(),
                    Failure::NoPlaces => "The place of this row isn't known.".into(),
                    Failure::Other(why) => why,
                });
                Taken::Failed
            }
        }
    }

    /// Whether there is more on a side, where `got` rows came of the `due` ones.
    fn side(stopped: Option<R::Key>, got: usize, due: u32) -> Side<R::Key> {
        match stopped {
            Some(key) => Side::Beside(key),
            None if got < due as usize => Side::Done,
            None => Side::More,
        }
    }

    /// Adds rows on a side.
    fn join(&mut self, ask: Ask<R::Key>, answer: Answer<R>) -> Taken {
        if answer.version != self.version {
            // The data is another by now. These rows don't fit the ones that are here.
            self.old = true;
            return Taken::Rows;
        }
        let stopped = if ask.after > 0 { answer.stopped.1 } else { answer.stopped.0 };
        if answer.rows.is_empty() && stopped.as_ref().is_some_and(|key| ask.from == From::Beside(key.clone())) {
            return self.failed(ask, For::More, Failure::Other("The search doesn't get on.".into()));
        }
        let got = answer.rows.len();
        self.extent = Some(answer.extent);
        let empty = self.rows.is_empty();
        if ask.after > 0 {
            self.below = Self::side(stopped, got, ask.after);
            self.rows.extend(answer.rows);
            let many = self.rows.len().saturating_sub(KEPT);
            self.rows.drain(..many);
            if many > 0 {
                self.above = Side::More;
            }
            self.first = if empty {
                answer.first
            } else {
                self.first.map(|first| first + many as u64)
            };
        } else {
            self.above = Self::side(stopped, got, ask.before);
            for row in answer.rows.into_iter().rev() {
                self.rows.push_front(row);
            }
            if self.rows.len() > KEPT {
                self.rows.truncate(KEPT);
                self.below = Side::More;
            }
            self.first = if empty {
                answer.first
            } else {
                self.first.map(|first| first.saturating_sub(got as u64))
            };
        }
        Taken::Rows
    }

    /// Takes these rows instead of those that are here.
    fn replace(&mut self, ask: &Ask<R::Key>, reason: For, answer: Answer<R>) -> Taken {
        let got = answer.rows.len();
        // So many came above the beginning, and below it. None: nobody can say, so there may be more on both sides.
        let parts = match (&ask.from, answer.anchor) {
            (From::Start, _) => Some((0, got.saturating_sub(1))),
            (From::End, _) => Some((got.saturating_sub(1), 0)),
            (_, Some(Anchored::Found(n))) => Some((n as usize, got.saturating_sub(n as usize + 1))),
            (_, Some(Anchored::Hidden(n))) => Some((n as usize, got.saturating_sub(n as usize))),
            (_, None) if got == 0 => Some((0, 0)),
            (_, None) => None,
        };
        let (above, below) = parts.unwrap_or((usize::MAX, usize::MAX));
        self.above = match ask.from {
            From::Start => Side::Done,
            _ => Self::side(answer.stopped.0, above, ask.before),
        };
        self.below = match ask.from {
            From::End => Side::Done,
            _ => Self::side(answer.stopped.1, below, ask.after),
        };
        if let (Some(first), Extent::Places(all)) = (answer.first, answer.extent) {
            // The places say it exactly.
            let is = |done: bool| if done { Side::Done } else { Side::More };
            (self.above, self.below) = (is(first == 0), is(first + got as u64 >= all));
        }
        self.rows = answer.rows.into();
        (self.first, self.extent, self.version) = (answer.first, Some(answer.extent), answer.version);
        if reason != For::Goal || got == 0 {
            return Taken::Rows;
        }
        let (n, hidden) = match (&ask.from, answer.anchor) {
            (From::End, _) => (got - 1, false),
            (_, Some(Anchored::Found(n))) => (n as usize, false),
            (_, Some(Anchored::Hidden(n))) => (n as usize, true),
            _ => (0, false),
        };
        Taken::Show {
            place: self.first.unwrap_or(0) + n.min(got - 1) as u64,
            hidden,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;
    use std::ops::Range;

    impl Row for u32 {
        type Key = Self;
        fn key(&self) -> Self {
            *self
        }
    }

    /// A store with these rows. The filter lets every `every`th through; `looks` bounds how many it looks at on a side.
    struct Store {
        all: Vec<u32>,
        every: u32,
        looks: usize,
        places: bool,
        version: u64,
    }

    impl Store {
        fn new(all: impl IntoIterator<Item = u32>) -> Self {
            Self {
                all: all.into_iter().collect(),
                every: 1,
                looks: usize::MAX,
                places: true,
                version: 1,
            }
        }

        fn list(&self) -> Vec<u32> {
            self.all.iter().copied().filter(|n| n % self.every == 0).collect()
        }

        fn answer(&self, ask: &Ask<u32>) -> Result<Answer<u32>, Failure> {
            let list = self.list();
            // The own row, and where the rows above and below it begin in all rows.
            let (own, up, down) = match ask.from {
                From::Start => (None, 0, 0),
                From::End => (None, self.all.len(), self.all.len()),
                From::Row(key) => match self.all.binary_search(&key) {
                    Ok(at) => (Some(key).filter(|key| key % self.every == 0), at, at + 1),
                    Err(_) => return Err(Failure::Gone),
                },
                From::Beside(key) => {
                    let at = self.all.partition_point(|n| *n < key);
                    (None, at, at + usize::from(self.all.get(at) == Some(&key)))
                }
                From::Place(_) if !self.places => return Err(Failure::NoPlaces),
                From::Place(n) => {
                    let key = list[n as usize];
                    let at = self.all.partition_point(|n| *n < key);
                    (Some(key), at, at + 1)
                }
                From::Time(at) => {
                    let at = self.all.partition_point(|n| i64::from(*n) < at);
                    (None, at, at)
                }
            };
            // The first and the last row are the question's own row.
            let (before, after) = match ask.from {
                From::Start => (0, ask.after + 1),
                From::End => (ask.before + 1, 0),
                _ => (ask.before, ask.after),
            };
            let look = |rows: &mut dyn Iterator<Item = u32>, want: u32| {
                let (mut found, mut looked, mut last) = (Vec::new(), 0, None);
                while found.len() < want as usize {
                    if looked == self.looks {
                        return (found, last);
                    }
                    let Some(n) = rows.next() else { break };
                    (looked, last) = (looked + 1, Some(n));
                    found.extend(Some(n).filter(|n| n % self.every == 0));
                }
                (found, None)
            };
            let (mut above, stopped_above) = look(&mut self.all[..up].iter().rev().copied(), before);
            let (below, stopped_below) = look(&mut self.all[down..].iter().copied(), after);
            above.reverse();
            let n = above.len() as u32;
            let anchor = match ask.from {
                From::Beside(_) | From::Start | From::End => None,
                _ if own.is_some() => Some(Anchored::Found(n)),
                _ => Some(Anchored::Hidden(n)),
            };
            let rows: Vec<u32> = above.into_iter().chain(own).chain(below).collect();
            Ok(Answer {
                first: self
                    .places
                    .then(|| rows.first().map_or(0, |row| list.partition_point(|n| n < row) as u64)),
                rows,
                anchor,
                stopped: (stopped_above, stopped_below),
                extent: if self.places {
                    Extent::Places(list.len() as u64)
                } else {
                    Extent::Number { rows: 0, least: true }
                },
                version: self.version,
            })
        }
    }

    /// Asks and answers until nothing is missing. Gives what the last answer with a place to show said, and how many questions there were.
    fn settle(block: &mut Block<u32>, store: &Store, seen: Range<u64>) -> (Taken, usize) {
        let (mut shown, mut asked) = (Taken::Rows, 0);
        while let Some(ask) = block.ask(seen.clone()) {
            asked += 1;
            assert!(asked < 400, "it asks for ever: {ask:?}");
            let taken = block.take(ask.number, store.answer(&ask));
            if matches!(taken, Taken::Show { .. } | Taken::Failed) {
                shown = taken;
            }
        }
        (shown, asked)
    }

    fn here(block: &Block<u32>) -> (u32, u32) {
        (block.rows[0], block.rows[block.rows.len() - 1])
    }

    #[test]
    fn rows_come_where_the_view_is() {
        let store = Store::new(0..50_000_000 / 100);
        let mut block = Block::default();
        assert_eq!((block.count(), block.is_empty()), (0, false));
        assert_eq!(settle(&mut block, &store, 0..40).1, 1);
        assert_eq!((block.count(), here(&block)), (500_000, (0, 500)));
        // Somebody scrolls near the end of what is here.
        assert_eq!(settle(&mut block, &store, 400..440).1, 1);
        assert_eq!(here(&block), (0, 1_000));
        // And drags the bar far away.
        assert_eq!(settle(&mut block, &store, 400_000..400_040).1, 1);
        assert_eq!(here(&block), (399_770, 400_270));
        assert_eq!(
            (block.at(400_000), block.at(5), block.place(&400_001)),
            (Some(&400_000), None, Some(400_001))
        );
        assert_eq!(settle(&mut block, &store, 399_770..399_810).1, 1);
        assert_eq!(here(&block), (399_270, 400_270));
        // The very last ones.
        assert_eq!(settle(&mut block, &store, 499_960..500_000).1, 1);
        assert_eq!(block.at(499_999), Some(&499_999));
        // A window without height needs nothing.
        assert_eq!(block.ask(0..0), None);
    }

    #[test]
    fn so_many_rows_are_kept_and_no_more() {
        for places in [true, false] {
            let store = Store {
                places,
                ..Store::new(0..20_000)
            };
            let mut block = Block::default();
            settle(&mut block, &store, 0..40);
            let mut key = 0;
            for _ in 0..150 {
                // The table stays at its row, also when rows above it go.
                while let Some(ask) = block.ask(block.place(&key).map(|top| top..top + 40).unwrap()) {
                    assert_eq!(block.take(ask.number, store.answer(&ask)), Taken::Rows);
                }
                let (first, last) = here(&block);
                assert!(block.rows.len() <= KEPT && (last - first + 1) as usize == block.rows.len());
                key = *block.at(block.place(&key).unwrap() + 100).unwrap();
            }
            assert!(here(&block).0 > 5_000, "{places}");
            settle(&mut block, &store, 0..40);
            assert!(here(&block).0 < 10_000, "{places}");
        }
    }

    #[test]
    fn dragging_the_bar_asks_only_for_where_it_is_now() {
        let store = Store::new(0..1_000_000);
        let mut block = Block::default();
        settle(&mut block, &store, 0..40);
        let first = block.ask(300_000..300_040).unwrap();
        assert_eq!(block.ask(300_100..300_140), None, "what is on its way helps");
        let second = block.ask(700_000..700_040).unwrap();
        assert_eq!(block.take(first.number, store.answer(&first)), Taken::Late);
        assert_eq!(block.take(second.number, store.answer(&second)), Taken::Rows);
        assert_eq!(block.at(700_020), Some(&700_020));
    }

    #[test]
    fn the_view_goes_where_somebody_wants_it() {
        let store = Store {
            every: 2,
            ..Store::new(0..10_000)
        };
        let show = |place, hidden| Taken::Show { place, hidden };
        for (to, want) in [
            (From::Start, show(0, false)),
            (From::End, show(4_999, false)),
            (From::Row(4_000), show(2_000, false)),
            (From::Row(4_001), show(2_001, true)),
            (From::Row(9_999), show(4_999, true)),
            (From::Time(6_000), show(3_000, true)),
            (From::Place(17), show(17, false)),
            (From::Row(20_000), Taken::Failed),
        ] {
            let mut block = Block::default();
            settle(&mut block, &store, 0..40);
            block.go(to.clone());
            let ask = block.ask(0..40).unwrap();
            assert_eq!(block.take(ask.number, store.answer(&ask)), want, "{to:?}");
        }
    }

    #[test]
    fn the_persons_wheel_wins_over_the_newest_rows() {
        let mut store = Store::new(0..3_000);
        let mut block = Block::default();
        block.restart(From::End);
        assert_eq!(
            settle(&mut block, &store, 0..0).0,
            Taken::Show {
                place: 2_999,
                hidden: false
            }
        );
        // New rows: the end is asked for, and before the answer comes the wheel turns.
        (store.all, store.version) = ((0..3_010).collect(), 2);
        block.go(From::End);
        let ask = block.ask(2_960..3_000).unwrap();
        assert_eq!((ask.from.clone(), ask.before), (From::End, PAGE));
        block.let_go();
        assert_eq!(block.take(ask.number, store.answer(&ask)), Taken::Late);
        // The new rows come in all the same, around the row at the top of the view.
        let ask = block.ask(2_900..2_940).unwrap();
        assert_eq!(ask.from, From::Row(2_900));
        assert_eq!(block.take(ask.number, store.answer(&ask)), Taken::Rows);
        assert_eq!((block.count(), block.at(2_900)), (3_010, Some(&2_900)));
        // Before the question was sent it is the same.
        block.go(From::End);
        block.let_go();
        assert_eq!(block.ask(2_900..2_940).unwrap().from, From::Row(2_900));
        // A jump to an event is the person's own wish. The wheel doesn't undo it.
        block.go(From::Row(5));
        block.let_go();
        assert_eq!(block.ask(2_900..2_940).unwrap().from, From::Row(5));
        // And without any rows something must come.
        let mut empty = Block::<u32>::default();
        empty.restart(From::End);
        empty.let_go();
        assert_eq!(empty.ask(0..0).unwrap().from, From::End);
    }

    #[test]
    fn a_list_that_is_not_read_to_its_end_says_so() {
        let looking = |found| Extent::Looking { found, looked: 5, of: 9 };
        let cases = [
            (Extent::Places(7), Number::exact(7)),
            (Extent::Number { rows: 7, least: false }, Number::exact(7)),
            (Extent::Number { rows: 7, least: true }, Number::at_least(7, "")),
            (looking(3), Number::at_least(3, "")),
            (looking(0), Number::not_known("the store is still looking")),
        ];
        for (extent, want) in cases {
            assert_eq!(extent.number(), want, "{extent:?}");
        }
    }

    #[test]
    fn fast_new_rows_do_not_keep_the_answer_away() {
        let mut store = Store::new(0..3_000);
        let mut block = Block::default();
        settle(&mut block, &store, 0..40);
        block.go(From::End);
        let ask = block.ask(0..40).unwrap();
        store.all.extend(3_000..3_005);
        block.go(From::End);
        assert_eq!(block.ask(0..40), None, "one is on its way");
        assert!(matches!(block.take(ask.number, store.answer(&ask)), Taken::Show { .. }));
        assert_eq!(block.ask(2_960..3_000).unwrap().from, From::End);
    }

    #[test]
    fn rows_of_two_states_never_stand_below_each_other() {
        let mut store = Store::new((0..3_000).map(|n| n * 2));
        let mut block = Block::default();
        settle(&mut block, &store, 0..40);
        let more = block.ask(400..440).unwrap();
        assert_eq!((more.from.clone(), more.after), (From::Beside(1_000), PAGE));
        // Rows come in between, and only then the store answers.
        (store.all, store.version) = ((0..6_000).collect(), 2);
        assert_eq!(block.take(more.number, store.answer(&more)), Taken::Rows);
        assert_eq!(here(&block), (0, 1_000));
        let ask = block.ask(400..440).unwrap();
        assert_eq!(ask.from, From::Row(800));
        assert_eq!(block.take(ask.number, store.answer(&ask)), Taken::Rows);
        assert_eq!((block.at(800), block.place(&801)), (Some(&800), Some(801)));
    }

    #[test]
    fn a_row_that_is_gone_leaves_the_view_where_it_was() {
        let mut store = Store::new(0..3_000);
        let mut block = Block::default();
        block.go(From::Row(1_500));
        settle(&mut block, &store, 1_480..1_520);
        (store.all, store.version) = ((0..3_000).filter(|n| !(1_400..1_490).contains(n)).collect(), 2);
        block.outdate();
        let (taken, asked) = settle(&mut block, &store, 1_480..1_520);
        assert_eq!((taken, asked), (Taken::Rows, 2));
        assert_eq!(here(&block), (1_150, 1_739));
    }

    #[test]
    fn a_search_that_takes_long_goes_on_where_it_stopped() {
        let store = Store {
            every: 5_000,
            looks: 1_000,
            places: false,
            ..Store::new(1..20_000)
        };
        let mut block = Block::default();
        let ask = block.ask(0..40).unwrap();
        block.take(ask.number, store.answer(&ask));
        assert_eq!((block.count(), block.is_empty()), (0, false), "nothing found yet isn't nothing");
        let asked = settle(&mut block, &store, 0..40).1;
        assert_eq!(
            (block.rows().copied().collect::<Vec<_>>(), asked),
            (vec![5_000, 10_000, 15_000], 19)
        );
        let none = Store { every: 100_000, ..store };
        block.restart(From::Start);
        settle(&mut block, &none, 0..40);
        assert!(block.is_empty());
    }

    #[test]
    fn a_failure_is_said_and_not_asked_again_and_again() {
        let store = Store::new(0..3_000);
        let mut block = Block::default();
        settle(&mut block, &store, 0..40);
        let ask = block.ask(400..440).unwrap();
        assert_eq!(
            block.take(ask.number, Err(Failure::Other("The disk is full.".into()))),
            Taken::Failed
        );
        assert_eq!(block.ask(400..440), None);
        assert_eq!(block.failure(), Some("The disk is full."));
        block.retry();
        assert_eq!(block.ask(400..440).unwrap().from, ask.from);
        // A jump that failed is the same jump again.
        block.go(From::Time(2_000));
        let ask = block.ask(400..440).unwrap();
        block.take(ask.number, Err(Failure::Other("No.".into())));
        block.retry();
        assert_eq!(block.ask(400..440).unwrap().from, From::Time(2_000));
        // New rows are a reason to try again.
        block.on_its_way = None;
        block.failure = Some("No.".into());
        block.outdate();
        assert!(block.ask(400..440).is_some());
    }

    #[test]
    fn a_store_that_does_not_keep_its_word_is_refused() {
        let store = Store::new(0..3_000);
        let mut block = Block::default();
        let ask = block.ask(0..40).unwrap();
        let mut answer = store.answer(&ask).unwrap();
        answer.rows.extend(501..504);
        assert_eq!(block.take(ask.number, Ok(answer)), Taken::Failed);
        assert_eq!(block.failure(), Some("The store sent 504 rows instead of at most 501."));
        // It says for ever that it stopped at the place where it began.
        block.restart(From::Start);
        settle(&mut block, &store, 0..40);
        let ask = block.ask(400..440).unwrap();
        let mut answer = store.answer(&ask).unwrap();
        (answer.rows, answer.stopped.1) = (Vec::new(), Some(500));
        assert_eq!(block.take(ask.number, Ok(answer)), Taken::Failed);
        assert_eq!(block.failure(), Some("The search doesn't get on."));
    }

    #[test]
    fn places_that_get_lost_leave_the_rows() {
        let mut store = Store::new(0..3_000);
        let mut block = Block::default();
        settle(&mut block, &store, 0..40);
        store.places = false;
        settle(&mut block, &store, 2_000..2_040);
        assert_eq!(block.failure(), None);
        assert!(block.count() > 0 && block.count() < 3_000);
    }

    #[test]
    fn whatever_somebody_does_the_rows_in_view_come() {
        let mut seed = 11_u64;
        let mut next = move |most: u64| {
            seed = seed * 16_807 % 2_147_483_647;
            seed % most
        };
        for round in 0..300 {
            let mut store = Store {
                every: [1, 3, 400][next(3) as usize],
                looks: [700, usize::MAX][next(2) as usize],
                places: next(2) == 0,
                ..Store::new((0..next(9_000) as u32).map(|n| n * 2))
            };
            if store.places {
                // Who knows the places has looked at everything.
                store.looks = usize::MAX;
            }
            let mut block = Block::default();
            let (mut top, mut late) = (0, None);
            for _ in 0..25 {
                match next(6) {
                    0 => top = next(block.count() + 1),
                    1 => top = (top + 30).min(block.count().saturating_sub(40)),
                    2 => block.go([From::Start, From::End, From::Time(next(9_000) as i64)][next(3) as usize].clone()),
                    3 => block.let_go(),
                    4 => {
                        // Rows come, some of them in between.
                        let more = next(50);
                        store.all.extend((0..more).map(|_| next(20_000) as u32));
                        store.all.sort_unstable();
                        store.all.dedup();
                        store.version += 1;
                        block.outdate();
                    }
                    _ => late = late.or_else(|| block.ask(top..top + 40)),
                }
                if next(3) == 0 {
                    if let Some(ask) = late.take() {
                        // The store answers with what it has now.
                        let held = block.at(top).copied();
                        let taken = block.take(ask.number, store.answer(&ask));
                        top = match taken {
                            Taken::Show { place, .. } => place.saturating_sub(20),
                            _ => held.and_then(|key| block.place(&key)).unwrap_or(top),
                        };
                    }
                }
            }
            if let Some(ask) = late {
                block.take(ask.number, store.answer(&ask));
            }
            block.outdate();
            // As the table does it: the view stays inside, and with its first row that is still there.
            for _ in 0..400 {
                top = top.min(block.count().saturating_sub(40));
                let Some(ask) = block.ask(top..top + 40) else { break };
                let held: Vec<(u64, u32)> = (top..top + 40).filter_map(|place| Some((place, *block.at(place)?))).collect();
                match block.take(ask.number, store.answer(&ask)) {
                    Taken::Show { place, .. } => top = place.saturating_sub(20),
                    Taken::Failed => panic!("round {round}: {:?}", block.failure()),
                    _ => {
                        let kept = held.iter().find_map(|(old, key)| Some((*old, block.place(key)?)));
                        top = kept.map_or(top, |(old, new)| (top + new).saturating_sub(old));
                    }
                }
            }
            top = top.min(block.count().saturating_sub(40));
            assert_eq!(block.ask(top..top + 40), None, "round {round}");
            let list = store.list();
            let rows: Vec<u32> = block.rows().copied().collect();
            let begin = rows.first().map_or(0, |row| list.partition_point(|n| n < row));
            assert_eq!(rows[..], list[begin..begin + rows.len()], "round {round}: no gap");
            if store.places {
                assert_eq!(block.count(), list.len() as u64, "round {round}");
                let seen = top..(top + 40).min(block.count());
                assert!(
                    seen.clone().all(|place| block.at(place) == list.get(place as usize)),
                    "round {round}"
                );
            } else {
                assert!(
                    rows.len() == list.len() || rows.len() >= 40,
                    "round {round}: {} of {}",
                    rows.len(),
                    list.len()
                );
            }
        }
    }
}
