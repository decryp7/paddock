//! What a frame of the timeline costs: 5,000 lanes, 50 million events, 50 lanes in view, 1,000 frames while a hand moves it, with a store that
//! answers after 50 ms, after 500 ms and never, with a full cache of thin lanes while new rows come, and with errors everywhere. Windows in memory; nothing
//! is shown.
//!
//! `cargo run --release --example frames [-- <folder for pictures>]`
//!
//! The counts are a formula (`prepared`). With the store's own counts this has to run again.

#![allow(clippy::expect_used, reason = "a measurement ends at its first fault")]

extern crate paddock_kit as gpui;

use debrief_view::timeline::page::{Kept, Timeline};
use debrief_view::timeline::prepared::{Delay, Prepared, CALM, FROM, LONG, STORM};
use debrief_view::timeline::view::{Hold, Span, View};
use gpui::test::TestWindowExt as _;
use gpui::test_support::pictures::Studio;
use gpui::theme::{Accent, Look};
use gpui::{AnyWindowHandle, AppContext as _, Context, Entity};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

const HOUR: i64 = 3_600_000_000;
/// A frame at 120 Hz.
const FRAME: Duration = Duration::from_micros(8_333);
/// The names take 200 points and the head 50, so 1,000 points and 50 lanes are left.
const WIDE: f32 = 1_200.0;
const HIGH: f32 = 950.0;
const PLOT: f32 = 1_000.0;

/// What the hand does in a frame.
type Hand = fn(usize, &mut Timeline, &mut Context<Timeline>);

/// 250 frames each.
const HANDS: [(&str, Hand); 5] = [
    ("drag the time", |n, line, cx| {
        line.turn(cx, |view| view.pan(if n < 125 { 9.0 } else { -9.0 }, PLOT));
    }),
    ("zoom in and out", |n, line, cx| {
        line.turn(cx, |view| view.zoom(400.0, PLOT, if n < 125 { 0.93 } else { 1.0 / 0.93 }));
    }),
    ("move the minimap", |n, line, cx| {
        line.turn(cx, |view| *view = view.dragged(Hold::Whole, if n < 125 { 0.002 } else { -0.002 }));
    }),
    ("choose parts", |n, line, cx| {
        line.turn(cx, |view| {
            if n % 50 == 49 {
                view.choose(300.0, 420.0, PLOT);
            } else if n % 50 == 0 {
                view.show(middle());
            }
        });
        cx.notify();
    }),
    ("scroll the lanes", |n, line, cx| {
        line.scroll_by(if n < 125 { 47.0 } else { -47.0 }, cx);
    }),
];

fn middle() -> Span {
    Span::new(FROM + LONG / 2, FROM + LONG / 2 + 6 * HOUR)
}

struct Stage {
    studio: Studio,
    window: AnyWindowHandle,
    line: Entity<Timeline>,
    store: Prepared,
}

impl Stage {
    fn new() -> Self {
        let mut studio = Studio::new(Look::new(Accent::GRAPHITE), ());
        let store = Prepared::new(Delay::After(Duration::from_millis(50)));
        let (source, kept) = (store.clone(), Rc::new(RefCell::new(None)));
        let keep = kept.clone();
        let window = studio.open(WIDE, HIGH, move |_, cx| {
            let line = cx.new(|cx| Timeline::new(source, cx));
            *keep.borrow_mut() = Some(line.clone());
            line
        });
        let line = kept.borrow_mut().take().expect("the timeline was made");
        Self {
            studio,
            window,
            line,
            store,
        }
    }

    fn with<R>(&mut self, f: impl FnOnce(&mut Timeline, &mut Context<Timeline>) -> R) -> R {
        let line = self.line.clone();
        self.studio.update(|cx| line.update(cx, f))
    }

    fn draw(&mut self) {
        let window = self.window;
        self.studio
            .update(|cx| window.update(cx, |_, w, cx| w.render_frame(cx)).expect("the window is open"));
    }

    /// The time of a frame goes by, and answers that are due come in.
    fn wait(&mut self) {
        // Outside of the program's own turn: what is due runs at once, and it takes a turn of its own.
        let executor = self.studio.update(|cx| cx.background_executor().clone());
        executor.advance_clock(FRAME);
        self.studio.update(|_| ());
    }

    fn settle(&mut self) {
        self.store.delay.set(Delay::After(Duration::from_millis(50)));
        for _ in 0..200 {
            self.wait();
            self.draw();
        }
    }

    fn kept(&mut self) -> Kept {
        self.with(|line, _| line.kept())
    }

