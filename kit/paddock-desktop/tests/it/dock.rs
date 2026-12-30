//! The workbench's panels: where they go, that what is in them goes along, and what a saved arrangement gives back.

use gpui::component::IconName;
use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use gpui::{
    AnyWindowHandle, App, AppContext, Context, FocusHandle, Focusable, InteractiveElement, IntoElement, MouseButton, ParentElement, Render,
    Styled, TestAppContext, VisualTestContext, WeakEntity, Window, WindowOptions, div, px,
};
use paddock_desktop::dock::{self, Area, Changed, Content, Dock, Kind, Place, Start};
use paddock_desktop::windows;
use serde_json::{Value, json};
use std::cell::Cell;
use std::rc::Rc;

/// Counts the clicks on it.
struct Counter {
    clicks: u64,
    name: Option<String>,
    focus: FocusHandle,
}

impl Render for Counter {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (clicks, name) = (self.clicks, self.name.clone().unwrap_or_default());
        let click = cx.listener(|counter, _, _, cx| {
            counter.clicks += 1;
            if counter.clicks == 3 && counter.name.is_some() {
                counter.name = Some("many".to_owned());
            }
            cx.notify();
        });
        div()
            .size_full()
            .track_focus(&self.focus)
            .on_mouse_down(MouseButton::Left, click)
            .child(div().debug_selector(move || format!("clicks{name}-{clicks}")).child("clicks"))
    }
}

impl Focusable for Counter {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Content for Counter {
    fn save(&self, _: &App) -> Value {
        json!({ "clicks": self.clicks })
    }

    fn title(&self, _: &App) -> Option<gpui::SharedString> {
        self.name.clone().map(Into::into)
    }
}

/// Another panel beside the counter.
struct Text(FocusHandle);

impl Render for Text {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().track_focus(&self.0).child("text")
    }
}

impl Focusable for Text {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.0.clone()
    }
}

impl Content for Text {}

const COUNTER: &str = "sample.counter";
const TWO: &str = "sample.counter#two";

fn kinds() -> Vec<Kind> {
    let text = |id, title: &'static str| Kind::new(id, title, IconName::Info, |_, _, _, cx| cx.new(|cx| Text(cx.focus_handle())));
    vec![
        Kind::new(COUNTER, "Counter", IconName::Info, |key, saved, _, cx| {
            let (name, clicks) = (key.map(str::to_owned), saved["clicks"].as_u64().unwrap_or(0));
            cx.new(|cx| Counter {
                clicks,
                name,
                focus: cx.focus_handle(),
            })
        }),
        text("sample.files", "Files"),
        text("sample.log", "Log"),
        text("sample.hints", "Hints"),
    ]
}

fn parts() -> Vec<Start> {
    let part = |area, size, panels: &[&'static str], hidden| Start {
        area,
        size,
        panels: panels.to_vec(),
        hidden,
    };
    vec![
        part(Area::Left, 220.0, &["sample.files"], false),
        part(Area::Center, 0.0, &[COUNTER], false),
        part(Area::Bottom, 160.0, &["sample.log"], false),
        part(Area::Right, 260.0, &["sample.hints"], true),
    ]
}

/// The dock in a main window.
struct Bench {
    cx: TestAppContext,
    page: Page,
    /// Weak: the window alone holds it.
    dock: WeakEntity<Dock>,
    changes: Rc<Cell<u32>>,
}

fn bench_with(cx: &TestAppContext, saved: Option<Value>) -> Bench {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |cx| dock::start(kinds(), cx));
    open(&cx, saved)
}

/// A second dock of the same program.
fn open(cx: &TestAppContext, saved: Option<Value>) -> Bench {
    let cx = cx.clone();
    let name = format!("main-{}", cx.windows().len());
    let shown = name.clone();
    let dock = Rc::new(Cell::new(None));
    let made = dock.clone();
    drop(cx.update(|cx| {
        windows::show(shown, WindowOptions::default(), cx, move |window, cx| {
            let dock = cx.new(|cx| Dock::new(parts(), saved.as_ref(), window, cx));
            made.set(Some(dock.downgrade()));
            dock
        })
    }));
    cx.run_until_parked();
    let window = cx.read(|cx| windows::get(&name, cx)).expect("the main window is open");
    let page = Page::new(name, window, &cx);
    page.resize(1100.0, 760.0);
    let changes = Rc::new(Cell::new(0));
    let (count, dock) = (changes.clone(), dock.take().unwrap());
    cx.update(|cx| {
        cx.subscribe(&dock.upgrade().unwrap(), move |_, _: &Changed, _| count.set(count.get() + 1))
            .detach()
    });
    cx.run_until_parked();
    Bench { cx, page, dock, changes }
}

