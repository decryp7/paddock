use crate::page::{Folder, Page, TestApp};
use gpui::{Entity, Modifiers, TestAppContext, point, px};
use gpui_trial::events::rows::{Level, STORED, row};
use gpui_trial::events::{Events, ROW};
use std::time::Duration;

const TICK: Duration = Duration::from_millis(100);

fn open(app: &TestApp) -> (Page, Entity<Events>) {
    app.command("page.open:events");
    let (page, view) = app.page("events");
    page.resize(1440.0, 900.0);
    (page, view.downcast().unwrap())
}

/// With fewer rows, so that a filter is quick in a test's build.
fn open_small(app: &TestApp, rows: u64) -> (Page, Entity<Events>) {
    let (page, e) = open(app);
    app.cx.update(|cx| {
        e.update(cx, |e, cx| {
            e.live = false;
            e.set_rows(rows);
            cx.notify();
        })
    });
    (page, e)
}

fn read<R>(app: &TestApp, e: &Entity<Events>, f: impl FnOnce(&Events) -> R) -> R {
    app.cx.read(|cx| f(e.read(cx)))
}

/// The rows on the screen by number, each checked to be drawn right below the one before.
fn shown(app: &TestApp, page: &Page, e: &Entity<Events>) -> Vec<u64> {
    let list = page.bounds("events-list").unwrap();
    let rows: Vec<(u64, f32)> = read(app, e, |e| {
        let places = e.scroll.visible();
        places
            .map(|p| (e.at(p).unwrap_or_else(|| panic!("no row at {p}")).number, e.scroll.y(p)))
            .collect()
    });
    let mut bottom = None;
    for (number, y) in &rows {
        let b = page
            .bounds_drawn(&format!("row-{number}"))
            .unwrap_or_else(|| panic!("row {number} is not drawn"));
        assert!(
            (b.top() - list.top() - px(*y)).abs() < px(0.51),
            "row {number} is at {:?}, not {y}",
            b.top() - list.top()
        );
        if let Some(last) = bottom {
            assert!((b.top() - last as gpui::Pixels).abs() < px(0.51), "a gap above row {number}");
        }
        bottom = Some(b.bottom());
    }
    assert!(
        rows[0].1 <= 0.0 && bottom.unwrap() >= list.bottom() - px(0.51),
        "the view is not full"
    );
    rows.into_iter().map(|r| r.0).collect()
}

#[gpui::test]
fn ten_minutes_of_new_rows_lose_nothing_and_never_jump(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let app = TestApp::start(cx, &folder.0);
    let (page, e) = open(&app);
    assert_eq!(read(&app, &e, |e| e.total), STORED);
    let mut frames = 0;
    // Five minutes at the newest row.
    for tick in 1..=3000u64 {
        app.wait(TICK);
        if tick % 10 == 0 {
            let rows = shown(&app, &page, &e);
            assert_eq!(*rows.last().unwrap(), STORED + tick * 100 - 1, "the newest row, tick {tick}");
            assert!(rows.windows(2).all(|w| w[1] == w[0] + 1), "a row is missing: {rows:?}");
            frames += 1;
        }
    }
    // Five minutes reading older rows, now and then one px further.
    page.point_at("events-list", 0.0, 0.0)
        .scroll_here(0.0, 5000.0, Modifiers::default());
    assert!(!read(&app, &e, |e| e.follow));
    let mut top = read(&app, &e, |e| e.scroll.top);
    for tick in 3001..=6000u64 {
        app.wait(TICK);
        if tick % 10 == 0 {
            let rows = shown(&app, &page, &e);
            assert_eq!(read(&app, &e, |e| e.scroll.top), top, "the view moved by itself, tick {tick}");
            assert!(rows.windows(2).all(|w| w[1] == w[0] + 1));
            page.scroll_here(0.0, 1.0, Modifiers::default());
            top -= 1.0;
            frames += 1;
        }
    }
    assert_eq!(read(&app, &e, |e| e.total), STORED + 600_000);
    assert_eq!(frames, 600);
    page.click("newest");
    assert!(read(&app, &e, |e| e.follow && e.scroll.at_end()));
    app.wait(TICK);
    assert_eq!(*shown(&app, &page, &e).last().unwrap(), STORED + 600_099);
}

#[gpui::test]
fn slow_scrolling_works_at_every_place(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let app = TestApp::start(cx, &folder.0);
    let (page, e) = open_small(&app, STORED);
    for number in [900_000, 25_000_000, STORED - 40] {
        app.cx.update(|cx| e.update(cx, |e, cx| e.jump(&number.to_string(), cx)));
        page.point_at("events-list", 0.0, 0.0);
        let name = format!("row-{}", number - 1);
        let start = page.bounds(&name).expect("the row is in the view").top();
        for step in 1..=10 {
            page.scroll_here(0.0, -1.0, Modifiers::default());
            let now = page.bounds(&name).unwrap().top();
            assert_eq!(start - now, px(step as f32), "row {number}, step {step}");
        }
    }
}

