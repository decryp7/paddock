//! The counts that were fetched. They are kept in tiles of 256 bars, up to a limit in bytes.

use super::counts::{Answer, Bar, Lane, Mark, Question, State, ALL};
use super::step::Step;
use super::view::Span;
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;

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
    /// Whether its events changed since. It is drawn until the new one comes.
    pub old: bool,
}

impl Tile {
    fn bytes(&self) -> usize {
        EMPTY + size_of_val(&*self.bars) + size_of_val(&*self.marks)
    }
}

type Key = (Lane, Step, i64);

/// Where a person looks: tiles far from it go first.
#[derive(Debug, Clone, Copy)]
pub struct Look<'a> {
    /// The time that is seen.
    pub seen: Span,
    /// The step of the picture.
    pub step: Step,
    /// The step that shows the whole time. Its tiles stay as long as their lanes are near.
    pub whole: Step,
    /// The lanes in view.
    pub lanes: &'a [Lane],
}

/// The tiles.
#[derive(Debug)]
pub struct Tiles {
    kept: HashMap<Key, Tile>,
    /// How many tiles there are of a step.
    steps: BTreeMap<Step, usize>,
    /// The highest bar of a step: of one lane, and of all together.
    highest: HashMap<(Step, bool), u32>,
    bytes: usize,
    most: usize,
}

impl Tiles {
    /// None yet, and at most this many bytes of them.
    pub fn new(most: usize) -> Self {
        Self {
            kept: HashMap::new(),
            steps: BTreeMap::new(),
            highest: HashMap::new(),
            bytes: 0,
            most,
        }
    }

    /// The bytes that they take.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Forgets all, as when the list of lanes is another one.
    pub fn clear(&mut self) {
        *self = Self::new(self.most);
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

    /// Takes in the answer to this question. `old`: what it counted has changed since.
    pub fn take(&mut self, question: &Question, answer: Answer, old: Option<Span>) {
        let counting = matches!(answer.state, State::Counting { .. });
        let mut lanes: HashMap<Lane, _> = answer.lanes.into_iter().collect();
        for lane in &question.lanes {
            let mut counts = lanes.remove(lane).unwrap_or_default();
            // The drawing goes through them from left to right.
            counts.bars.sort_unstable_by_key(|bar| bar.from);
            counts.marks.sort_unstable_by_key(|mark| mark.at);
            let highest = counts.bars.iter().map(|bar| bar.n).max().unwrap_or(0);
            let most = self.highest.entry((answer.step, *lane == ALL)).or_insert(1);
            *most = highest.max(*most);
            for number in question.tiles.clone() {
                let span = question.step.tile(number);
                let bars = part(
                    &counts.bars,
                    |bar| bar.from + answer.step.micros() <= span.from(),
                    |bar| bar.from < span.to(),
                );
                let marks = part(&counts.marks, |mark| mark.at < span.from(), |mark| mark.at < span.to());
                let tile = Tile {
                    has: answer.step,
                    bars: bars.into(),
                    marks: marks.into(),
                    counting,
                    old: old.is_some_and(|old| old.common(span).is_some()),
                };
                self.put((*lane, question.step, number), tile);
            }
        }
    }

    fn put(&mut self, key: Key, tile: Tile) {
        self.bytes += tile.bytes();
        match self.kept.insert(key, tile) {
            Some(before) => self.bytes -= before.bytes(),
            None => *self.steps.entry(key.1).or_default() += 1,
        }
    }

    /// The events of this time changed.
    pub fn changed(&mut self, span: Span) {
        for ((_, step, number), tile) in &mut self.kept {
            tile.old |= step.tile(*number).common(span).is_some();
        }
    }

    /// The tiles and lanes that are not there, as one question without a number. With `old`, those that are there and old count too.
    pub fn missing(&self, step: Step, tiles: Range<i64>, lanes: &[Lane], old: bool) -> Option<Question> {
        let lacks = |lane: Lane, number: i64| match self.get(lane, step, number) {
            None => true,
            Some(tile) => tile.counting || (old && tile.old),
        };
        let mut found: Option<Range<i64>> = None;
        let mut which = Vec::new();
        for lane in lanes {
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
            tiles,
            lanes: which,
        })
    }

