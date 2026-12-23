use crate::page::{Folder, Page, TestApp};
use dyno_engine::widgets::DashboardKind as K;
use gpui::{Bounds, Entity, Pixels, TestAppContext, px};
use gpui_trial::dyno::Dashboard;
use gpui_trial::dyno::data::{Data, Range};
use paddock_widgets::Rect;
use serde_json::Value;
use std::time::Duration;

/// The dashboard's window at the size of Dyno's full screenshot: every widget is in it.
fn open(app: &TestApp) -> (Page, Entity<Dashboard>) {
    app.command("page.open:dyno");
    let (page, view) = app.page("dyno");
    page.resize(1440.0, 2352.0);
    (page, view.downcast().unwrap())
}

fn places(app: &TestApp, d: &Entity<Dashboard>) -> Vec<(String, Rect)> {
    app.cx.read(|cx| {
        d.read(cx)
            .places(1176.0)
            .1
            .into_iter()
            .map(|p| (p.id.to_string(), p.rect))
            .collect()
    })
}

fn place(app: &TestApp, d: &Entity<Dashboard>, id: &str) -> Rect {
    places(app, d)
        .into_iter()
        .find(|p| p.0 == id)
        .unwrap_or_else(|| panic!("no widget {id}"))
        .1
}

/// The id of the first widget of a kind.
fn id_of(app: &TestApp, d: &Entity<Dashboard>, kind: K) -> String {
    app.cx
        .read(|cx| {
            d.read(cx)
                .layout
                .layout()
                .placements
                .iter()
                .find(|p| p.widget.kind == kind)
                .map(|p| p.id.to_string())
        })
        .unwrap()
}

fn said(app: &TestApp, d: &Entity<Dashboard>) -> String {
    app.cx
        .read(|cx| d.read(cx).said.as_ref().map(|s| s.0.to_string()).unwrap_or_default())
}

fn data<R>(app: &TestApp, d: &Entity<Dashboard>, read: impl FnOnce(&Data) -> R) -> R {
    app.cx.read(|cx| read(d.read(cx).data.read(cx)))
}

fn near(a: Bounds<Pixels>, x: f32, y: f32, w: f32, h: f32) {
    let off = [a.left() - px(x), a.top() - px(y), a.size.width - px(w), a.size.height - px(h)];
    assert!(off.iter().all(|v| v.abs() < px(0.6)), "{a:?} is not at {x}, {y} with {w} x {h}");
}

#[gpui::test]
fn every_widget_is_where_dyno_puts_it(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let app = TestApp::start(cx, &folder.0);
    let (page, d) = open(&app);
    let all = places(&app, &d);
    let kinds = app.cx.read(|cx| {
        d.read(cx)
            .layout
            .layout()
            .placements
            .iter()
            .map(|p| p.widget.kind)
            .collect::<Vec<_>>()
    });
    for kind in [
        K::Health,
        K::Diagnosis,
        K::Issues,
        K::Cpu,
        K::Graph,
        K::Ring,
        K::TopProcesses,
        K::Events,
        K::Consumers,
        K::History,
        K::DiskTrend,
    ] {
        assert!(kinds.contains(&kind), "{kind:?}");
    }
    // The first two are 12 rows high, six columns each, from (240, 343) on: read from Dyno's own screenshot.
    near(page.bounds(&format!("widget-{}", all[0].0)).unwrap(), 240.0, 343.0, 580.0, 464.0);
    near(page.bounds(&format!("widget-{}", all[1].0)).unwrap(), 836.0, 343.0, 580.0, 464.0);
    for (id, r) in &all {
        let b = page.bounds(&format!("widget-{id}")).unwrap_or_else(|| panic!("{id} is not drawn"));
        near(
            b,
            240.0 + f32::from(r.x) * 99.333,
            343.0 + f32::from(r.y) * 40.0,
            f32::from(r.w) * 99.333 - 16.0,
            f32::from(r.h) * 40.0 - 16.0,
        );
    }
}

