use debrief_view::timeline::lanes::LaneOrder;
use debrief_view::timeline::page::Timeline;
use debrief_view::timeline::prepared::{Delay, Prepared, FROM, LONG};
use debrief_view::timeline::step::Step;
use debrief_view::timeline::view::{Follow, Span};
use gpui::test_support::{start, Page};
use gpui::theme::{Accent, Look};
use gpui::{point, px, AppContext, Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, WindowOptions};
use std::time::Duration;

const SOON: Delay = Delay::After(Duration::from_millis(50));
const HOUR: i64 = 3_600_000_000;
/// A reason of a store that is far longer than the window is wide.
const LONG_REASON: &str = "The file /srv/a-folder-with-a-long-name/another-folder-with-a-long-name/and-one-more/worker.log of 27 December 2026 could not be read from its third part on: another program holds it, and it was still held after five tries. Close that program and try again, or leave this file out.";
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

    fn scroll(&self, points: f64) {
        self.cx.update(|cx| self.line.update(cx, |line, cx| line.scroll_by(points, cx)));
        self.draw();
    }

    fn changed(&self, span: Span) {
        self.cx.update(|cx| self.line.update(cx, |line, cx| line.changed(span, cx)));
    }

    /// The whole names of the lanes in view.
    fn names(&self) -> Vec<String> {
        self.cx.read(|cx| self.line.read(cx).names())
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

/// One that has its picture.
fn ready(cx: &TestAppContext) -> Shown {
    let s = shown(cx, SOON);
    s.wait(400);
    let frame = s.frame();
    assert_eq!((frame.gaps, frame.rough), (0, 0));
    assert!(frame.blocks > 1_000, "{frame:?}");
    s
}

#[gpui::test]
fn the_whole_height_says_loading_until_the_lanes_and_their_bars_are_there(cx: &mut TestAppContext) {
    let s = shown(cx, SOON);
    let first = s.frame();
    assert_eq!((first.blocks, first.gaps), (0, first.lanes), "no lane is empty");
    assert!((30..40).contains(&first.lanes), "{first:?}");
    assert_eq!(ready(cx).frame().lanes, first.lanes);
}

#[gpui::test]
fn a_zoom_shows_the_coarse_picture_at_once_and_the_fine_one_when_it_comes(cx: &mut TestAppContext) {
    let s = ready(cx);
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
    let s = ready(cx);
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
    let s = ready(cx);
    s.scroll(40_000.0);
    let frame = s.frame();
    assert_eq!(frame.gaps, frame.lanes, "{frame:?}");
    s.wait(300);
    assert_eq!(s.frame().gaps, 0);
}

#[gpui::test]
fn the_hand_moves_the_time_chooses_a_part_and_zooms(cx: &mut TestAppContext) {
    let s = ready(cx);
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
    let s = ready(cx);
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
    let s = ready(cx);
    s.store.fails.set(Some("The disk is full."));
    s.show(FROM + HOUR, FROM + 2 * HOUR);
    s.wait(100);
    assert!(s.page.shows("Not up to date. The disk is full."));
    assert!(s.frame().blocks > 0, "the old picture stays");
    // Lanes that come into view now: their counts are not on the way, so nothing says "loading".
    s.scroll(3_000.0);
    let frame = s.frame();
    assert_eq!((frame.gaps, frame.unknown), (0, frame.lanes), "{frame:?}");
    s.page.click("timeline-retry");
    s.wait(200);
    assert!(!s.page.shows("Not up to date. The disk is full."));
    assert_eq!(s.frame().rough, 0);
}

#[gpui::test]
fn new_rows_move_nothing_unless_somebody_follows_the_end(cx: &mut TestAppContext) {
    let s = ready(cx);
    let end = FROM + LONG;
    let grow = |by: i64| {
        let until = s.store.until.get();
        s.store.until.set(until + by);
        s.changed(Span::new(until, until + by));
        s.wait(100);
    };
    for from in [end - HOUR, FROM + HOUR] {
        s.show(from, from + HOUR);
        s.wait(300);
        let before = s.seen();
        grow(HOUR / 6);
        assert_eq!(s.seen(), before, "it stays where the person put it");
    }
    s.cx.update(|cx| s.line.update(cx, |line, _| line.follow(Follow::End)));
    grow(HOUR / 6);
    assert_eq!(s.seen().to(), end + 3 * (HOUR / 6));
    assert_eq!(s.seen().long(), HOUR);
    assert_eq!(s.frame().gaps, 0, "something is drawn at once");
}

#[gpui::test]
fn another_rule_shows_no_count_under_a_wrong_name(cx: &mut TestAppContext) {
    let s = ready(cx);
    // The lanes change while a question is at work.
    s.show(FROM + HOUR, FROM + 2 * HOUR);
    s.store.rule.set(2);
    s.changed(Span::new(FROM, FROM + 1));
    let mut seen = false;
    for _ in 0..40 {
        let before = s.names();
        s.wait(10);
        let (now, frame) = (s.names(), s.frame());
        if before != now {
            assert!(before[0].starts_with("Shop") && now[0].starts_with("host"), "{before:?} {now:?}");
            assert_eq!(
                (frame.blocks, frame.gaps),
                (0, frame.lanes),
                "the old counts are gone with the old names"
            );
            seen = true;
        }
    }
    assert!(seen);
    let frame = s.frame();
    assert!(frame.gaps == 0 && frame.rough == 0 && frame.blocks > 0, "{frame:?}");
}

#[gpui::test]
fn no_lane_changes_its_place_under_the_hand(cx: &mut TestAppContext) {
    let s = ready(cx);
    let top = s.names();
    s.scroll(200.0);
    s.wait(100);
    let before = s.names();
    s.store.turned.set(3);
    s.changed(Span::new(FROM, FROM + 1));
    // The pointer lies over the lanes with each frame.
    s.wait(200);
    assert_eq!(s.names(), before);
    assert!(s.page.shows("New order waiting"));
    let blocks = s.frame().blocks;
    assert!(blocks > 0, "the bars are there as always");
    let mut hand = VisualTestContext::from_window(s.page.window(), &s.cx);
    let mut away = |button| {
        for _ in 0..20 {
            s.cx.executor().advance_clock(Duration::from_millis(10));
            hand.simulate_mouse_move(point(px(WIDE + 50.0), px(HIGH + 50.0)), button, Modifiers::default());
        }
    };
    // A hand that drags the time can leave the window.
    s.page.hold("timeline", 40.0, 0.0);
    away(Some(MouseButton::Left));
    assert!(s.page.shows("New order waiting"));
    s.page.release();
    away(None);
    assert!(!s.page.shows("New order waiting"));
    assert_eq!(s.names(), before, "three came above them, and those in view stand where they stood");
    s.scroll(-1e9);
    assert_eq!(s.names()[3..], top[..top.len() - 3]);
}

#[gpui::test]
fn a_search_and_an_order_are_the_stores_work_and_keep_the_counts(cx: &mut TestAppContext) {
    let s = ready(cx);
    assert!(s.page.shows("5,000 lanes"));
    let choose = |search: Option<&str>, order| {
        let search = search.map(Into::into);
        s.cx.update(|cx| s.line.update(cx, |line, cx| line.choose(search, order, cx)));
        s.wait(60);
    };
    choose(Some("Worker00 · WEB00"), LaneOrder::Name);
    assert!(s.page.shows("5 of 5,000 lanes"));
    let names = s.names();
    assert!(names.len() == 5 && names[0].contains("WEB00 · 4000"), "{names:?}");
    assert!(s.frame().gaps < 5, "the counts of a lane that was in view are still there");
    choose(None, LaneOrder::Name);
    s.wait(300);
    let names = s.names();
    assert!(names.windows(2).all(|two| two[0] <= two[1]), "{names:?}");
    assert_eq!(s.frame().gaps, 0);
}

#[gpui::test]
fn longer_bars_and_counting_in_parts_are_shown_as_rough(cx: &mut TestAppContext) {
    let s = ready(cx);
    s.store.finest.set(Some(Step::at_least(60e6)));
    s.show(FROM + LONG / 2, FROM + LONG / 2 + HOUR);
    s.wait(300);
    let frame = s.frame();
    assert!(frame.rough == frame.blocks && frame.blocks > 0 && frame.gaps == 0, "{frame:?}");
    let asked = s.store.asked.get();
    s.wait(200);
    assert_eq!(s.store.asked.get(), asked, "there is no finer one, so nobody asks again");
    s.store.finest.set(None);
    s.store.parts.set(3);
    s.show(FROM + LONG / 4, FROM + LONG / 4 + HOUR);
    s.wait(70);
    assert!(s.page.shows("Counting: 25 %"));
    assert!(s.frame().rough > 0);
    s.wait(900);
    assert!(!s.page.shows("Counting: 25 %"));
    assert_eq!(s.frame().rough, 0);
}

#[gpui::test]
fn a_lane_that_the_store_can_not_read_says_so_and_the_others_go_on(cx: &mut TestAppContext) {
    let s = shown(cx, SOON);
    s.store.damaged.set(Some(5));
    s.wait(400);
    let frame = s.frame();
    assert_eq!((frame.gaps, frame.unknown), (0, 1), "{frame:?}");
    assert!(s.page.shows("Some counts are not known. A file of this lane is damaged."));
    s.store.damaged.set(None);
    s.page.click("timeline-retry");
    s.wait(10);
    assert_eq!(
        (s.frame().gaps, s.frame().unknown),
        (1, 0),
        "it is on its way, and the lane says so"
    );
    assert!(s.page.shows("Loading details") && !s.page.shows("timeline-failure"));
    s.wait(300);
    assert_eq!((s.frame().gaps, s.frame().unknown), (0, 0));
}

#[gpui::test]
fn a_lane_that_is_known_again_takes_its_words_away(cx: &mut TestAppContext) {
    let s = shown(cx, SOON);
    s.store.damaged.set(Some(5));
    s.wait(400);
    let words = "Some counts are not known. A file of this lane is damaged.";
    assert!(s.page.shows(words));
    s.scroll(40_000.0);
    s.wait(300);
    assert!(!s.page.shows(words), "that lane is out of view");
    s.scroll(-40_000.0);
    s.wait(300);
    assert!(s.page.shows(words));
    s.store.damaged.set(None);
    s.changed(Span::new(FROM, FROM + LONG));
    s.wait(300);
    assert!(!s.page.shows(words), "nobody pressed a button");
    assert_eq!(s.frame().unknown, 0);
}

#[gpui::test]
fn a_failure_hides_no_lane_and_no_other_words(cx: &mut TestAppContext) {
    let s = shown(cx, SOON);
    s.store.damaged.set(Some(0));
    s.wait(400);
    let words = "Some counts are not known. A file of this lane is damaged.";
    let (strip, lanes) = (s.page.bounds("timeline-failure").unwrap(), s.page.bounds("timeline").unwrap());
    assert!(
        strip.top() >= lanes.bottom() && lanes.bottom() > px(HIGH - 60.0),
        "{strip:?} {lanes:?}"
    );
    assert_eq!(s.frame().unknown, 1, "the damaged lane is the first one, and it is seen");
    let search = Some("Worker00 · WEB00".into());
    s.cx.update(|cx| s.line.update(cx, |line, cx| line.choose(search, LaneOrder::Events, cx)));
    s.wait(300);
    assert!(s.page.shows(words) && s.page.shows("5 of 5,000 lanes"));
    // A press on the strip is none on the lanes.
    let before = s.seen();
    s.page.drag("timeline-failure", -100.0, 0.0);
    assert_eq!(s.seen(), before);
}

#[gpui::test]
fn the_strip_stays_when_it_lies_over_the_lane_that_it_speaks_of(cx: &mut TestAppContext) {
    let s = shown(cx, SOON);
    // The last lane in view: the strip takes the place of this one.
    let last = s.frame().lanes as u32 - 1;
    s.store.damaged.set(Some(last));
    s.wait(400);
    let lanes: Vec<(usize, usize)> = (0..5)
        .map(|_| {
            s.cx.update(|cx| s.line.update(cx, |_, cx| cx.notify()));
            s.cx.run_until_parked();
            (s.frame().lanes, s.frame().unknown)
        })
        .collect();
    assert_eq!(
        lanes,
        [(last as usize - 1, 0); 5],
        "the strip is there in every frame, and the list doesn't jump"
    );
    assert!(s.page.shows("timeline-failure"));
    // Scrolled away from it, the strip goes.
    s.scroll(40_000.0);
    s.wait(300);
    assert!(!s.page.shows("timeline-failure"));
}

#[gpui::test]
fn a_long_reason_takes_one_line_and_is_read_whole_under_the_pointer(cx: &mut TestAppContext) {
    let s = shown(cx, SOON);
    let whole = || {
        s.page.point_at("timeline-failure", -200.0, 0.0);
        s.cx.executor().advance_clock(Duration::from_secs(2));
        s.cx.run_until_parked();
        s.page.shows("whole-text")
    };
    s.store.fails.set(Some(LONG_REASON));
    s.wait(400);
    let (strip, button) = (s.page.bounds("timeline-failure").unwrap(), s.page.bounds("timeline-retry").unwrap());
    assert_eq!((strip.size.width, strip.size.height), (px(WIDE), px(40.0)));
    assert!(button.right() < strip.right() && button.top() > strip.top(), "{button:?}");
    let words = s.page.bounds(&format!("Not up to date. {LONG_REASON}")).unwrap();
    assert!(words.size.height < px(24.0) && words.right() < button.left(), "one line: {words:?}");
    assert!(whole());
}

#[gpui::test]
fn a_minimap_without_counts_is_not_an_empty_one(cx: &mut TestAppContext) {
    let s = shown(cx, SOON);
    s.store.together_fails.set(true);
    s.wait(400);
    let frame = s.frame();
    assert_eq!(
        (frame.gaps, frame.unknown, frame.map),
        (0, 0, (0, 1)),
        "every lane is right: {frame:?}"
    );
    assert!(s.page.shows("Some counts are not known. A file is damaged."));
    s.store.together_fails.set(false);
    s.page.click("timeline-retry");
    s.wait(300);
    assert_eq!(s.frame().map, (0, 0));
    assert!(s.page.shows("5,000 lanes"));
}

#[gpui::test]
fn a_minimap_that_nobody_counts_any_more_does_not_say_loading(cx: &mut TestAppContext) {
    let s = shown(cx, SOON);
    assert_eq!(s.frame().map, (1, 0), "it is on its way");
    s.store.fails.set(Some("The disk is full."));
    s.wait(200);
    assert_eq!(s.frame().map, (0, 1), "the bars failed");
    let s = shown(cx, SOON);
    s.store.list_fails.set(Some("The disk is full."));
    s.cx.update(|cx| s.line.update(cx, |line, cx| line.choose(None, LaneOrder::Name, cx)));
    s.wait(200);
    assert_eq!(s.frame().map, (0, 1), "there is no list, so nobody asks for bars");
}

#[gpui::test]
fn a_list_that_fails_after_another_rule_is_not_asked_for_in_a_circle(cx: &mut TestAppContext) {
    let s = ready(cx);
    s.store.rule.set(2);
    s.store.list_fails.set(Some("The disk is full."));
    let before = (s.store.lists.get(), s.store.asked.get().0);
    s.show(FROM + HOUR, FROM + 2 * HOUR);
    for n in 0..40 {
        s.wait(10);
        assert!(
            n < 15 || s.page.shows("Not up to date. The disk is full."),
            "the words stand still: {n}"
        );
    }
    assert_eq!((s.store.lists.get(), s.store.asked.get().0), (before.0 + 1, before.1 + 1));
    assert!(s.frame().blocks > 0 && s.names()[0].starts_with("Shop"), "the old picture stays");
    s.store.list_fails.set(None);
    s.page.click("timeline-retry");
    s.wait(400);
    assert!(s.names()[0].starts_with("host") && s.page.shows("5,000 lanes"));
    assert_eq!((s.frame().gaps, s.frame().rough), (0, 0));
}

#[gpui::test]
fn counts_go_on_when_only_the_list_failed(cx: &mut TestAppContext) {
    let s = ready(cx);
    s.store.list_fails.set(Some("The disk is full."));
    s.changed(Span::new(FROM, FROM + 1));
    s.wait(200);
    assert!(s.page.shows("Not up to date. The disk is full."));
    // These lanes have names, and their counts are on the way.
    s.scroll(3_000.0);
    let frame = s.frame();
    assert_eq!((frame.gaps, frame.unknown), (frame.lanes, 0), "{frame:?}");
    s.wait(300);
    assert_eq!((s.frame().gaps, s.frame().unknown), (0, 0));
    // Nobody knows the names of these, and nobody asks.
    s.scroll(60_000.0);
    let frame = s.frame();
    assert_eq!((frame.gaps, frame.unknown), (0, frame.lanes), "{frame:?}");
}

#[gpui::test]
fn new_rows_stay_while_the_minimap_is_dragged(cx: &mut TestAppContext) {
    let s = ready(cx);
    s.show(FROM + LONG / 2 - 6 * HOUR, FROM + LONG / 2 + 6 * HOUR);
    s.page.hold("timeline-map", 50.0, 0.0);
    let (until, moved) = (s.store.until.get(), s.seen());
    assert!(moved.from() > FROM + LONG / 2, "the hand has its window");
    s.store.until.set(until + 12 * HOUR);
    s.changed(Span::new(until, until + 12 * HOUR));
    for _ in 0..10 {
        s.cx.executor().advance_clock(Duration::from_millis(10));
        s.cx.run_until_parked();
    }
    let whole = || s.cx.read(|cx| s.line.read(cx).view().whole().to());
    assert_eq!(whole(), until + 12 * HOUR);
    let to = s.page.bounds("timeline-map").unwrap().center() + point(px(60.0), px(0.0));
    let mut hand = VisualTestContext::from_window(s.page.window(), &s.cx);
    hand.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::default());
    assert!(s.seen().from() > moved.from(), "it moved on");
    assert_eq!(whole(), until + 12 * HOUR);
    s.page.release();
}

#[gpui::test]
fn a_long_name_stays_in_its_column(cx: &mut TestAppContext) {
    let s = ready(cx);
    assert!(s.names().iter().any(|name| name.len() > 200), "the stand-in has one");
    let names = s.frame().names;
    assert!(names > 100.0 && names <= 184.0, "{names}");
}

#[gpui::test]
fn many_lanes_with_few_events_stay_within_the_limit(cx: &mut TestAppContext) {
    let s = ready(cx);
    s.show(FROM, FROM + 2 * HOUR);
    for _ in 0..145 {
        s.scroll(600.0);
        s.wait(250);
    }
    let kept = s.cx.read(|cx| s.line.read(cx).kept());
    assert!(kept.cleaned.gone > 0, "the clean-up ran: {kept:?}");
    assert!(kept.tiles <= 32_768, "{kept:?}");
}
