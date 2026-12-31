use gpui::chart::{Axis, Bar, Bars, Chart, Data, Line, Mark, MarkKind, Measure, Reading, Ring, Scale, Sparkline};
use gpui::number::{Region, Thousand};
use gpui::test::TestWindowExt;
use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look, Theme};
use gpui::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, ParentElement,
    PlatformInput, Render, Styled, TestAppContext, VisualTestContext, Window, WindowHandle, WindowOptions, div, point, px, size,
};
use jiff::tz::TimeZone;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;

/// Two charts over the same time, on a page that scrolls.
struct Two {
    charts: [Entity<Chart>; 2],
    scrolled: Rc<Cell<u32>>,
}

impl Render for Two {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let scrolled = self.scrolled.clone();
        let charts = self.charts.iter().enumerate();
        let charts = charts.map(|(n, chart)| {
            div()
                .debug_selector(move || format!("box-{n}"))
                .h(px(200.0))
                .w_full()
                .max_w(px(800.0))
                .child(chart.clone())
        });
        div()
            .id("page")
            .size_full()
            .on_scroll(move |_, _, _| scrolled.set(scrolled.get() + 1))
            .children(charts)
    }
}

#[expect(clippy::disallowed_methods, reason = "a window in memory, below the crate that opens windows")]
fn open<V: Render>(cx: &TestAppContext, view: impl FnOnce(&mut Context<V>) -> V + 'static) -> WindowHandle<V> {
    cx.update(|cx| cx.open_window(WindowOptions::default(), |_, cx| cx.new(view)).detach());
    cx.run_until_parked();
    cx.windows()[0].downcast().unwrap()
}

struct Shown {
    page: Page,
    charts: [Entity<Chart>; 2],
    axis: Entity<Axis>,
    scrolled: Rc<Cell<u32>>,
    cx: TestAppContext,
}

/// A reading each minute for ten hours, from zero to 599.
fn every_minute() -> Vec<Reading> {
    (0..600).map(|n| Reading::new(n * MINUTE, n as f64)).collect()
}

fn shown(cx: &TestAppContext, second: impl FnOnce(Chart) -> Chart + 'static) -> Shown {
    let scrolled = Rc::<Cell<u32>>::default();
    let heard = scrolled.clone();
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    let axis = cx.update(|cx| cx.new(|_| Axis::new(0, 600 * MINUTE).in_zone(TimeZone::UTC)));
    let shared = axis.clone();
    let window = open(&cx, |cx| Two {
        charts: [
            cx.new(|cx| Chart::new("Processor", shared.clone(), cx).measure(Measure::unit("°C"))),
            cx.new(|cx| second(Chart::new("Second", shared, cx))),
        ],
        scrolled: heard,
    });
    let charts = cx.read(|cx| window.read(cx).unwrap().charts.clone());
    let page = Page::new("page", window.into(), &cx);
    page.resize(900.0, 500.0);
    Shown {
        cx,
        page,
        charts,
        axis,
        scrolled,
    }
}

impl Shown {
    fn set(&self, n: usize, data: Data) {
        self.cx.update(|cx| self.charts[n].update(cx, |chart, cx| chart.set(data, cx)));
        self.cx.run_until_parked();
    }

    fn seen(&self) -> (i64, i64) {
        let (from, to) = self.cx.read(|cx| self.axis.read(cx).seen());
        (from.round() as i64, to.round() as i64)
    }

    /// What a screen reader gets.
    fn told(&self) -> String {
        let mut seen = VisualTestContext::from_window(self.page.window(), &self.cx);
        seen.simulate_accessibility_activation();
        self.page.shows("chart");
        seen.update(|w, _| w.debug_a11y_tree_json()).unwrap()
    }

    fn cursor(&self) -> Option<i64> {
        self.cx.read(|cx| self.axis.read(cx).cursor())
    }
}

