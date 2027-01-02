//! A stand-in for the store: 5,000 lanes with 50 million events that exist only as a formula. How many events a lane has up to a time is one
//! rising function, so the counts of every step fit together exactly. It refuses what the store refuses, and can do all that the store may do:
//! be slow, count in parts, have only longer bars, not know a lane, fail, or never answer.
//!
//! What it doesn't show: the store's own cost, and how long the store goes on after somebody let go of a question. So whatever is measured with
//! it has to be measured again with the store.

use super::counts::{Bar, Mark, Refused, Row, State, BARS_AT_ONCE, LANES_AT_ONCE};
use super::lanes::{LaneHead, LaneKey, LaneOrder, List, Wanted};
use super::source::{BarsOf, BarsRequest, Reply, Source};
use super::step::Step;
use super::view::Span;
use gpui::{App, Task};
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// The lanes.
pub const LANES: u32 = 5_000;
/// The events of all lanes together.
pub const EVENTS: f64 = 50_000_000.0;
/// 25 December 2026, 22:00 UTC.
pub const FROM: i64 = 1_798_236_000_000_000;
/// A week.
pub const LONG: i64 = 7 * 86_400 * 1_000_000;
/// The lane with a name as long as a path in a log can be.
pub const LONG_NAME: u32 = 3;

/// How often events are warnings and errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Often {
    /// Each so-many-th event is a warning.
    pub warnings: u64,
    /// Each so-many-th is an error.
    pub errors: u64,
    /// Within this time each so-many-th is an error instead.
    pub burst: Option<(Span, u64)>,
}

/// A usual log: few warnings, and fewer errors.
pub const CALM: Often = Often {
    warnings: 101,
    errors: 997,
    burst: None,
};
/// The worst for the drawing: nearly every bar has events, warnings and errors, each in another number than its neighbours.
pub const STORM: Often = Often {
    warnings: 3,
    errors: 7,
    burst: None,
};

/// When an answer comes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delay {
    /// After this time.
    After(Duration),
    /// Never, and nobody says so.
    Never,
}

/// The names of the lanes by one rule.
#[derive(Debug)]
struct Names {
    keys: Vec<LaneKey>,
    places: HashMap<LaneKey, u32>,
}

impl Names {
    fn new(name: impl Fn(u32) -> String) -> Arc<Self> {
        let keys: Vec<LaneKey> = (0..LANES).map(|n| LaneKey(name(n).into())).collect();
        let places = keys.iter().cloned().zip(0..).collect();
        Arc::new(Self { keys, places })
    }
}

/// What the store does; a test can change it while the window is open.
#[derive(Debug, Clone)]
pub struct Prepared {
    /// When answers come.
    pub delay: Rc<Cell<Delay>>,
    /// The next answer about bars is this failure.
    pub fails: Rc<Cell<Option<&'static str>>>,
    /// Every list is this failure, as long as it stands here.
    pub list_fails: Rc<Cell<Option<&'static str>>>,
    /// How many questions for the list were asked.
    pub lists: Rc<Cell<u32>>,
    /// The end of the events.
    pub until: Rc<Cell<i64>>,
    /// The rule by which lanes are made: 1, or another one with other names.
    pub rule: Rc<Cell<u64>>,
    /// So many lanes of the end stand first. So there is another order.
    pub turned: Rc<Cell<usize>>,
    /// So many answers say "counting" before the last one; each comes after the delay.
    pub parts: Rc<Cell<u32>>,
    /// The shortest bars that there are.
    pub finest: Rc<Cell<Option<Step>>>,
    /// The store can't read this lane.
    pub damaged: Rc<Cell<Option<u32>>>,
    /// The store can't read all lanes together.
    pub together_fails: Rc<Cell<bool>>,
    /// How often events are warnings and errors.
    pub often: Rc<Cell<Often>>,
    /// How many questions for bars were asked, and how many were stopped before their last answer.
    pub asked: Rc<Cell<(u32, u32)>>,
    names: [Arc<Names>; 2],
}

