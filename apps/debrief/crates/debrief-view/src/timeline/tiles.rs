//! The counts that were fetched. They are kept in tiles of 256 bars, up to a limit in bytes and in number.
//!
//! Nothing here goes through all tiles: what a change or a clean-up costs doesn't depend on how many there are.

use super::counts::{Bar, Lane, Mark, Question, Row, State, ALL, BARS_AT_ONCE, LANES_AT_ONCE};
use super::step::{Step, TILE};
use super::view::Span;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ops::Range;
use std::sync::Arc;

/// At most so many tiles are looked at in one clean-up. It is more than one answer can bring, so the limits hold.
const PORTION: usize = 4_096;
/// So many changes are remembered by themselves. Then the two oldest become one that covers both.
const CHANGES: usize = 64;
/// What a tile takes besides its bars: its key, its place in the table and its own fields.
const EMPTY: usize = 128;

/// One lane's counts for the time of a tile.
#[derive(Debug, Clone, PartialEq)]
pub struct Tile {
    /// The length of its bars. It can be longer than that of the tile, when the store has no finer ones.
    pub has: Step,
    /// Its bars in the order of time. One at an edge can reach beyond the tile.
    pub bars: Box<[Bar]>,
    /// Its marks in the order of time.
    pub marks: Box<[Mark]>,
    /// Whether its events are still being counted.
    pub counting: bool,
    /// Why nobody knows what it holds, when the store said so.
    pub unknown: Option<Unknown>,
    /// Whether the store had more marks than it could send, so that their numbers are the least there are.
    pub more_marks: bool,
    /// When its question was asked ([`Tiles::now`]).
    asked: u64,
}

/// Why a tile has no counts. It goes with the tile, so the next answer ends it and nobody has to remember that.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unknown {
    /// The store has no such lane any more. The next list is without it.
    Gone,
    /// The store could not read it.
    Why(Arc<str>),
}

impl Unknown {
    /// The words for a person. A lane that is gone needs none.
    pub fn why(&self) -> Option<&str> {
        match self {
            Self::Gone => None,
            Self::Why(why) => Some(why),
        }
    }
}

impl Tile {
    fn bytes(&self) -> usize {
        EMPTY + size_of_val(&*self.bars) + size_of_val(&*self.marks)
    }
}

type Key = (Lane, Step, i64);

/// What is needed now. It stays; the rest goes in the order in which it came.
#[derive(Debug, Clone, Copy)]
pub struct Look<'a> {
    /// The time that is seen, with its margins.
    pub wide: Span,
    /// The step of the picture.
    pub step: Step,
    /// The step that shows the whole time.
    pub whole: Step,
    /// The lanes in view.
    pub lanes: &'a [Lane],
    /// The lanes just above and below them.
    pub near: &'a [Lane],
}

impl Look<'_> {
    fn needs(&self, (lane, step, number): &Key) -> bool {
        let seen = || self.lanes.contains(lane);
        let whole = *step == self.whole && (*lane == ALL || seen() || self.near.contains(lane));
        whole || (*step == self.step && step.tile(*number).common(self.wide).is_some() && seen())
    }
}

/// What the clean-up did up to now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Cleaned {
    /// The tiles that it looked at.
    pub looked: u64,
    /// Those of them that it let go.
    pub gone: u64,
}

/// The tiles.
#[derive(Debug)]
pub struct Tiles {
    kept: HashMap<Key, Tile>,
    /// The tiles in the order in which they came, each once. What the clean-up found to be needed stands at the end again.
    order: VecDeque<Key>,
    /// How many tiles there are of a step.
    steps: BTreeMap<Step, usize>,
    /// The highest bar of a step: of one lane, and of all together.
    highest: HashMap<(Step, bool), u32>,
    bytes: usize,
    most_bytes: usize,
    most: usize,
    cleaned: Cleaned,
    /// It goes on with every change.
    now: u64,
    /// When which time changed, in that order.
    changes: VecDeque<(u64, Span)>,
    /// When somebody last wanted to try again.
    retried: u64,
}

impl Tiles {
    /// None yet, and at most this many bytes and this many of them.
    pub fn new(most_bytes: usize, most: usize) -> Self {
        // With room for all from the beginning: a table that grows moves all its tiles, and that would be a slow frame.
        let room = most + PORTION;
        Self {
            kept: HashMap::with_capacity(room),
            order: VecDeque::with_capacity(room),
            steps: BTreeMap::new(),
            highest: HashMap::new(),
            bytes: 0,
            most_bytes,
            most,
            cleaned: Cleaned::default(),
            now: 0,
            changes: VecDeque::new(),
            retried: 0,
        }
    }

