//! What is drawn of a lane: from the tiles that are there, whatever their step is. Nothing here waits for an answer.

use super::counts::{Bar, Lane};
use super::step::Step;
use super::tiles::{Tile, Tiles};
use super::view::{Span, View};
use crate::number::Number;

/// The most tiles of a finer step that are added up for one longer tile.
const FOLD: usize = 16;
/// Marks within a time that is at least so many points wide become one.
const MERGE: f32 = 12.0;
/// Half the width of a mark's sign, and the room between it and its number.
const SIGN: f32 = 8.0;
/// Half the width of the sign itself, with its edge. It stays so far inside its cell, so two signs never lie over each other.
pub const HALF: f32 = 5.0;
/// So far beside the middle of a mark the pointer still means it, in points.
const NEAR: f32 = 12.0;
/// The least height of the part of a bar that says "warnings", in points.
const PART: f32 = 1.0;
/// The least height of a bar with an error, and of its part that says "errors". The first error of a lane is often the one that matters, and a
/// point of red among points of yellow isn't seen.
const ERROR: f32 = 3.0;
/// The width of a digit of the number, in points.
const DIGIT: f32 = 6.0;

/// A rectangle of a lane: bars of one height that stand side by side.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Block {
    /// Its left side, in points.
    pub from: f32,
    /// Its right side.
    pub to: f32,
    /// Its height, in points.
    pub high: f32,
    /// It is made of longer bars than the picture should have, or of counts that are old or not complete.
    pub rough: bool,
}

/// Marks at one place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sign {
    /// Its middle, in points.
    pub x: f32,
    /// The most important kind.
    pub kind: u8,
    /// How many events it stands for. In words only through [`Sign::number`].
    pub n: u32,
    /// Whether there can be more: the store could not send all marks, or still counts.
    pub more: bool,
    /// Whether its number has room.
    pub says: bool,
    /// The time of the first event of that kind.
    pub at: i64,
}

impl Sign {
    /// How many events it stands for, for a text.
    pub fn number(&self) -> Number {
        if self.more {
            Number::at_least(self.n.into(), "not all marks are here")
        } else {
            Number::exact(self.n.into())
        }
    }
}

/// A picture of one lane.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LanePicture {
    /// The bars, each with all its events.
    pub blocks: Vec<Block>,
    /// What lies over the lower part of the bars: as high as a bar of so many warnings and errors.
    pub warnings: Vec<Block>,
    /// What lies over that: the part of the errors. So one error looks different from many.
    pub errors: Vec<Block>,
    /// The marks.
    pub signs: Vec<Sign>,
    /// Where nothing is there yet.
    pub gaps: Vec<(f32, f32)>,
    /// Where the store could not say what there is.
    pub unknown: Vec<(f32, f32)>,
    /// The tiles that were looked up.
    pub looked: usize,
}

impl LanePicture {
    /// The sign that a pointer at this place means: the nearest one, when one is near enough for a hand.
    pub fn sign_at(&self, x: f32) -> Option<&Sign> {
        let far = |sign: &&Sign| (sign.x - x).abs();
        let near = self.signs.iter().filter(|sign| far(sign) <= NEAR);
        near.min_by(|a, b| far(a).total_cmp(&far(b)))
    }
}

/// How lanes are drawn.
#[derive(Debug, Clone, Copy)]
pub struct Pen {
    /// The time that is seen.
    pub view: View,
    /// The width of the plot, in points.
    pub width: f32,
    /// The length of a bar that the picture should have.
    pub step: Step,
    /// The height of the highest bar, in points.
    pub high: f32,
    /// The pixels of a point.
    pub scale: f32,
}

impl Pen {
    /// Draws a lane.
    pub fn lane(&self, tiles: &Tiles, lane: Lane) -> LanePicture {
        let mut drawing = Drawing {
            pen: self,
            tiles,
            lane,
            seen: self.view.seen(),
            marks: Vec::new(),
            picture: LanePicture::default(),
        };
        for number in self.step.tiles(drawing.seen) {
            drawing.tile(number);
        }
        let Drawing { marks, mut picture, .. } = drawing;
        let cell = Step::at_least(self.view.long() * f64::from(MERGE) / f64::from(self.width.max(1.0)));
        picture.signs = self.signs(marks, cell);
        picture
    }