#[gpui::test]
fn a_widget_is_moved_and_resized_with_the_pointer(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let app = TestApp::start(cx, &folder.0);
    let (page, d) = open(&app);
    let health = id_of(&app, &d, K::Health);
    let frame = format!("widget-{health}");
    page.drag(&frame, 600.0, 0.0);
    assert_eq!(place(&app, &d, &health).x, 0, "without Edit layout a drag moves nothing");
    page.click("edit-layout");
    page.drag(&frame, 600.0, 0.0);
    assert_eq!(place(&app, &d, &health).x, 6, "the right half");
    let x = page.bounds(&frame).unwrap().left();
    assert!((x - px(836.0)).abs() < px(1.0), "it is drawn there: {x:?}");
    let other = id_of(&app, &d, K::Diagnosis);
    assert!(
        !place(&app, &d, &other).overlaps(&place(&app, &d, &health)),
        "the other one made room"
    );

    let before = place(&app, &d, &health);
    // One step is 40 px down and 99 px to the left.
    page.drag(&format!("corner-{health}"), -199.0, -80.0);
    let after = place(&app, &d, &health);
    assert_eq!((after.w, after.h), (before.w - 2, before.h - 2));
    page.drag(&format!("bottom-{health}"), 0.0, 40.0);
    assert_eq!(place(&app, &d, &health).h, before.h - 1, "the bottom edge");
    page.drag(&format!("right-{health}"), 99.0, 0.0);
    assert_eq!(place(&app, &d, &health).w, before.w - 1, "the right edge");
    page.drag(&format!("corner-{health}"), -2000.0, -2000.0);
    let least = place(&app, &d, &health);
    assert!(least.w >= 2 && least.h >= 2, "a widget keeps its smallest size: {least:?}");
}

#[gpui::test]
fn escape_puts_a_held_widget_back(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let app = TestApp::start(cx, &folder.0);
    let (page, d) = open(&app);
    page.click("edit-layout");
    let before = places(&app, &d);
    let id = id_of(&app, &d, K::Health);
    page.hold(&format!("widget-{id}"), 600.0, 0.0);
    assert!(page.shows("placeholder"), "the place it would get is shown");
    page.press("escape");
    assert!(!page.shows("placeholder"));
    page.release();
    assert_eq!(places(&app, &d), before);
    assert!(page.shows("done"), "the layout is still being edited");
}

#[gpui::test]
fn the_page_scrolls_under_a_widget_held_at_its_edge(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let app = TestApp::start(cx, &folder.0);
    let (page, d) = open(&app);
    page.resize(1440.0, 900.0);
    page.click("edit-layout");
    let id = id_of(&app, &d, K::Health);
    let top = page.bounds(&format!("widget-{}", id_of(&app, &d, K::Diagnosis))).unwrap().top();
    page.hold(&format!("widget-{id}"), 0.0, 290.0);
    app.wait(Duration::from_millis(500));
    let now = page.bounds(&format!("widget-{}", id_of(&app, &d, K::Diagnosis))).unwrap().top();
    assert!(now < top - px(100.0), "scrolled from {top:?} to {now:?}");
    page.release();
    let y = place(&app, &d, &id).y;
    assert!(y > 7, "dropped further down than the pointer alone moved it: row {y}");
}

#[gpui::test]
fn keys_and_the_menu_arrange_and_say_why_not(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let app = TestApp::start(cx, &folder.0);
    let (page, d) = open(&app);
    page.click("edit-layout");
    let id = id_of(&app, &d, K::Health);
    page.click(&format!("widget-{id}")).press("left");
    assert_eq!(said(&app, &d), "Health is already at the left edge.");
    assert!(page.shows("said"));
    page.press("right");
    assert_eq!((place(&app, &d, &id).x, said(&app, &d)), (6, String::new()));
    page.press("left");
    assert_eq!(place(&app, &d, &id).x, 0);
    page.press("shift-down");
    assert_eq!(place(&app, &d, &id).h, 13);
    page.press("secondary-z");
    assert_eq!(place(&app, &d, &id).h, 12, "undo");
    page.press("secondary-shift-z");
    assert_eq!(place(&app, &d, &id).h, 13, "redo");
    page.press("home");
    assert_eq!((place(&app, &d, &id).x, place(&app, &d, &id).y), (0, 0));
    page.click(&format!("more-{id}")).click("Make Health shorter");
    assert_eq!(place(&app, &d, &id).h, 12, "from the menu");
    page.click(&format!("widget-{id}")).press("delete");
    assert!(!places(&app, &d).iter().any(|p| p.0 == id));
    assert_eq!(said(&app, &d), "Health removed. Undo brings it back.");
    page.click("undo");
    assert!(places(&app, &d).iter().any(|p| p.0 == id));
    page.click(&format!("widget-{id}")).press("escape");
    assert!(page.shows("edit-layout"), "Escape ends editing");
}

