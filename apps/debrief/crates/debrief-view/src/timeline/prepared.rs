//! A stand-in for the store: 5,000 lanes with 50 million events that exist only as a formula. How many events a lane has up to a time is one
//! rising function, so the counts of every step fit together exactly. Whatever is measured with it has to be measured again with the store.

use super::counts::{Answer, Bar, Counts, Lane, Mark, Question, State, Tone, ALL};
use super::source::Source;
use super::view::Span;
use futures::channel::mpsc::UnboundedSender;
use gpui::{App, SharedString, Task};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

/// The lanes.
pub const LANES: u32 = 5_000;
/// The events of all lanes together.
pub const EVENTS: f64 = 50_000_000.0;
/// 25 December 2026, 22:00 UTC.
pub const FROM: i64 = 1_798_236_000_000_000;
/// A week.
pub const LONG: i64 = 7 * 86_400 * 1_000_000;

/// When an answer comes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delay {
    /// After this time.
    After(Duration),
    /// Never, and nobody says so.
    Never,
}

/// What the store does; a test can change it while the window is open.
#[derive(Debug, Clone)]
pub struct Prepared {
    /// When answers come.
    pub delay: Rc<Cell<Delay>>,
    /// The next answer is this failure.
    pub fails: Rc<Cell<Option<&'static str>>>,
    /// The end of the events.
    pub until: Rc<Cell<i64>>,
    /// How many questions were asked, and how many were stopped before their answer.
    pub asked: Rc<Cell<(u32, u32)>>,
    names: Rc<[SharedString]>,
}

impl Prepared {
    /// A week of events.
    pub fn new(delay: Delay) -> Self {
        let name = |n: u32| format!("Shop.Worker{:02} · WEB{:02} · {}", n % 40, n / 40 % 25, 4_000 + n).into();
        Self {
            delay: Rc::new(Cell::new(delay)),
            fails: Rc::default(),
            until: Rc::new(Cell::new(FROM + LONG)),
            asked: Rc::default(),
            names: (0..LANES).map(name).collect(),
        }
    }

    /// How many events a lane has before a time.
    pub fn before(&self, lane: Lane, at: i64) -> u64 {
        before(lane, at.min(self.until.get()))
    }
}

fn before(lane: Lane, at: i64) -> u64 {
    if at <= FROM {
        return 0;
    }
    let share = (at - FROM) as f64 / LONG as f64;
    // A few lanes have most of the events.
    let n = if lane == ALL { 0.0 } else { f64::from(lane.0) };
    let events = if lane == ALL {
        EVENTS
    } else {
        EVENTS * 0.1 / (n + 1.0).powf(0.9) / 1.45 + 400.0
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

/// Answers a question about events up to `until`.
pub fn answer(question: &Question, until: i64) -> Answer {
    let all = question.span();
    let counts = |lane: Lane| {
        let (mut bars, mut marks) = (Vec::new(), Vec::new());
        let first = question.step.bar(all.from()).from();
        let long = question.step.micros();
        let mut so_far = before(lane, first.min(until));
        let mut from = first.max(question.step.bar(FROM).from());
        while from < all.to().min(until) {
            let now = before(lane, (from + long).min(until));
            if now > so_far {
                let any = |every: u64| now / every > so_far / every;
                let tone = match () {
                    () if any(997) => Tone::Error,
                    () if any(101) => Tone::Warning,
                    () => Tone::Plain,
                };
                let n = u32::try_from(now - so_far).unwrap_or(u32::MAX);
                bars.push(Bar { from, n, tone });
                for (kind, every) in [(0, 9_001), (1, 5_003), (2, 1_009)] {
                    if any(every) {
                        let n = u32::try_from(now / every - so_far / every).unwrap_or(u32::MAX);
                        marks.push(Mark { at: from, kind, n });
                    }
                }
            }
            (so_far, from) = (now, from + long);
        }
        (lane, Counts { bars, marks })
    };
    Answer {
        question: question.number,
        version: 1,
        state: State::Exact,
        step: question.step,
        lanes: question.lanes.iter().map(|lane| counts(*lane)).collect(),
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

impl Source for Prepared {
    fn whole(&self) -> Span {
        Span::new(FROM, self.until.get())
    }

    fn lanes(&self) -> u32 {
        LANES
    }

    fn name(&self, lane: Lane) -> SharedString {
        self.names.get(lane.0 as usize).cloned().unwrap_or_default()
    }

    fn ask(&self, question: Question, reply: UnboundedSender<Answer>, cx: &App) -> Task<()> {
        let (delay, fails, until) = (self.delay.get(), self.fails.take(), self.until.get());
        let (asked, stopped) = self.asked.get();
        self.asked.set((asked + 1, stopped));
        let watch = Asked {
            of: self.asked.clone(),
            done: false,
        };
        let timer = match delay {
            Delay::After(time) => Some(cx.background_executor().timer(time)),
            Delay::Never => None,
        };
        cx.spawn(async move |_| {
            match timer {
                Some(timer) => timer.await,
                None => std::future::pending().await,
            }
            let mut answer = answer(&question, until);
            if let Some(why) = fails {
                answer.state = State::NotKnown(why.into());
            }
            watch.answered();
            // The window may be gone by now.
            gpui::if_there(reply.unbounded_send(answer));
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::step::Step;
    use super::*;

    #[test]
    fn the_events_add_up_to_fifty_million_in_every_step() {
        let all: u64 = (0..LANES).map(|n| before(Lane(n), FROM + LONG)).sum();
        assert!((45_000_000..55_000_000).contains(&all), "{all}");
        for (lane, step) in [(0, 60e6), (0, 3_600e6), (4_999, 3_600e6)] {
            let step = Step::at_least(step);
            let question = Question {
                number: 1,
                step,
                tiles: step.tiles(Span::new(FROM, FROM + LONG)),
                lanes: vec![Lane(lane)],
            };
            let answer = answer(&question, FROM + LONG);
            let sum: u64 = answer.lanes[0].1.bars.iter().map(|bar| u64::from(bar.n)).sum();
            assert_eq!(sum, before(Lane(lane), FROM + LONG), "lane {lane}, {step:?}");
        }
    }

    #[test]
    fn a_lane_never_loses_events() {
        for lane in [0, 17, 4_999] {
            let counts: Vec<u64> = (0..50_000).map(|n| before(Lane(lane), FROM + n * (LONG / 50_000))).collect();
            assert!(counts.windows(2).all(|two| two[0] <= two[1]), "{lane}");
        }
    }
}