    /// Makes one sign of the marks within a cell of time. Cells begin at whole steps, so the signs hold still while the picture moves. A sign
    /// shows the most important kind, at the place of the first of that kind. Marks come in the order of time.
    fn signs(&self, marks: Vec<Sign>, cell: Step) -> Vec<Sign> {
        let mut signs: Vec<Sign> = Vec::new();
        let mut ends = i64::MIN;
        for mark in marks {
            match signs.last_mut() {
                Some(last) if mark.at < ends => {
                    last.n = last.n.saturating_add(mark.n);
                    last.more |= mark.more;
                    if mark.kind < last.kind {
                        (last.kind, last.x, last.at) = (mark.kind, mark.x, mark.at);
                    }
                }
                _ => {
                    ends = cell.bar(mark.at).to();
                    signs.push(mark);
                }
            }
        }
        for sign in &mut signs {
            let cell = cell.bar(sign.at);
            let (from, to) = (
                self.view.x(cell.from(), self.width) + HALF,
                self.view.x(cell.to(), self.width) - HALF,
            );
            // A cell is at least `MERGE` wide, so there is room between the two.
            sign.x = sign.x.max(from).min(to);
        }
        for i in 0..signs.len() {
            let Sign { x, n, more, .. } = signs[i];
            let letters = n.max(1).ilog10() + 1 + u32::from(more);
            let next = signs.get(i + 1).map_or(self.width, |next| next.x - SIGN);
            signs[i].says = (n > 1 || more) && x + SIGN + letters as f32 * DIGIT <= next;
        }
        signs
    }

    /// A place on a whole pixel. Otherwise the edges of the bars shimmer while the picture moves.
    fn snap(&self, at: i64) -> f32 {
        (self.view.x(at, self.width) * self.scale).round() / self.scale
    }

    /// The left and the right side of a time.
    fn piece(&self, span: Span) -> (f32, f32) {
        (self.snap(span.from()).max(0.0), self.snap(span.to()).min(self.width))
    }

    /// The height of a bar, and of the part of it that says "errors": by the logarithm, so that one event is seen beside ten thousand. So the
    /// part is as high as a bar of so many events, and 300 errors among 10,000 events look different from 10.
    fn height(&self, n: u32, highest: f32) -> f32 {
        let share = if highest > 0.0 { (n.max(1) as f32).ln() / highest } else { 1.0 };
        1.0 + ((self.high - 1.0) * share.min(1.0)).round()
    }
}

struct Drawing<'a> {
    pen: &'a Pen,
    tiles: &'a Tiles,
    lane: Lane,
    seen: Span,
    marks: Vec<Sign>,
    picture: LanePicture,
}