#[gpui::test]
fn widgets_are_added_changed_and_kept_after_a_restart(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let app = TestApp::start(cx, &folder.0);
    let (page, d) = open(&app);
    let first = places(&app, &d);
    page.resize(1440.0, 3400.0).click("edit-layout").click("add-widget");
    // Every kind can be added, also the four the first layout does not have.
    for kind in ["graph", "number", "bars", "heatmap"] {
        page.click(&format!("add-{kind}"));
    }
    page.click("sheet-done");
    let added = places(&app, &d);
    assert_eq!(added.len(), first.len() + 4);
    for (id, _) in &added {
        assert!(page.shows(&format!("widget-{id}")), "{id} is drawn");
    }
    let bars = id_of(&app, &d, K::Bars);
    page.click(&format!("more-{bars}"))
        .click(&format!("Options for {}...", title(&app, &d, &bars)));
    page.click("metric-Memory").click("sheet-done");
    assert_eq!(title(&app, &d, &bars), "Memory");
    page.click(&format!("more-{bars}")).click("Remove Memory");
    let last = places(&app, &d);
    assert_eq!(last.len(), first.len() + 3);
    app.stop();

    let app = TestApp::start(cx, &folder.0);
    let (_page, d) = open(&app);
    assert_eq!(places(&app, &d), last);
}

/// Alone: an edit of the layout afterwards would save the choice with it.
#[gpui::test]
fn the_cpu_view_is_kept_after_a_restart(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let app = TestApp::start(cx, &folder.0);
    let (page, _) = open(&app);
    page.resize(1440.0, 3400.0).click("cpu-view-Per core");
    app.stop();

    let app = TestApp::start(cx, &folder.0);
    let (_page, d) = open(&app);
    assert!(app.cx.read(|cx| d.read(cx).per_core));
}

fn title(app: &TestApp, d: &Entity<Dashboard>, id: &str) -> String {
    app.cx.read(|cx| {
        let d = d.read(cx);
        let w = d.layout.layout().placements.iter().find(|p| p.id.to_string() == id).unwrap();
        d.title_of(&w.widget, cx)
    })
}

#[gpui::test]
fn presets_are_saved_and_applied(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let app = TestApp::start(cx, &folder.0);
    let (page, d) = open(&app);
    page.click("edit-layout");
    let mine = places(&app, &d);
    page.click("layout-more").click("Save as preset...");
    app.dialog_of(&page).expect("it asks for a name").type_text("Mine").press("enter");
    assert_eq!(said(&app, &d), "Saved as Mine.");
    page.click("layout-more").click("Reset to defaults");
    assert_ne!(places(&app, &d), mine);
    page.click("layout-more").click("Mine");
    let (mut again, mut mine) = (places(&app, &d), mine);
    again.sort_by(|a, b| a.0.cmp(&b.0));
    mine.sort_by(|a, b| a.0.cmp(&b.0));
    // The engine closes the gap the first layout has beside the CPU, so places further down may differ.
    assert_eq!(
        again.iter().map(|p| &p.0).collect::<Vec<_>>(),
        mine.iter().map(|p| &p.0).collect::<Vec<_>>()
    );
    let first = |all: &[(String, Rect)]| all.iter().filter(|p| p.1.y <= 12).cloned().collect::<Vec<_>>();
    assert_eq!(first(&again), first(&mine));
}