    /// The bytes that they take.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// How many there are.
    pub fn many(&self) -> usize {
        self.kept.len()
    }

    /// What the clean-up did up to now.
    pub fn cleaned(&self) -> Cleaned {
        self.cleaned
    }

    /// The change that came last. A question that is asked now knows all up to it.
    pub fn now(&self) -> u64 {
        self.now
    }

    /// Forgets all, as when the numbers of the lanes are new.
    pub fn clear(&mut self) {
        *self = Self::new(self.most_bytes, self.most);
    }

    /// A tile.
    pub fn get(&self, lane: Lane, step: Step, tile: i64) -> Option<&Tile> {
        self.kept.get(&(lane, step, tile))
    }

    /// The highest bar of this step that was seen up to now. It never falls, so bars don't change their height while the picture moves.
    pub fn highest(&self, lane: Lane, step: Step) -> u32 {
        self.highest.get(&(step, lane == ALL)).copied().unwrap_or(1)
    }

    /// The steps of which there are tiles, from the nearest finer one down.
    pub fn finer(&self, than: Step) -> impl Iterator<Item = Step> + '_ {
        self.steps.range(..than).rev().map(|(step, _)| *step)
    }

    /// The steps of which there are tiles, from the nearest longer one up.
    pub fn longer(&self, than: Step) -> impl Iterator<Item = Step> + '_ {
        let after = (std::ops::Bound::Excluded(than), std::ops::Bound::Unbounded);
        self.steps.range(after).map(|(step, _)| *step)
    }

    /// Takes in the answer to this question, which was asked at this [`Tiles::now`]. What changed since then is old at once.
    pub fn take(&mut self, question: &Question, rows: Vec<Row>, asked: u64) {
        for (lane, mut row) in question.lanes.iter().zip(rows) {
            let has = match row.state {
                State::Coarser(step) => step,
                _ => question.step,
            };
            let unknown = match &row.state {
                State::NoSuchLane => Some(Unknown::Gone),
                State::NotKnown(why) => Some(Unknown::Why(why.as_str().into())),
                State::Exact | State::Coarser(_) | State::Counting { .. } => None,
            };
            // The drawing goes through them from left to right.
            row.bars.sort_unstable_by_key(|bar| bar.from);
            row.marks.sort_unstable_by_key(|mark| mark.at);
            let highest = row.bars.iter().map(|bar| bar.n).max().unwrap_or(0);
            let most = self.highest.entry((has, *lane == ALL)).or_insert(1);
            *most = highest.max(*most);
            for number in question.tiles.clone() {
                let span = question.step.tile(number);
                let bars = part(&row.bars, |bar| bar.from + has.micros() <= span.from(), |bar| bar.from < span.to());
                let marks = part(&row.marks, |mark| mark.at < span.from(), |mark| mark.at < span.to());
                let tile = Tile {
                    has,
                    bars: bars.into(),
                    marks: marks.into(),
                    counting: matches!(row.state, State::Counting { .. }),
                    unknown: unknown.clone(),
                    more_marks: row.more_marks,
                    asked,
                };
                self.put((*lane, question.step, number), tile);
            }
        }
    }

    fn put(&mut self, key: Key, tile: Tile) {
        self.bytes += tile.bytes();
        match self.kept.insert(key, tile) {
            Some(before) => self.bytes -= before.bytes(),
            None => {
                *self.steps.entry(key.1).or_default() += 1;
                self.order.push_back(key);
            }
        }
    }

    /// The events of this time changed.
    pub fn changed(&mut self, span: Span) {
        self.now += 1;
        self.changes.push_back((self.now, span));
        if self.changes.len() > CHANGES {
            if let (Some((_, a)), Some((at, b))) = (self.changes.pop_front(), self.changes.pop_front()) {
                let both = Span::new(a.from().min(b.from()), a.to().max(b.to()));
                self.changes.push_front((at, both));
            }
        }
    }

    /// What the store could not say is asked once more.
    pub fn retry(&mut self) {
        self.now += 1;
        self.retried = self.now;
    }

    /// Whether the events of a tile changed since it was asked for. It is drawn until the new one comes.
    fn is_old(&self, (_, step, number): &Key, tile: &Tile) -> bool {
        let since = self.changes.iter().rev().take_while(|(at, _)| *at > tile.asked);
        let mut spans = since.map(|(_, span)| span);
        spans.any(|span| step.tile(*number).common(*span).is_some())
    }

    /// The tiles and lanes that are not there, as one question without a number. With `old`, those that are there and old count too. It is never
    /// more than the store answers at once: the rest is missing again when this has come.
    pub fn missing(&self, step: Step, tiles: Range<i64>, lanes: &[Lane], old: bool) -> Option<Question> {
        let lacks = |lane: Lane, number: i64| match self.get(lane, step, number) {
            None => true,
            Some(tile) if tile.unknown.is_some() && tile.asked < self.retried => true,
            Some(tile) => tile.counting || (old && self.is_old(&(lane, step, number), tile)),
        };
        let mut found: Option<Range<i64>> = None;
        let mut which = Vec::new();
        for lane in lanes {
            if which.len() == LANES_AT_ONCE {
                break;
            }
            for number in tiles.clone().filter(|number| lacks(*lane, *number)) {
                let all = found.get_or_insert(number..number + 1);
                *all = all.start.min(number)..all.end.max(number + 1);
                if which.last() != Some(lane) {
                    which.push(*lane);
                }
            }
        }
        found.map(|tiles| Question {
            number: 0,
            step,
            tiles: tiles.start..tiles.end.min(tiles.start + BARS_AT_ONCE / TILE),
            lanes: which,
        })
    }

    /// Lets go of the oldest tiles that nobody needs now, when there are too many. It looks at a limited number, whatever there is; the rest
    /// waits for the next time.
    pub fn trim(&mut self, look: Look<'_>) {
        for _ in 0..PORTION {
            if self.bytes <= self.most_bytes && self.kept.len() <= self.most {
                break;
            }
            let Some(key) = self.order.pop_front() else { break };
            self.cleaned.looked += 1;
            if look.needs(&key) {
                self.order.push_back(key);
                continue;
            }
            let Some(tile) = self.kept.remove(&key) else { continue };
            self.cleaned.gone += 1;
            self.bytes -= tile.bytes();
            if let Some(count) = self.steps.get_mut(&key.1) {
                *count -= 1;
                if *count == 0 {
                    self.steps.remove(&key.1);
                }
            }
        }
    }
}