impl Drawing<'_> {
    fn get(&mut self, step: Step, number: i64) -> Option<&Tile> {
        self.picture.looked += 1;
        self.tiles.get(self.lane, step, number)
    }

    fn tile(&mut self, number: i64) {
        let Some(span) = self.pen.step.tile(number).common(self.seen) else {
            return;
        };
        let tiles = self.tiles;
        self.picture.looked += 1;
        match tiles.get(self.lane, self.pen.step, number) {
            Some(tile) => self.put(tile, span, tile.has != self.pen.step || tile.counting),
            None if self.fold(span) => {}
            None => self.longer(span, self.pen.step),
        }
    }

    /// Adds up the bars of a finer step, when all its tiles for this time are there.
    fn fold(&mut self, span: Span) -> bool {
        let (tiles, step) = (self.tiles, self.pen.step);
        for finer in tiles.finer(step) {
            let numbers = finer.tiles(span);
            if numbers.clone().count() > FOLD {
                return false;
            }
            if !numbers.clone().all(|n| {
                self.get(finer, n)
                    .is_some_and(|tile| tile.has <= step && !tile.counting && tile.unknown.is_none())
            }) {
                continue;
            }
            let mut sums: Vec<Bar> = Vec::new();
            for number in numbers {
                let Some(tile) = tiles.get(self.lane, finer, number) else {
                    continue;
                };
                // A bar that reaches into two tiles stands in both.
                let own = finer.tile(number);
                for bar in tile.bars.iter().filter(|bar| bar.from >= own.from() && bar.from < span.to()) {
                    let from = step.bar(bar.from).from();
                    match sums.last_mut() {
                        Some(sum) if sum.from == from => {
                            sum.n = sum.n.saturating_add(bar.n);
                            sum.warnings = sum.warnings.saturating_add(bar.warnings);
                            sum.errors = sum.errors.saturating_add(bar.errors);
                        }
                        _ => sums.push(Bar { from, ..*bar }),
                    }
                }
                self.mark(tile, span);
            }
            // No answer in this step has come yet, perhaps. Then these sums are all that is known of its highest bar.
            let highest = sums.iter().map(|sum| sum.n).fold(tiles.highest(self.lane, step), u32::max);
            for sum in sums {
                self.bar(sum, step, span, (highest as f32).ln(), true);
            }
            return true;
        }
        false
    }

    /// Stretches the bars of the nearest longer step that is there; each piece of the time by itself.
    fn longer(&mut self, span: Span, than: Step) {
        let tiles = self.tiles;
        let Some(longer) = tiles.longer(than).next() else {
            join(&mut self.picture.gaps, self.pen.piece(span));
            return;
        };
        for number in longer.tiles(span) {
            let Some(piece) = longer.tile(number).common(span) else { continue };
            self.picture.looked += 1;
            match tiles.get(self.lane, longer, number) {
                Some(tile) => self.put(tile, piece, true),
                None => self.longer(piece, longer),
            }
        }
    }

    fn put(&mut self, tile: &Tile, span: Span, rough: bool) {
        if tile.unknown.is_some() {
            let pieces = if self.tiles.is_retried(tile) {
                &mut self.picture.gaps
            } else {
                &mut self.picture.unknown
            };
            join(pieces, self.pen.piece(span));
            return;
        }
        let highest = (self.tiles.highest(self.lane, tile.has) as f32).ln();
        let first = tile.bars.partition_point(|bar| bar.from + tile.has.micros() <= span.from());
        for bar in tile.bars[first..].iter().take_while(|bar| bar.from < span.to()) {
            self.bar(*bar, tile.has, span, highest, rough);
        }
        self.mark(tile, span);
    }

    fn bar(&mut self, bar: Bar, step: Step, within: Span, highest: f32, rough: bool) {
        let Some(span) = Span::new(bar.from, bar.from + step.micros()).common(within) else {
            return;
        };
        let from = self.pen.snap(span.from()).max(0.0);
        let to = self.pen.snap(span.to()).max(from + 1.0 / self.pen.scale).min(self.pen.width);
        if from >= to {
            return;
        }
        let least = if bar.errors > 0 { ERROR.min(self.pen.high) } else { 0.0 };
        let high = self.pen.height(bar.n, highest).max(least);
        let block = |high| Block { from, to, high, rough };
        let errors = match bar.errors {
            0 => 0.0,
            n => self.pen.height(n, highest).clamp(least, high),
        };
        add(&mut self.picture.blocks, block(high));
        if bar.warnings > 0 {
            // Above the errors there is something left to see of the warnings, as long as the bar has room.
            let both = self.pen.height(bar.warnings.saturating_add(bar.errors), highest);
            add(&mut self.picture.warnings, block(both.max(errors + PART).min(high)));
        }
        if bar.errors > 0 {
            add(&mut self.picture.errors, block(errors));
        }
    }

    fn mark(&mut self, tile: &Tile, span: Span) {
        let first = tile.marks.partition_point(|mark| mark.at < span.from());
        for mark in tile.marks[first..].iter().take_while(|mark| mark.at < span.to()) {
            self.marks.push(Sign {
                x: self.pen.view.x(mark.at, self.pen.width),
                kind: mark.kind,
                n: mark.n,
                more: tile.more_marks || tile.counting,
                says: false,
                at: mark.at,
            });
        }
    }
}