fn bench(cx: &TestAppContext) -> Bench {
    bench_with(cx, None)
}

impl Bench {
    fn act(&self, f: impl FnOnce(&mut Dock, &mut Window, &mut Context<Dock>)) {
        let mut cx = self.cx.clone();
        cx.update_window(self.page.window(), |_, window, cx| {
            self.dock.update(cx, |dock, cx| f(dock, window, cx))
        })
        .unwrap()
        .unwrap();
        cx.run_until_parked();
    }

    fn close(&self) {
        let window = self.page.window();
        self.cx.clone().update(|cx| windows::close_window(window, cx));
        self.cx.run_until_parked();
    }

    fn put(&self, id: &str, to: Place) -> &Self {
        self.act(|dock, window, cx| dock.put(id, to, window, cx));
        self
    }

    fn place(&self, id: &str) -> Place {
        self.cx.read(|cx| self.dock.upgrade().unwrap().read(cx).place(id, cx))
    }

    fn save(&self) -> Value {
        self.cx.read(|cx| self.dock.upgrade().unwrap().read(cx).save(cx))
    }

    fn window_of(&self, id: &str) -> Option<AnyWindowHandle> {
        self.cx.read(|cx| self.dock.upgrade().unwrap().read(cx).window(id, cx))
    }

    fn popped_out(&self, id: &str) -> Page {
        self.put(id, Place::PoppedOut);
        Page::new(id, self.window_of(id).expect("the panel has a window"), &self.cx)
    }

    fn width(&self, name: &str) -> f32 {
        self.page.bounds(name).unwrap().size.width.into()
    }
}

#[gpui::test]
fn the_first_arrangement_is_the_one_of_the_program(cx: &mut TestAppContext) {
    let bench = bench(cx);
    let places = ["sample.files", COUNTER, "sample.log", "sample.hints", "sample.unknown"].map(|id| bench.place(id));
    assert_eq!(places, [Place::Docked, Place::Docked, Place::Docked, Place::Hidden, Place::Closed]);
    let at = |id: &str| bench.page.bounds(&format!("panel-{id}")).unwrap();
    let (files, middle, log) = (at("sample.files"), at(COUNTER), at("sample.log"));
    assert!(files.right() <= middle.left() && middle.bottom() <= log.top());
    assert!((f32::from(files.size.width) - 220.0).abs() <= 2.0, "{files:?}");
    assert!(!bench.page.shows("panel-sample.hints"));
}

/// The panel goes to every place and back; its clicks stay, for it is the same entity.
#[gpui::test]
fn what_is_in_a_panel_goes_along(cx: &mut TestAppContext) {
    let bench = bench(cx);
    bench.page.click("clicks-0");
    for to in [
        Place::Floating,
        Place::Hidden,
        Place::Docked,
        Place::Hidden,
        Place::Floating,
        Place::Docked,
    ] {
        bench.put(COUNTER, to);
        assert_eq!(bench.place(COUNTER), to);
        if to == Place::Hidden {
            assert!(!bench.page.shows("clicks-1"));
            bench.page.click("hidden-sample.counter");
        }
        assert!(bench.page.shows("clicks-1"), "{to:?}");
    }
    let out = bench.popped_out(COUNTER);
    assert!(!bench.page.shows("clicks-1"));
    out.click("clicks-1");
    assert!(out.shows("clicks-2"));
    bench.put(COUNTER, Place::Docked);
    assert!(bench.page.shows("clicks-2"));
    assert_eq!(bench.cx.windows(), [bench.page.window()]);
}

