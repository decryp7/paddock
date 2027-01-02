//! What the timeline knows, what is on its way and what failed: for the list of lanes, for the bars, and for each lane. All that happens comes
//! in by one function, [`Known::on`], and it alone changes a state and gives out a question. So no path can undo what another one found out.
//!
//! - The list and the bars each have one [`Fetch`]: open, on its way, known or failed. A failure stays until somebody wants it again: "Try
//!   again", new rows, or for the list another search or order. Nothing that the store answers ends the failure of the other.
//! - A lane has its state in its tiles ([`super::tiles::Tile::unknown`]). The next answer takes its place, and a lane out of view has none.
//! - When the store refuses the rule of our lanes, only a new list helps: until then no bars are asked for, because all would be refused.
//!
//! One question of each kind is at work at a time. What waits isn't written down: when the one at work has ended, or is no use any more, the
//! next one is made from what is seen then. So no old wish is ever asked.

use super::ask::{helps, Shown};
use super::counts::{Answer, Question, Refused, State, ALL};
use super::hold::Hand;
use super::lanes::{LaneOrder, Lanes, List, Wanted, PAGE};
use super::source::{BarsOf, BarsRequest};
use super::tiles::Tiles;
use super::view::Span;
use super::words::count;
use crate::number::{counting, Number};
use gpui::number::Region;
use std::borrow::Cow;
use std::ops::Range;
use std::sync::Arc;

/// What can happen.
#[derive(Debug)]
pub enum Event<'a> {
    /// A frame begins. It shows these places of the list, and this.
    Seen(Range<u64>, Shown<'a>),
    /// Somebody wants only the lanes whose names hold this, in this order.
    Choose(Option<Arc<str>>, LaneOrder),
    /// The hand came to the lanes, or went.
    Hand(Hand),
    /// The events of this time changed.
    Changed(Span),
    /// "Try again".
    Retry,
    /// The answer to the question for the list with this number. None: it ended.
    List(u64, Option<Result<List, Refused>>),
    /// The same for bars.
    Bars(u64, Option<Answer>),
}

/// What the window does now.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Todo {
    /// Ask for a page of the list.
    pub list: Option<Wanted>,
    /// Ask for bars, with this number.
    pub bars: Option<(u64, BarsRequest)>,
    /// All events are within this time now.
    pub whole: Option<Span>,
    /// Draw again.
    pub news: bool,
}

/// How a thing stands that is asked for.
#[derive(Debug)]
enum Fetch<Q> {
    /// Something happened; the next frame looks whether anything is missing.
    Open,
    /// This question is at work.
    Away(Q),
    /// All that the last frame needed is there.
    Known,
    /// The last question failed. Nothing is asked until somebody wants it again.
    Failed(String),
}

impl<Q> Fetch<Q> {
    /// Takes the question out, if it is this one.
    fn take(&mut self, is: impl FnOnce(&Q) -> bool) -> Option<Q> {
        match std::mem::replace(self, Self::Open) {
            Self::Away(question) if is(&question) => Some(question),
            other => {
                *self = other;
                None
            }
        }
    }

    /// Somebody wants it again. A question at work stays at work.
    fn open(&mut self) {
        if !matches!(self, Self::Away(_)) {
            *self = Self::Open;
        }
    }

    fn failed(&self) -> Option<&str> {
        match self {
            Self::Failed(why) => Some(why),
            _ => None,
        }
    }
}

/// Whether the store still makes its lanes by the rule of ours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rule {
    /// As far as we know.
    Good,
    /// It refused the rule. No bars are asked for until a list comes that was asked for after that.
    Refused,
    /// That list had the same rule again. When the store refuses it once more, it contradicts itself, and that is a failure.
    Doubted,
}

#[derive(Debug)]
struct ListAsked {
    wanted: Wanted,
    /// When it was asked ([`Lanes::now`]).
    at: u64,
    /// It was asked after the rule was refused.
    refused: bool,
}

#[derive(Debug)]
struct BarsAsked {
    question: Question,
    /// When it was asked ([`Tiles::now`]).
    at: u64,
    /// How far the store has counted, when it says so.
    counting: Option<(u64, u64)>,
}

/// A place of the picture where nothing is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum At {
    /// A place in the list whose lane nobody knows yet.
    Unnamed,
    /// A lane.
    Lane,
    /// The minimap.
    Map,
}

