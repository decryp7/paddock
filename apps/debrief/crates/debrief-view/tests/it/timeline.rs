use debrief_view::timeline::page::Timeline;
use debrief_view::timeline::prepared::{Delay, Prepared, FROM, LONG};
use debrief_view::timeline::view::Span;
use gpui::test_support::{start, Page};
use gpui::theme::{Accent, Look};
use gpui::{AppContext, Entity, Modifiers, TestAppContext, WindowOptions};
use std::time::Duration;

const SOON: Delay = Delay::After(Duration::from_millis(50));
const HOUR: i64 = 3_600_000_000;
/// The window, and the plot in it: the names take 200 points.
const WIDE: f32 = 1_200.0;
const HIGH: f32 = 600.0;
const PLOT: f32 = 1_000.0;

struct Shown {
    cx: TestAppContext,
    page: Page,
    line: Entity<Timeline>,
    store: Prepared,
}

fn shown(cx: &TestAppContext, delay: Delay) -> Shown {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    let store = Prepared::new(delay);
    let source = store.clone();
    cx.update(|cx| {
        cx.open_window(WindowOptions::default(), |_, cx| cx.new(|cx| Timeline::new(source, cx)))
            .detach()
    });
    cx.run_until_parked();
    let window = cx.windows()[0].downcast::<Timeline>().unwrap();
    let line = window.entity(&cx).unwrap();
    let page = Page::new("timeline", window.into(), &cx);
    page.resize(WIDE, HIGH);
    Shown { cx, page, line, store }
}

impl Shown {
    /// Lets time go by, and draws.
    fn wait(&self, millis: u64) {
        for _ in 0..millis.div_ceil(10) {
            self.cx.executor().advance_clock(Duration::from_millis(10));
            self.cx.run_until_parked();
            self.draw();
        }
    }

    fn draw(&self) {
        self.page.point_at("timeline", 0.0, 0.0);
    }

    fn seen(&self) -> Span {
        self.cx.read(|cx| self.line.read(cx).view().seen())
    }

    fn show(&self, from: i64, to: i64) {
        self.cx.update(|cx| {
            self.line
                .update(cx, |line, cx| line.turn(cx, |view| view.show(Span::new(from, to))))
        });
        self.draw();
    }

    fn frame(&self) -> debrief_view::timeline::frames::Frame {
        self.cx.update(|cx| self.line.update(cx, |line, _| *line.frames().last().unwrap()))
    }
}

#[gpui::test]
fn every_lane_says_loading_and_then_shows_its_bars(cx: &mut TestAppContext) {
    let s = shown(cx, SOON);
    let first = s.frame();
    assert_eq!(
        (first.blocks, first.gaps),
        (0, first.lanes),
        "a gap in every lane, and no lane is empty"
    );
    assert!((30..40).contains(&first.lanes), "{first:?}");
    s.wait(300);
    let then = s.frame();
    assert_eq!((then.gaps, then.rough), (0, 0));
    assert!(then.blocks > 1_000, "{then:?}");
}

#[gpui::test]
fn a_zoom_shows_the_coarse_picture_at_once_and_the_fine_one_when_it_comes(cx: &mut TestAppContext) {
    let s = shown(cx, SOON);
    s.wait(300);
    s.show(FROM + LONG / 2, FROM + LONG / 2 + HOUR);
    let at_once = s.frame();
    assert!(at_once.blocks > 0 && at_once.gaps == 0, "{at_once:?}");
    assert_eq!(at_once.rough, at_once.blocks, "it says that it is rough");
    s.wait(200);
    let then = s.frame();
    assert_eq!((then.gaps, then.rough), (0, 0));
    assert!(then.blocks > at_once.blocks);
}

#[gpui::test]
fn a_store_that_never_answers_keeps_the_old_picture(cx: &mut TestAppContext) {
    let s = shown(cx, SOON);
    s.wait(300);
    s.store.delay.set(Delay::Never);
    for n in 0..20 {
        s.show(FROM + n * 8 * HOUR, FROM + n * 8 * HOUR + HOUR / 2);
        let frame = s.frame();
        assert!(frame.gaps == 0 && frame.blocks > 0, "{n}: {frame:?}");
    }
    let (asked, stopped) = s.store.asked.get();
    assert!(
        stopped >= 19 && asked - stopped <= 20,
        "only one question is at work: {asked} asked, {stopped} stopped"
    );
}