#[gpui::test]
fn a_popped_out_panel_comes_back(cx: &mut TestAppContext) {
    let bench = bench(cx);
    let before = bench.page.bounds("panel-sample.files").unwrap();
    // With its button, and as the system closes a window that nobody else may keep open.
    for way in ["dock-sample.files", "vanish"] {
        let out = bench.popped_out("sample.files");
        assert!(!bench.page.shows("panel-sample.files"));
        match way {
            "vanish" => out.vanish(),
            button => drop(out.click(button)),
        }
        bench.cx.run_until_parked();
        assert_eq!(
            (bench.place("sample.files"), bench.window_of("sample.files")),
            (Place::Docked, None),
            "{way}"
        );
        assert_eq!(bench.page.bounds("panel-sample.files"), Some(before), "{way}");
        assert_eq!(bench.cx.windows(), [bench.page.window()], "{way}");
    }
}

#[gpui::test]
fn the_windows_of_the_panels_close_with_the_dock_and_the_arrangement_keeps_them(cx: &mut TestAppContext) {
    let first = bench(cx);
    first.popped_out("sample.log");
    let saved = first.save();
    let cx = first.cx.clone();
    first.close();
    assert_eq!(cx.windows(), []);
    let again = open(&cx, Some(saved));
    assert_eq!(again.place("sample.log"), Place::PoppedOut);
    assert!(again.window_of("sample.log").is_some());
    assert_eq!(cx.windows().len(), 2);
}

/// Every kind of place, with what is in the panels.
#[gpui::test]
fn a_saved_arrangement_comes_back(cx: &mut TestAppContext) {
    let first = bench(cx);
    first.page.click("clicks-0");
    first.put(COUNTER, Place::Floating);
    first.page.drag("title-sample.counter", 60.0, 45.0);
    let (floating, saved) = (first.page.bounds("floating-sample.counter"), first.save());
    // As it is after it was a file.
    let saved: Value = serde_json::from_str(&saved.to_string()).unwrap();
    first.close();
    let again = open(&first.cx, Some(saved.clone()));
    assert_eq!(again.page.bounds("floating-sample.counter"), floating);
    assert!(again.page.shows("clicks-1"));
    assert_eq!(again.place("sample.hints"), Place::Hidden);
    assert_eq!(again.save(), saved);
}

#[gpui::test]
fn a_layout_with_a_missing_panel_opens(cx: &mut TestAppContext) {
    let first = bench(cx);
    first.put("sample.log", Place::Floating);
    let text = first.save().to_string();
    let text = text.replace("sample.files", "old.docked").replace("sample.log", "old.floating");
    let text = text.replace(
        "\"id\":\"old.docked\",\"state\":null",
        "\"id\":\"old.docked\",\"state\":{\"open\":[1,2]}",
    );
    assert!(text.contains("[1,2]"));
    let saved: Value = serde_json::from_str(&text).unwrap();
    let again = open(&first.cx, Some(saved.clone()));
    assert_eq!(
        [again.place("old.docked"), again.place("old.floating")],
        [Place::Docked, Place::Floating]
    );
    assert!(again.page.shows("missing-panel") && again.page.shows("clicks-0"));
    // An older or newer version of the program finds what it saved.
    assert_eq!(again.save(), saved);
    again.put("old.docked", Place::Closed).put("old.floating", Place::Closed);
    assert_eq!(again.place("old.docked"), Place::Closed);
    assert!(!again.page.shows("missing-panel"));
}

#[gpui::test]
fn an_arrangement_that_cant_be_read_gives_the_first_one(cx: &mut TestAppContext) {
    let first = bench(cx);
    let start = first.save();
    let mut other = start.clone();
    other["version"] = json!(99);
    for bad in [
        Value::Null,
        json!("text"),
        json!({ "version": 1 }),
        json!({ "version": 1, "dock": [] }),
        other,
    ] {
        let bench = open(&first.cx, Some(bad.clone()));
        assert_eq!(bench.save(), start, "{bad}");
        bench.close();
    }
}

#[gpui::test]
fn an_id_that_was_saved_twice_opens_once(cx: &mut TestAppContext) {
    let first = bench(cx);
    first.put("sample.log", Place::Floating);
    let twice = first
        .save()
        .to_string()
        .replace("sample.files", COUNTER)
        .replace("sample.log", COUNTER);
    let again = open(&first.cx, Some(serde_json::from_str(&twice).unwrap()));
    assert_eq!(again.save().to_string().matches(COUNTER).count(), 1);
    assert_eq!(again.place(COUNTER), Place::Docked);
}