impl Prepared {
    /// A week of events.
    pub fn new(delay: Delay) -> Self {
        let first = |n: u32| match n {
            LONG_NAME => format!("/srv/{}/worker.log", "a-folder-with-a-long-name/".repeat(8)),
            _ => format!("Shop.Worker{:02} · WEB{:02} · {}", n % 40, n / 40 % 25, 4_000 + n),
        };
        Self {
            delay: Rc::new(Cell::new(delay)),
            fails: Rc::default(),
            list_fails: Rc::default(),
            lists: Rc::default(),
            until: Rc::new(Cell::new(FROM + LONG)),
            rule: Rc::new(Cell::new(1)),
            turned: Rc::default(),
            parts: Rc::default(),
            finest: Rc::default(),
            damaged: Rc::default(),
            together_fails: Rc::default(),
            often: Rc::new(Cell::new(CALM)),
            asked: Rc::default(),
            names: [Names::new(first), Names::new(|n| format!("host-{n:04}"))],
        }
    }

    fn names(&self) -> Arc<Names> {
        self.names[usize::from(self.rule.get() != 1)].clone()
    }

    fn wait(&self, cx: &App) -> Waiting {
        let executor = cx.background_executor().clone();
        Waiting(match self.delay.get() {
            Delay::After(time) => Some((executor, time)),
            Delay::Never => None,
        })
    }
}

struct Waiting(Option<(gpui::BackgroundExecutor, Duration)>);

impl Waiting {
    async fn once(&self) {
        match &self.0 {
            Some((executor, time)) => executor.timer(*time).await,
            None => std::future::pending().await,
        }
    }
}

/// How many events a lane has before a time. The lane is its place by the number of events; none is all lanes together.
fn before(lane: Option<u32>, at: i64) -> u64 {
    if at <= FROM {
        return 0;
    }
    let share = (at - FROM) as f64 / LONG as f64;
    // A few lanes have most of the events.
    let n = f64::from(lane.unwrap_or(0));
    let events = match lane {
        None => EVENTS,
        Some(_) => EVENTS * 0.1 / (n + 1.0).powf(0.9) / 1.45 + 400.0,
    };
    let turns = std::f64::consts::TAU;
    // Days and nights, and a beat of minutes. Together they never go back, because both shares are less than 1.
    let wave = |times: f64, part: f64| part * (turns * (times * share + n * 0.37)).sin() / (turns * times);
    let start = wave_start(n);
    (events * (share + wave(7.0, 0.55) + wave(1_009.0, 0.4) - start)).max(0.0) as u64
}

/// What the waves are at the beginning, so that the count begins at zero.
fn wave_start(n: f64) -> f64 {
    let turns = std::f64::consts::TAU;
    let at = (turns * n * 0.37).sin();
    0.55 * at / (turns * 7.0) + 0.4 * at / (turns * 1_009.0)
}

/// The bars and marks of a lane, for events up to `until`.
fn row(lane: Option<u32>, step: Step, span: Span, until: i64, often: Often) -> Row {
    let (mut bars, mut marks) = (Vec::new(), Vec::new());
    let long = step.micros();
    let mut from = step.bar(span.from()).from().max(step.bar(FROM).from());
    let mut so_far = before(lane, from.min(until));
    while from < span.to().min(until) {
        let now = before(lane, (from + long).min(until));
        if now > so_far {
            let of = |every: u64| u32::try_from(now / every - so_far / every).unwrap_or(u32::MAX);
            let errors = match often.burst {
                Some((within, every)) if (within.from()..within.to()).contains(&from) => every,
                _ => often.errors,
            };
            bars.push(Bar {
                from,
                n: of(1),
                warnings: of(often.warnings),
                errors: of(errors),
            });
            for (kind, every) in [(0, 9_001), (1, 5_003), (2, 1_009)] {
                if of(every) > 0 {
                    marks.push(Mark {
                        at: from,
                        kind,
                        n: of(every),
                    });
                }
            }
        }
        (so_far, from) = (now, from + long);
    }
    Row {
        state: State::Exact,
        bars,
        marks,
        more_marks: false,
    }
}

/// What the store is when a question comes.
#[derive(Debug, Clone)]
struct Now {
    names: Arc<Names>,
    rule: u64,
    until: i64,
    turned: usize,
    finest: Option<Step>,
    damaged: Option<u32>,
    together_fails: bool,
    often: Often,
}