/// Adds a block. One that touches the last one and is as high makes it longer.
fn add(blocks: &mut Vec<Block>, block: Block) {
    match blocks.last_mut() {
        Some(last) if last.to >= block.from && last.high == block.high && last.rough == block.rough => last.to = block.to,
        _ => blocks.push(block),
    }
}

/// Adds a piece. One that touches the last one makes it longer.
fn join(pieces: &mut Vec<(f32, f32)>, piece: (f32, f32)) {
    match pieces.last_mut() {
        Some(last) if last.1 >= piece.0 => last.1 = piece.1,
        _ => pieces.push(piece),
    }
}

/// The words of an axis that have room within this width, in the order given: each with the left side and the width that it takes.
pub fn with_room(words: &[(f32, f32)], width: f32, apart: f32) -> Vec<usize> {
    let mut ends = f32::MIN;
    let fits = words.iter().enumerate().filter(|(_, (from, wide))| {
        let fits = *from >= ends && from + wide <= width;
        if fits {
            ends = from + wide + apart;
        }
        fits
    });
    fits.map(|(n, _)| n).collect()
}

#[cfg(test)]
mod tests {
    use super::super::ask::MOST;
    use super::super::counts::{Mark, Question, Row, State};
    use super::*;

    const SECOND: i64 = 1_000_000;
    const LANE: Lane = Lane(1);

    fn step(seconds: i64) -> Step {
        Step::at_least((seconds * SECOND) as f64)
    }

    /// 1,000 seconds on 1,000 points: a bar of a second is a point wide.
    fn pen() -> Pen {
        Pen {
            view: View::new(Span::new(0, 1000 * SECOND)),
            width: 1000.0,
            step: step(1),
            high: 15.0,
            scale: 2.0,
        }
    }

    /// Bars of this step: where each begins, in seconds, and how many events it has.
    fn fill(tiles: &mut Tiles, step: Step, numbers: std::ops::Range<i64>, bars: &[(i64, u32)], marks: &[Mark]) {
        let question = Question {
            number: 1,
            step,
            tiles: numbers,
            lanes: vec![LANE],
        };
        let bar = |(s, n): &(i64, u32)| Bar {
            from: s * SECOND,
            n: *n,
            warnings: 0,
            errors: u32::from(*n == 7),
        };
        let row = Row {
            state: State::Exact,
            bars: bars.iter().map(bar).collect(),
            marks: marks.to_vec(),
            more_marks: false,
        };
        tiles.take(&question, vec![row], 0);
    }

    fn tiles() -> Tiles {
        Tiles::new(1 << 24, 10_000)
    }

    fn places(picture: &LanePicture) -> Vec<(f32, f32)> {
        picture.blocks.iter().map(|b| (b.from, b.to)).collect()
    }

    #[test]
    fn neighbours_of_one_height_are_one_block_and_a_gap_stays_one() {
        let mut tiles = tiles();
        fill(&mut tiles, step(1), 0..4, &[(10, 3), (11, 3), (12, 3), (13, 7), (20, 3)], &[]);
        let picture = pen().lane(&tiles, LANE);
        assert_eq!(places(&picture), [(10.0, 13.0), (13.0, 14.0), (20.0, 21.0)]);
        let errors: Vec<_> = picture.errors.iter().map(|b| (b.from, b.to)).collect();
        assert_eq!((errors, picture.warnings.len()), (vec![(13.0, 14.0)], 0));
        assert!(picture.gaps.is_empty() && picture.blocks.iter().all(|b| !b.rough));
        assert!(picture.blocks[0].high < picture.blocks[1].high && picture.blocks[1].high == 15.0);
    }