#[gpui::test]
fn the_cursor_stands_at_the_same_time_in_all_charts_of_an_axis(cx: &mut TestAppContext) {
    let s = shown(cx, |c| c.measure(Measure::unit("°C")));
    s.set(0, Data::Lines(vec![Line::new("Core 1", every_minute())]));
    let half: Vec<_> = (0..20)
        .map(|n| Reading::new(n * 30 * MINUTE, (n != 10).then_some(n as f64)))
        .collect();
    s.set(
        1,
        Data::Lines(vec![Line::new("Fan", half), Line::new("Pump", vec![Reading::new(0, 1.0)])]),
    );
    s.page.point_at("chart-plot", 0.0, 0.0);
    let at = s.cursor().unwrap();
    // The middle of the plot stands a bit right of the middle of the chart, where the words of the values are.
    assert!(at > 280 * MINUTE && at < 310 * MINUTE, "{at}");
    assert!(s.page.shows(&format!("Core 1: {} °C", at / MINUTE)));
    s.page.point_at("box-1", 0.0, 0.0);
    // Its reading at that time says that nothing is known, and the other line has none near it.
    assert_eq!(s.cursor(), Some(300 * MINUTE));
    assert!(s.page.shows("Core 1: 300 °C") && s.page.shows("Fan: Not known") && s.page.shows("Pump: Not known"));
    // Straight down from one to the next, at one time.
    s.set(1, Data::Lines(vec![Line::new("Core 2", every_minute())]));
    s.page.point_at("box-0", 0.0, 0.0);
    let at = s.cursor();
    s.page.point_at("box-1", 0.0, 0.0);
    assert!(at.is_some() && s.cursor() == at);
    s.page.point_at("box-1", 0.0, 250.0);
    assert!(s.cursor().is_none() && !s.page.shows("chart-readout"));
}

#[gpui::test]
fn the_wheel_zooms_where_the_pointer_is_and_lets_the_page_scroll_at_the_end(cx: &mut TestAppContext) {
    let s = shown(cx, |c| c);
    s.set(0, Data::Lines(vec![Line::new("a", every_minute())]));
    assert!(!s.page.shows("chart-reset"));
    s.page.scroll("chart-plot", 0.0, -40.0);
    assert_eq!((s.seen(), s.scrolled.get()), ((0, 600 * MINUTE), 1), "all is seen already");
    s.page.point_at("chart-plot", 100.0, 0.0);
    let under = s.cursor().unwrap();
    s.page.scroll_here(0.0, 100.0, Modifiers::default());
    let (from, to) = s.seen();
    assert!(from > 0 && to < 600 * MINUTE && s.scrolled.get() == 1);
    s.page.point_at("chart-plot", 101.0, 0.0);
    assert!((s.cursor().unwrap() - under).abs() <= 2 * MINUTE);
    let long = to - from;
    s.page.scroll_here(-100.0, 0.0, Modifiers::default());
    assert!(s.seen().0 > from && (s.seen().1 - s.seen().0 - long).abs() <= 1);
    s.page.click("chart-reset");
    assert_eq!(s.seen(), (0, 600 * MINUTE));
}