#[gpui::test]
fn lanes_that_come_into_view_have_their_row_at_once(cx: &mut TestAppContext) {
    let s = shown(cx, SOON);
    s.wait(300);
    s.cx.update(|cx| s.line.update(cx, |line, cx| line.scroll_by(40_000.0, cx)));
    s.draw();
    let frame = s.frame();
    assert_eq!(frame.gaps, frame.lanes, "{frame:?}");
    s.wait(300);
    assert_eq!(s.frame().gaps, 0);
}

#[gpui::test]
fn the_hand_moves_the_time_chooses_a_part_and_zooms(cx: &mut TestAppContext) {
    let s = shown(cx, SOON);
    s.show(FROM + LONG / 2, FROM + LONG / 2 + HOUR);
    let point = HOUR / PLOT as i64;
    s.page.drag("timeline", -100.0, 0.0);
    let moved = s.seen().from() - (FROM + LONG / 2);
    assert!((moved - 100 * point).abs() <= 2, "{moved}");
    // The pointer is in the middle of the window: 600 points from its left side, and 400 from that of the plot.
    let before = s.seen();
    s.page.point_at("timeline", 0.0, 0.0);
    let at = |span: Span| span.from() + span.long() * 4 / 10;
    for dy in [200.0, 300.0, -100.0] {
        s.page.scroll_here(0.0, dy, Modifiers::control());
    }
    let after = s.seen();
    assert!(after.long() < before.long());
    assert!((at(before) - at(after)).abs() < 2 * point, "the time under the pointer stays");
    // Without a key the wheel scrolls the lanes, and the time stays.
    s.page.scroll_here(0.0, -300.0, Modifiers::default());
    assert_eq!(s.seen(), after);
}

#[gpui::test]
fn the_minimap_moves_the_time_by_its_window(cx: &mut TestAppContext) {
    let s = shown(cx, SOON);
    s.show(FROM + LONG / 2, FROM + LONG / 2 + 12 * HOUR);
    let before = s.seen();
    // From the middle of the window to the minimap's window: it begins in the middle of the plot, at 700.
    let frame = s.page.bounds("timeline").unwrap();
    let map = gpui::point(frame.origin.x + gpui::px(720.0), frame.origin.y + gpui::px(15.0));
    s.page.click_at(map);
    assert_eq!(s.seen(), before, "a click on its window moves nothing");
    let beside = gpui::point(frame.origin.x + gpui::px(400.0), map.y);
    s.page.click_at(beside);
    let middle = (s.seen().from() + s.seen().to()) / 2 - FROM;
    assert!((middle - LONG / 5).abs() < HOUR / 10, "beside it the window comes to the pointer");
}

#[gpui::test]
fn a_failure_is_said_and_asked_again(cx: &mut TestAppContext) {
    let s = shown(cx, SOON);
    s.wait(300);
    s.store.fails.set(Some("The disk is full."));
    s.show(FROM + HOUR, FROM + 2 * HOUR);
    s.wait(100);
    assert!(s.page.shows("Not up to date. The disk is full."));
    assert!(s.frame().blocks > 0, "the old picture stays");
    s.page.click("timeline-retry");
    s.wait(200);
    assert!(!s.page.shows("Not up to date. The disk is full."));
    assert_eq!(s.frame().rough, 0);
}

#[gpui::test]
fn new_rows_go_along_at_the_end_and_move_nothing_elsewhere(cx: &mut TestAppContext) {
    let s = shown(cx, SOON);
    let end = FROM + LONG;
    let grow = |by: i64| {
        let until = s.store.until.get();
        s.store.until.set(until + by);
        s.cx.update(|cx| s.line.update(cx, |line, cx| line.changed(Span::new(until, until + by), cx)));
        s.wait(100);
    };
    s.show(end - HOUR, end);
    s.wait(300);
    grow(HOUR / 6);
    assert_eq!(s.seen(), Span::new(end - HOUR + HOUR / 6, end + HOUR / 6));
    assert_eq!(s.frame().gaps, 0, "what was there is moved and not fetched as a whole");
    s.show(FROM + HOUR, FROM + 2 * HOUR);
    let before = s.seen();
    grow(HOUR / 6);
    assert_eq!(s.seen(), before);
}