    /// Goes through lanes with few events until the cache is full and the clean-up has begun.
    fn fill(&mut self) {
        self.with(|line, cx| line.turn(cx, |view| view.show(Span::new(FROM, FROM + 2 * HOUR))));
        for _ in 0..400 {
            if self.kept().cleaned.gone > 0 {
                return;
            }
            self.with(|line, cx| line.scroll_by(800.0, cx));
            for _ in 0..40 {
                self.wait();
                self.draw();
            }
        }
        panic!("the cache never got full: {:?}", self.kept());
    }

    /// Lanes by another rule: all counts go at once, from a full cache.
    fn other_rule(&mut self) {
        let before = self.kept();
        self.store.rule.set(2);
        self.with(|line, cx| {
            line.frames().clear();
            line.changed(Span::new(FROM, FROM + LONG), cx);
        });
        self.settle();
        let slowest = self.with(|line, _| line.frames().slowest().copied()).expect("frames were drawn");
        println!(
            "another rule, {} tiles go at once: the slowest frame {:.2} ms, {:.2} ms of it for the answers",
            before.tiles,
            slowest.cost().as_secs_f64() * 1e3,
            slowest.took_in.as_secs_f64() * 1e3
        );
    }

    /// An hour of new rows at the end.
    fn grow(&mut self) {
        let until = self.store.until.get();
        self.store.until.set(until + HOUR);
        self.with(|line, cx| line.changed(Span::new(until, until + HOUR), cx));
    }
}

fn main() {
    let pictures = std::env::args().nth(1).map(PathBuf::from);
    println!("ms of the window's thread for a frame, with the answers and changes that came in");
    println!("the hand          answers            median  99 of 100  slowest  the slowest drew");
    let soon = Delay::After(Duration::from_millis(50));
    for (delay, name, full, often) in [
        (soon, "after 50 ms", false, CALM),
        (Delay::After(Duration::from_millis(500)), "after 500 ms", false, CALM),
        (Delay::Never, "never", false, CALM),
        (soon, "50 ms, full cache", true, CALM),
        (soon, "50 ms, all errors", false, STORM),
    ] {
        let mut stage = Stage::new();
        stage.store.often.set(often);
        // The first lanes came before that.
        stage.with(|line, cx| line.changed(Span::new(FROM, FROM + LONG), cx));
        stage.settle();
        if full {
            stage.fill();
        }
        for (what, hand) in HANDS {
            stage.with(|line, cx| line.turn(cx, |view: &mut View| view.show(middle())));
            stage.settle();
            stage.store.delay.set(delay);
            stage.with(|line, _| line.frames().clear());
            let before = stage.kept();
            let (began, mut clock) = (Instant::now(), Duration::ZERO);
            for n in 0..250 {
                if full && n % 30 == 15 {
                    stage.grow();
                }
                stage.with(|line, cx| hand(n, line, cx));
                let frame = Instant::now();
                stage.draw();
                clock = clock.max(frame.elapsed());
                stage.wait();
                if let (110, Some(folder)) = (n, &pictures) {
                    stage.picture(folder, &format!("{what}, {name}"));
                }
            }
            let ms = |time: Option<Duration>| time.map_or(f64::NAN, |time| time.as_secs_f64() * 1e3);
            let (median, most, slowest) = stage.with(|line, _| {
                let frames = line.frames();
                (ms(frames.within(50)), ms(frames.within(99)), frames.slowest().copied())
            });
            let slowest = slowest.expect("frames were drawn");
            println!(
                "{what:<17} {name:<17} {median:>7.2} {most:>10.2} {:>8.2}  {} lanes, {} blocks ({} rough), {} signs, {} gaps, answers {:.2} ms",
                ms(Some(slowest.cost())),
                slowest.lanes,
                slowest.blocks,
                slowest.rough,
                slowest.signs,
                slowest.gaps,
                ms(Some(slowest.took_in)),
            );
            let kept = stage.kept();
            println!(
                "{:<36}{} tiles, {:.1} MB; the clean-up looked at {} and let {} go; all of GPUI's frame, slowest: {:.2} ms; {:.1} s",
                "",
                kept.tiles,
                kept.bytes as f64 / 1e6,
                kept.cleaned.looked - before.cleaned.looked,
                kept.cleaned.gone - before.cleaned.gone,
                ms(Some(clock)),
                began.elapsed().as_secs_f64()
            );
        }
        if full {
            stage.other_rule();
        }
        let (asked, stopped) = stage.store.asked.get();
        println!("{:<36}{asked} questions, {stopped} of them stopped", "");
    }
}

impl Stage {
    fn picture(&mut self, folder: &std::path::Path, name: &str) {
        match self.studio.picture(self.window) {
            Ok(picture) => picture.save(folder.join(format!("{name}.png"))).expect("the picture is saved"),
            Err(why) => println!("no picture of {name}: {why:?}"),
        }
    }
}
