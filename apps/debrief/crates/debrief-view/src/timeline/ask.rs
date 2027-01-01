//! What is asked next. One question is at work at a time. What waits isn't written down: when the one at work has ended, or is no use any
//! more, the next one is made from what is seen then. So no old wish is ever asked.

use super::counts::{Answer, Lane, Question, State, ALL};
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

    /// What to forget last.
    pub fn look(&self) -> Look<'a> {
        Look {
            seen: self.view.seen(),
            step: self.step(),
            whole: self.whole(),
            lanes: self.lanes,
        }
    }

    /// The most urgent question that the tiles leave open.
    fn needs(&self, tiles: &Tiles) -> Option<Question> {
        let (step, whole) = (self.step(), self.whole());
        let map = self.tiles(whole, self.view.whole());
        let seen = self.tiles(step, self.view.seen());
        // Half a picture on each side.
        let half = (self.view.long() / 2.0) as i64;
        let wide = Span::new(
            self.view.seen().from().saturating_sub(half),
            self.view.seen().to().saturating_add(half),
        );
        let wide = self.tiles(step, wide);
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
}

/// The question at work.
#[derive(Debug)]
struct AtWork {
    question: Question,
    /// What changed since it was asked.
    changed: Option<Span>,
    /// How far the store has counted, when it says so.
    counting: Option<(u64, u64)>,
}

/// Which question is at work, and how the last one ended.
#[derive(Debug, Default)]
pub struct Asking {
    numbers: u64,
    at_work: Option<AtWork>,
    failed: Option<String>,
}

impl Asking {
    /// The question to ask now, in the place of the one at work. None: nothing has to be done.
    pub fn next(&mut self, tiles: &Tiles, shown: &Shown<'_>) -> Option<Question> {
        if self.failed.is_some() || shown.width < 1.0 {
            return None;
        }
        let mut question = shown.needs(tiles)?;
        if self.at_work.as_ref().is_some_and(|at| helps(&at.question, &question)) {
            return None;
        }
        self.numbers += 1;
        question.number = self.numbers;
        self.at_work = Some(AtWork {
            question: question.clone(),
            changed: None,
            counting: None,
        });
        Some(question)
    }

    /// Takes in an answer. False: it belongs to a question that nobody waits for any more.
    pub fn answered(&mut self, answer: Answer, tiles: &mut Tiles, shown: &Shown<'_>) -> bool {
        let Some(at) = self.at_work.as_mut().filter(|at| at.question.number == answer.question) else {
            return false;
        };
        match answer.state.clone() {
            State::NotKnown(why) => {
                self.at_work = None;
                self.failed = Some(why);
                return true;
            }
            State::Counting { done, of } => at.counting = Some((done, of)),
            State::Exact | State::Coarser => at.counting = None,
        }
        let last = at.counting.is_none();
        tiles.take(&at.question, answer, at.changed);
        if last {
            self.at_work = None;
        }
        tiles.trim(shown.look());
        true
    }

    /// The store ended this question. If it was still waited for, that is a failure.
    pub fn ended(&mut self, number: u64) {
        if self.at_work.as_ref().is_some_and(|at| at.question.number == number) {
            self.at_work = None;
            self.failed = Some("The store ended without an answer.".into());
        }
    }

    /// The events of this time changed. After a failure that is a reason to ask again.
    pub fn changed(&mut self, span: Span, tiles: &mut Tiles) {
        tiles.changed(span);
        if let Some(at) = &mut self.at_work {
            at.changed = Some(
                at.changed
                    .map_or(span, |before| Span::new(before.from().min(span.from()), before.to().max(span.to()))),
            );
        }
        self.failed = None;
    }

    /// The list of lanes is another one: nothing that was asked counts any more.
    pub fn forget(&mut self) {
        self.at_work = None;
        self.failed = None;
    }

    /// "Try again".
    pub fn retry(&mut self) {
        self.failed = None;
    }

    /// Why there was no answer.
    pub fn failed(&self) -> Option<&str> {
        self.failed.as_deref()
    }

    /// How far the store has counted, when that takes long.
    pub fn counting(&self) -> Option<(u64, u64)> {
        self.at_work.as_ref()?.counting
    }