#[gpui::test(iterations = 20)]
fn a_drag_moves_the_time_and_with_shift_it_chooses_a_part(cx: &mut TestAppContext) {
    let s = shown(cx, |c| c);
    s.set(0, Data::Lines(vec![Line::new("a", every_minute())]));
    let show = |from: i64, to: i64| {
        s.cx.update(|cx| s.axis.update(cx, |a, _| a.show(from as f64, to as f64)));
    };
    show(200 * MINUTE, 400 * MINUTE);
    s.page.drag("chart-plot", 100.0, 0.0);
    let (from, to) = s.seen();
    assert!(from < 190 * MINUTE && to - from == 200 * MINUTE, "{from} {to}");
    // The pointer may leave the chart while the button is down.
    s.page.drag("chart-plot", -200.0, 200.0);
    assert!(s.seen().0 > from + 30 * MINUTE);
    show(0, 600 * MINUTE);
    let middle = s.page.bounds("chart-plot").unwrap().center();
    let mut cx = VisualTestContext::from_window(s.page.window(), &s.cx);
    let left = Some(MouseButton::Left);
    cx.simulate_mouse_down(middle, MouseButton::Left, Modifiers::shift());
    cx.update(|w, cx| w.render_frame(cx));
    cx.simulate_mouse_move(middle + point(px(100.0), px(0.0)), left, Modifiers::shift());
    cx.simulate_mouse_up(middle + point(px(100.0), px(0.0)), MouseButton::Left, Modifiers::shift());
    let (from, to) = s.seen();
    let minutes = (to - from) / MINUTE;
    assert!((60..100).contains(&minutes), "{minutes}");
    // The box with the values goes while the time moves, and the button may be let go outside the window.
    show(200 * MINUTE, 400 * MINUTE);
    s.page.point_at("chart-plot", 0.0, 0.0);
    assert!(s.page.shows("chart-readout"));
    s.page.hold("chart-plot", 50.0, 0.0);
    assert!(!s.page.shows("chart-readout"));
    let held = s.seen();
    s.page.point_at("chart-plot", -100.0, 0.0).point_at("chart-plot", 100.0, 0.0);
    assert_eq!(s.seen(), held);
    assert!(s.page.shows("chart-readout"));
    // So does a click that is over before the next frame.
    cx.update(|w, cx| {
        let (button, position) = (MouseButton::Left, middle);
        let down = MouseDownEvent {
            button,
            position,
            click_count: 1,
            ..MouseDownEvent::default()
        };
        w.dispatch_event(PlatformInput::MouseDown(down), cx);
        let up = MouseUpEvent {
            button,
            position,
            click_count: 1,
            ..MouseUpEvent::default()
        };
        w.dispatch_event(PlatformInput::MouseUp(up), cx);
    });
    // The pointer has not moved since.
    assert!(s.page.shows("chart-readout"));
    // A click with Shift chooses nothing.
    show(0, 600 * MINUTE);
    s.page.click_with("chart-plot", Modifiers::shift());
    assert_eq!(s.seen(), (0, 600 * MINUTE));
}

#[gpui::test]
fn the_keys_do_what_the_pointer_does(cx: &mut TestAppContext) {
    let s = shown(cx, |c| c);
    s.set(0, Data::Lines(vec![Line::new("a", every_minute())]));
    s.page.click("chart-plot");
    s.page.press("end");
    assert_eq!(s.cursor(), Some(599 * MINUTE));
    s.page.press("escape");
    s.page.press("right");
    assert_eq!(s.cursor(), Some(0));
    s.page.press("right right");
    // The next reading on another pixel.
    assert_eq!(s.cursor(), Some(2 * MINUTE));
    s.page.press("left left left");
    assert_eq!(s.cursor(), Some(0));
    assert!(s.page.shows("a: 0 °C") && s.page.shows("focus-ring"));
    assert!(s.told().contains("1 Jan 1970, 00:00; a: 0 °C"), "{}", s.told());
    s.page.press("+ +");
    assert_eq!(s.seen(), (0, 384 * MINUTE));
    s.page.press("shift-right");
    assert_eq!(s.seen().0, 384 * MINUTE / 10);
    // The part goes along with the cursor.
    s.page.press("left");
    assert_eq!((s.cursor(), s.page.shows("chart-readout")), (Some(0), true));
    s.page.press("- 0");
    assert_eq!(s.seen(), (0, 600 * MINUTE));
    // With these held a key is a command of the program.
    s.page.press("cmd-+ ctrl-right alt-end");
    assert_eq!((s.seen(), s.cursor()), ((0, 600 * MINUTE), Some(0)));
    s.page.press("escape");
    assert_eq!(s.cursor(), None);
    assert!(s.told().contains("The arrow keys show the values"));
}

#[gpui::test]
fn the_left_key_begins_at_the_newest_reading(cx: &mut TestAppContext) {
    let s = shown(cx, |c| c);
    s.set(0, Data::Lines(vec![Line::new("a", every_minute())]));
    s.page.click("chart-plot");
    s.page.press("escape");
    s.page.press("left");
    assert_eq!(s.cursor(), Some(599 * MINUTE));
    assert!(s.page.shows("a: 599 °C"));
}