impl Now {
    /// The lanes of a question. None in the list: all together. None in the result: there is no such lane.
    fn places(&self, request: &BarsRequest) -> Result<Vec<Option<Option<u32>>>, Refused> {
        if request.rule != self.rule {
            return Err(Refused::RuleChanged);
        }
        let bars = request.span.long() / request.step.micros();
        if bars > BARS_AT_ONCE {
            return Err(Refused::NotKnown(format!("{bars} bars are too many at once.")));
        }
        match &request.of {
            BarsOf::Together => Ok(vec![Some(None)]),
            BarsOf::Each(keys) if keys.len() > LANES_AT_ONCE => {
                Err(Refused::NotKnown(format!("{} lanes are too many at once.", keys.len())))
            }
            BarsOf::Each(keys) => Ok(keys.iter().map(|key| self.names.places.get(key).map(|n| Some(*n))).collect()),
        }
    }

    fn bars(&self, place: Option<Option<u32>>, request: &BarsRequest) -> Row {
        let nothing = |state| Row {
            state,
            bars: vec![],
            marks: vec![],
            more_marks: false,
        };
        match (place, self.finest) {
            (None, _) => nothing(State::NoSuchLane),
            (Some(Some(n)), _) if self.damaged == Some(n) => nothing(State::NotKnown("A file of this lane is damaged.".into())),
            (Some(None), _) if self.together_fails => nothing(State::NotKnown("A file is damaged.".into())),
            (Some(lane), Some(finest)) if finest > request.step => Row {
                state: State::Coarser(finest),
                ..row(lane, finest, request.span, self.until, self.often)
            },
            (Some(lane), _) => row(lane, request.step, request.span, self.until, self.often),
        }
    }

    fn list(&self, wanted: &Wanted) -> List {
        let search = wanted.search.as_deref().unwrap_or_default();
        let found = self.names.keys.iter().zip(0..).filter(|(key, _)| key.0.contains(search));
        let head = |(key, n): (&LaneKey, u32)| {
            let total = before(Some(n), self.until);
            LaneHead {
                key: key.clone(),
                // Good enough for the order: all lanes reach from end to end.
                first: FROM + i64::from(n * 7_919 % LANES),
                last: self.until - 1 - i64::from(n * 104_729 % LANES),
                total,
                errors: total / 997,
            }
        };
        let mut heads: Vec<LaneHead> = found.map(head).collect();
        heads.sort_by(|a, b| {
            let first = match wanted.order {
                LaneOrder::Events => b.total.cmp(&a.total),
                LaneOrder::Errors => b.errors.cmp(&a.errors),
                LaneOrder::LastSeen => b.last.cmp(&a.last),
                LaneOrder::FirstSeen => a.first.cmp(&b.first),
                LaneOrder::Name => std::cmp::Ordering::Equal,
            };
            first.then_with(|| a.key.cmp(&b.key))
        });
        let turn = self.turned.min(heads.len());
        heads.rotate_right(turn);
        let (found, all) = (heads.len() as u64, u64::from(LANES));
        let page = heads.into_iter().skip(wanted.from as usize).take(wanted.most as usize);
        List {
            rule: self.rule,
            version: self.until.unsigned_abs() + self.turned as u64,
            lanes: page.collect(),
            found,
            all,
            whole: Span::new(FROM, self.until),
        }
    }
}

/// Counts a question as stopped when it goes without its answer.
struct Asked {
    of: Rc<Cell<(u32, u32)>>,
    done: bool,
}

impl Asked {
    /// Takes all of it, so that the whole guard goes into the task and not only its field.
    fn answered(mut self) {
        self.done = true;
    }
}

impl Drop for Asked {
    fn drop(&mut self) {
        if !self.done {
            let (asked, stopped) = self.of.get();
            self.of.set((asked, stopped + 1));
        }
    }
}

impl Prepared {
    fn now(&self) -> Now {
        Now {
            names: self.names(),
            rule: self.rule.get(),
            until: self.until.get(),
            turned: self.turned.get(),
            finest: self.finest.get(),
            damaged: self.damaged.get(),
            together_fails: self.together_fails.get(),
            often: self.often.get(),
        }
    }
}

impl Source for Prepared {
    fn lanes(&self, wanted: Wanted, reply: Reply<List>, cx: &App) -> Task<()> {
        let (wait, now, executor) = (self.wait(cx), self.now(), cx.background_executor().clone());
        let fails = self.list_fails.get();
        self.lists.set(self.lists.get() + 1);
        cx.spawn(async move |_| {
            wait.once().await;
            if let Some(why) = fails {
                return reply.say(Err(Refused::NotKnown(why.into())));
            }
            let list = executor.spawn(async move { now.list(&wanted) }).await;
            reply.say(Ok(list));
        })
    }