    /// Lets go of the farthest tiles until the rest has room again.
    pub fn trim(&mut self, look: Look<'_>) {
        if self.bytes <= self.most {
            return;
        }
        let ends = (look.lanes.iter().min(), look.lanes.iter().max());
        let screen = look.lanes.len().max(1) as f64;
        let far = |(lane, step, number): &Key| -> f64 {
            let lanes = match ends {
                _ if *lane == ALL => 0.0,
                (Some(first), Some(last)) => f64::from(first.0.saturating_sub(lane.0).max(lane.0.saturating_sub(last.0))) / screen,
                _ => 0.0,
            };
            if *step == look.whole {
                return lanes;
            }
            let span = step.tile(*number);
            let away = (look.seen.from() - span.to()).max(span.from() - look.seen.to()).max(0);
            let zoom = (step.micros() as f64 / look.step.micros() as f64).log2().abs();
            lanes + zoom + away as f64 / look.seen.long() as f64
        };
        let mut all: Vec<(f64, Key)> = self.kept.keys().map(|key| (far(key), *key)).collect();
        all.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
        // A little more than needed, so that the next answer doesn't sort everything again.
        let enough = self.most / 10 * 9;
        for (_, key) in all {
            if self.bytes <= enough {
                break;
            }
            let Some(tile) = self.kept.remove(&key) else { continue };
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
    use super::super::counts::{Counts, Tone};
    use super::*;

    const SECOND: i64 = 1_000_000;

    fn step(seconds: i64) -> Step {
        Step::at_least((seconds * SECOND) as f64)
    }

    fn question(step: Step, tiles: Range<i64>, lanes: &[u32]) -> Question {
        Question {
            number: 1,
            step,
            tiles,
            lanes: lanes.iter().copied().map(Lane).collect(),
        }
    }

    /// Lane 1 with these bars, in seconds.
    fn answer(has: Step, state: State, bars: &[i64]) -> Answer {
        let bar = |s: &i64| Bar {
            from: s * SECOND,
            n: 3,
            tone: Tone::Plain,
        };
        Answer {
            question: 1,
            version: 1,
            state,
            step: has,
            lanes: vec![(
                Lane(1),
                Counts {
                    bars: bars.iter().map(bar).collect(),
                    marks: vec![],
                },
            )],
        }
    }

    fn froms(tiles: &Tiles, lane: u32, step: Step, tile: i64) -> Option<Vec<i64>> {
        let tile = tiles.get(Lane(lane), step, tile)?;
        Some(tile.bars.iter().map(|bar| bar.from / SECOND).collect())
    }

    #[test]
    fn an_answer_is_cut_into_tiles_and_a_lane_without_events_is_known_too() {
        let mut tiles = Tiles::new(1 << 20);
        tiles.take(
            &question(step(1), 0..2, &[1, 2]),
            answer(step(1), State::Exact, &[256, 0, 255]),
            None,
        );
        assert_eq!(froms(&tiles, 1, step(1), 0), Some(vec![0, 255]), "in the order of time");
        assert_eq!(froms(&tiles, 1, step(1), 1), Some(vec![256]));
        assert_eq!(froms(&tiles, 2, step(1), 1), Some(vec![]), "no events is an answer");
        assert_eq!(froms(&tiles, 1, step(1), 2), None);
        assert_eq!(tiles.missing(step(1), 0..2, &[Lane(1), Lane(2)], true), None);
    }

    #[test]
    fn a_longer_bar_stands_in_both_tiles_that_it_reaches() {
        let mut tiles = Tiles::new(1 << 20);
        // Bars of ten seconds in tiles of 256: the one from 250 to 260 lies in two.
        tiles.take(
            &question(step(1), 0..2, &[1]),
            answer(step(10), State::Coarser, &[240, 250, 260]),
            None,
        );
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
    fn only_what_is_missing_is_asked_for() {
        let mut tiles = Tiles::new(1 << 20);
        tiles.take(&question(step(1), 2..4, &[1, 2]), answer(step(1), State::Exact, &[]), None);
        let lanes = [Lane(1), Lane(2), Lane(3)];
        let missing = tiles.missing(step(1), 2..4, &lanes, false).unwrap();
        assert_eq!((missing.tiles, missing.lanes), (2..4, vec![Lane(3)]));
        let missing = tiles.missing(step(1), 3..6, &lanes[..2], false).unwrap();
        assert_eq!((missing.tiles, missing.lanes), (4..6, lanes[..2].to_vec()));
        // What is still being counted is missing; what is old only when somebody asks for that.
        tiles.take(
            &question(step(1), 2..3, &[1]),
            answer(step(1), State::Counting { done: 1, of: 2 }, &[]),
            None,
        );
        assert_eq!(tiles.missing(step(1), 2..4, &lanes[..2], false).unwrap().lanes, [Lane(1)]);
        tiles.take(&question(step(1), 2..3, &[1]), answer(step(1), State::Exact, &[]), None);
        tiles.changed(Span::new(3 * 256 * SECOND, 3 * 256 * SECOND + 1));
        assert_eq!(tiles.missing(step(1), 2..4, &lanes[..2], false), None);
        assert_eq!(tiles.missing(step(1), 2..4, &lanes[..2], true).unwrap().tiles, 3..4);
    }

    #[test]
    fn what_changed_while_it_was_counted_is_old_at_once() {
        let mut tiles = Tiles::new(1 << 20);
        let late = Span::new(300 * SECOND, 301 * SECOND);
        tiles.take(&question(step(1), 0..2, &[1]), answer(step(1), State::Exact, &[1]), Some(late));
        let old = [0, 1].map(|n| tiles.get(Lane(1), step(1), n).unwrap().old);
        assert_eq!(old, [false, true]);
    }

    #[test]
    fn the_farthest_tiles_go_first_and_the_limit_holds() {
        let mut tiles = Tiles::new(100 * EMPTY);
        let lanes: Vec<Lane> = (0..5).map(Lane).collect();
        let whole = step(3600);
        let look = |tiles: &mut Tiles| {
            let seen = step(1).tile(0);
            tiles.trim(Look {
                seen,
                step: step(1),
                whole,
                lanes: &lanes,
            });
        };
        for lane in 0..5 {
            tiles.take(&question(whole, 0..1, &[lane]), answer(whole, State::Exact, &[]), None);
            tiles.take(&question(step(1), 0..40, &[lane]), answer(step(1), State::Exact, &[]), None);
            look(&mut tiles);
        }
        assert!(tiles.bytes() <= 100 * EMPTY, "{}", tiles.bytes());
        for lane in &lanes {
            assert!(tiles.get(*lane, step(1), 0).is_some(), "what is seen stays");
            assert!(tiles.get(*lane, whole, 0).is_some(), "the picture of the whole time stays");
        }
        assert!(tiles.get(Lane(4), step(1), 39).is_none());
        let counted: usize = tiles.kept.values().map(Tile::bytes).sum();
        assert_eq!(tiles.bytes(), counted);
        assert_eq!(tiles.steps.values().sum::<usize>(), tiles.kept.len());
    }

    #[test]
    fn the_highest_bar_never_falls_and_all_lanes_together_have_their_own() {
        let mut tiles = Tiles::new(1 << 20);
        let mut first = answer(step(1), State::Exact, &[1]);
        first.lanes[0].1.bars[0].n = 50;
        tiles.take(&question(step(1), 0..1, &[1]), first, None);
        tiles.take(&question(step(1), 0..1, &[1]), answer(step(1), State::Exact, &[1]), None);
        assert_eq!((tiles.highest(Lane(7), step(1)), tiles.highest(ALL, step(1))), (50, 1));
    }
}