/// Within minutes the seconds count, and nobody asks for the day.
#[gpui::test]
fn a_short_time_is_said_with_its_seconds(cx: &mut TestAppContext) {
    let s = shown(cx, |c| c);
    s.set(0, Data::Lines(vec![Line::new("a", vec![Reading::new(65_000, 7.0)])]));
    s.cx.update(|cx| {
        s.axis.update(cx, |axis, cx| {
            axis.set_whole(0, 5 * MINUTE);
            cx.notify();
        })
    });
    s.page.click("chart-plot");
    s.page.press("home");
    assert!(s.told().contains("00:01:05; a: 7 °C"), "{}", s.told());
}

#[gpui::test]
fn the_values_stay_at_the_cursor_when_the_window_gets_another_size(cx: &mut TestAppContext) {
    let s = shown(cx, |c| c);
    s.set(0, Data::Lines(vec![Line::new("a", every_minute())]));
    s.page.click("chart-plot").press("end left left");
    s.cx.update(|cx| s.axis.update(cx, |a, _| a.point_to(Some(HOUR))));
    // As the system draws it, without the frames that a page of the tests asks for.
    let mut cx = VisualTestContext::from_window(s.page.window(), &s.cx);
    for width in [800.0, 400.0] {
        cx.simulate_resize(size(px(width), px(500.0)));
        cx.run_until_parked();
        let now = cx.debug_bounds("chart-readout").unwrap();
        // One more frame changes nothing.
        assert_eq!(Some(now), s.page.bounds("chart-readout"), "{width}");
    }
}

#[gpui::test]
fn a_line_can_be_switched_off_and_more_than_eight_are_said(cx: &mut TestAppContext) {
    let s = shown(cx, |c| c);
    let lines = |n| (0..n).map(|n| Line::new(format!("line {n}"), every_minute())).collect();
    s.set(0, Data::Lines(lines(2)));
    s.page.point_at("chart-plot", 0.0, 0.0);
    let both = || {
        s.page.point_at("chart-plot", 0.0, 0.0);
        let at = s.cursor().unwrap() / MINUTE;
        [0, 1].map(|n| s.page.shows(&format!("line {n}: {at} °C")))
    };
    assert_eq!(both(), [true, true]);
    s.page.click("chart-line-0");
    assert_eq!(both(), [false, true]);
    s.page.click("chart-line-0");
    assert_eq!(both(), [true, true]);
    assert!(!s.page.shows("chart-more"));
    s.set(0, Data::Lines(lines(10)));
    assert!(s.page.shows("chart-line-7") && !s.page.shows("chart-line-8") && s.page.shows("chart-more"));
}

/// A small line isn't flat at the bottom because of a big one that is switched off.
#[gpui::test]
fn the_numbers_fit_the_lines_that_are_shown(cx: &mut TestAppContext) {
    let written = Rc::<RefCell<Vec<f64>>>::default();
    let writes = written.clone();
    let measure = Measure::new(move |v, _| {
        writes.borrow_mut().push(v);
        v.to_string().into()
    });
    let s = shown(cx, |c| c.measure(measure));
    let line = |name: &'static str, most: f64| Line::new(name, vec![Reading::new(0, 0.0), Reading::new(HOUR, most)]);
    // No reading is a round number, so 10 and 1000 are written only at the edge.
    s.set(1, Data::Lines(vec![line("small", 9.7), line("big", 970.0)]));
    let ends = || {
        written.borrow_mut().clear();
        assert!(s.page.shows("chart-line-1"));
        [10.0, 1000.0].map(|end| written.borrow().contains(&end))
    };
    assert_eq!(ends(), [false, true]);
    s.page.click("chart-line-1");
    assert_eq!(ends(), [true, false]);
    s.page.click("chart-line-1");
    assert_eq!(ends(), [false, true]);
}