/// What stands in the timeline about what it knows. Nobody else writes these words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Says<'a> {
    /// It is on its way, and nothing is there.
    Loading,
    /// Nothing is on its way.
    NoData,
    /// What is there is rough, and finer counts are on their way.
    Details,
    /// What is there is rough, and the store has nothing finer.
    NoFiner,
    /// So many of so many events were looked at.
    Counting(u64, u64),
    /// So many lanes are in the list, of so many.
    Lanes(u64, u64),
    /// The lanes have another order by now. It comes when the hand is gone.
    OrderWaits,
    /// The list or the bars failed: why.
    Failed(&'a str),
    /// The store doesn't know some counts: why.
    NotKnown(&'a str),
}

impl Says<'_> {
    /// The words, with numbers as the person writes them.
    pub fn words(&self, region: &Region) -> Cow<'static, str> {
        match self {
            Self::Loading => "loading".into(),
            Self::NoData => "no data".into(),
            Self::Details => "Loading details".into(),
            Self::NoFiner => "No finer counts".into(),
            Self::Counting(done, of) => counting(*done, *of).into(),
            Self::Lanes(found, all) if found == all => Number::exact(*all).of(region, "lane").into(),
            Self::Lanes(found, all) => format!("{} lanes", count(region, &Number::exact(*found), &Number::exact(*all))).into(),
            Self::OrderWaits => "New order waiting".into(),
            Self::Failed(why) => format!("Not up to date. {why}").into(),
            Self::NotKnown(why) => format!("Some counts are not known. {why}").into(),
        }
    }
}

/// All that the timeline knows.
#[derive(Debug)]
pub struct Known {
    lanes: Lanes,
    tiles: Tiles,
    list: Fetch<ListAsked>,
    bars: Fetch<BarsAsked>,
    rule: Rule,
    hand: Hand,
    /// The number of the last question.
    number: u64,
}

impl Known {
    /// Nothing yet, and at most this many bytes of tiles and this many tiles.
    pub fn new(most_bytes: usize, most: usize) -> Self {
        Self {
            lanes: Lanes::default(),
            tiles: Tiles::new(most_bytes, most),
            list: Fetch::Open,
            bars: Fetch::Open,
            rule: Rule::Good,
            hand: Hand::default(),
            number: 0,
        }
    }

    /// The lanes.
    pub fn lanes(&self) -> &Lanes {
        &self.lanes
    }

    /// The counts.
    pub fn tiles(&self) -> &Tiles {
        &self.tiles
    }

    /// Whether a question for the list and one for bars are at work.
    pub fn on_their_way(&self) -> [bool; 2] {
        [matches!(self.list, Fetch::Away(_)), matches!(self.bars, Fetch::Away(_))]
    }

    /// Why no list is asked for any more.
    fn list_failed(&self) -> Option<&str> {
        self.list.failed()
    }

    /// Why no bars are asked for any more. They wait for the list when there is none, or when the rule was refused.
    fn bars_failed(&self) -> Option<&str> {
        let waits = self.rule == Rule::Refused || self.lanes.rule().is_none();
        let list = || self.list.failed().filter(|_| waits);
        self.bars.failed().or_else(list)
    }