#[gpui::test]
fn a_damaged_layout_gives_the_defaults(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let app = TestApp::start(cx, &folder.0);
    app.cx.update(|cx| {
        let broken = serde_json::json!({ "layout": { "version": 99, "placements": "?" } });
        let Value::Object(map) = broken else { unreachable!() };
        gpui_trial::shell::store("dyno", map, cx);
    });
    let (page, d) = open(&app);
    let all = places(&app, &d);
    assert!(all.len() > 5, "{all:?}");
    assert!(page.shows(&format!("widget-{}", all[0].0)));
}

#[gpui::test]
fn a_tile_loads_is_empty_fails_and_recovers(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let app = TestApp::start(cx, &folder.0);
    let (page, d) = open(&app);
    let (cpu, events) = (id_of(&app, &d, K::Cpu), id_of(&app, &d, K::Events));
    let loading = |id: &str| page.shows(&format!("loading-widget-{id}"));
    assert!(!loading(&cpu));
    app.command("dyno.state:loading");
    assert!(loading(&cpu) && loading(&events) && !page.shows("cpu-view-Overall"));
    app.command("dyno.state:empty");
    assert!(!loading(&cpu) && !page.shows("event-0"));
    app.command("dyno.state:error");
    assert!(page.shows(&format!("retry-{cpu}")) && page.shows(&format!("retry-{events}")));
    page.click(&format!("retry-{events}"));
    assert!(loading(&events) && !loading(&cpu), "only the tile that was asked");
    app.wait(Duration::from_millis(400));
    assert!(page.shows("event-0") && !loading(&events));
    assert!(page.shows(&format!("retry-{cpu}")), "the others still fail");
    app.command("dyno.state:ready");
    assert!(page.shows("cpu-view-Overall"));
}

#[gpui::test]
fn the_values_move_once_a_second(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let app = TestApp::start(cx, &folder.0);
    let (_page, d) = open(&app);
    app.wait(Duration::from_secs(1));
    let at = data(&app, &d, |d| d.live.system.at.0);
    app.wait(Duration::from_secs(3));
    assert_eq!(data(&app, &d, |d| d.live.system.at.0), at + 3000);
}

#[gpui::test]
fn the_history_changes_its_range_and_zooms(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let app = TestApp::start(cx, &folder.0);
    let (page, d) = open(&app);
    let span = || app.cx.read(|cx| d.read(cx).history.read(cx).axis);
    let span = || (span().from as i64, span().to as i64);
    let day = span();
    page.click("range-7d");
    assert_eq!(app.cx.read(|cx| d.read(cx).range), Range::Week, "the other history cards follow");
    let week = span();
    assert!(week.1 - week.0 > 6 * (day.1 - day.0), "{day:?} {week:?}");
    page.click("range-24h");
    page.scroll("history-chart", 0.0, 240.0);
    let near = span();
    assert!(near.1 - near.0 < (day.1 - day.0) * 9 / 10, "zoomed in: {near:?}");
    page.drag("history-chart", 100.0, 0.0);
    let moved = span();
    assert!(
        moved.0 < near.0 && ((moved.1 - moved.0) - (near.1 - near.0)).abs() <= 1,
        "moved to earlier: {moved:?}"
    );
}

#[gpui::test]
fn a_narrow_window_has_fewer_columns_and_no_editing(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let app = TestApp::start(cx, &folder.0);
    let (page, d) = open(&app);
    let id = id_of(&app, &d, K::Health);
    page.resize(1000.0, 900.0);
    // 1000 less the sidebar and the padding is six columns wide; six of the twelve become three of them.
    near(page.bounds(&format!("widget-{id}")).unwrap(), 240.0, 368.5, 360.0, 464.0);
    page.click("edit-layout");
    assert!(!page.shows("done"), "arranging needs twelve columns");
    page.click("sidebar");
    page.resize(1440.0, 900.0).click("edit-layout");
    assert!(page.shows("done"));
    page.resize(700.0, 900.0);
    assert!(!page.shows("done"), "editing ends when the window gets narrow");
}