#[gpui::test]
fn a_chart_without_readings_says_why(cx: &mut TestAppContext) {
    let s = shown(cx, |c| c);
    assert!(s.page.shows("No readings yet") && !s.page.shows("chart-plot"));
    s.set(0, Data::Lines(vec![Line::new("a", vec![Reading::new(0, f64::NAN)])]));
    assert!(s.page.shows("No readings yet"));
    s.set(0, Data::Unknown("The sensor doesn't answer.".into()));
    assert!(s.page.shows("Not known") && s.page.shows("chart-why") && !s.page.shows("chart-plot"));
    assert!(s.told().contains("Processor: Not known; The sensor doesn't answer."));
    // A sensor that stopped before the time that is shown.
    s.set(0, Data::Lines(vec![Line::new("a", vec![Reading::new(-HOUR, 5.0)])]));
    assert!(s.page.shows("No readings in this time") && !s.page.shows("chart-plot"));
    // One reading is a chart.
    s.set(0, Data::Lines(vec![Line::new("a", vec![Reading::new(HOUR, 5.0)])]));
    s.page.point_at("chart-plot", 0.0, 0.0);
    assert!(s.page.shows("a: 5 °C") || s.page.shows("chart-plot"));
    assert_eq!(s.cursor(), Some(HOUR));
}

#[gpui::test]
fn events_are_named_at_the_cursor_until_their_kind_is_off(cx: &mut TestAppContext) {
    let kinds = vec![
        MarkKind {
            name: "Alert".into(),
            color: |c| c.danger,
        },
        MarkKind {
            name: "Restart".into(),
            color: |c| c.chart_4,
        },
    ];
    let s = shown(cx, |c| c.kinds(kinds));
    s.set(1, Data::Lines(vec![Line::new("a", every_minute())]));
    let marks = [(0, "Too hot"), (1, "Started"), (7, "Nobody knows this kind")];
    let marks = marks.map(|(kind, name)| Mark {
        at: 300 * MINUTE,
        kind,
        name: name.into(),
    });
    s.cx.update(|cx| s.charts[1].update(cx, |chart, cx| chart.set_marks(marks.to_vec(), cx)));
    s.cx.update(|cx| {
        s.axis.update(cx, |a, cx| {
            a.point_to(Some(300 * MINUTE));
            cx.notify();
        })
    });
    let named = || ["mark: Too hot", "mark: Started", "mark: Nobody knows this kind"].map(|m| s.page.shows(m));
    assert_eq!(named(), [true, true, false]);
    s.page.click("chart-kind-0");
    s.cx.update(|cx| {
        s.axis.update(cx, |a, cx| {
            a.point_to(Some(300 * MINUTE));
            cx.notify();
        })
    });
    assert_eq!(named(), [false, true, false]);
}

#[gpui::test]
fn a_heat_map_says_the_row_under_the_pointer(cx: &mut TestAppContext) {
    let s = shown(cx, |c| c.heat().scale(Scale::Zero(Some(100.0))).measure(Measure::percent()));
    let rows = (0..12).map(|n| {
        Line::new(
            format!("Core {n}"),
            vec![Reading::new(0, n as f64), Reading::new(300 * MINUTE, None)],
        )
    });
    s.set(1, Data::Lines(rows.collect()));
    let said = |n: usize, what: &str| s.page.shows(&format!("Core {n}: {what}"));
    s.page.point_at("box-1", -300.0, -60.0);
    assert!(said(0, "0 %") && !said(1, "1 %"));
    s.page.point_at("box-1", -300.0, 75.0);
    assert!(said(11, "11 %") && !s.page.shows("chart-more"));
    s.page.point_at("box-1", 300.0, 75.0);
    assert!(said(11, "Not known"));
    s.page.point_at("box-1", 300.0, 15.0).click("chart-plot").press("down up up");
    assert!(said(5, "Not known"), "the pointer was on row 6");
}