    #[test]
    fn a_hand_finds_the_nearest_mark() {
        let sign = |x| Sign {
            x,
            kind: 0,
            n: 1,
            more: false,
            says: false,
            at: 0,
        };
        let picture = |places: &[f32]| LanePicture {
            signs: places.iter().copied().map(sign).collect(),
            ..LanePicture::default()
        };
        let cases: [(&[f32], f32, Option<f32>); 8] = [
            (&[100.0], 100.0, Some(100.0)),
            (&[100.0], 112.0, Some(100.0)),
            (&[100.0], 87.9, None),
            (&[100.0, 112.0], 105.0, Some(100.0)),
            (&[100.0, 112.0], 107.0, Some(112.0)),
            (&[100.0, 112.0], 124.0, Some(112.0)),
            (&[], 5.0, None),
            (&[100.0], f32::NAN, None),
        ];
        for (signs, x, want) in cases {
            assert_eq!(picture(signs).sign_at(x).map(|sign| sign.x), want, "{signs:?} at {x}");
        }
    }

    #[test]
    fn many_errors_look_different_from_one() {
        let mut tiles = tiles();
        let bar = |second: i64, n, warnings, errors| Bar {
            from: second * SECOND,
            n,
            warnings,
            errors,
        };
        let question = Question {
            number: 1,
            step: step(1),
            tiles: 0..1,
            lanes: vec![LANE],
        };
        let row = Row {
            state: State::Exact,
            bars: vec![
                bar(0, 10_000, 0, 1),
                bar(2, 10_000, 0, 5_000),
                bar(4, 10_000, 0, 10_000),
                bar(6, 10_000, 1, 0),
                bar(8, 10_000, 1, 1),
                bar(10, 10_000, 2_000, 2_000),
                bar(12, 1, 0, 1),
            ],
            marks: vec![],
            more_marks: false,
        };
        tiles.take(&question, vec![row], 0);
        let picture = pen().lane(&tiles, LANE);
        let high = |blocks: &[Block]| -> Vec<(f32, f32)> { blocks.iter().map(|b| (b.from, b.high)).collect() };
        assert_eq!(picture.blocks.len(), 7, "every bar keeps its own height");
        assert_eq!(picture.blocks[6].high, 3.0, "a bar with one event, an error, is seen too");
        assert_eq!(
            high(&picture.errors),
            [(0.0, 3.0), (2.0, 14.0), (4.0, 15.0), (8.0, 3.0), (10.0, 13.0), (12.0, 3.0)]
        );
        assert_eq!(high(&picture.warnings), [(6.0, 1.0), (8.0, 4.0), (10.0, 14.0)]);
    }

    #[test]
    fn a_bad_hour_stands_out() {
        let highest = 10_000f32.ln();
        for high in [14.0, 26.0] {
            let pen = Pen { high, ..pen() };
            let (usual, bad) = (pen.height(10, highest), pen.height(300, highest));
            assert!(
                bad >= 2.0 * usual && bad - usual >= 4.0,
                "1 in 1,000: {usual}, 3 in 100: {bad} of {high}"
            );
        }
    }

    #[test]
    fn a_lane_without_an_answer_says_so_and_is_never_empty() {
        let mut tiles = tiles();
        assert_eq!(pen().lane(&tiles, LANE).gaps, [(0.0, 1000.0)]);
        // Two of four tiles are there; the gap is only where they aren't.
        fill(&mut tiles, step(1), 0..2, &[], &[]);
        let picture = pen().lane(&tiles, LANE);
        assert_eq!((picture.gaps.as_slice(), picture.blocks.len()), (&[(512.0, 1000.0)][..], 0));
    }

    #[test]
    fn the_coarse_picture_is_stretched_until_the_fine_one_is_there() {
        let mut tiles = tiles();
        fill(&mut tiles, step(60), 0..1, &[(0, 1), (480, 9)], &[]);
        let picture = pen().lane(&tiles, LANE);
        assert_eq!(places(&picture), [(0.0, 60.0), (480.0, 540.0)]);
        assert!(picture.blocks.iter().all(|b| b.rough) && picture.gaps.is_empty());
        // The fine tile takes its own part, and the coarse one keeps the rest: the bar from 480 ends at 512 on one side.
        fill(&mut tiles, step(1), 0..2, &[(500, 9)], &[]);
        let picture = pen().lane(&tiles, LANE);
        assert_eq!(places(&picture), [(500.0, 501.0), (512.0, 540.0)]);
        assert_eq!(picture.blocks.iter().map(|b| b.rough).collect::<Vec<_>>(), [false, true]);
    }