    fn bars(&self, request: BarsRequest, reply: Reply<Vec<Row>>, cx: &App) -> Task<()> {
        let (wait, now, executor) = (self.wait(cx), self.now(), cx.background_executor().clone());
        let (fails, parts) = (self.fails.take(), self.parts.get());
        let (asked, stopped) = self.asked.get();
        self.asked.set((asked + 1, stopped));
        let watch = Asked {
            of: self.asked.clone(),
            done: false,
        };
        cx.spawn(async move |_| {
            wait.once().await;
            let places = match fails {
                Some(why) => Err(Refused::NotKnown(why.into())),
                None => now.places(&request),
            };
            let places = match places {
                Ok(places) => places,
                Err(why) => {
                    watch.answered();
                    return reply.say(Err(why));
                }
            };
            let of = u64::from(parts + 1);
            for done in 1..=of {
                let (now, places, request) = (now.clone(), places.clone(), request.clone());
                let rows = executor.spawn(async move { places.iter().map(|place| now.bars(*place, &request)).collect::<Vec<Row>>() });
                let mut rows = rows.await;
                if done < of {
                    for row in &mut rows {
                        row.state = State::Counting { done, of };
                        for bar in &mut row.bars {
                            bar.n = (u64::from(bar.n) * done).div_ceil(of) as u32;
                        }
                    }
                }
                reply.say(Ok(rows));
                if done < of {
                    wait.once().await;
                }
            }
            watch.answered();
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;

    fn now() -> Now {
        Prepared::new(Delay::Never).now()
    }

    fn request(now: &Now, lanes: std::ops::Range<usize>, step: f64, span: Span) -> BarsRequest {
        BarsRequest {
            of: BarsOf::Each(now.names.keys[lanes].to_vec()),
            rule: 1,
            step: Step::at_least(step),
            span,
        }
    }

    #[test]
    fn the_events_add_up_to_fifty_million_in_every_step() {
        let all: u64 = (0..LANES).map(|n| before(Some(n), FROM + LONG)).sum();
        assert!((45_000_000..55_000_000).contains(&all), "{all}");
        for (lane, step) in [(0, 60e6), (0, 3_600e6), (4_999, 3_600e6)] {
            let row = row(Some(lane), Step::at_least(step), Span::new(FROM, FROM + LONG), FROM + LONG, CALM);
            let sum: u64 = row.bars.iter().map(|bar| u64::from(bar.n)).sum();
            assert_eq!(sum, before(Some(lane), FROM + LONG), "lane {lane}, {step:?}");
        }
    }

    #[test]
    fn a_lane_never_loses_events() {
        for lane in [0, 17, 4_999] {
            let counts: Vec<u64> = (0..50_000).map(|n| before(Some(lane), FROM + n * (LONG / 50_000))).collect();
            assert!(counts.windows(2).all(|two| two[0] <= two[1]), "{lane}");
        }
    }

    #[test]
    fn it_refuses_what_the_store_refuses() {
        let now = now();
        let hour = Span::new(FROM, FROM + 3_600_000_000);
        assert_eq!(now.places(&request(&now, 0..200, 1e6, hour)).unwrap().len(), 200);
        assert!(matches!(now.places(&request(&now, 0..201, 1e6, hour)), Err(Refused::NotKnown(_))));
        assert!(matches!(now.places(&request(&now, 0..1, 5e5, hour)), Err(Refused::NotKnown(_))));
        let mut other = request(&now, 0..1, 1e6, hour);
        other.rule = 2;
        assert_eq!(now.places(&other), Err(Refused::RuleChanged));
    }

    #[test]
    fn the_list_has_pages_a_search_and_an_order() {
        let now = now();
        let mut wanted = Wanted {
            number: 1,
            from: 0,
            most: 10,
            search: None,
            order: LaneOrder::Events,
        };
        let list = now.list(&wanted);
        assert_eq!((list.found, list.all, list.lanes.len()), (5_000, 5_000, 10));
        assert!(list.lanes.windows(2).all(|two| two[0].total >= two[1].total));
        (wanted.search, wanted.order, wanted.from) = (Some("WEB07".into()), LaneOrder::Name, 195);
        let list = now.list(&wanted);
        assert_eq!((list.found, list.all, list.lanes.len()), (200, 5_000, 5));
        assert!(list.lanes.windows(2).all(|two| two[0].key < two[1].key));
    }
}