/// In place of the value, for a line as for a row of a heat map. What is not known has no other words.
#[gpui::test]
fn a_line_brings_its_own_words_for_the_cursor(cx: &mut TestAppContext) {
    let around = |r: &Reading, region: &paddock_kit::number::Region| {
        let v = r.value.unwrap();
        format!("{} at most {}", region.number(v, 1), region.number(v * 2.0, 1)).into()
    };
    let readings = || vec![Reading::new(0, 1.5), Reading::new(300 * MINUTE, None)];
    for heat in [false, true] {
        let s = shown(cx, move |c| if heat { c.heat() } else { c });
        let line = Line::new("Core", readings()).says(around);
        s.set(1, Data::Lines(vec![line, Line::new("Plain", readings())]));
        s.page.point_at("box-1", -300.0, -60.0);
        assert!(s.page.shows("Core: 1.5 at most 3.0"), "heat: {heat}");
        assert_eq!(s.page.shows("Plain: 1.50"), !heat, "of a heat map one row speaks");
        s.page.point_at("box-1", 300.0, -60.0);
        assert!(s.page.shows("Core: Not known"), "heat: {heat}");
    }
}

#[gpui::test]
fn small_charts_say_what_is_not_known(cx: &mut TestAppContext) {
    struct Small;
    impl Render for Small {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let long = "a name that is far too long for the room that a bar leaves for it";
            let bars = vec![
                Bar::new("Mail", 12.0, "12 %").more("1.2 GB of memory"),
                Bar::unknown("Backup"),
                Bar::new(long, f64::NAN, "0 %"),
            ];
            div()
                .w(px(500.0))
                .child(div().h(px(30.0)).child(Sparkline::new("spark", "Load", vec![None, Some(1.0)], 60)))
                .child(div().size(px(100.0)).child(Ring::new("ring", "Health", None)))
                .child(Bars::new("bars", bars))
                .child(Bars::new("none", vec![]))
        }
    }
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    let window = open(&cx, |_| Small);
    let page = Page::new("small", window.into(), &cx);
    assert!(page.shows("12 %") && page.shows("Not known") && !page.shows("0 %"));
    let mut seen = VisualTestContext::from_window(window.into(), &cx);
    seen.simulate_accessibility_activation();
    let told = seen.update(|w, _| w.debug_a11y_tree_json()).unwrap().to_string();
    for says in ["Health: Not known", "Backup: Not known", "Mail: 12 %, 1.2 GB of memory"] {
        assert!(told.contains(says), "{says} in {told}");
    }
    // What else is known of one stands beside the pointer.
    page.point_at("12 %", 0.0, 0.0);
    cx.executor().advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    assert!(page.shows("bar-more"));
    page.point_at("bars", -200.0, 25.0);
    cx.executor().advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    assert!(page.shows("whole-text"));
}

/// A number that is cut off is read as another one.
#[gpui::test]
fn a_narrow_place_cuts_no_number_of_a_bar(cx: &mut TestAppContext) {
    struct Narrow;
    impl Render for Narrow {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let bars = vec![Bar::new("Mail", 1011.0, "1,011 MB"), Bar::new("Browser", 987.0, "987 MB")];
            div().w(px(172.0)).overflow_hidden().child(Bars::new("bars", bars))
        }
    }
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    let page = Page::new("narrow", open(&cx, |_| Narrow).into(), &cx);
    for number in ["1,011 MB", "987 MB"] {
        assert!(
            page.bounds(number).unwrap().right() <= px(172.0),
            "{number}: {:?}",
            page.bounds(number)
        );
    }
}