    /// What stands at a place where nothing is drawn.
    pub fn gap(&self, at: At) -> Says<'static> {
        let stopped = match at {
            At::Unnamed => self.list_failed(),
            At::Lane | At::Map => self.bars_failed(),
        };
        if stopped.is_some() {
            Says::NoData
        } else {
            Says::Loading
        }
    }

    /// What failed, when "Try again" can help. It has a place of its own, so that it hides neither a lane nor the other words.
    pub fn failure<'a>(&'a self, shown: &Shown<'_>) -> Option<Says<'a>> {
        let failed = self.list_failed().or(self.bars_failed()).map(Says::Failed);
        failed.or_else(|| shown.sees(&self.tiles).unknown.map(Says::NotKnown))
    }

    /// What stands above the names: how many lanes there are, and then how good the picture is.
    pub fn head(&self, shown: &Shown<'_>) -> Vec<Says<'static>> {
        let lanes = match self.lanes.found() {
            Some(found) => Some(Says::Lanes(found, self.lanes.all())),
            None => self.list_failed().is_none().then_some(Says::Loading),
        };
        let sees = shown.sees(&self.tiles);
        let counting = match &self.bars {
            Fetch::Away(at) => at.counting.map(|(done, of)| Says::Counting(done, of)),
            _ => None,
        };
        let comes = sees.missing && self.lanes.found().is_some() && self.bars_failed().is_none();
        let details = counting
            .or(comes.then_some(Says::Details))
            .or(sees.coarser.then_some(Says::NoFiner));
        let waits = self.lanes.waits().then_some(Says::OrderWaits);
        lanes.into_iter().chain(details).chain(waits).collect()
    }

    /// Takes in what happened, and says what to do.
    pub fn on(&mut self, event: Event<'_>) -> Todo {
        let mut todo = Todo {
            news: true,
            ..Todo::default()
        };
        match event {
            Event::Seen(places, shown) => {
                todo.news = false;
                todo.list = self.ask_list(&places);
                // A clean-up that isn't ready goes on here, a portion in each frame.
                self.tiles.trim(shown.look());
                todo.bars = self.ask_bars(&shown);
            }
            Event::Choose(search, order) => {
                if self.lanes.choose(search, order) {
                    // The question at work, and the failure, were about another list.
                    self.list = Fetch::Open;
                }
            }
            Event::Hand(hand) => self.hand = hand,
            Event::Changed(span) => {
                self.lanes.outdate();
                self.tiles.changed(span);
                self.again();
            }
            Event::Retry => {
                self.tiles.retry();
                self.again();
            }
            Event::List(number, answer) => match self.list.take(|at| at.wanted.number == number) {
                Some(at) => todo.whole = self.list_came(&at, answer),
                None => todo.news = false,
            },
            Event::Bars(number, answer) => match self.bars.take(|at| at.question.number == number) {
                Some(at) => self.bars_came(at, answer),
                None => todo.news = false,
            },
        }
        todo
    }

    /// There is a reason to ask for all that failed.
    fn again(&mut self) {
        self.list.open();
        self.bars.open();
        if self.rule == Rule::Doubted {
            self.rule = Rule::Good;
        }
    }

    /// Gives the time of all events, when the list is taken in.
    fn list_came(&mut self, at: &ListAsked, answer: Option<Result<List, Refused>>) -> Option<Span> {
        let list = match answer {
            Some(Ok(list)) => Ok(list),
            Some(Err(Refused::NotKnown(why))) => Err(why),
            // A question for the list names no rule.
            Some(Err(Refused::RuleChanged)) => Err("The store refused to list its lanes by another rule.".into()),
            None => Err("The store ended without a list of lanes.".into()),
        };
        let taken = list.and_then(|list| {
            let whole = list.whole;
            Ok((whole, self.lanes.take(&at.wanted, at.at, list, self.hand)?))
        });
        match taken {
            Ok((whole, new)) => {
                if new {
                    // All counts belong to lanes that are gone, and so does the question at work.
                    self.tiles.clear();
                    (self.bars, self.rule) = (Fetch::Open, Rule::Good);
                } else if self.rule == Rule::Refused && at.refused {
                    self.rule = Rule::Doubted;
                }
                Some(whole)
            }
            Err(why) => {
                self.list = Fetch::Failed(why);
                None
            }
        }
    }

    fn bars_came(&mut self, mut at: BarsAsked, answer: Option<Answer>) {
        let asked = at.question.lanes.len();
        let rows = match answer {
            Some(Ok(rows)) if rows.len() == asked => rows,
            Some(Err(Refused::RuleChanged)) if self.rule != Rule::Doubted => {
                self.rule = Rule::Refused;
                // Only a list ends this. One that failed before stays a failure.
                if matches!(self.list, Fetch::Known) {
                    self.list = Fetch::Open;
                }
                return;
            }
            other => {
                self.bars = Fetch::Failed(match other {
                    Some(Err(Refused::NotKnown(why))) => why,
                    Some(Err(Refused::RuleChanged)) => "The store refuses the lanes that it lists.".into(),
                    Some(Ok(rows)) => format!("The store answered for {} lanes instead of {asked}.", rows.len()),
                    None => "The store ended without an answer.".into(),
                });
                return;
            }
        };
        self.rule = Rule::Good;
        if rows.iter().any(|row| row.state == State::NoSuchLane) {
            self.lanes.outdate();
        }
        let parts = rows.iter().filter_map(|row| match row.state {
            State::Counting { done, of } => Some((done, of)),
            _ => None,
        });
        at.counting = parts.reduce(|a, b| (a.0.saturating_add(b.0), a.1.saturating_add(b.1)));
        self.tiles.take(&at.question, rows, at.at);
        if at.counting.is_some() {
            // Another answer follows.
            self.bars = Fetch::Away(at);
        }
    }

    /// The page to ask for now.
    fn ask_list(&mut self, places: &Range<u64>) -> Option<Wanted> {
        let pages = self.lanes.pages(places);
        match &self.list {
            Fetch::Failed(_) => return None,
            Fetch::Away(at) if pages.contains(&(at.wanted.from / PAGE)) => return None,
            _ => {}
        }
        let refused = self.rule == Rule::Refused;
        let first = refused.then_some(*pages.start());
        let Some(page) = self.lanes.lacks(pages, self.hand).or(first) else {
            if matches!(self.list, Fetch::Open) {
                self.list = Fetch::Known;
            }
            return None;
        };
        self.number += 1;
        let wanted = self.lanes.wanted(self.number, page);
        self.list = Fetch::Away(ListAsked {
            wanted: wanted.clone(),
            at: self.lanes.now(),
            refused,
        });
        Some(wanted)
    }

    /// The bars to ask for now, in the place of the question at work.
    fn ask_bars(&mut self, shown: &Shown<'_>) -> Option<(u64, BarsRequest)> {
        let rule = self.lanes.rule()?;
        if self.rule == Rule::Refused || matches!(self.bars, Fetch::Failed(_)) || shown.width < 1.0 {
            return None;
        }
        let Some(mut question) = shown.needs(&self.tiles) else {
            if matches!(self.bars, Fetch::Open) {
                self.bars = Fetch::Known;
            }
            return None;
        };
        if matches!(&self.bars, Fetch::Away(at) if helps(&at.question, &question)) {
            return None;
        }
        self.number += 1;
        question.number = self.number;
        let names = question.lanes.iter().filter_map(|lane| self.lanes.name(*lane).cloned());
        let request = BarsRequest {
            of: if question.lanes == [ALL] {
                BarsOf::Together
            } else {
                BarsOf::Each(names.collect())
            },
            rule,
            step: question.step,
            span: question.span(),
        };
        self.bars = Fetch::Away(BarsAsked {
            question,
            at: self.tiles.now(),
            counting: None,
        });
        Some((self.number, request))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::super::ask::{size, MOST};
    use super::super::counts::{Bar, Lane, Row};
    use super::super::lanes::{LaneHead, LaneKey};
    use super::super::step::Step;
    use super::super::view::View;
    use super::*;

    const SECOND: i64 = 1_000_000;
    const DAY: i64 = 86_400 * SECOND;
    const FULL: &str = "The disk is full.";

    /// A timeline of a few lanes, and what it asked for.
    struct Desk {
        known: Known,
        view: View,
        width: f32,
        places: Range<u64>,
        /// The rule by which the store makes its lanes, and how many there are.
        rule: u64,
        many: u64,
        /// The state of its data. An odd one has the lanes the other way round.
        version: u64,
        lists: Vec<Wanted>,
        bars: Vec<(Question, BarsRequest)>,
    }

    impl Desk {
        fn new() -> Self {
            Self {
                known: Known::new(1 << 24, 100_000),
                view: View::new(Span::new(0, 7 * DAY)),
                width: 1000.0,
                places: 1..4,
                rule: 1,
                many: 9,
                version: 0,
                lists: vec![],
                bars: vec![],
            }
        }

        /// One that went through this.
        fn after(events: &str) -> Self {
            let mut desk = Self::new();
            desk.steps(events);
            desk
        }

        /// One that has all it needs.
        fn ready() -> Self {
            let mut desk = Self::after("*");
            (desk.lists, desk.bars) = (vec![], vec![]);
            desk
        }

        fn lanes(&self) -> Vec<Lane> {
            self.places.clone().filter_map(|place| self.known.lanes.at(place)).collect()
        }

        fn seen(&mut self) {
            let ends = [self.places.start - 1, self.places.end];
            let near: Vec<Lane> = ends.into_iter().filter_map(|place| self.known.lanes.at(place)).collect();
            let shown = Shown {
                view: self.view,
                width: self.width,
                lanes: &self.lanes(),
                near: &near,
            };
            let todo = self.known.on(Event::Seen(self.places.clone(), shown));
            self.lists.extend(todo.list);
            if let (Some((number, request)), Fetch::Away(at)) = (todo.bars, &self.known.bars) {
                assert_eq!(number, at.question.number);
                self.bars.push((at.question.clone(), request));
            }
        }

        fn with_shown<R>(&self, f: impl FnOnce(&Shown<'_>) -> R) -> R {
            f(&Shown {
                view: self.view,
                width: self.width,
                lanes: &self.lanes(),
                near: &[],
            })
        }

        fn failure(&self) -> Option<String> {
            let words = |says: Says<'_>| says.words(&Region::new("en-GB").unwrap()).into_owned();
            self.with_shown(|shown| self.known.failure(shown).map(words))
        }

        /// What stands at a place without a name, in a lane and in the minimap when nothing is drawn there; then above the names; then what failed.
        fn says(&self) -> String {
            let gaps = [At::Unnamed, At::Lane, At::Map].map(|at| self.known.gap(at));
            let head = self.with_shown(|shown| self.known.head(shown));
            let words = gaps
                .iter()
                .chain(&head)
                .map(|says| says.words(&Region::new("en-GB").unwrap()))
                .collect::<Vec<_>>();
            let failure = self.failure().map(|why| format!(" || {why}")).unwrap_or_default();
            words.join(" | ") + failure.as_str()
        }

        fn page(&self) -> List {
            let head = |n| LaneHead {
                key: LaneKey(format!("{}-{n}", self.rule).into()),
                first: 0,
                last: 1,
                total: 1,
                errors: 0,
            };
            let from = self.lists.last().map_or(0, |wanted| wanted.from);
            let place = |n| if self.version.is_multiple_of(2) { n } else { self.many - 1 - n };
            List {
                rule: self.rule,
                version: self.version,
                lanes: (from..self.many.min(from + PAGE)).map(place).map(head).collect(),
                found: self.many,
                all: self.many,
                whole: Span::new(0, 7 * DAY),
            }
        }

        /// The answer to the last question for the list. When it isn't at work any more, nobody waits for it.
        fn list(&mut self, answer: Option<Result<List, Refused>>) -> Todo {
            let number = self.lists.last().map_or(0, |wanted| wanted.number);
            self.known.on(Event::List(number, answer))
        }

        fn bars(&mut self, answer: impl FnOnce(&Question) -> Option<Answer>) -> Todo {
            let (number, answer) = match self.bars.last() {
                Some((question, _)) => (question.number, answer(question)),
                None => (0, None),
            };
            self.known.on(Event::Bars(number, answer))
        }

        /// Answers until nothing is asked any more, and gives the questions for bars.
        fn settle(&mut self) -> Vec<Question> {
            let before = self.bars.len();
            for _ in 0..30 {
                self.seen();
                match self.known.on_their_way() {
                    [true, _] => self.steps("l"),
                    [_, true] => self.steps("b"),
                    _ => return self.bars[before..].iter().map(|(question, _)| question.clone()).collect(),
                }
            }
            panic!("it never ends: {:?}", self.bars);
        }

        /// Things that happen, each by its letter: see the table.
        fn steps(&mut self, all: &str) {
            let full = || Refused::NotKnown(FULL.into());
            for what in all.chars() {
                match what {
                    's' => self.seen(),
                    'c' => drop(self.known.on(Event::Changed(Span::new(0, 1)))),
                    'r' => drop(self.known.on(Event::Retry)),
                    'o' => {
                        let other = match self.known.lanes.wanted(0, 0).order {
                            LaneOrder::Events => LaneOrder::Name,
                            _ => LaneOrder::Events,
                        };
                        self.known.on(Event::Choose(None, other));
                    }
                    'l' => drop(self.list(Some(Ok(self.page())))),
                    'n' => {
                        self.rule += 1;
                        self.list(Some(Ok(self.page())));
                    }
                    'x' => drop(self.list(Some(Err(full())))),
                    'b' => drop(self.bars(exact)),
                    'q' => drop(self.bars(|_| Some(Err(Refused::RuleChanged)))),
                    'y' => drop(self.bars(|_| Some(Err(full())))),
                    '*' => drop(self.settle()),
                    other => panic!("nothing is called {other}"),
                }
            }
        }

        /// How the list, the bars and the rule stand.
        fn stands(&self) -> String {
            fn letter<Q>(fetch: &Fetch<Q>) -> char {
                match fetch {
                    Fetch::Open => 'o',
                    Fetch::Away(_) => 'a',
                    Fetch::Known => 'k',
                    Fetch::Failed(_) => 'f',
                }
            }
            let rule = match self.known.rule {
                Rule::Good => '.',
                Rule::Refused => '!',
                Rule::Doubted => '?',
            };
            [letter(&self.known.list), letter(&self.known.bars), rule].iter().collect()
        }
    }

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

    fn damaged(question: &Question) -> Option<Answer> {
        rows(question, &State::NotKnown("Damaged.".into()))
    }

    /// How the list, the bars and the rule stand (open, away, known, failed; good `.`, refused `!`, doubted `?`) after each event in each state.
    /// The events: a frame is seen, rows changed, "Try again", another order; the list comes, comes by a new rule, fails; the bars come, are
    /// refused because of the rule, fail. An answer that nobody waits for changes nothing.
    #[test]
    fn every_event_in_every_state() {
        let events = "s   c   r   o   l   n   x   b   q   y";
        let table = [
            ("", "oo.", "ao. oo. oo. oo. oo. oo. oo. oo. oo. oo."),
            ("s", "ao.", "ao. ao. ao. oo. oo. oo. fo. ao. ao. ao."),
            ("sx", "fo.", "fo. oo. oo. oo. fo. fo. fo. fo. fo. fo."),
            ("sls", "ka.", "ka. oa. oa. oa. ka. ka. ka. ko. oo! kf."),
            ("*", "kk.", "kk. oo. oo. ok. kk. kk. kk. kk. kk. kk."),
            ("slsy", "kf.", "kf. oo. oo. of. kf. kf. kf. kf. kf. kf."),
            // New rows came while bars were at work: the list is asked for too, and fails.
            ("slscs", "aa.", "aa. aa. aa. oa. oa. oo. fa. ao. ao! af."),
            ("slscsx", "fa.", "fa. oa. oa. oa. fa. fa. fa. fo. fo! ff."),
            // The store has another rule.
            ("slsq", "oo!", "ao! oo! oo! oo! oo! oo! oo! oo! oo! oo!"),
            ("slsqs", "ao!", "ao! ao! ao! oo! oo? oo. fo! ao! ao! ao!"),
            ("slsqsx", "fo!", "fo! oo! oo! oo! fo! fo! fo! fo! fo! fo!"),
            ("slsqsl", "oo?", "ka? oo. oo. oo? oo? oo? oo? oo? oo? oo?"),
            ("slsqsls", "ka?", "ka? oa. oa. oa? ka? ka? ka? ko. kf? kf?"),
            ("slsqslsq", "kf?", "kf? oo. oo. of? kf? kf? kf? kf? kf? kf?"),
        ];
        for (before, stands, after) in table {
            assert_eq!(after.split(' ').count(), events.split_whitespace().count());
            for (event, want) in events.split_whitespace().zip(after.split(' ')) {
                let mut desk = Desk::after(before);
                assert_eq!(desk.stands(), stands, "after {before:?}");
                desk.steps(event);
                assert_eq!(desk.stands(), want, "{event} after {before:?}");
            }
        }
    }

    /// What stands in each of those states.
    #[test]
    fn the_words_of_every_state() {
        let comes = "loading | loading | loading | 9 lanes | Loading details";
        let full = "no data | no data | no data || Not up to date. The disk is full.";
        let table = [
            ("", "loading | loading | loading | loading"),
            ("s", "loading | loading | loading | loading"),
            ("sx", full),
            ("sls", comes),
            ("*", "loading | loading | loading | 9 lanes"),
            ("slsy", "loading | no data | no data | 9 lanes || Not up to date. The disk is full."),
            ("slscs", comes),
            (
                "slscsx",
                "no data | loading | loading | 9 lanes | Loading details || Not up to date. The disk is full.",
            ),
            ("slsq", comes),
            ("slsqs", comes),
            (
                "slsqsx",
                "no data | no data | no data | 9 lanes || Not up to date. The disk is full.",
            ),
            ("slsqsl", comes),
            ("slsqsls", comes),
            (
                "slsqslsq",
                "loading | no data | no data | 9 lanes || Not up to date. The store refuses the lanes that it lists.",
            ),
        ];
        for (before, want) in table {
            let desk = Desk::after(before);
            assert_eq!(desk.says(), want, "after {before:?}");
        }
    }

    #[test]
    fn a_damaged_lane_hides_no_other_words() {
        let mut desk = Desk::new();
        for _ in 0..30 {
            desk.seen();
            match desk.known.on_their_way() {
                [true, _] => desk.steps("l"),
                [_, true] => drop(desk.bars(damaged)),
                _ => break,
            }
        }
        let gaps = "loading | loading | loading";
        assert_eq!(desk.says(), format!("{gaps} | 9 lanes || Some counts are not known. Damaged."));
        desk.view.show(Span::new(DAY, DAY + 3_600 * SECOND));
        assert_eq!(
            desk.says(),
            format!("{gaps} | 9 lanes | Loading details || Some counts are not known. Damaged.")
        );
        // After "Try again" it is on its way: the old words would look as if nothing had happened.
        desk.steps("rs");
        assert_eq!(desk.says(), format!("{gaps} | 9 lanes | Loading details"));
    }

    #[test]
    fn a_rough_picture_says_that_it_is_rough() {
        let mut desk = Desk::ready();
        desk.view.show(Span::new(DAY, DAY + 3_600 * SECOND));
        assert!(desk.says().ends_with("9 lanes | Loading details"), "{}", desk.says());
        let longer = |q: &Question| rows(q, &State::Coarser(Step::at_least(60e6)));
        for _ in 0..30 {
            desk.seen();
            desk.bars(longer);
        }
        assert!(desk.says().ends_with("9 lanes | No finer counts"), "{}", desk.says());
    }

    #[test]
    fn what_failed_asks_nothing_by_itself() {
        let failed = |desk: &Desk| desk.known.list_failed().or(desk.known.bars_failed()).map(str::to_owned);
        // The list; the bars; the list, and the bars for which the rule was refused; the bars of a store that contradicts itself.
        for before in ["sx", "slsy", "slsqsx", "slsqslsq"] {
            let mut desk = Desk::after(before);
            let (why, asked) = (failed(&desk), (desk.lists.len(), desk.bars.len()));
            assert!(why.is_some());
            for _ in 0..20 {
                desk.seen();
                assert_eq!(failed(&desk), why, "the words stand still");
            }
            assert_eq!((desk.lists.len(), desk.bars.len()), asked, "{before}");
            desk.steps("r*");
            assert_eq!(failed(&desk), None);
        }
    }

    #[test]
    fn a_slow_list_after_another_rule_is_asked_for_once_and_no_bars_before_it() {
        // The store told us by itself, or only when we asked for bars.
        for told in ["c", ""] {
            let mut desk = Desk::ready();
            desk.view.show(Span::new(DAY, DAY + 3_600 * SECOND));
            desk.rule = 2;
            desk.steps(told);
            desk.steps("sqssssssssssssssssssss");
            assert_eq!((desk.lists.len(), desk.bars.len()), (1, 1), "{told}");
            assert_eq!(desk.known.bars_failed(), None);
            desk.steps("l");
            assert_eq!(desk.known.tiles.many(), 0, "the counts of the old lanes are gone");
            desk.settle();
            assert_eq!(desk.lists.len(), 1, "the list is right, so nobody asks for it again");
            assert_eq!(desk.bars.last().unwrap().1.rule, 2);
        }
    }

    #[test]
    fn a_list_from_before_the_refusal_is_asked_for_once_more() {
        let mut desk = Desk::ready();
        desk.view.show(Span::new(DAY, DAY + 3_600 * SECOND));
        // It was on its way when the bars were refused, and still has the old rule.
        desk.steps("csql");
        assert_eq!(desk.stands(), "oo!");
        desk.seen();
        assert_eq!((desk.lists.len(), desk.bars.len()), (2, 1));
        desk.steps("n*");
        assert_eq!(desk.stands(), "kk.");
    }

    #[test]
    fn a_lane_that_is_known_again_takes_its_words_away() {
        let mut desk = Desk::new();
        let (first, last) = (Span::new(0, 3 * DAY), Span::new(4 * DAY, 7 * DAY));
        desk.view.show(first);
        desk.steps("*c");
        for _ in 0..30 {
            desk.seen();
            match desk.known.on_their_way() {
                [true, _] => desk.steps("l"),
                // Only the lanes: all of them together can be counted.
                [_, true] => drop(desk.bars(|q| if q.lanes == [ALL] { exact(q) } else { damaged(q) })),
                _ => break,
            }
        }
        assert_eq!(
            (desk.failure().as_deref(), desk.stands().as_str()),
            (Some("Some counts are not known. Damaged."), "kk.")
        );
        desk.places = 7..9;
        assert_eq!(desk.failure().as_deref(), None, "a lane out of view has nothing to say");
        desk.places = 1..4;
        desk.view.show(last);
        assert_eq!(desk.failure().as_deref(), None, "nor has a time out of view");
        desk.view.show(first);
        desk.steps("c*");
        assert_eq!(desk.failure().as_deref(), None, "nobody pressed a button");
    }

    #[test]
    fn the_picture_of_the_whole_time_says_when_it_is_not_known() {
        let mut desk = Desk::after("sls");
        assert_eq!(desk.bars[0].0.lanes, [ALL]);
        desk.bars(damaged);
        desk.settle();
        assert_eq!(desk.failure().as_deref(), Some("Some counts are not known. Damaged."));
        desk.steps("r*");
        assert_eq!(desk.failure().as_deref(), None);
    }

    #[test]
    fn a_page_that_nobody_needs_any_more_gives_way() {
        let mut desk = Desk::new();
        desk.many = 3 * PAGE;
        desk.settle();
        desk.places = PAGE + 500..PAGE + 503;
        desk.seen();
        desk.places = 2 * PAGE + 500..2 * PAGE + 503;
        desk.seen();
        let from: Vec<u64> = desk.lists.iter().map(|wanted| wanted.from).collect();
        assert_eq!(from, [0, PAGE, 2 * PAGE]);
        let late = desk.known.on(Event::List(desk.lists[1].number, Some(Ok(desk.page()))));
        assert_eq!((late, desk.known.lanes.at(PAGE)), (Todo::default(), None), "it comes too late");
        desk.settle();
        assert_eq!(desk.known.lanes.name(desk.lanes()[0]), Some(&LaneKey("1-2500".into())));
    }

    #[test]
    fn a_new_order_comes_when_the_hand_is_gone() {
        let mut desk = Desk::ready();
        let hand = |over| Event::Hand(Hand { over, held: false });
        let before = desk.lanes();
        assert!(desk.known.on(hand(true)).news);
        desk.version = 1;
        desk.steps("cs");
        // New rows also make the time longer. That doesn't wait.
        let todo = desk.list(Some(Ok(desk.page())));
        assert!(todo.whole.is_some());
        desk.steps("*");
        assert_eq!(desk.lanes(), before);
        assert!(desk.says().ends_with("9 lanes | New order waiting"), "{}", desk.says());
        assert_eq!(desk.lists.len(), 1, "it is asked for once");
        desk.known.on(hand(false));
        desk.steps("*");
        assert_ne!(desk.lanes(), before);
        assert!(desk.says().ends_with("9 lanes"), "{}", desk.says());
    }

    #[test]
    fn a_change_while_a_page_is_on_its_way_asks_for_it_once_more() {
        let desk = Desk::after("scls");
        assert_eq!((desk.lists.len(), desk.stands().as_str()), (2, "aa."));
        assert_eq!(Desk::after("scl*").lists.len(), 2, "and then it is right");
    }

    #[test]
    fn one_lane_that_is_not_known_stops_nobody_and_try_again_asks_for_it() {
        let mut desk = Desk::after("sls");
        desk.bars(damaged);
        desk.seen();
        assert_ne!(desk.bars[1].0.lanes, desk.bars[0].0.lanes, "the others go on");
        desk.steps("brs");
        assert_eq!(desk.bars[2].0.lanes, desk.bars[0].0.lanes);
    }

    #[test]
    fn a_lane_that_is_gone_asks_for_the_list_and_leaves_a_failure_alone() {
        let gone = |q: &Question| rows(q, &State::NoSuchLane);
        let mut desk = Desk::after("slsbs");
        desk.bars(gone);
        desk.seen();
        assert_eq!(desk.lists.len(), 2);
        assert_eq!(
            desk.failure().as_deref(),
            Some("Some counts are not known. The store has no such lane any more."),
            "until the next list is there"
        );
        desk.steps("x");
        desk.bars(gone);
        desk.seen();
        assert_eq!((desk.lists.len(), desk.known.list_failed()), (2, Some(FULL)));
    }

    #[test]
    fn an_answer_that_is_none_is_a_failure() {
        let mut desk = Desk::after("s");
        desk.list(None);
        assert!(desk.known.list_failed().is_some());
        desk.steps("rs");
        desk.list(Some(Ok(List { found: 10, ..desk.page() })));
        assert_eq!(desk.known.list_failed(), Some("The store listed 9 lanes instead of 10."));
        desk.steps("rsls");
        desk.bars(|_| Some(Ok(vec![])));
        assert!(desk.known.bars_failed().is_some(), "rows for other lanes are no answer");
        desk.steps("rs");
        desk.bars(|_| None);
        assert!(desk.known.bars_failed().is_some());
    }

    #[test]
    fn first_the_coarse_picture_then_the_fine_one_then_the_margin() {
        let mut desk = Desk::new();
        desk.view.show(Span::new(3 * DAY, 3 * DAY + 3_600 * SECOND));
        let asked = desk.settle();
        let (whole, seen) = (asked[0].step, desk.view.seen());
        assert_eq!(asked[0].lanes, [ALL]);
        assert_eq!((asked[1].step, &asked[1].lanes), (whole, &desk.lanes()));
        let fine = asked[2].step;
        assert!(fine < whole && asked[2].tiles == fine.tiles(seen));
        assert!(asked[3].step == fine && asked[3].tiles.start < asked[2].tiles.start, "the margin");
        assert_eq!(asked.last().unwrap().lanes, [Lane(0), Lane(4)]);
        assert!(asked.windows(2).all(|two| two[0].number < two[1].number));
    }

    #[test]
    fn an_old_question_gives_way_and_its_answer_is_not_taken() {
        let mut desk = Desk::ready();
        desk.view.show(Span::new(DAY, DAY + 3_600 * SECOND));
        desk.seen();
        // A little further: the question at work still helps.
        desk.view.pan(40.0, 1000.0);
        desk.seen();
        assert_eq!(desk.bars.len(), 1);
        // Far away it doesn't.
        desk.view.show(Span::new(5 * DAY, 5 * DAY + 3_600 * SECOND));
        desk.seen();
        let (old, new) = (desk.bars[0].0.clone(), desk.bars[1].0.clone());
        assert!(new.number > old.number);
        let late = desk.known.on(Event::Bars(old.number, exact(&old)));
        assert_eq!(late, Todo::default(), "the old one comes too late");
        assert!(desk.known.tiles.get(Lane(1), old.step, old.tiles.start).is_none());
        // Its end is no failure of the new one.
        desk.known.on(Event::Bars(old.number, None));
        assert_eq!(desk.stands(), "ka.");
        assert!(desk.bars(exact).news);
    }

    #[test]
    fn new_rows_bring_only_their_own_tiles_again() {
        let mut desk = Desk::new();
        desk.view.show(Span::new(7 * DAY - 3_600 * SECOND, 7 * DAY));
        let fine = desk.settle()[2].step;
        desk.known.on(Event::Changed(Span::new(7 * DAY - SECOND, 7 * DAY)));
        let asked = desk.settle();
        assert_eq!(asked[0].step, fine, "what is seen comes first");
        assert!(asked.iter().all(|q| q.tiles.clone().count() == 1), "{asked:?}");
    }

    #[test]
    fn rows_that_come_while_it_counts_make_the_answer_old() {
        let mut desk = Desk::ready();
        desk.steps("cscbs");
        assert_eq!(desk.bars[1].0.tiles, desk.bars[0].0.tiles, "it is asked once more");
    }

    #[test]
    fn counting_goes_on_until_the_last_answer() {
        let mut desk = Desk::after("sls");
        desk.bars(|q| rows(q, &State::Counting { done: 34, of: 100 }));
        assert!(desk.says().ends_with("9 lanes | Counting: 34 %"), "{}", desk.says());
        desk.seen();
        assert_eq!(desk.bars.len(), 1, "it is still at work");
        desk.steps("b");
        assert_eq!(desk.stands(), "ko.");
        assert!(!desk.says().contains("Counting"));
    }

    #[test]
    fn a_question_never_brings_more_than_a_few_pictures() {
        for len in [500, SECOND, 600 * SECOND, DAY, 7 * DAY] {
            let mut desk = Desk::new();
            (desk.width, desk.many, desk.places) = (1800.0, 52, 1..51);
            desk.view.show(Span::new(DAY, DAY + len));
            for question in desk.settle() {
                assert!(size(&question) <= 4 * MOST, "{len}: {}", size(&question));
            }
        }
    }
}