/// What stands between the last one `before` a time and the last one still `within` it, in a list that is in order.
fn part<T>(all: &[T], before: impl Fn(&T) -> bool, within: impl Fn(&T) -> bool) -> &[T] {
    let first = all.partition_point(before);
    let last = all.partition_point(within).max(first);
    &all[first..last]
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;

    const SECOND: i64 = 1_000_000;

    fn step(seconds: i64) -> Step {
        Step::at_least((seconds * SECOND) as f64)
    }

    fn tiles() -> Tiles {
        Tiles::new(1 << 20, 1_000)
    }

    fn question(step: Step, tiles: Range<i64>, lanes: &[u32]) -> Question {
        Question {
            number: 1,
            step,
            tiles,
            lanes: lanes.iter().copied().map(Lane).collect(),
        }
    }

    /// A lane with these bars, in seconds.
    fn row(state: State, bars: &[i64]) -> Row {
        let bar = |s: &i64| Bar {
            from: s * SECOND,
            n: 3,
            warnings: 0,
            errors: 0,
        };
        Row {
            state,
            bars: bars.iter().map(bar).collect(),
            marks: vec![],
            more_marks: false,
        }
    }

    fn froms(tiles: &Tiles, lane: u32, step: Step, tile: i64) -> Option<Vec<i64>> {
        let tile = tiles.get(Lane(lane), step, tile)?;
        Some(tile.bars.iter().map(|bar| bar.from / SECOND).collect())
    }

    #[test]
    fn an_answer_is_cut_into_tiles_and_a_lane_without_events_is_known_too() {
        let mut tiles = tiles();
        let rows = vec![row(State::Exact, &[256, 0, 255]), row(State::Exact, &[])];
        tiles.take(&question(step(1), 0..2, &[1, 2]), rows, 0);
        assert_eq!(froms(&tiles, 1, step(1), 0), Some(vec![0, 255]), "in the order of time");
        assert_eq!(froms(&tiles, 1, step(1), 1), Some(vec![256]));
        assert_eq!(froms(&tiles, 2, step(1), 1), Some(vec![]), "no events is an answer");
        assert_eq!(froms(&tiles, 1, step(1), 2), None);
        assert_eq!(tiles.missing(step(1), 0..2, &[Lane(1), Lane(2)], true), None);
    }

    #[test]
    fn a_longer_bar_stands_in_both_tiles_that_it_reaches() {
        let mut tiles = tiles();
        // Bars of ten seconds in tiles of 256: the one from 250 to 260 lies in two.
        let rows = vec![row(State::Coarser(step(10)), &[240, 250, 260])];
        tiles.take(&question(step(1), 0..2, &[1]), rows, 0);
        assert_eq!(froms(&tiles, 1, step(1), 0), Some(vec![240, 250]));
        assert_eq!(froms(&tiles, 1, step(1), 1), Some(vec![250, 260]));
        assert_eq!(tiles.get(Lane(1), step(1), 0).unwrap().has, step(10));
        assert_eq!(
            tiles.missing(step(1), 0..2, &[Lane(1)], true),
            None,
            "there is no finer one, so nobody asks again"
        );
    }

    #[test]
    fn each_lane_has_a_state_of_its_own() {
        let mut tiles = tiles();
        let states = [
            State::Exact,
            State::Coarser(step(10)),
            State::Counting { done: 1, of: 2 },
            State::NotKnown("No".into()),
            State::NoSuchLane,
        ];
        let rows = states.into_iter().map(|state| row(state, &[])).collect();
        tiles.take(&question(step(1), 0..1, &[0, 1, 2, 3, 4]), rows, 0);
        let got = [0, 1, 2, 3, 4].map(|lane| {
            let tile = tiles.get(Lane(lane), step(1), 0).unwrap();
            (tile.has == step(1), tile.counting, tile.unknown.is_some())
        });
        let want = [
            (true, false, false),
            (false, false, false),
            (true, true, false),
            (true, false, true),
            (true, false, true),
        ];
        assert_eq!(got, want);
        let lanes = [0, 1, 2, 3, 4].map(Lane);
        assert_eq!(tiles.missing(step(1), 0..1, &lanes, true).unwrap().lanes, [Lane(2)]);
        tiles.retry();
        assert_eq!(
            tiles.missing(step(1), 0..1, &lanes, true).unwrap().lanes,
            [Lane(2), Lane(3), Lane(4)]
        );
    }

    #[test]
    fn only_what_is_missing_is_asked_for() {
        let mut tiles = tiles();
        let none = |many: usize| vec![row(State::Exact, &[]); many];
        tiles.take(&question(step(1), 2..4, &[1, 2]), none(2), 0);
        let lanes = [Lane(1), Lane(2), Lane(3)];
        let missing = tiles.missing(step(1), 2..4, &lanes, false).unwrap();
        assert_eq!((missing.tiles, missing.lanes), (2..4, vec![Lane(3)]));
        let missing = tiles.missing(step(1), 3..6, &lanes[..2], false).unwrap();
        assert_eq!((missing.tiles, missing.lanes), (4..6, lanes[..2].to_vec()));
        // What is old is missing only when somebody asks for that.
        tiles.changed(Span::new(3 * 256 * SECOND, 3 * 256 * SECOND + 1));
        assert_eq!(tiles.missing(step(1), 2..4, &lanes[..2], false), None);
        assert_eq!(tiles.missing(step(1), 2..4, &lanes[..2], true).unwrap().tiles, 3..4);
        tiles.take(&question(step(1), 3..4, &[1, 2]), none(2), tiles.now());
        assert_eq!(tiles.missing(step(1), 2..4, &lanes[..2], true), None);
    }

    #[test]
    fn a_question_is_never_more_than_the_store_answers_at_once() {
        let tiles = tiles();
        let lanes: Vec<Lane> = (0..450).map(Lane).collect();
        let first = tiles.missing(step(1), 5..100, &lanes, false).unwrap();
        assert_eq!(first.lanes, lanes[..LANES_AT_ONCE]);
        assert_eq!(first.tiles, 5..20);
        assert!((first.tiles.end - first.tiles.start) * TILE <= BARS_AT_ONCE);
    }

    #[test]
    fn what_changed_while_it_was_counted_is_old_at_once() {
        let mut tiles = tiles();
        let asked = tiles.now();
        tiles.changed(Span::new(300 * SECOND, 301 * SECOND));
        tiles.take(&question(step(1), 0..2, &[1]), vec![row(State::Exact, &[1])], asked);
        assert_eq!(tiles.missing(step(1), 0..2, &[Lane(1)], true).unwrap().tiles, 1..2);
    }

    #[test]
    fn many_changes_are_remembered_in_little_room_and_none_is_lost() {
        let mut tiles = tiles();
        tiles.take(&question(step(1), 0..10, &[1]), vec![row(State::Exact, &[])], 0);
        tiles.changed(Span::new(0, 1));
        // A followed log: each second the next one.
        for second in 0..1_000 {
            let from = (5 * 256 + second % 256) * SECOND;
            tiles.changed(Span::new(from, from + SECOND));
        }
        assert_eq!(tiles.changes.len(), CHANGES);
        let old = |n: i64| tiles.missing(step(1), n..n + 1, &[Lane(1)], true).is_some();
        assert!(old(0) && old(5) && !old(6));
    }

    /// Thin lanes: each tile is nearly empty, so the number is the limit and not the bytes.
    fn full(tiles: &mut Tiles, lanes: Range<u32>) {
        for lane in lanes {
            tiles.take(&question(step(1), 0..10, &[lane]), vec![row(State::Exact, &[])], 0);
        }
    }

    fn look(lanes: &[Lane]) -> Look<'_> {
        Look {
            wide: Span::new(0, 512 * SECOND),
            step: step(1),
            whole: step(3600),
            lanes,
            near: &[],
        }
    }

    #[test]
    fn a_clean_up_looks_at_a_portion_whatever_there_is() {
        let mut tiles = Tiles::new(1 << 30, 1_000);
        full(&mut tiles, 0..2_000);
        assert_eq!(tiles.many(), 20_000);
        for turn in 1..=4 {
            tiles.trim(look(&[Lane(0)]));
            assert_eq!(tiles.cleaned().looked, turn * PORTION as u64);
        }
        tiles.trim(look(&[Lane(0)]));
        assert_eq!(tiles.many(), 1_000, "the limit holds after a few frames");
        let before = tiles.cleaned();
        tiles.trim(look(&[Lane(0)]));
        assert_eq!(tiles.cleaned(), before, "nothing to do");
    }

    #[test]
    fn one_answer_never_brings_more_than_a_clean_up_takes() {
        assert!(LANES_AT_ONCE as i64 * (BARS_AT_ONCE / TILE) <= PORTION as i64);
    }

    #[test]
    fn what_is_needed_stays_and_the_oldest_goes_first() {
        let whole = step(3600);
        let mut tiles = Tiles::new(100 * EMPTY, 1_000);
        for lane in 0..5 {
            tiles.take(&question(whole, 0..1, &[lane]), vec![row(State::Exact, &[])], 0);
        }
        full(&mut tiles, 0..20);
        let lanes: Vec<Lane> = (0..5).map(Lane).collect();
        tiles.trim(look(&lanes));
        assert!(tiles.bytes() <= 100 * EMPTY, "{}", tiles.bytes());
        for lane in &lanes {
            assert!(tiles.get(*lane, step(1), 0).is_some(), "what is seen stays");
            assert!(tiles.get(*lane, whole, 0).is_some(), "the picture of the whole time stays");
        }
        assert!(tiles.get(Lane(0), step(1), 9).is_none(), "the time far away goes");
        assert!(tiles.get(Lane(5), step(1), 0).is_none() && tiles.get(Lane(19), step(1), 0).is_some());
        let counted: usize = tiles.kept.values().map(Tile::bytes).sum();
        assert_eq!(tiles.bytes(), counted);
        assert_eq!(tiles.steps.values().sum::<usize>(), tiles.many());
        assert_eq!(tiles.order.len(), tiles.many());
    }

    #[test]
    fn the_highest_bar_never_falls_and_all_lanes_together_have_their_own() {
        let mut tiles = tiles();
        let mut first = row(State::Exact, &[1]);
        first.bars[0].n = 50;
        tiles.take(&question(step(1), 0..1, &[1]), vec![first], 0);
        tiles.take(&question(step(1), 0..1, &[1]), vec![row(State::Exact, &[1])], 0);
        assert_eq!((tiles.highest(Lane(7), step(1)), tiles.highest(ALL, step(1))), (50, 1));
    }
}
