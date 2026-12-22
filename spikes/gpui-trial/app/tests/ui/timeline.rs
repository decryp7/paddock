use crate::page::{Folder, Page, TestApp};
use gpui::{Entity, Modifiers, TestAppContext, point, px};
use gpui_trial::axis::TimeAxis;
use gpui_trial::timeline::data::{Data, FROM, Mark, TO};
use gpui_trial::timeline::marks::{SIGN, layout};
use gpui_trial::timeline::{LANE, NAMES, Timeline};

fn open(app: &TestApp) -> (Page, Entity<Timeline>) {
    app.command("page.open:timeline");
    let (page, view) = app.page("timeline");
    page.resize(1440.0, 900.0);
    (page, view.downcast().unwrap())
}

fn read<R>(app: &TestApp, t: &Entity<Timeline>, f: impl FnOnce(&Timeline) -> R) -> R {
    app.cx.read(|cx| f(t.read(cx)))
}

fn axis(app: &TestApp, t: &Entity<Timeline>) -> TimeAxis {
    read(app, t, |t| t.axis)
}

#[gpui::test]
fn the_wheel_zooms_where_the_pointer_is(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let app = TestApp::start(cx, &folder.0);
    let (page, t) = open(&app);
    for area in ["timeline-histogram", "timeline-chart"] {
        page.point_at(area, 200.0, 0.0);
        let (at, before) = (read(&app, &t, Timeline::cursor).unwrap(), axis(&app, &t));
        page.scroll_here(0.0, 120.0, Modifiers::default());
        let after = axis(&app, &t);
        assert!(after.span() < before.span() * 0.7, "{area}");
        let now = read(&app, &t, Timeline::cursor).unwrap();
        assert!(
            (now - at).abs() < after.span() / 1000.0,
            "{area}: the time under the pointer stays: {at} {now}"
        );
    }
    let before = axis(&app, &t);
    page.scroll_here(-100.0, 0.0, Modifiers::default());
    let after = axis(&app, &t);
    assert!(
        after.from > before.from && (after.span() - before.span()).abs() < 1.0,
        "sideways moves on in time"
    );
    page.click("fit");
    assert_eq!((axis(&app, &t).from, axis(&app, &t).to), (FROM, TO));
}

#[gpui::test]
fn the_lanes_scroll_and_zoom_only_with_the_key(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let app = TestApp::start(cx, &folder.0);
    let (page, t) = open(&app);
    let before = axis(&app, &t);
    let top = || read(&app, &t, |t| -t.scroll.offset().y);
    page.point_at("timeline-lanes", 0.0, 0.0)
        .scroll_here(0.0, -330.0, Modifiers::default());
    assert_eq!(top(), px(330.0));
    assert_eq!(axis(&app, &t), before);
    page.scroll_here(0.0, 100.0, app.cx.read(Modifiers::secondary_key));
    assert!(axis(&app, &t).span() < before.span());
    assert_eq!(top(), px(330.0));
    page.scroll_here(0.0, -100_000.0, Modifiers::default());
    let high = page.bounds("timeline-lanes").unwrap().size.height;
    assert_eq!(top(), px(500.0 * LANE) - high, "the last lane is at the bottom");
}

#[gpui::test]
fn dragging_moves_the_lanes_and_marks_a_stretch(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let app = TestApp::start(cx, &folder.0);
    let (page, t) = open(&app);
    page.click("zoom-in").click("zoom-in");
    let before = axis(&app, &t);
    page.drag("timeline-lanes", -200.0, -120.0);
    let after = axis(&app, &t);
    let width = f64::from(read(&app, &t, Timeline::width));
    assert!((after.from - before.from - before.span() * 200.0 / width).abs() < 1.0, "in time");
    assert_eq!(read(&app, &t, |t| -t.scroll.offset().y), px(120.0), "and down the lanes");

    page.click("fit");
    let whole = axis(&app, &t);
    for part in ["timeline-histogram", "timeline-chart"] {
        page.click("fit").hold(part, 300.0, 0.0);
        let marked = read(&app, &t, Timeline::marked).expect("the stretch shows while the button is down");
        page.release();
        let now = axis(&app, &t);
        assert!(
            (now.from - marked.0).abs() < 1.0 && (now.to - marked.1).abs() < 1.0,
            "{part}: {now:?} {marked:?}"
        );
        assert!(
            (now.span() - whole.span() * 300.0 / width).abs() < whole.span() / 500.0,
            "{part}: 300 px of it"
        );
    }
}