    #[test]
    fn the_fine_picture_is_added_up_when_somebody_zooms_out() {
        let mut tiles = tiles();
        fill(&mut tiles, step(1), 0..4, &[(0, 1), (9, 1), (10, 5), (999, 1)], &[]);
        let pen = Pen { step: step(10), ..pen() };
        let picture = pen.lane(&tiles, LANE);
        assert_eq!(places(&picture), [(0.0, 10.0), (10.0, 20.0), (990.0, 1000.0)]);
        assert!(picture.gaps.is_empty());
        // With one of the four gone it can't be right any more, so the rest says "loading".
        let mut three = self::tiles();
        fill(&mut three, step(1), 0..3, &[(0, 1)], &[]);
        assert_eq!(pen.lane(&three, LANE).gaps, [(0.0, 1000.0)]);
    }

    #[test]
    fn a_picture_never_has_more_blocks_than_points() {
        let all: Vec<(i64, u32)> = (0..1024).map(|s| (s, 1 + (s as u32 * 7919) % 5000)).collect();
        let mut tiles = tiles();
        fill(&mut tiles, step(1), 0..4, &all, &[]);
        let picture = pen().lane(&tiles, LANE);
        assert!(
            picture.blocks.len() > 500 && picture.blocks.len() <= 1000,
            "{}",
            picture.blocks.len()
        );
        for (width, lanes) in [(1000.0, 50), (1800.0, 50), (3000.0, 200)] {
            let bars = 1000.0 * SECOND as f64 / Step::for_picture(1000.0 * SECOND as f64, width, lanes, MOST).micros() as f64;
            assert!((bars + 1.0) * lanes as f64 <= MOST as f64);
        }
    }

    #[test]
    fn a_million_marks_in_a_minute_are_a_few_signs() {
        let pen = Pen {
            view: View::new(Span::new(0, 60 * SECOND)),
            step: Step::at_least(60_000.0),
            ..pen()
        };
        // The store gives one for each step and kind, with its number.
        let marks: Vec<Mark> = (0..600)
            .map(|n| Mark {
                at: n * 100_000,
                kind: (n % 3) as u8,
                n: 1_667,
            })
            .collect();
        let mut tiles = tiles();
        fill(&mut tiles, pen.step, 0..3, &[], &marks);
        let picture = pen.lane(&tiles, LANE);
        assert!(picture.signs.len() <= 84, "{}", picture.signs.len());
        assert_eq!(picture.signs.iter().map(|s| s.n).sum::<u32>(), 600 * 1_667, "none is lost");
        assert!(picture.signs.windows(2).all(|two| two[0].x < two[1].x));
    }

    /// 200 seconds on 200 points.
    fn pen_of_200() -> Pen {
        Pen {
            view: View::new(Span::new(0, 200 * SECOND)),
            width: 200.0,
            ..pen()
        }
    }

    fn sign(second: i64, kind: u8, n: u32, more: bool) -> Sign {
        Sign {
            x: second as f32,
            kind,
            n,
            more,
            says: false,
            at: second * SECOND,
        }
    }

    #[test]
    fn two_signs_never_lie_over_each_other() {
        // One second apart, on both sides of a cell's edge; and the worst at every edge.
        let marks: Vec<Sign> = (1..10)
            .flat_map(|n| [sign(n * 20 - 1, 1, 1, false), sign(n * 20, 1, 1, false)])
            .collect();
        let signs = pen_of_200().signs(marks, step(20));
        assert_eq!(signs.len(), 10);
        assert!(signs.windows(2).all(|two| two[1].x - two[0].x >= 2.0 * HALF), "{signs:?}");
        let pair = pen_of_200().signs(vec![sign(19, 1, 1, false), sign(20, 1, 1, false)], step(20));
        assert_eq!((pair[0].x, pair[1].x), (15.0, 25.0));
    }

