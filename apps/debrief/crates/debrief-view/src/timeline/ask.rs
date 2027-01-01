//! What is asked next. One question is at work at a time. What waits isn't written down: when the one at work has ended, or is no use any
//! more, the next one is made from what is seen then. So no old wish is ever asked.

use super::counts::{Answer, Lane, Question, Refused, State, ALL};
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
    fn needs(&self, tiles: &Tiles) -> Option<Question> {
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
}

/// The question at work.
#[derive(Debug)]
struct AtWork {
    question: Question,
    /// When it was asked ([`Tiles::now`]).
    asked: u64,
    /// How far the store has counted, when it says so.
    counting: Option<(u64, u64)>,
}

/// What an answer means for the list of lanes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Took {
    /// Nobody waited for it any more.
    Nothing,
    /// It is taken in.
    News,
    /// The store has other lanes by now: the list has to be asked for again.
    OtherLanes,
}

/// Which question is at work, and how the last one ended.
#[derive(Debug, Default)]
pub struct Asking {
    numbers: u64,
    at_work: Option<AtWork>,
    failed: Option<String>,
    /// Why a lane is not known. The others go on.
    unknown: Option<String>,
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
            asked: tiles.now(),
            counting: None,
        });
        Some(question)
    }

    /// Takes in an answer to the question with this number. None: it ended without one.
    pub fn answered(&mut self, number: u64, answer: Option<Answer>, tiles: &mut Tiles) -> Took {
        let Some(mut at) = self.at_work.take_if(|at| at.question.number == number) else {
            return Took::Nothing;
        };
        let rows = match answer {
            Some(Ok(rows)) if rows.len() == at.question.lanes.len() => rows,
            Some(Err(Refused::RuleChanged)) => return Took::OtherLanes,
            Some(Err(Refused::NotKnown(why))) => {
                self.failed = Some(why);
                return Took::News;
            }
            Some(Ok(rows)) => {
                let (got, asked) = (rows.len(), at.question.lanes.len());
                self.failed = Some(format!("The store answered for {got} lanes instead of {asked}."));
                return Took::News;
            }
            None => {
                self.failed = Some("The store ended without an answer.".into());
                return Took::News;
            }
        };
        let (mut counting, mut gone) = (None, false);
        for row in &rows {
            match &row.state {
                State::Counting { done, of } => {
                    let (all_done, all) = counting.unwrap_or((0u64, 0u64));
                    counting = Some((all_done.saturating_add(*done), all.saturating_add(*of)));
                }
                State::NoSuchLane => gone = true,
                State::NotKnown(why) => self.unknown = Some(why.clone()),
                State::Exact | State::Coarser(_) => {}
            }
        }
        tiles.take(&at.question, rows, at.asked);
        if counting.is_some() {
            at.counting = counting;
            self.at_work = Some(at);
        }
        if gone {
            Took::OtherLanes
        } else {
            Took::News
        }
    }

    /// The events of this time changed. After a failure that is a reason to ask again.
    pub fn changed(&mut self, span: Span, tiles: &mut Tiles) {
        tiles.changed(span);
        self.failed = None;
    }

    /// The numbers of the lanes are new: nothing that was asked counts any more.
    pub fn forget(&mut self) {
        (self.at_work, self.failed, self.unknown) = (None, None, None);
    }

    /// "Try again".
    pub fn retry(&mut self, tiles: &mut Tiles) {
        tiles.retry();
        (self.failed, self.unknown) = (None, None);
    }

    /// Why nothing is asked any more.
    pub fn failed(&self) -> Option<&str> {
        self.failed.as_deref()
    }

    /// Why some lanes are not known.
    pub fn unknown(&self) -> Option<&str> {
        self.unknown.as_deref()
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

/// Whether the answer to `at` gives at least half of what `needed` asks. With less it would hold up the rest for too long.
fn helps(at: &Question, needed: &Question) -> bool {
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
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::super::counts::{Bar, Row};
    use super::*;

    const SECOND: i64 = 1_000_000;
    const DAY: i64 = 86_400 * SECOND;
    const LANES: [Lane; 3] = [Lane(4), Lane(5), Lane(6)];

    fn rows(question: &Question, state: &State) -> Option<Answer> {
        let bar = Bar {
            from: question.span().from(),
            n: 1,
            warnings: 0,
            errors: 0,
        };
        let row = Row {
            state: state.clone(),
            bars: vec![bar],
            marks: vec![],
            more_marks: false,
        };
        Some(Ok(vec![row; question.lanes.len()]))
    }

    fn exact(question: &Question) -> Option<Answer> {
        rows(question, &State::Exact)
    }

    fn failure(why: &str) -> Option<Answer> {
        Some(Err(Refused::NotKnown(why.into())))
    }

    fn start() -> (Asking, Tiles) {
        (Asking::default(), Tiles::new(1 << 24, 100_000))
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
            assert_eq!(asking.answered(question.number, exact(&question), tiles), Took::News);
            asked.push(question);
            assert!(asked.len() < 20, "it never ends: {asked:?}");
        }
        asked
    }

    #[test]
    fn first_the_coarse_picture_then_the_fine_one_then_the_margin() {
        let (mut asking, mut tiles) = start();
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
        let (mut asking, mut tiles) = start();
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
        let late = asking.answered(old.number, exact(&old), &mut tiles);
        assert_eq!(late, Took::Nothing, "the old one comes too late");
        assert!(tiles.get(Lane(4), old.step, old.tiles.start).is_none());
        // Its end is no failure of the new one.
        asking.answered(old.number, None, &mut tiles);
        assert_eq!((asking.failed(), asking.at_work()), (None, Some(&new)));
        assert_eq!(asking.answered(new.number, exact(&new), &mut tiles), Took::News);
    }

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

    #[test]
    fn a_failure_is_told_and_asked_again_only_when_somebody_wants_it() {
        let (mut asking, mut tiles) = start();
        let shown = shown(week());
        let question = asking.next(&tiles, &shown).unwrap();
        asking.answered(question.number, failure("The disk is full."), &mut tiles);
        assert_eq!(asking.failed(), Some("The disk is full."));
        assert_eq!(asking.next(&tiles, &shown), None, "it doesn't ask in a circle");
        asking.retry(&mut tiles);
        let again = asking.next(&tiles, &shown).unwrap();
        asking.answered(again.number, None, &mut tiles);
        assert!(asking.failed().is_some(), "an end without an answer is a failure");
        asking.changed(Span::new(0, 1), &mut tiles);
        // New rows are a reason too.
        let third = asking.next(&tiles, &shown).unwrap();
        asking.answered(third.number, Some(Ok(vec![])), &mut tiles);
        assert!(asking.failed().is_some(), "rows for other lanes are no answer");
    }

    #[test]
    fn another_rule_or_a_lane_that_is_gone_asks_for_the_list() {
        let (mut asking, mut tiles) = start();
        let shown = shown(week());
        let question = asking.next(&tiles, &shown).unwrap();
        let other = asking.answered(question.number, Some(Err(Refused::RuleChanged)), &mut tiles);
        assert_eq!((other, asking.failed()), (Took::OtherLanes, None));
        let question = asking.next(&tiles, &shown).unwrap();
        let gone = asking.answered(question.number, rows(&question, &State::NoSuchLane), &mut tiles);
        assert_eq!(gone, Took::OtherLanes);
    }

    #[test]
    fn one_lane_that_is_not_known_stops_nobody() {
        let (mut asking, mut tiles) = start();
        let shown = shown(week());
        let question = asking.next(&tiles, &shown).unwrap();
        asking.answered(question.number, rows(&question, &State::NotKnown("Damaged.".into())), &mut tiles);
        assert_eq!((asking.failed(), asking.unknown()), (None, Some("Damaged.")));
        assert_ne!(asking.next(&tiles, &shown).unwrap().lanes, question.lanes);
        asking.retry(&mut tiles);
        assert_eq!(asking.next(&tiles, &shown).unwrap().lanes, question.lanes);
    }

    #[test]
    fn new_rows_bring_only_their_own_tiles_again() {
        let (mut asking, mut tiles) = start();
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
        let (mut asking, mut tiles) = start();
        let shown = shown(week());
        settle(&mut asking, &mut tiles, &shown);
        asking.changed(Span::new(DAY, DAY + 1), &mut tiles);
        let question = asking.next(&tiles, &shown).unwrap();
        asking.changed(Span::new(DAY, DAY + 1), &mut tiles);
        asking.answered(question.number, exact(&question), &mut tiles);
        assert_eq!(asking.next(&tiles, &shown).unwrap().tiles, question.tiles, "it is asked once more");
    }

    #[test]
    fn counting_goes_on_until_the_last_answer() {
        let (mut asking, mut tiles) = start();
        let shown = shown(week());
        let question = asking.next(&tiles, &shown).unwrap();
        let part = rows(&question, &State::Counting { done: 34, of: 100 });
        asking.answered(question.number, part, &mut tiles);
        assert_eq!(asking.counting(), Some((34, 100)));
        assert_eq!(asking.next(&tiles, &shown), None, "it is still at work");
        asking.answered(question.number, exact(&question), &mut tiles);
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
            let (mut asking, mut tiles) = start();
            for question in settle(&mut asking, &mut tiles, &shown) {
                assert!(size(&question) <= 4 * MOST, "{len}: {}", size(&question));
            }
        }
    }
}
