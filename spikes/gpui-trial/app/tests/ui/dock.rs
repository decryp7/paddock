use crate::page::{Folder, TestApp};
use gpui::TestAppContext;
use gpui_trial::live::{LiveState, TICK};
use serde_json::Value;
use std::time::Duration;

fn live(app: &TestApp) -> LiveState {
    app.bench(|b, cx| b.panel("live", cx).unwrap().read(cx).live().unwrap().read(cx).state())
}

/// Compares two layouts and names what differs.
fn same(a: &Value, b: &Value) {
    fn walk(at: String, a: &Value, b: &Value, out: &mut Vec<String>) {
        match (a, b) {
            (Value::Object(x), Value::Object(y)) if x.keys().eq(y.keys()) => {
                x.iter().for_each(|(k, v)| walk(format!("{at}.{k}"), v, &y[k], out));
            }
            (Value::Array(x), Value::Array(y)) if x.len() == y.len() => {
                x.iter()
                    .zip(y)
                    .enumerate()
                    .for_each(|(i, (v, w))| walk(format!("{at}[{i}]"), v, w, out));
            }
            _ if a != b => out.push(format!("{at}: {a} is now {b}")),
            _ => {}
        }
    }
    let mut out = vec![];
    walk("layout".into(), a, b, &mut out);
    assert!(out.is_empty(), "the layout changed:\n  {}", out.join("\n  "));
}

/// The layout without what the live view got meanwhile.
fn strip(mut v: Value) -> Value {
    if let Some(o) = v.as_object_mut() {
        o.remove("live");
        o.values_mut().for_each(|v| *v = strip(v.take()));
    } else if let Some(a) = v.as_array_mut() {
        a.iter_mut().for_each(|v| *v = strip(v.take()));
    }
    v
}

/// The live view with 200 rows, scrolled to row 60, with row 62 selected.
fn reading(app: &TestApp) {
    app.main().click("show-live");
    for _ in 0..200 {
        app.wait(TICK);
    }
    app.cx.update(|cx| {
        let (_, bench) = cx.global::<gpui_trial::shell::Shell>().main().unwrap().clone();
        let view = bench.read(cx).panel("live", cx).unwrap().read(cx).live().unwrap().clone();
        view.update(cx, |v, cx| v.show(60, cx));
    });
    app.main().click("live-row-62");
}

#[gpui::test]
fn the_layout_is_the_same_after_20_restarts(cx: &mut TestAppContext) {
    let data = Folder::new();
    let app = TestApp::start(cx, &data.0);
    app.command("view.split:live");
    assert!(
        app.main().shows("panel-live") && app.main().shows("panel-overview"),
        "both parts of the split show"
    );
    app.command("view.float:notes");
    app.command("view.auto-hide:explorer");
    app.main().click("tab-output");
    let before = strip(app.layout());
    app.stop();
    for _ in 0..20 {
        let app = TestApp::start(cx, &data.0);
        assert!(app.main().shows("floating-notes") && app.main().shows("hidden-explorer"));
        same(&before, &strip(app.layout()));
        app.stop();
    }
}

#[gpui::test]
fn a_tab_dragged_to_the_edge_splits_its_group(cx: &mut TestAppContext) {
    let data = Folder::new();
    let app = TestApp::start(cx, &data.0);
    let main = app.main();
    assert!(!main.shows("panel-live"));
    let from = main.bounds("tab-live").unwrap().center();
    let area = main.bounds("panel-overview").unwrap();
    let to = gpui::point(area.right() - gpui::px(30.0), area.center().y);
    main.drag("tab-live", (to.x - from.x).into(), (to.y - from.y).into());
    let (left, right) = (
        main.bounds("panel-overview").unwrap(),
        main.bounds("panel-live").expect("live shows beside it"),
    );
    assert!(left.right() <= right.left(), "{left:?} {right:?}");
}