    #[test]
    fn a_number_says_when_there_can_be_more_marks() {
        let mut tiles = tiles();
        let counting = State::Counting { done: 1, of: 2 };
        for (number, state, more_marks) in [(0, State::Exact, true), (1, State::Exact, false), (2, counting, false)] {
            let question = Question {
                number: 1,
                step: step(1),
                tiles: number..number + 1,
                lanes: vec![LANE],
            };
            let at = (number * 256 + 100) * SECOND;
            let row = Row {
                state,
                bars: vec![],
                marks: vec![Mark { at, kind: 1, n: 1 }],
                more_marks,
            };
            tiles.take(&question, vec![row], 0);
        }
        let signs = pen().lane(&tiles, LANE).signs;
        let got: Vec<_> = signs.iter().map(|sign| (sign.number().short(), sign.says)).collect();
        let want = [("1+", true), ("1", false), ("1+", true)].map(|(number, says)| (number.to_owned(), says));
        assert_eq!(got, want, "one alone isn't said");
    }

    #[test]
    fn a_sign_shows_its_most_important_kind_and_its_number_when_there_is_room() {
        // A point is a second, and a cell has 20.
        let marks = [
            (1, 2, 1),
            (15, 0, 1),
            (19, 1, 1),
            (60, 1, 1),
            (80, 1, 1234),
            (100, 1, 1),
            (150, 1, 0),
        ];
        let signs = pen_of_200().signs(marks.map(|(s, kind, n)| sign(s, kind, n, false)).to_vec(), step(20));
        let got: Vec<_> = signs.iter().map(|s| (s.x, s.kind, s.n, s.says)).collect();
        assert_eq!(
            got,
            [
                (15.0, 0, 3, true),
                (65.0, 1, 1, false),
                (85.0, 1, 1234, false),
                (105.0, 1, 1, false),
                // A mark without a number comes from a fault in the store; it must not end the window.
                (150.0, 1, 0, false)
            ]
        );
    }

    #[test]
    fn signs_hold_still_while_the_picture_moves() {
        let marks: Vec<Mark> = (0..200)
            .map(|n| Mark {
                at: n * 5 * SECOND,
                kind: 1,
                n: 1,
            })
            .collect();
        let mut tiles = tiles();
        fill(&mut tiles, step(1), 0..4, &[], &marks);
        let mut view = View::new(Span::new(0, 1000 * SECOND));
        view.show(Span::new(100 * SECOND, 600 * SECOND));
        let times = |view: View| -> Vec<i64> {
            let signs = Pen { view, ..pen() }.lane(&tiles, LANE).signs;
            signs
                .iter()
                .map(|s| s.at)
                .filter(|at| (200 * SECOND..500 * SECOND).contains(at))
                .collect()
        };
        let before = times(view);
        assert!(before.len() > 10);
        for _ in 0..20 {
            view.pan(3.0, 1000.0);
            assert_eq!(times(view), before);
        }
    }

    #[test]
    fn what_the_store_does_not_know_is_told_apart_from_what_is_still_coming() {
        let mut tiles = tiles();
        let question = Question {
            number: 1,
            step: step(1),
            tiles: 0..2,
            lanes: vec![LANE],
        };
        let row = Row {
            state: State::NotKnown("No".into()),
            bars: vec![],
            marks: vec![],
            more_marks: false,
        };
        tiles.take(&question, vec![row], 0);
        let picture = pen().lane(&tiles, LANE);
        assert_eq!((picture.unknown, picture.gaps), (vec![(0.0, 512.0)], vec![(512.0, 1000.0)]));
    }

    #[test]
    fn words_that_would_overlap_are_left_out() {
        assert_eq!(
            with_room(&[(0.0, 50.0), (40.0, 50.0), (60.0, 50.0), (200.0, 10.0)], 210.0, 8.0),
            [0, 2, 3]
        );
        assert_eq!(
            with_room(&[(0.0, 50.0), (60.0, 50.0)], 109.0, 8.0),
            [0],
            "nor is one cut at the end"
        );
    }

    #[test]
    fn places_far_from_the_view_are_not_looked_at() {
        let mut tiles = tiles();
        fill(&mut tiles, step(1), 0..400, &[], &[]);
        assert_eq!(pen().lane(&tiles, LANE).looked, 4);
    }
}