#[gpui::test]
fn the_filter_keeps_what_has_all_words_and_can_be_cancelled(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let app = TestApp::start(cx, &folder.0);
    let (page, e) = open_small(&app, 300_000);
    page.click("filter").type_text("error gateway");
    app.settle();
    let expected: Vec<u64> = (0..300_000)
        .filter(|n| row(*n).level == Level::Error && row(*n).instance.starts_with("Gateway"))
        .collect();
    assert_eq!(read(&app, &e, |e| (e.count(), e.progress())), (expected.len() as u64, None));
    let rows = shown(&app, &page, &e);
    assert_eq!(rows, expected[expected.len() - rows.len()..], "the newest of them");

    // New rows pass the filter too.
    app.cx.update(|cx| e.update(cx, |e, _| e.live = true));
    app.wait(Duration::from_secs(20));
    let more = (0..320_000)
        .filter(|n| row(*n).level == Level::Error && row(*n).instance.starts_with("Gateway"))
        .count();
    assert_eq!(read(&app, &e, |e| (e.total, e.count())), (320_000, more as u64));

    // Cancel while it still looks: all rows are back, and nothing of the filter comes later.
    page.window
        .update(&mut app.cx.clone(), |_, w, cx| {
            e.update(cx, |e, cx| {
                e.set_filter("error order", cx);
                assert!(e.progress().is_some_and(|p| p < 1.0));
                e.cancel(w, cx);
            })
        })
        .unwrap();
    app.settle();
    assert_eq!(read(&app, &e, |e| (e.count(), e.progress())), (320_000, None));
    page.click("filter").type_text("zebra");
    app.settle();
    assert_eq!(read(&app, &e, Events::count), 0);
}

#[gpui::test]
fn a_jump_goes_to_the_row_or_says_why_not(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let app = TestApp::start(cx, &folder.0);
    let (page, e) = open_small(&app, 300_000);
    page.click("jump").type_text("123,457").press("enter");
    assert_eq!(read(&app, &e, |e| e.selected), Some((123_456, 123_456)));
    let (list, b) = (page.bounds("events-list").unwrap(), page.bounds("row-123456").unwrap());
    assert!((b.center().y - list.center().y).abs() < px(ROW), "it is in the middle");
    assert!(page.shows("events-details"));
    page.type_text("9999").press("enter");
    let said = read(&app, &e, |e| e.said.clone().unwrap_or_default());
    assert_eq!(said, "There is no row 123,4579999. Rows go from 1 to 300,000.");
}

#[gpui::test]
fn a_range_is_selected_with_the_mouse_and_the_keys(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let app = TestApp::start(cx, &folder.0);
    let (page, e) = open_small(&app, 1000);
    let range = || read(&app, &e, |e| e.range()).unwrap();
    page.click("row-980");
    assert_eq!(range(), 980..=980);
    page.click_with("row-990", Modifiers::shift());
    assert_eq!(range(), 980..=990);
    page.press("shift-down");
    assert_eq!(range(), 980..=991);
    page.press("up");
    assert_eq!(range(), 990..=990);
    page.press("home");
    assert_eq!(range(), 0..=0);
    assert!(
        page.shows("row-0") && !page.shows("row-990"),
        "the view follows the row with the focus"
    );
    page.press("shift-pagedown");
    let (first, last) = range().into_inner();
    assert!(first == 0 && last > 20);
    page.press("escape");
    assert_eq!(read(&app, &e, |e| e.selected), None);
    page.press("end");
    assert_eq!(range(), 999..=999);
    assert!(read(&app, &e, |e| e.follow), "at the newest row it follows again");
}

#[gpui::test]
fn the_thumb_reaches_the_first_and_the_last_row(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let app = TestApp::start(cx, &folder.0);
    let (page, e) = open_small(&app, STORED);
    page.drag("events-thumb", 0.0, -2000.0);
    assert_eq!(shown(&app, &page, &e)[0], 0);
    let bar = page.bounds("events-bar").unwrap();
    page.click_at(bar.center());
    let middle = shown(&app, &page, &e)[0];
    assert!(middle.abs_diff(STORED / 2) < STORED / 200, "{middle}");
    page.drag("events-thumb", 0.0, 2000.0);
    assert_eq!(*shown(&app, &page, &e).last().unwrap(), STORED - 1);
    page.click_at(bar.origin + point(px(5.0), px(1.0)));
    assert!(shown(&app, &page, &e)[0] < 10, "a press beside the thumb brings it there");
}