#[gpui::test]
fn the_live_view_keeps_its_state_out_back_and_over_a_restart(cx: &mut TestAppContext) {
    let data = Folder::new();
    let app = TestApp::start(cx, &data.0);
    reading(&app);
    let before = live(&app);
    assert_eq!((before.selected, before.top.round() as u64), (Some(62), 60));
    let layout = app.layout();

    app.main().press("secondary-shift-l");
    assert_eq!(app.where_is("live"), "popped-out");
    let out = app.popped("live");
    assert!(out.shows("live-row-62") && !out.shows("live-row-59"));
    app.wait(TICK * 5);
    out.click("live-row-63");
    let there = live(&app);
    assert_eq!((there.selected, there.top), (Some(63), before.top));
    assert!(there.next >= before.next + 5, "it goes on in its own window");

    out.click("panel-dock");
    assert_eq!((app.where_is("live"), app.windows()), ("dock", 1));
    assert!(app.main().shows("live-row-63"));
    assert_eq!(live(&app).top, before.top);
    // Apart from the rows that came in, the layout is the one from before.
    same(&strip(layout), &strip(app.layout()));

    let kept = live(&app);
    app.stop();
    let app = TestApp::start(cx, &data.0);
    app.main().shows("live-row-63");
    let again = live(&app);
    assert_eq!((again.selected, again.top, again.follow), (kept.selected, kept.top, false));
    assert!(app.main().shows("live-row-63"));
}

#[gpui::test]
fn a_popped_out_view_opens_in_its_window_after_a_restart(cx: &mut TestAppContext) {
    let data = Folder::new();
    let app = TestApp::start(cx, &data.0);
    app.command("view.pop-out:notes");
    let first = app.popped("notes").frame();
    app.popped("notes").resize(700.0, 500.0);
    let frame = app.popped("notes").frame();
    assert_ne!(frame, first);
    app.stop();
    let app = TestApp::start(cx, &data.0);
    assert_eq!((app.windows(), app.popped("notes").frame()), (2, frame));
    // Its Close button docks it.
    app.popped("notes").click_close();
    assert_eq!((app.where_is("notes"), app.windows()), ("dock", 1));
}

#[gpui::test]
fn text_goes_on_in_a_popped_out_view(cx: &mut TestAppContext) {
    let data = Folder::new();
    let app = TestApp::start(cx, &data.0);
    let text = |app: &TestApp| app.bench(|b, cx| b.panel("notes", cx).unwrap().read(cx).notes().unwrap().read(cx).value().to_string());
    app.main().click("show-notes").click("panel-notes").type_text("one ");
    app.command("view.pop-out:notes");
    app.popped("notes").click("panel-notes").type_text("two ");
    app.popped("notes").click("panel-dock");
    app.main().click("panel-notes").type_text("three ");
    let text = text(&app);
    assert!(["one ", "two ", "three "].iter().all(|w| text.contains(w)), "{text}");
}

#[gpui::test]
fn a_view_that_was_alone_goes_back_to_its_side_and_size(cx: &mut TestAppContext) {
    let data = Folder::new();
    let app = TestApp::start(cx, &data.0);
    app.command("view.split:live");
    app.main().shows("panel-live");
    let before = app.main().bounds("panel-live");
    app.command("view.pop-out:live");
    assert!(app.main().shows("panel-overview") && !app.main().shows("panel-live"));
    app.command("view.dock:live");
    app.main().shows("panel-live");
    assert_eq!(app.main().bounds("panel-live"), before);
}

#[gpui::test]
fn a_floating_view_is_moved_and_resized_by_hand(cx: &mut TestAppContext) {
    let data = Folder::new();
    let app = TestApp::start(cx, &data.0);
    app.command("view.float:notes");
    let main = app.main();
    let before = main.bounds("floating-notes").unwrap();
    main.drag("header-notes", 60.0, 30.0).drag("resize-notes", 40.0, 20.0);
    let after = main.bounds("floating-notes").unwrap();
    assert_eq!(after.origin - before.origin, gpui::point(gpui::px(60.0), gpui::px(30.0)));
    assert_eq!(f32::from(after.size.width - before.size.width), 40.0);
}

#[gpui::test]
fn an_auto_hidden_view_slides_out_and_goes_away(cx: &mut TestAppContext) {
    let data = Folder::new();
    let app = TestApp::start(cx, &data.0);
    let main = app.main();
    main.click("hidden-inspector");
    assert!(main.shows("flyout") && main.shows("panel-inspector"));
    main.click("tab-overview");
    assert!(!main.shows("flyout"));
}

#[gpui::test]
fn a_damaged_file_opens_the_default_layout(cx: &mut TestAppContext) {
    let data = Folder::new();
    std::fs::write(data.0.join("workbench-layout.json"), "{ not json").unwrap();
    let app = TestApp::start(cx, &data.0);
    assert_eq!((app.where_is("live"), app.where_is("inspector")), ("dock", "auto-hidden"));
    app.wait(Duration::from_secs(1));
}