/// The hints of all parts are made in one place; these belong to bars. A path is one long word.
#[gpui::test]
fn a_long_hint_goes_on_in_the_next_line(cx: &mut TestAppContext) {
    struct Long;
    impl Render for Long {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let more = "more is known of this one than fits in one line of a window; ".repeat(5);
            let path = "/a/folder/in/a/folder".repeat(12);
            let bars = vec![Bar::new("Mail", 1.0, "12 %").more(more), Bar::new(path, 1.0, "13 %")];
            div().w(px(500.0)).child(Bars::new("bars", bars))
        }
    }
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    let page = Page::new("long", open(&cx, |_| Long).into(), &cx);
    let name = page.bounds("bars").unwrap().size.height / 4.0;
    for (hint, x, y) in [("bar-more", 0.0, -f32::from(name)), ("whole-text", -200.0, f32::from(name))] {
        page.point_at("bars", x, y);
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        let place = page.bounds(hint).unwrap_or_else(|| panic!("no {hint}"));
        assert!(place.size.width <= px(360.0) && place.size.height > px(60.0), "{hint}: {place:?}");
    }
}

#[test]
fn values_are_written_with_their_unit() {
    let region = Region::new("en-GB").unwrap();
    let of = |m: Measure, v| m.write(v, &region).replace('\u{a0}', " ");
    let table = [
        (Measure::percent(), 12.345, "12.3 %"),
        (Measure::percent(), 100.0, "100 %"),
        (Measure::unit("ms"), 0.25, "0.25 ms"),
        (Measure::unit(""), 1234.0, "1,234"),
        (Measure::bytes(Thousand::Storage, "/s"), 17_100_000.0, "17.1 MB/s"),
        (Measure::bytes(Thousand::Memory, ""), 1_073_741_824.0, "1 GB"),
        (Measure::bytes(Thousand::Memory, ""), -5.0, "0 B"),
    ];
    for (measure, v, want) in table {
        assert_eq!(of(measure, v), want);
    }
}

#[gpui::test]
fn a_zoom_moves_no_plot_and_the_legend_is_whole(cx: &mut TestAppContext) {
    let s = shown(cx, |c| c);
    s.set(0, Data::Lines(vec![Line::new("a", every_minute())]));
    let place = || s.page.bounds("chart-plot").unwrap();
    let before = place();
    s.page.scroll("chart-plot", 0.0, 40.0);
    assert!(s.page.shows("chart-reset"));
    assert_eq!(place(), before);
    s.set(
        0,
        Data::Lines(vec![Line::new("jpg", every_minute()), Line::new("b", every_minute())]),
    );
    let line = s.cx.read(|cx| Theme::get(cx).text.label.line);
    assert_eq!(s.page.bounds("chart-line-0").unwrap().size.height, line);
}

/// Chosen by a click or with Enter, a time stays when the pointer goes, and it is the time of a reading.
#[gpui::test]
fn a_chosen_time_stays_when_the_pointer_leaves(cx: &mut TestAppContext) {
    let s = shown(cx, |c| c);
    s.set(0, Data::Lines(vec![Line::new("a", every_minute())]));
    let chosen = || s.cx.read(|cx| s.axis.read(cx).chosen());
    s.page.click("chart-plot").press("end enter");
    assert_eq!(chosen(), None, "this axis lets nobody choose");
    s.cx.update(|cx| s.axis.update(cx, |axis, _| *axis = axis.clone().choosing()));
    s.page.click("chart-plot");
    let at = chosen().unwrap();
    assert!((280 * MINUTE..310 * MINUTE).contains(&at) && at % MINUTE == 0, "{at}");
    s.page.point_at("box-1", 0.0, 0.0);
    assert_eq!(chosen(), Some(at));
    s.page.click("chart-plot").press("end enter");
    assert_eq!(chosen(), Some(599 * MINUTE));
    s.page.press("escape");
    assert_eq!((s.cursor(), chosen()), (None, Some(599 * MINUTE)));
    s.page.press("left");
    assert_eq!(s.cursor(), Some(598 * MINUTE), "the arrows begin at the chosen time");
    s.page.press("escape");
    // Moving the time and choosing a part are no choice of a time.
    s.cx.update(|cx| s.axis.update(cx, |axis, _| axis.show(0.0, (300 * MINUTE) as f64)));
    s.page.drag("chart-plot", 100.0, 0.0);
    s.page.click_with("chart-plot", Modifiers::shift()).press("escape enter");
    assert_eq!(chosen(), Some(599 * MINUTE));
}