    /// The question at work.
    pub fn at_work(&self) -> Option<&Question> {
        self.at_work.as_ref().map(|at| &at.question)
    }
}

/// Whether an answer to `at` gives a part of what `needed` asks.
fn helps(at: &Question, needed: &Question) -> bool {
    at.step == needed.step
        && at.tiles.start < needed.tiles.end
        && needed.tiles.start < at.tiles.end
        && at.lanes.iter().any(|lane| needed.lanes.contains(lane))
}

/// The bars that a question can bring.
pub fn size(question: &Question) -> usize {
    (question.tiles.end.saturating_sub(question.tiles.start)).saturating_mul(TILE) as usize * question.lanes.len()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::super::counts::{Bar, Counts, Tone};
    use super::*;

    const SECOND: i64 = 1_000_000;
    const DAY: i64 = 86_400 * SECOND;
    const LANES: [Lane; 3] = [Lane(4), Lane(5), Lane(6)];

    fn exact(question: &Question) -> Answer {
        let bar = Bar {
            from: question.span().from(),
            n: 1,
            tone: Tone::Plain,
        };
        let counts = Counts {
            bars: vec![bar],
            marks: vec![],
        };
        Answer {
            question: question.number,
            version: 1,
            state: State::Exact,
            step: question.step,
            lanes: question.lanes.iter().map(|lane| (*lane, counts.clone())).collect(),
        }
    }

    fn shown(view: View) -> Shown<'static> {
        Shown {
            view,
            width: 1000.0,
            lanes: &LANES,
            near: &[Lane(3), Lane(7)],
        }
    }

    fn week() -> View {
        View::new(Span::new(0, 7 * DAY))
    }

    /// Answers until nothing is asked any more.
    fn settle(asking: &mut Asking, tiles: &mut Tiles, shown: &Shown<'_>) -> Vec<Question> {
        let mut asked = Vec::new();
        while let Some(question) = asking.next(tiles, shown) {
            assert!(asking.answered(exact(&question), tiles, shown));
            asked.push(question);
            assert!(asked.len() < 20, "it never ends: {asked:?}");
        }
        asked
    }

    #[test]
    fn first_the_coarse_picture_then_the_fine_one_then_the_margin() {
        let (mut asking, mut tiles) = (Asking::default(), Tiles::new(1 << 24));
        let mut view = week();
        view.show(Span::new(3 * DAY, 3 * DAY + 3_600 * SECOND));
        let shown = shown(view);
        let asked = settle(&mut asking, &mut tiles, &shown);
        let whole = shown.whole();
        assert_eq!((asked[0].step, &asked[0].lanes[..]), (whole, &[ALL][..]));
        assert_eq!((asked[1].step, &asked[1].lanes[..]), (whole, &LANES[..]));
        assert_eq!(
            (asked[2].step, asked[2].tiles.clone()),
            (shown.step(), shown.step().tiles(view.seen()))
        );
        assert!(
            asked[3].step == shown.step() && asked[3].tiles.start < asked[2].tiles.start,
            "the margin"
        );
        assert_eq!(asked.last().unwrap().lanes, [Lane(3), Lane(7)]);
        assert!(asked.windows(2).all(|two| two[0].number < two[1].number));
    }

    #[test]
    fn an_old_question_gives_way_and_its_answer_is_not_taken() {
        let (mut asking, mut tiles) = (Asking::default(), Tiles::new(1 << 24));
        settle(&mut asking, &mut tiles, &shown(week()));
        let mut view = week();
        view.show(Span::new(DAY, DAY + 3_600 * SECOND));
        let old = asking.next(&tiles, &shown(view)).unwrap();
        // A little further: the question at work still helps.
        view.pan(40.0, 1000.0);
        assert_eq!(asking.next(&tiles, &shown(view)), None);
        // Far away it doesn't.
        view.show(Span::new(5 * DAY, 5 * DAY + 3_600 * SECOND));
        let new = asking.next(&tiles, &shown(view)).unwrap();
        assert!(new.number > old.number);
        assert!(
            !asking.answered(exact(&old), &mut tiles, &shown(view)),
            "the old one comes too late"
        );
        assert!(tiles.get(Lane(4), old.step, old.tiles.start).is_none());
        // Its end is no failure of the new one.
        asking.ended(old.number);
        assert_eq!((asking.failed(), asking.at_work()), (None, Some(&new)));
        assert!(asking.answered(exact(&new), &mut tiles, &shown(view)));
    }

    #[test]
    fn a_failure_is_told_and_asked_again_only_when_somebody_wants_it() {
        let (mut asking, mut tiles) = (Asking::default(), Tiles::new(1 << 24));
        let shown = shown(week());
        let question = asking.next(&tiles, &shown).unwrap();
        let mut answer = exact(&question);
        answer.state = State::NotKnown("The disk is full.".into());
        asking.answered(answer, &mut tiles, &shown);
        assert_eq!(asking.failed(), Some("The disk is full."));
        assert_eq!(asking.next(&tiles, &shown), None, "it doesn't ask in a circle");
        asking.retry();
        let again = asking.next(&tiles, &shown).unwrap();
        asking.ended(again.number);
        assert!(asking.failed().is_some(), "an end without an answer is a failure");
        asking.changed(Span::new(0, 1), &mut tiles);
        assert!(asking.next(&tiles, &shown).is_some(), "new rows are a reason too");
    }

    #[test]
    fn new_rows_bring_only_their_own_tiles_again() {
        let (mut asking, mut tiles) = (Asking::default(), Tiles::new(1 << 24));
        let mut view = week();
        view.show(Span::new(7 * DAY - 3_600 * SECOND, 7 * DAY));
        let shown = shown(view);
        settle(&mut asking, &mut tiles, &shown);
        asking.changed(Span::new(7 * DAY - SECOND, 7 * DAY), &mut tiles);
        let asked = settle(&mut asking, &mut tiles, &shown);
        assert_eq!(asked[0].step, shown.step(), "what is seen comes first");
        assert!(asked.iter().all(|q| q.tiles.clone().count() == 1), "{asked:?}");
    }

    #[test]
    fn rows_that_come_while_it_counts_make_the_answer_old() {
        let (mut asking, mut tiles) = (Asking::default(), Tiles::new(1 << 24));
        let shown = shown(week());
        settle(&mut asking, &mut tiles, &shown);
        asking.changed(Span::new(DAY, DAY + 1), &mut tiles);
        let question = asking.next(&tiles, &shown).unwrap();
        asking.changed(Span::new(DAY, DAY + 1), &mut tiles);
        asking.answered(exact(&question), &mut tiles, &shown);
        assert_eq!(asking.next(&tiles, &shown).unwrap().tiles, question.tiles, "it is asked once more");
    }

    #[test]
    fn counting_goes_on_until_the_last_answer() {
        let (mut asking, mut tiles) = (Asking::default(), Tiles::new(1 << 24));
        let shown = shown(week());
        let question = asking.next(&tiles, &shown).unwrap();
        let mut part = exact(&question);
        part.state = State::Counting { done: 34, of: 100 };
        asking.answered(part, &mut tiles, &shown);
        assert_eq!(asking.counting(), Some((34, 100)));
        assert_eq!(asking.next(&tiles, &shown), None, "it is still at work");
        asking.answered(exact(&question), &mut tiles, &shown);
        assert_eq!((asking.counting(), asking.at_work()), (None, None));
    }

    #[test]
    fn a_question_never_brings_more_than_a_few_pictures() {
        for len in [500, SECOND, 600 * SECOND, DAY, 7 * DAY] {
            let lanes: Vec<Lane> = (0..50).map(Lane).collect();
            let mut view = week();
            view.show(Span::new(DAY, DAY + len));
            let shown = Shown {
                view,
                width: 1800.0,
                lanes: &lanes,
                near: &[],
            };
            let (mut asking, mut tiles) = (Asking::default(), Tiles::new(1 << 24));
            for question in settle(&mut asking, &mut tiles, &shown) {
                assert!(size(&question) <= 4 * MOST, "{len}: {}", size(&question));
            }
        }
    }
}
