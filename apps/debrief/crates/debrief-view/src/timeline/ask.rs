//! What a picture needs, and which question for it comes first. Whether it is asked is for [`super::known`] to say.

use super::counts::{Lane, Question, ALL};
use super::step::{Step, TILE};
use super::tiles::{Look, Tiles};
use super::view::{Span, View};
use std::ops::Range;

/// How many points wide the picture of the whole time is counted, whatever the width of the window.
const WHOLE: f32 = 1000.0;
/// The bars that a picture may have in all its lanes together.
pub const MOST: usize = 50_000;

/// What the timeline shows.
#[derive(Debug, Clone, Copy)]
pub struct Shown<'a> {
    /// The time.
    pub view: View,
    /// The width of the plot, in points.
    pub width: f32,
    /// The lanes in view.
    pub lanes: &'a [Lane],
    /// The lanes just above and below them.
    pub near: &'a [Lane],
}

impl<'a> Shown<'a> {
    /// The length of a bar in this picture.
    pub fn step(&self) -> Step {
        Step::for_picture(self.view.long(), self.width, self.lanes.len(), MOST)
    }

    /// The length of a bar in the picture of the whole time.
    pub fn whole(&self) -> Step {
        Step::for_picture(self.view.whole().long() as f64, WHOLE, 1, MOST)
    }

    /// The tiles of a step within a time, as far as there is data.
    fn tiles(&self, step: Step, span: Span) -> Range<i64> {
        span.common(self.view.whole()).map_or(0..0, |span| step.tiles(span))
    }

    /// The time that is seen, with half a picture on each side.
    fn wide(&self) -> Span {
        let (seen, half) = (self.view.seen(), (self.view.long() / 2.0) as i64);
        Span::new(seen.from().saturating_sub(half), seen.to().saturating_add(half))
    }

    /// All that is asked for. What is asked for is never forgotten, so nothing is asked in a circle.
    pub fn look(&self) -> Look<'a> {
        Look {
            wide: self.wide(),
            step: self.step(),
            whole: self.whole(),
            lanes: self.lanes,
            near: self.near,
        }
    }

    /// The most urgent question that the tiles leave open.
    pub fn needs(&self, tiles: &Tiles) -> Option<Question> {
        let (step, whole) = (self.step(), self.whole());
        let map = self.tiles(whole, self.view.whole());
        let seen = self.tiles(step, self.view.seen());
        let wide = self.tiles(step, self.wide());
        // First something coarse for every lane, then the fine picture, then what has changed, then what may be seen next.
        None.or_else(|| tiles.missing(whole, map.clone(), &[ALL], false))
            .or_else(|| tiles.missing(whole, map.clone(), self.lanes, false))
            .or_else(|| tiles.missing(step, seen.clone(), self.lanes, false))
            .or_else(|| tiles.missing(step, seen, self.lanes, true))
            .or_else(|| tiles.missing(whole, map.clone(), &[ALL], true))
            .or_else(|| tiles.missing(whole, map.clone(), self.lanes, true))
            .or_else(|| tiles.missing(step, wide, self.lanes, true))
            .or_else(|| tiles.missing(whole, map, self.near, true))
    }

    /// Why a lane in view, or the picture of the whole time, has no counts at some place, when the store said so.
    pub fn unknown<'t>(&self, tiles: &'t Tiles) -> Option<&'t str> {
        let (step, whole, seen) = (self.step(), self.whole(), self.view.seen());
        let why = |lane: Lane, step: Step, number: i64| tiles.get(lane, step, number)?.unknown.as_deref();
        let here = |lane: Lane, number: i64| match (tiles.get(lane, step, number), step.tile(number).common(seen)) {
            // What is drawn until the tile is there.
            (None, Some(span)) => whole.tiles(span).find_map(|number| why(lane, whole, number)),
            _ => why(lane, step, number),
        };
        let numbers = self.tiles(step, seen);
        let lanes = || {
            self.lanes
                .iter()
                .find_map(|lane| numbers.clone().find_map(|number| here(*lane, number)))
        };
        let map = || self.tiles(whole, self.view.whole()).find_map(|number| why(ALL, whole, number));
        lanes().or_else(map)
    }
}

/// Whether the answer to `at` gives at least half of what `needed` asks. With less it would hold up the rest for too long.
pub fn helps(at: &Question, needed: &Question) -> bool {
    let tiles = |q: &Question| (q.tiles.end - q.tiles.start).max(0) as usize;
    let both = at.tiles.end.min(needed.tiles.end) - at.tiles.start.max(needed.tiles.start);
    let lanes = needed.lanes.iter().filter(|lane| at.lanes.contains(lane)).count();
    at.step == needed.step && 2 * lanes * both.max(0) as usize >= needed.lanes.len() * tiles(needed)
}

/// The bars that a question can bring.
pub fn size(question: &Question) -> usize {
    (question.tiles.end.saturating_sub(question.tiles.start)).saturating_mul(TILE) as usize * question.lanes.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_that_brings_less_than_half_gives_way() {
        let question = |tiles, lanes: Range<u32>| Question {
            number: 1,
            step: Step::at_least(1e6),
            tiles,
            lanes: lanes.map(Lane).collect(),
        };
        let needed = question(0..4, 100..150);
        for (at, holds) in [
            (question(0..4, 99..149), true),
            (question(0..4, 51..101), false),
            (question(3..7, 100..150), false),
            (question(1..5, 100..150), true),
            (question(8..12, 100..150), false),
        ] {
            assert_eq!(helps(&at, &needed), holds, "{at:?}");
        }
    }
}