#[gpui::test]
fn one_cursor_goes_through_all_parts(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let app = TestApp::start(cx, &folder.0);
    let (page, t) = open(&app);
    let colours = app.cx.read(gpui_trial::theme::pd);
    let texts = || {
        let scene = read(&app, &t, |t| t.chart(&colours));
        let text = |s: &gpui_trial::scene::Shape| match s {
            gpui_trial::scene::Shape::Text { text, at, .. } if at.0 == 178.0 => Some(text.clone()),
            _ => None,
        };
        scene.shapes.iter().filter_map(text).collect::<Vec<_>>()
    };
    let mut seen = vec![];
    for part in ["timeline-histogram", "timeline-lanes", "timeline-chart"] {
        page.point_at(part, 150.0, 0.0);
        let at = read(&app, &t, Timeline::cursor).unwrap();
        let expected = read(&app, &t, |t| {
            t.data
                .series
                .iter()
                .map(|s| format!("{:.0}%", s[Data::bucket_at(at)] * 100.0))
                .collect::<Vec<_>>()
        });
        assert_eq!(texts(), expected, "the chart reads the values at the pointer over {part}");
        seen.push(at);
    }
    assert!(seen.iter().all(|at| *at == seen[0]), "{seen:?}");
    page.point_at("fit", 0.0, 0.0);
    assert_eq!(texts(), Vec::<String>::new());
}

/// Every marker on the screen, at three zooms and two places of the list: the tip names an event of that lane and kind, at a
/// time that is drawn where the pointer is.
#[gpui::test]
fn the_pointer_gets_the_marker_it_is_on(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let app = TestApp::start(cx, &folder.0);
    let (page, t) = open(&app);
    let area = page.bounds("timeline-lanes").unwrap();
    let mut checked = 0;
    for (zoom, down) in [(1.0, 0.0), (0.3, 4010.0), (0.05, 19_000.0)] {
        app.cx.update(|cx| {
            t.update(cx, |t, cx| {
                t.axis = TimeAxis::new(FROM, TO, 1000.0);
                t.axis.zoom(FROM + 0.6 * (TO - FROM), zoom);
                t.scroll.set_offset(point(px(0.0), px(-down)));
                cx.notify();
            })
        });
        let width = read(&app, &t, Timeline::width);
        for row in 1..8 {
            let lane = (down / LANE) as usize + row;
            let y = lane as f32 * LANE - down + LANE / 2.0;
            let markers = read(&app, &t, |t| layout(&t.data.lanes[lane].events, &t.axis, width, &t.hidden));
            for m in markers.iter().filter(|m| (0.0..=width).contains(&m.x)) {
                page.point_at_place(area.origin + point(px(NAMES + m.x), px(y)));
                let (got_lane, got) = read(&app, &t, Timeline::under_pointer).expect("a marker is there");
                let event = read(&app, &t, |t| t.data.lanes[lane].events[got.first]);
                let x = axis(&app, &t).px(event.at, width);
                assert_eq!((got_lane, event.mark), (lane, got.mark));
                assert!((x - m.x).abs() <= SIGN, "{m:?} gave {got:?}, which is drawn at {x}");
                assert!(got.mark >= m.mark, "the one on top wins");
                checked += 1;
            }
        }
        assert!(page.shows("marker-tip"));
    }
    assert!(checked > 100, "{checked}");
}

#[gpui::test]
fn a_marker_is_selected_and_a_kind_is_hidden(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let app = TestApp::start(cx, &folder.0);
    let (page, t) = open(&app);
    let width = read(&app, &t, Timeline::width);
    let shown = || read(&app, &t, |t| layout(&t.data.lanes[2].events, &t.axis, width, &t.hidden));
    let m = shown().into_iter().find(|m| m.mark == Mark::Exception && m.x > 20.0).unwrap();
    let area = page.bounds("timeline-lanes").unwrap();
    page.click_at(area.origin + point(px(NAMES + m.x), px(2.5 * LANE)));
    assert_eq!(read(&app, &t, |t| t.selected), Some((2, m.first)));
    page.press("escape");
    assert_eq!(read(&app, &t, |t| t.selected), None);
    page.click("kind-Exception");
    assert!(shown().iter().all(|m| m.mark != Mark::Exception));
    page.click("kind-Exception");
    assert!(shown().contains(&m));
}

#[gpui::test]
fn the_picture_is_saved_as_svg(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let app = TestApp::start(cx, &folder.0);
    let (page, _t) = open(&app);
    page.click("export");
    let svg = std::fs::read_to_string(folder.0.join("timeline.svg")).unwrap();
    assert!(svg.starts_with("<svg") && svg.contains("OrderService · WEB01 · 1000") && svg.contains("GC pauses"));
    // A second lane list further down is another picture; what is not in the view is not in the file.
    assert!(!svg.contains("WEB24"));
}