/// Back among its tabs, at its place, and beside its neighbour with the sizes that the split had.
#[gpui::test]
fn a_panel_goes_back_to_where_it_was(cx: &mut TestAppContext) {
    let bench = bench(cx);
    bench.act(|dock, window, cx| dock.show("sample.counter#two", window, cx));
    bench.act(|dock, window, cx| dock.show("sample.counter#three", window, cx));
    let order = |b: &Bench| ["", "#two", "#three"].map(|key| b.page.bounds(&format!("tab-{COUNTER}{key}")).unwrap().left());
    let before = order(&bench);
    assert!(before.is_sorted());
    for to in [Place::Floating, Place::Hidden, Place::PoppedOut] {
        bench.put("sample.counter#two", to).put("sample.counter#two", Place::Docked);
        assert_eq!(order(&bench), before, "{to:?}");
    }
    // Alone in its area: the area is as wide as before.
    let width = bench.width("panel-sample.files");
    bench.put("sample.files", Place::Floating);
    assert!(
        bench.width("panel-sample.counter#three") > 1000.0,
        "the empty part gives its room away"
    );
    bench.put("sample.files", Place::Docked);
    assert_eq!(bench.width("panel-sample.files"), width);
}

#[gpui::test]
fn a_floating_panel_stays_in_reach(cx: &mut TestAppContext) {
    let bench = bench(cx);
    bench.put(COUNTER, Place::Floating);
    let inside = || {
        let (panel, dock) = (bench.page.bounds("floating-sample.counter").unwrap(), bench.page.frame().size);
        assert!(panel.left() >= px(0.0) && panel.top() >= px(0.0), "{panel:?}");
        assert!(
            panel.left() <= dock.width - px(80.0) && panel.top() <= dock.height - px(30.0),
            "{panel:?} in {dock:?}"
        );
        panel
    };
    bench.page.drag("title-sample.counter", -3000.0, -3000.0);
    assert_eq!(inside().origin, gpui::point(px(0.0), px(0.0)));
    bench.page.drag("resize-sample.counter", -3000.0, -3000.0);
    assert_eq!(inside().size, gpui::size(px(200.0), px(120.0)));
    bench.page.drag("resize-sample.counter", 100.0, 80.0);
    assert_eq!(inside().size, gpui::size(px(300.0), px(200.0)));
    bench.page.drag("title-sample.counter", 700.0, 400.0);
    inside();
    bench.page.resize(500.0, 300.0);
    inside();
}

#[gpui::test]
fn a_hidden_panel_shows_until_a_click_elsewhere_or_escape(cx: &mut TestAppContext) {
    let bench = bench(cx);
    bench.page.click("hidden-sample.hints");
    assert!(bench.page.shows("flyout") && bench.page.shows("panel-sample.hints"));
    assert_eq!(bench.width("flyout"), 260.0);
    bench.page.click("panel-sample.hints");
    assert!(bench.page.shows("flyout"));
    bench.page.click("clicks-0");
    assert!(!bench.page.shows("flyout"));
    bench.page.click("hidden-sample.hints").press("escape");
    assert!(!bench.page.shows("flyout"));
    bench.page.click("hidden-sample.hints").click("hidden-sample.hints");
    assert!(!bench.page.shows("flyout"), "a second click hides it again");
    assert_eq!(bench.place("sample.hints"), Place::Hidden);
}

/// The menu of a docked panel, and the buttons of one that isn't docked.
#[gpui::test]
fn the_person_moves_panels_with_the_menu_and_the_buttons(cx: &mut TestAppContext) {
    let bench = bench(cx);
    let menu = bench.page.bounds("panel-sample.files").unwrap();
    // The menu's button is at the right end of the tabs.
    bench.page.click_at(gpui::point(menu.right() - px(18.0), menu.top() - px(14.0)));
    bench.page.press("down down enter");
    assert_eq!(bench.place("sample.files"), Place::Floating);
    bench.page.click("hide-sample.files");
    assert_eq!(bench.place("sample.files"), Place::Hidden);
    bench.page.click("hidden-sample.files").click("float-sample.files");
    assert_eq!(bench.place("sample.files"), Place::Floating);
    bench.page.click("pop-out-sample.files");
    assert_eq!(bench.place("sample.files"), Place::PoppedOut);
    bench.put("sample.files", Place::Floating);
    bench.page.click("dock-sample.files");
    assert_eq!(bench.place("sample.files"), Place::Docked);
    assert!(bench.changes.get() >= 6);
}

#[gpui::test]
fn show_brings_a_panel_wherever_it_is(cx: &mut TestAppContext) {
    let bench = bench(cx);
    let show = |id: &str| bench.act(|dock, window, cx| dock.show(id, window, cx));
    show("sample.counter#two");
    assert!(bench.page.shows("clickstwo-0") && !bench.page.shows("clicks-0"));
    show(COUNTER);
    assert!(bench.page.shows("clicks-0") && !bench.page.shows("clickstwo-0"));
    show("sample.hints");
    assert!(bench.page.shows("flyout"));
    bench.popped_out("sample.log");
    show("sample.log");
    assert_eq!(bench.cx.windows().len(), 2);
}

#[gpui::test]
fn only_so_many_panels_get_a_window(cx: &mut TestAppContext) {
    let bench = bench(cx);
    let ids: Vec<_> = (0..13).map(|n| format!("{COUNTER}#{n}")).collect();
    for id in &ids {
        bench.act(|dock, window, cx| dock.show(id, window, cx));
        bench.put(id, Place::PoppedOut);
    }
    let out = ids.iter().filter(|id| bench.place(id) == Place::PoppedOut).count();
    assert_eq!((out, bench.cx.windows().len(), bench.place(&ids[12])), (12, 13, Place::Docked));
}

#[gpui::test]
fn reset_gives_the_first_arrangement_and_keeps_what_is_in_the_panels(cx: &mut TestAppContext) {
    let bench = bench(cx);
    let start = bench.save();
    bench.page.click("clicks-0");
    bench.popped_out(COUNTER);
    bench.put("sample.files", Place::Hidden).put("sample.log", Place::Closed);
    bench.act(|dock, window, cx| dock.show("sample.counter#two", window, cx));
    bench.act(|dock, window, cx| dock.reset(window, cx));
    assert!(bench.page.shows("clicks-1"));
    assert_eq!(bench.cx.windows(), [bench.page.window()]);
    let clicked = start.to_string().replace("\"clicks\":0", "\"clicks\":1");
    assert_eq!(bench.save().to_string(), clicked);
}

/// The middle as a split of the counter (left) and `#two` (right).
fn with_split(start: &Value, sizes: [f32; 2]) -> Value {
    let mut saved = start.clone();
    let center = &mut saved["dock"]["center"];
    let two = center["children"][0].to_string().replace(COUNTER, TWO);
    center["children"].as_array_mut().unwrap().push(serde_json::from_str(&two).unwrap());
    center["info"]["stack"]["sizes"] = json!(sizes);
    saved
}

#[gpui::test]
fn a_panel_goes_back_beside_its_neighbour_with_the_sizes(cx: &mut TestAppContext) {
    let first = bench(cx);
    let b = open(&first.cx, Some(with_split(&first.save(), [600.0, 240.0])));
    let both = || [COUNTER, TWO].map(|id| b.page.bounds(&format!("panel-{id}")).unwrap());
    for id in [TWO, COUNTER] {
        let before = both();
        for to in [Place::Floating, Place::Hidden, Place::PoppedOut] {
            b.put(id, to).put(id, Place::Docked);
            for (now, was) in both().iter().zip(&before) {
                let off = (now.left() - was.left()).abs().max((now.size.width - was.size.width).abs());
                assert!(off < px(3.0), "{id} {to:?}: {now:?} {was:?}");
            }
        }
    }
}

/// Its own width, wherever it was. One that was as wide as the window, or that shared its height with others, gets the usual one.
#[gpui::test]
fn a_hidden_panel_shows_with_its_own_width(cx: &mut TestAppContext) {
    let first = bench(cx);
    let b = open(&first.cx, Some(with_split(&first.save(), [600.0, 240.0])));
    for id in [TWO, "sample.files"] {
        let own = b.width(&format!("panel-{id}"));
        assert!((200.0..400.0).contains(&own), "{own}");
        b.put(id, Place::Hidden).page.click(&format!("hidden-{id}"));
        assert!((b.width("flyout") - own).abs() < 3.0, "{id}: {} {own}", b.width("flyout"));
        b.put(id, Place::Docked);
    }
    b.put("sample.log", Place::Hidden).page.click("hidden-sample.log");
    assert_eq!(b.width("flyout"), 300.0);
}

#[gpui::test]
fn a_file_opens_no_more_windows_than_may(cx: &mut TestAppContext) {
    let first = bench(cx);
    first.popped_out("sample.log");
    let mut saved = first.save();
    let away = saved["away"].as_array_mut().unwrap();
    let one = away.iter().find(|a| a["place"]["kind"] == "poppedOut").unwrap().to_string();
    let more = (0..20).map(|n| serde_json::from_str(&one.replace("sample.log", &format!("{COUNTER}#{n}"))).unwrap());
    away.extend(more);
    first.close();
    let again = open(&first.cx, Some(saved));
    assert_eq!(first.cx.windows().len(), 13);
    assert_eq!(again.place(&format!("{COUNTER}#19")), Place::Docked);
}

#[gpui::test]
fn a_panels_window_opens_where_it_was(cx: &mut TestAppContext) {
    let first = bench(cx);
    let out = first.popped_out("sample.log");
    // The second is the least: its title bar stands above the least panel.
    for size in [(700.0, 500.0), (240.0, 192.0)] {
        out.resize(size.0, size.1);
        let was = out.frame();
        let again = open(&first.cx, Some(first.save()));
        let window = again.window_of("sample.log").unwrap();
        assert_eq!(Page::new("again", window, &first.cx).frame(), was);
        again.close();
    }
}

#[gpui::test]
fn a_window_that_nobody_wants_any_more_closes(cx: &mut TestAppContext) {
    let b = bench(cx);
    b.act(|dock, window, cx| {
        dock.put(COUNTER, Place::PoppedOut, window, cx);
        dock.put(COUNTER, Place::Docked, window, cx);
    });
    assert_eq!(b.cx.windows(), [b.page.window()]);
    assert!(b.page.shows("clicks-0"));
}

/// The system can keep the end of a drag for itself, for example when another program comes to the front.
#[gpui::test]
fn a_drag_ends_when_nobody_heard_the_button(cx: &mut TestAppContext) {
    let b = bench(cx);
    b.put(COUNTER, Place::Floating);
    b.page.hold("title-sample.counter", 40.0, 40.0);
    let held = b.page.bounds("floating-sample.counter");
    b.page.point_at("title-sample.counter", 90.0, 90.0);
    b.page.point_at("title-sample.counter", 120.0, 120.0);
    assert_eq!(b.page.bounds("floating-sample.counter"), held);
}

#[gpui::test]
fn a_click_brings_a_floating_panel_to_the_front(cx: &mut TestAppContext) {
    let b = bench(cx);
    b.act(|dock, window, cx| dock.show(TWO, window, cx));
    b.put(COUNTER, Place::Floating).put(TWO, Place::Floating);
    b.page.drag(&format!("title-{TWO}"), 60.0, 60.0);
    let both = b.page.bounds(&format!("panel-{TWO}")).unwrap().origin + gpui::point(px(40.0), px(40.0));
    b.page.click_at(both);
    assert!(b.page.shows("clickstwo-1") && b.page.shows("clicks-0"));
    b.page.click("title-sample.counter").click_at(both);
    assert!(b.page.shows("clicks-1") && b.page.shows("clickstwo-1"));
}

/// In the window, and in the system's list of windows.
#[gpui::test]
fn a_panels_window_takes_the_new_title_of_its_panel(cx: &mut TestAppContext) {
    let b = bench(cx);
    b.act(|dock, window, cx| dock.show(TWO, window, cx));
    let out = b.popped_out(TWO);
    let title = || VisualTestContext::from_window(out.window(), &b.cx).window_title();
    assert_eq!(title().as_deref(), Some("two"));
    // The third click gives the counter another name.
    out.click("clickstwo-0").click("clickstwo-1").click("clickstwo-2");
    b.cx.run_until_parked();
    assert_eq!(title().as_deref(), Some("many"));
}

#[cfg(feature = "leak-detection")]
#[gpui::test]
fn nothing_is_left_after_20_rounds(cx: &mut TestAppContext) {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |cx| dock::start(kinds(), cx));
    gpui::test_support::leaks::assert_nothing_stays(&cx, 20, || {
        let bench = open(&cx, None);
        bench.popped_out(COUNTER);
        for to in [Place::Docked, Place::Floating, Place::Hidden, Place::PoppedOut] {
            bench.put(COUNTER, to);
        }
        bench.close();
        assert_eq!(cx.windows(), []);
    });
}
