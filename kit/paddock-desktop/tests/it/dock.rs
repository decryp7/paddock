//! The workbench's panels: where they go, that what is in them goes along, and what a saved arrangement gives back.

use gpui::component::IconName;
use gpui::test::TestWindowExt;
use gpui::test_support::{Page, news, start};
use gpui::theme::{Accent, Look};
use gpui::{
    AnyWindowHandle, App, AppContext, Context, FocusHandle, Focusable, Global, InteractiveElement, IntoElement, Modifiers, MouseButton,
    ParentElement, Render, Styled, Task, TestAppContext, VisualTestContext, WeakEntity, Window, WindowOptions, div, px,
};
use paddock_desktop::beside::beside;
use paddock_desktop::dock::{self, Area, Changed, Content, Dock, Kind, Place, Sizes, Start, Typed};
use paddock_desktop::menus::{self, Entry, Menu};
use paddock_desktop::{dialogs, notices, windows};
use serde_json::{Value, json};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

mod flight;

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

    /// Clicks are no text.
    fn typed(&self, _: &App) -> Typed {
        Typed::Nothing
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

impl Content for Text {
    fn typed(&self, _: &App) -> Typed {
        Typed::Nothing
    }
}

/// What the drafts of a test know: whether they can be saved, whether that takes [`A_WHILE`], and the names of those that were. With `waits`
/// the next one is saved on another thread, once the test sends something.
#[derive(Default)]
struct Disk {
    refuses: bool,
    slow: bool,
    waits: Option<Receiver<()>>,
    saved: Vec<String>,
}

impl Global for Disk {}

const A_WHILE: Duration = Duration::from_millis(100);

/// A text with something unsaved in it, until it is written or given up. Each click on it types an "x". A memo is in no file.
struct Draft {
    in_file: bool,
    /// How often it was saved: a state that is another one at each look, as in a panel that shows something live.
    looks: Cell<u32>,
    name: String,
    text: String,
    changed: bool,
    focus: FocusHandle,
}

impl Render for Draft {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let typed = cx.listener(|draft, _, _, cx| {
            draft.text.push('x');
            draft.changed = true;
            cx.notify();
        });
        let name = format!("text-{}-{}", self.name, self.text);
        div()
            .size_full()
            .track_focus(&self.focus)
            .on_mouse_down(MouseButton::Left, typed)
            .child(div().debug_selector(move || name).child("draft"))
    }
}

impl Focusable for Draft {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Content for Draft {
    fn save(&self, _: &App) -> Value {
        self.looks.set(self.looks.get() + 1);
        json!({ "looks": self.looks.get() })
    }

    fn typed(&self, _: &App) -> Typed {
        match (self.changed, self.in_file) {
            (false, _) => Typed::Nothing,
            (true, true) => Typed::Unsaved(self.text.clone()),
            (true, false) => Typed::OnlyHere(self.text.clone()),
        }
    }

    fn discard(&mut self, cx: &mut Context<Self>) {
        self.text.clear();
        self.changed = false;
        cx.notify();
    }

    fn write(&mut self, cx: &mut Context<Self>) -> Task<bool> {
        let (text, slow) = (self.text.clone(), cx.global::<Disk>().slow);
        let waits = cx.global_mut::<Disk>().waits.take();
        let written = waits.map(|waits| beside(cx, "saves", move || waits.recv().unwrap()));
        // As with a real file: not at once.
        cx.spawn(async move |draft, cx| {
            if let Some(written) = written {
                written.await.unwrap();
            }
            if slow {
                cx.background_executor().timer(A_WHILE).await;
            }
            let write = |draft: &mut Self, cx: &mut Context<Self>| {
                let disk = cx.global_mut::<Disk>();
                if disk.refuses {
                    return false;
                }
                disk.saved.push(draft.name.clone());
                // What was typed since isn't in the file.
                draft.changed = draft.text != text;
                true
            };
            draft.update(cx, write).unwrap()
        })
    }

    fn title(&self, _: &App) -> Option<gpui::SharedString> {
        Some(self.name.clone().into())
    }
}

const COUNTER: &str = "sample.counter";
const TWO: &str = "sample.counter#two";

const MEMO: &str = "sample.memo";
/// It says how much room it wants and needs.
const WIDE: &str = "sample.wide";

fn draft(id: &'static str, in_file: bool) -> Kind {
    Kind::new(id, "Draft", IconName::File, move |key, saved, _, cx| {
        let name = key.unwrap_or("none").to_owned();
        let draft = saved.typed.clone();
        cx.new(|cx| Draft {
            in_file,
            looks: Cell::default(),
            changed: draft.is_some() || in_file && !name.starts_with("clean"),
            text: draft.unwrap_or_default(),
            name,
            focus: cx.focus_handle(),
        })
    })
}

fn kinds() -> Vec<Kind> {
    let text = |id, title: &'static str| Kind::new(id, title, IconName::Info, |_, _, _, cx| cx.new(|cx| Text(cx.focus_handle())));
    vec![
        Kind::new(COUNTER, "Counter", IconName::Info, |key, saved, _, cx| {
            let (name, clicks) = (key.map(str::to_owned), saved.state["clicks"].as_u64().unwrap_or(0));
            cx.new(|cx| Counter {
                clicks,
                name,
                focus: cx.focus_handle(),
            })
        }),
        // One that begins with "clean" has nothing to lose.
        draft("sample.draft", true).document(),
        draft(MEMO, false),
        text("sample.files", "Files"),
        text("sample.log", "Log"),
        text("sample.hints", "Hints"),
        text(WIDE, "Wide").sizes(Sizes {
            wanted: Some((300.0, 200.0)),
            least: (180.0, 250.0),
        }),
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

fn started(cx: &TestAppContext) -> TestAppContext {
    start(cx, Look::new(Accent::GRAPHITE), |cx| {
        cx.set_global(Disk::default());
        dock::start(kinds(), cx);
    })
}

fn bench_with(cx: &TestAppContext, saved: Option<Value>) -> Bench {
    open(&started(cx), saved)
}

/// A second dock of the same program.
fn open(cx: &TestAppContext, saved: Option<Value>) -> Bench {
    open_with(cx, parts(), saved)
}

fn open_with(cx: &TestAppContext, parts: Vec<Start>, saved: Option<Value>) -> Bench {
    let cx = cx.clone();
    let name = format!("main-{}", cx.windows().len());
    let shown = name.clone();
    let dock = Rc::new(Cell::new(None));
    let made = dock.clone();
    drop(cx.update(|cx| {
        windows::show(shown, WindowOptions::default(), cx, move |window, cx| {
            let dock = cx.new(|cx| Dock::new(parts, saved.as_ref(), window, cx));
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

    fn show(&self, id: &str) -> &Self {
        self.act(|dock, window, cx| dock.show(id, window, cx));
        self
    }

    /// A click with the middle button. `Page` has none yet.
    fn click_middle(&self, name: &str) {
        let at = self.page.bounds(name).unwrap().center();
        let mut cx = VisualTestContext::from_window(self.page.window(), &self.cx);
        cx.simulate_mouse_down(at, MouseButton::Middle, Modifiers::default());
        cx.simulate_mouse_up(at, MouseButton::Middle, Modifiers::default());
        self.cx.run_until_parked();
    }

    /// The question that this window waits for.
    fn question(&self, over: AnyWindowHandle) -> Option<Page> {
        let dialog = self.cx.read(|cx| dialogs::blocking(over.window_id(), cx))?;
        Some(Page::new("question", dialog, &self.cx))
    }

    fn saved_drafts(&self) -> Vec<String> {
        self.cx.read(|cx| cx.global::<Disk>().saved.clone())
    }

    fn width(&self, name: &str) -> f32 {
        size_of(self, name).0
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
    for to in [Place::Hidden, Place::Docked, Place::Hidden, Place::Docked] {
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
    for way in ["dock-window", "vanish"] {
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
    first.put("sample.files", Place::Hidden);
    let saved = first.save();
    // As it is after it was a file.
    let saved: Value = serde_json::from_str(&saved.to_string()).unwrap();
    first.close();
    let again = open(&first.cx, Some(saved.clone()));
    assert_eq!(again.place("sample.files"), Place::Hidden);
    assert!(again.page.shows("clicks-1"));
    assert_eq!(again.place("sample.hints"), Place::Hidden);
    assert_eq!(again.save(), saved);
}

/// A panel that the program no longer has, in the dock, behind its icon, and closed: it goes, and everything else stays.
#[gpui::test]
fn a_layout_with_a_missing_panel_opens(cx: &mut TestAppContext) {
    let first = bench(cx);
    first.page.click("clicks-0");
    first.act(|dock, window, cx| dock.show(TWO, window, cx));
    first.put(TWO, Place::Closed).put("sample.log", Place::Hidden);
    let text = first.save().to_string();
    let text = text.replace("sample.files", "old.docked").replace("sample.log", "old.hidden");
    let saved: Value = serde_json::from_str(&text.replace(TWO, "old.closed#two")).unwrap();
    assert!(saved.to_string().contains("old.closed#two"));
    let again = open(&first.cx, Some(saved));
    for id in ["old.docked", "old.hidden", "old.closed#two"] {
        assert_eq!(again.place(id), Place::Closed, "{id}");
        // Nobody can open it either.
        again.act(|dock, window, cx| dock.show(id, window, cx));
        assert_eq!(again.place(id), Place::Closed, "{id}");
    }
    assert!(again.page.shows("clicks-1"));
    assert_eq!(again.place("sample.hints"), Place::Hidden);
    assert!(again.width("panel-sample.counter") > 1000.0, "the empty part gives its room away");
    assert!(!again.save().to_string().contains("\"id\":\"old."));
}

/// One kind, many panels: each has its own key, its own place and its own state, closed and after a new start too.
#[gpui::test]
fn two_panels_of_one_kind_have_nothing_in_common(cx: &mut TestAppContext) {
    let first = bench(cx);
    first.act(|dock, window, cx| dock.show(TWO, window, cx));
    first.page.click("clickstwo-0");
    first.put(TWO, Place::PoppedOut).put(TWO, Place::Hidden);
    assert!(first.page.shows("clicks-0"));
    assert_eq!([first.place(COUNTER), first.place(TWO)], [Place::Docked, Place::Hidden]);
    let again = open(&first.cx, Some(first.save()));
    assert_eq!([again.place(COUNTER), again.place(TWO)], [Place::Docked, Place::Hidden]);
    again.page.click("hidden-sample.counter#two");
    assert!(again.page.shows("clickstwo-1") && again.page.shows("clicks-0"));
    again.put(TWO, Place::Closed);
    assert_eq!([again.place(COUNTER), again.place(TWO)], [Place::Docked, Place::Closed]);
}

/// Each way a panel can have closed, and whether the program ended in between.
#[gpui::test]
fn a_closed_panel_opens_where_it_last_was(cx: &mut TestAppContext) {
    let mut b = bench(cx);
    for id in [COUNTER, "sample.files", "sample.log", "sample.hints"] {
        for place in [Place::Docked, Place::Hidden, Place::PoppedOut] {
            for restart in [false, true] {
                b.put(id, place);
                let before = b.page.bounds(&format!("panel-{id}"));
                b.put(id, Place::Closed);
                assert_eq!(b.place(id), Place::Closed);
                if restart {
                    let saved = b.save();
                    b.close();
                    b = open(&b.cx, Some(saved));
                }
                b.act(|dock, window, cx| dock.show(id, window, cx));
                assert_eq!(b.place(id), place, "{id}, restart: {restart}");
                if place == Place::Docked {
                    assert_eq!(b.page.bounds(&format!("panel-{id}")), before, "{id}, restart: {restart}");
                }
            }
        }
        b.put(id, Place::Docked);
    }
}

/// One that was never open: where the first arrangement has it.
#[gpui::test]
fn a_panel_of_the_first_arrangement_opens_in_its_part(cx: &mut TestAppContext) {
    let b = bench(cx);
    let before = b.page.bounds("panel-sample.files").unwrap();
    b.put("sample.files", Place::Closed);
    let mut saved = b.save();
    saved["closed"] = json!([]);
    let again = open(&b.cx, Some(saved));
    assert_eq!(again.place("sample.files"), Place::Closed);
    again.act(|dock, window, cx| dock.show("sample.files", window, cx));
    assert_eq!(again.page.bounds("panel-sample.files"), Some(before));
}

const ONE: &str = "sample.draft#one";
const OTHER: &str = "sample.draft#other";

/// A way to close, as the person goes it. It gives the window that the question stands over.
type Way = fn(&Bench) -> AnyWindowHandle;

/// Every way in which [`ONE`] and maybe more panels close, whether [`OTHER`] goes too, and whether the main window does.
fn ways() -> [(&'static str, Way, bool, bool); 9] {
    [
        (
            "its menu",
            |b| {
                b.show(ONE).page.click("menu-sample.draft#one").press("up up up enter");
                b.page.window()
            },
            false,
            false,
        ),
        (
            "a middle click on its tab",
            |b| {
                b.click_middle("tab-sample.draft#one");
                b.page.window()
            },
            false,
            false,
        ),
        (
            "the keys of the program",
            |b| {
                b.show(ONE).act(|dock, window, cx| assert!(dock.close_current(window, cx)));
                b.page.window()
            },
            false,
            false,
        ),
        (
            "all documents",
            |b| {
                b.popped_out(OTHER);
                b.show(ONE).page.click("menu-sample.draft#one").press("up enter");
                b.page.window()
            },
            true,
            false,
        ),
        (
            "both at once",
            |b| {
                b.act(|dock, window, cx| dock.close(&[ONE.into(), OTHER.into()], window, cx));
                b.page.window()
            },
            true,
            false,
        ),
        (
            "the X of its own window",
            |b| {
                let out = b.popped_out(ONE);
                assert!(!out.click_close());
                out.window()
            },
            false,
            false,
        ),
        (
            "the first arrangement",
            |b| {
                b.act(|dock, window, cx| dock.reset(window, cx));
                b.page.window()
            },
            true,
            false,
        ),
        (
            "the X of the main window",
            |b| {
                b.popped_out(OTHER);
                assert!(!b.page.click_close());
                b.page.window()
            },
            true,
            true,
        ),
        (
            "the end of the program",
            |b| {
                b.popped_out(OTHER);
                // `end` and not `quit`: a program in memory can't go.
                let main = b.page.window();
                b.cx.clone()
                    .update(|cx| windows::end(cx, move |cx| windows::close_window(main, cx)));
                b.cx.run_until_parked();
                b.page.window()
            },
            true,
            true,
        ),
    ]
}

/// Every way, and every answer: one question, and with "no" nothing has changed.
#[gpui::test]
fn every_way_to_close_asks_once_for_what_is_unsaved(cx: &mut TestAppContext) {
    let start = bench(cx);
    for (name, way, both, whole) in ways() {
        for (answer, refuses, closes) in [
            ("escape", false, false),
            ("save-panels", false, true),
            ("save-panels", true, false),
            ("discard-panels", false, true),
        ] {
            let case = format!("{name}, {answer}, the disk refuses: {refuses}");
            start.cx.clone().update(|cx| {
                cx.set_global(Disk {
                    refuses,
                    ..Disk::default()
                })
            });
            let b = open(&start.cx, None);
            b.show(ONE).show(OTHER).show("sample.draft#clean");
            let over = way(&b);
            let places = || [ONE, OTHER, COUNTER].map(|id| b.place(id));
            let before = places();
            assert!(
                before.iter().all(|place| *place != Place::Closed),
                "{case}: closed before the answer"
            );
            let question = b.question(over).unwrap_or_else(|| panic!("{case}: no question"));
            match answer {
                "escape" => drop(question.press("escape")),
                button => drop(question.click(button)),
            }
            b.cx.run_until_parked();
            let windows = b.cx.windows();
            assert!(!windows.contains(&question.window()), "{case}: the question stays");
            if closes && whole {
                assert!(!windows.contains(&b.page.window()), "{case}: the main window stays");
            } else {
                assert!(b.question(b.page.window()).is_none(), "{case}: a second question");
                let after = places();
                let gone = |id: &str| closes && (id == ONE || both);
                assert_eq!(after[0] == Place::Closed, gone(ONE), "{case}");
                assert_eq!(after[1] == Place::Closed, gone(OTHER), "{case}");
                if !closes {
                    assert_eq!(after, before, "{case}: something moved");
                }
            }
            let written: &[&str] = match (answer, refuses, both) {
                ("save-panels", false, true) => &["one", "other"],
                ("save-panels", false, false) => &["one"],
                _ => &[],
            };
            let mut saved = b.saved_drafts();
            saved.sort();
            assert_eq!(saved, written, "{case}");
            // Without the question this time, for the next round.
            for window in b.cx.windows().into_iter().filter(|w| *w != start.page.window()) {
                b.cx.clone().update(|cx| windows::close_window(window, cx));
            }
            b.cx.run_until_parked();
        }
    }
}

const CLEAN: &str = "sample.draft#clean";

/// A document that had nothing unsaved when the person was asked about another one. It stands in a window of its own, and the person types in
/// it before the answer. It is asked about too, and with "no" everything is as it was, also what the person wanted to discard at first.
#[gpui::test]
fn what_is_typed_during_the_question_is_asked_about_too(cx: &mut TestAppContext) {
    let start = bench(cx);
    for name in [
        "all documents",
        "the first arrangement",
        "the X of the main window",
        "the end of the program",
    ] {
        let b = open(&start.cx, None);
        b.show(ONE).page.click("text-one-");
        let out = b.show(CLEAN).popped_out(CLEAN);
        let main = b.page.window();
        let go = || match name {
            "all documents" => b.act(|dock, window, cx| dock.close(&[ONE.into(), CLEAN.into()], window, cx)),
            "the first arrangement" => b.act(|dock, window, cx| dock.reset(window, cx)),
            "the X of the main window" => assert!(!b.page.click_close(), "{name}"),
            _ => {
                b.cx.clone()
                    .update(|cx| windows::end(cx, move |cx| windows::close_window(main, cx)));
                b.cx.run_until_parked();
            }
        };
        go();
        let first = b.question(main).unwrap_or_else(|| panic!("{name}: no question"));
        out.click("text-clean-");
        first.click("discard-panels");
        b.cx.run_until_parked();
        let second = b.question(main).unwrap_or_else(|| panic!("{name}: what was typed is lost"));
        second.press("escape");
        b.cx.run_until_parked();
        assert_eq!([ONE, CLEAN].map(|id| b.place(id)), [Place::Docked, Place::PoppedOut], "{name}");
        assert!(out.shows("text-clean-x") && b.page.shows("text-one-x"), "{name}: a text went");
        go();
        b.question(main)
            .unwrap_or_else(|| panic!("{name}: no question the next time"))
            .click("discard-panels");
        b.cx.run_until_parked();
        let windows = b.cx.windows();
        assert!(!windows.contains(&out.window()), "{name}");
        if windows.contains(&main) {
            assert!(b.question(main).is_none(), "{name}");
            assert_eq!([ONE, CLEAN].map(|id| b.place(id)), [Place::Closed; 2], "{name}");
            b.close();
        } else {
            assert!(name.starts_with("the X") || name.starts_with("the end"), "{name}");
        }
    }
}

/// Saving takes a while, and nothing keeps the person from typing meanwhile.
#[gpui::test]
fn what_is_typed_while_it_is_saved_is_asked_about_too(cx: &mut TestAppContext) {
    let b = bench(cx);
    b.cx.clone().update(|cx| cx.global_mut::<Disk>().slow = true);
    b.show(ONE).put(ONE, Place::Closed);
    let main = b.page.window();
    b.question(main).expect("it is unsaved").click("save-panels");
    b.cx.run_until_parked();
    assert!(b.question(main).is_none() && b.saved_drafts().is_empty(), "it is being saved");
    b.page.click("text-one-");
    b.cx.executor().advance_clock(A_WHILE);
    b.cx.run_until_parked();
    assert_eq!((b.saved_drafts().len(), b.place(ONE)), (1, Place::Docked));
    b.question(main).expect("what was typed since is unsaved").click("save-panels");
    b.cx.run_until_parked();
    b.cx.executor().advance_clock(A_WHILE);
    b.cx.run_until_parked();
    assert_eq!((b.saved_drafts().len(), b.place(ONE)), (2, Place::Closed));
}

/// Nobody was asked about it.
#[gpui::test]
fn a_panel_that_opens_during_the_question_stays(cx: &mut TestAppContext) {
    let b = bench(cx);
    b.show(ONE).act(|dock, window, cx| dock.reset(window, cx));
    let question = b.question(b.page.window()).expect("it is unsaved");
    b.show(OTHER);
    question.click("discard-panels");
    b.cx.run_until_parked();
    assert_eq!(
        [ONE, OTHER, COUNTER].map(|id| b.place(id)),
        [Place::Closed, Place::Docked, Place::Docked]
    );
    assert!(b.question(b.page.window()).is_none());
}

/// It closed by itself or with "reset", and the program ended in between or not.
#[gpui::test]
fn a_closed_panel_opens_with_what_was_in_it(cx: &mut TestAppContext) {
    let start = bench(cx);
    for resets in [false, true] {
        for restart in [false, true] {
            let case = format!("reset: {resets}, restart: {restart}");
            let mut b = open(&start.cx, None);
            b.show(TWO).page.click("clickstwo-0");
            if resets {
                b.act(|dock, window, cx| dock.reset(window, cx));
            } else {
                b.put(TWO, Place::Closed);
            }
            assert_eq!(b.place(TWO), Place::Closed, "{case}");
            if restart {
                let saved = b.save();
                b.close();
                b = open(&b.cx, Some(saved));
            }
            b.show(TWO);
            assert!(b.page.shows("clickstwo-1"), "{case}");
            b.close();
        }
    }
    // One of the first arrangement, which comes back with "reset".
    start.page.click("clicks-0");
    start.put(COUNTER, Place::Closed).act(|dock, window, cx| dock.reset(window, cx));
    assert!(start.page.shows("clicks-1"));
}

/// A log-off and a crash ask nobody. What the person gave up is really gone.
#[gpui::test]
fn a_draft_is_saved_until_it_is_given_up(cx: &mut TestAppContext) {
    let b = bench(cx);
    b.show(ONE).page.click("text-one-");
    let again = open(&b.cx, Some(b.save()));
    again.show(ONE);
    assert!(again.page.shows("text-one-x"));
    again.put(ONE, Place::Closed);
    again
        .question(again.page.window())
        .expect("a draft is unsaved")
        .click("discard-panels");
    again.cx.run_until_parked();
    assert_eq!(again.place(ONE), Place::Closed);
    again.show(ONE);
    assert!(again.page.shows("text-one-"));
}

/// What the person says is about the text that they saw. What they type in the same panel before they answer is asked about too.
#[gpui::test]
fn only_what_was_asked_about_is_discarded(cx: &mut TestAppContext) {
    let b = bench(cx);
    let main = b.page.window();
    let out = b.show(ONE).show(OTHER).popped_out(ONE);
    b.act(|dock, window, cx| dock.close(&[ONE.into(), OTHER.into()], window, cx));
    let question = b.question(main).expect("they are unsaved");
    out.click("text-one-");
    question.click("discard-panels");
    b.cx.run_until_parked();
    assert!(out.shows("text-one-x"), "it went without a question");
    b.question(main).expect("what was typed since is unsaved").click("discard-panels");
    b.cx.run_until_parked();
    assert_eq!([ONE, OTHER].map(|id| b.place(id)), [Place::Closed; 2]);
    b.show(ONE);
    assert!(b.cx.windows().iter().all(|w| !Page::new("text", *w, &b.cx).shows("text-one-x")));
}

/// It closes without a question. Then so many documents close that the dock forgets where the first ones were, and the program starts
/// again.
#[gpui::test]
fn text_of_its_own_outlives_the_limit_of_closed_panels(cx: &mut TestAppContext) {
    let b = bench(cx);
    b.show(MEMO).page.click("text-none-");
    b.put(MEMO, Place::Closed);
    assert_eq!((b.place(MEMO), b.question(b.page.window()).is_none()), (Place::Closed, true));
    for n in 0..65 {
        let one = format!("sample.draft#clean{n}");
        b.show(&one).put(&one, Place::Closed);
    }
    let saved = b.save();
    let closed = saved["closed"].as_array().unwrap();
    assert!(closed.len() == 64 && closed.iter().all(|one| one["id"] != MEMO), "the limit holds");
    let again = open(&b.cx, Some(saved));
    for b in [&b, &again] {
        b.show(MEMO);
        assert!(b.page.shows("text-none-x"));
        // It is in the panel again and nowhere else.
        assert!(b.save().get("drafts").is_none());
    }
}

/// Half a mebibyte of text is there already. The person is asked before the next one closes, and "no" leaves it open.
#[gpui::test]
fn text_without_room_is_asked_about(cx: &mut TestAppContext) {
    let first = bench(cx);
    let mut saved = first.save();
    saved["drafts"] = json!({ "sample.memo#long": "x".repeat(512 * 1024) });
    let b = open(&first.cx, Some(saved));
    let main = b.page.window();
    b.show(MEMO).page.click("text-none-");
    for answer in ["escape", "discard-panels"] {
        b.put(MEMO, Place::Closed);
        let question = b.question(main).expect("there is no room for it");
        assert!(!question.shows("save-panels"));
        match answer {
            "escape" => drop(question.press("escape")),
            button => drop(question.click(button)),
        }
        b.cx.run_until_parked();
        let stays = answer == "escape";
        assert_eq!(
            (b.place(MEMO) != Place::Closed, b.page.shows("text-none-x")),
            (stays, stays),
            "{answer}"
        );
    }
    assert_eq!(b.save()["drafts"].as_object().unwrap().len(), 1);
    b.show(MEMO);
    assert!(b.page.shows("text-none-"));
}

/// A program without the panel keeps its text for one that has it.
#[gpui::test]
fn text_of_a_foreign_panel_is_there_when_the_program_has_it_again(cx: &mut TestAppContext) {
    let first = bench(cx);
    first.show(MEMO).page.click("text-none-");
    let renamed = |b: &Bench, from: &str, to: &str| -> Value { serde_json::from_str(&b.save().to_string().replace(from, to)).unwrap() };
    let without = open(&first.cx, Some(renamed(&first, MEMO, "old.memo")));
    assert_eq!(without.place(MEMO), Place::Closed);
    let again = open(&first.cx, Some(renamed(&without, "old.memo", MEMO)));
    again.show(MEMO);
    assert!(again.page.shows("text-none-x"));
}

#[gpui::test]
fn a_panel_that_cant_be_saved_comes_to_the_front(cx: &mut TestAppContext) {
    let b = bench(cx);
    b.cx.clone().update(|cx| cx.global_mut::<Disk>().refuses = true);
    b.show(ONE).show(CLEAN);
    assert!(!b.page.shows("text-one-"));
    b.put(ONE, Place::Closed);
    b.question(b.page.window()).expect("it is unsaved").click("save-panels");
    b.cx.run_until_parked();
    assert!(b.page.shows("text-one-"));
}

/// The command comes from the window of the panel, and the dock is in another one.
#[gpui::test]
fn the_keys_close_a_panel_in_its_own_window(cx: &mut TestAppContext) {
    let b = bench(cx);
    let out = b.popped_out("sample.files");
    out.click("panel-sample.files");
    let closes = b.cx.clone().update_window(out.window(), |_, window, cx| {
        b.dock.update(cx, |dock, cx| dock.close_current(window, cx))
    });
    assert!(closes.unwrap().unwrap());
    b.cx.run_until_parked();
    assert_eq!(b.place("sample.files"), Place::Closed);
    assert!(!b.cx.windows().contains(&out.window()));
}

/// The one used last comes to the front only in the window whose panel closes. In another one it would take away what stands there.
#[gpui::test]
fn closing_a_panel_in_its_own_window_leaves_the_tabs_alone(cx: &mut TestAppContext) {
    let b = bench(cx);
    let [used, shown] = ["one", "two"].map(|key| format!("sample.draft#clean-{key}"));
    let out = b.popped_out("sample.files");
    b.act(|_, window, _| window.activate_window());
    b.show(&used);
    // Shown while the person is in the other window, so nobody has used it.
    b.cx.clone()
        .update_window(out.window(), |_, window, _| window.activate_window())
        .unwrap();
    b.cx.run_until_parked();
    b.show(&shown);
    let in_front = || (b.page.shows(&format!("panel-{used}")), b.page.shows(&format!("panel-{shown}")));
    assert_eq!(in_front(), (false, true));
    out.click("panel-sample.files");
    let closes = b.cx.clone().update_window(out.window(), |_, window, cx| {
        b.dock.update(cx, |dock, cx| dock.close_current(window, cx))
    });
    assert!(closes.unwrap().unwrap());
    b.cx.run_until_parked();
    assert_eq!(b.place("sample.files"), Place::Closed);
    assert_eq!(in_front(), (false, true), "another tab came to the front");
}

#[gpui::test]
fn nobody_is_asked_when_nothing_is_unsaved(cx: &mut TestAppContext) {
    let b = bench(cx);
    b.show("sample.draft#clean").put("sample.draft#clean", Place::Closed);
    assert_eq!(b.place("sample.draft#clean"), Place::Closed);
    b.show(ONE).put(ONE, Place::PoppedOut).put(ONE, Place::Docked);
    assert!(b.question(b.page.window()).is_none(), "it only moved");
    // A tool stays at a middle click.
    b.show(TWO).click_middle(&format!("tab-{TWO}"));
    assert_eq!(b.place(TWO), Place::Docked);
    let out = b.popped_out("sample.files");
    // As its X. The one of a window in memory can't be used: the window goes in that very step, and GPUI's test looks at it once more.
    b.cx.clone().update(|cx| windows::ask_to_close(out.window(), cx));
    b.cx.run_until_parked();
    assert_eq!(b.place("sample.files"), Place::Closed);
    assert!(!b.cx.windows().contains(&out.window()));
}

/// Not by its menu, not by the program, and not by a file.
#[gpui::test]
fn a_document_never_hides(cx: &mut TestAppContext) {
    let b = bench(cx);
    b.show(ONE).put(ONE, Place::Hidden);
    assert_eq!(b.place(ONE), Place::Docked);
    // The first entry, a line, and "Close": a tool has "Hide" in between.
    b.page.click("menu-sample.draft#one").press("down down enter").press("escape");
    let question = b.question(b.page.window()).expect("the second entry closes");
    question.press("escape");
    b.put("sample.log", Place::Hidden);
    let saved = b.save().to_string().replace("sample.log", OTHER);
    let again = open(&b.cx, Some(serde_json::from_str(&saved).unwrap()));
    assert_eq!(again.place(OTHER), Place::Docked);
}

#[gpui::test]
fn the_others_close_and_this_one_stays(cx: &mut TestAppContext) {
    let b = bench(cx);
    let clean = ["one", "two", "three"].map(|key| format!("sample.draft#clean-{key}"));
    for id in &clean {
        b.show(id);
    }
    // One of them stands in a window of its own.
    let out = b.popped_out(&clean[0]);
    b.page.click(&format!("menu-{}", clean[2])).press("up up enter");
    let places = || clean.each_ref().map(|id| b.place(id));
    assert_eq!(places(), [Place::Closed, Place::Closed, Place::Docked]);
    assert!(!b.cx.windows().contains(&out.window()));
    assert_eq!(b.place(COUNTER), Place::Docked, "a tool stays");
    // The program's command closes the one with the keyboard, and then there is none.
    b.show(&clean[2]).act(|dock, window, cx| assert!(dock.close_current(window, cx)));
    assert_eq!(places()[2], Place::Closed);
}

/// Not its neighbour in the tabs, which GPUI Kit would take.
#[gpui::test]
fn the_panel_used_before_gets_the_keyboard(cx: &mut TestAppContext) {
    let b = bench(cx);
    // GPUI tells of the keyboard only in the window in front.
    b.act(|_, window, _| window.activate_window());
    let [one, two, three] = ["one", "two", "three"].map(|key| format!("sample.draft#clean-{key}"));
    for id in ["sample.log", &one, &two, &three, "sample.log", &two] {
        b.show(id);
    }
    b.page.click(&format!("menu-{two}")).press("up up up enter");
    assert_eq!(b.place(&two), Place::Closed);
    // `close_current` closes the one that has the keyboard.
    for next in ["sample.log", &three, &one] {
        b.act(|dock, window, cx| assert!(dock.close_current(window, cx), "no panel has the keyboard before {next}"));
        assert_eq!(b.place(next), Place::Closed, "another panel had the keyboard");
    }
}

/// The file is written on another thread. Until that has ended the window stands there, and then it closes by itself.
#[gpui::test]
fn a_window_closes_when_what_is_in_it_is_saved(cx: &mut TestAppContext) {
    let b = bench(cx);
    let (saves, waits) = channel();
    b.cx.executor().allow_parking();
    b.cx.clone().update(|cx| {
        cx.set_global(news::Gate::default());
        cx.global_mut::<Disk>().waits = Some(waits);
    });
    b.show(ONE);
    let main = b.page.window();
    b.cx.clone().update(|cx| windows::ask_to_close(main, cx));
    b.cx.run_until_parked();
    b.question(main).expect("it is unsaved").click("save-panels");
    b.cx.run_until_parked();
    assert!(b.question(main).is_none() && b.saved_drafts().is_empty(), "it is being saved");
    assert!(b.cx.windows().contains(&main), "the window went before it was saved");
    saves.send(()).unwrap();
    news::rests(&b.cx);
    assert_eq!(b.saved_drafts(), ["one"]);
    assert!(!b.cx.windows().contains(&main));
}

/// Of two things, how far the second begins after the first ends.
fn gap(page: &Page, first: &str, second: &str) -> (f32, f32) {
    let [first, second] = [first, second].map(|name| page.bounds(name).unwrap_or_else(|| panic!("the page has no {name}")));
    ((second.left() - first.right()).into(), (second.top() - first.bottom()).into())
}

#[gpui::test]
fn a_tool_has_its_title_above_and_the_tabs_of_several_below(cx: &mut TestAppContext) {
    let b = bench(cx);
    let (title, title_two, tab, tab_two) = (
        "title-sample.counter",
        "title-sample.counter#two",
        "tab-sample.counter",
        "tab-sample.counter#two",
    );
    assert_eq!(gap(&b.page, title, "panel-sample.counter").1, 0.0);
    let sides = |name| b.page.bounds(name).map(|at| (at.left(), at.right())).unwrap();
    assert_eq!(sides(title), sides("panel-sample.counter"), "over the whole width");
    assert!(!b.page.shows("tabs-below"), "one tool has no tab");
    b.show(TWO);
    assert!(b.page.shows(title_two) && !b.page.shows(title), "the title of the one in front");
    assert_eq!(gap(&b.page, "panel-sample.counter#two", "tabs-below").1, 0.0);
    assert!(gap(&b.page, tab, tab_two).0 >= 0.0);
    b.page.click(tab);
    assert!(b.page.shows(title) && b.page.shows("panel-sample.counter"));
    assert_eq!(b.page.cut_off(), Vec::<String>::new());
    // With a document among them they are documents: their tabs stand above.
    b.show(CLEAN);
    assert!(!b.page.shows("tabs-below") && !b.page.shows(title));
    assert!(gap(&b.page, tab, &format!("panel-{CLEAN}")).1 >= 0.0);
}

/// GPUI Kit draws those of a document, in the row of its tabs, and the kit those of a tool.
#[gpui::test]
fn the_buttons_of_a_tool_are_as_big_as_those_of_a_document(cx: &mut TestAppContext) {
    let b = bench(cx);
    b.show(CLEAN);
    let size = |name| b.page.whole(name).size;
    for own in ["larger-sample.log", "menu-sample.log"] {
        assert_eq!(size(own), size("dock-tab-bar-zoom-control"), "{own}");
    }
    // One that slides in has such a title too.
    b.put("sample.log", Place::Hidden).show("sample.log");
    for own in ["dock-sample.log", "pop-out-sample.log"] {
        assert_eq!(size(own), size("dock-tab-bar-zoom-control"), "{own}");
    }
}

/// A line stands between two parts, and nothing else.
#[gpui::test]
fn there_is_no_gap_between_the_parts(cx: &mut TestAppContext) {
    let b = bench(cx);
    b.show(CLEAN);
    let (beside, _) = gap(&b.page, "panel-sample.files", &format!("panel-{CLEAN}"));
    let (_, below) = gap(&b.page, &format!("panel-{CLEAN}"), "title-sample.log");
    assert!((0.0..=1.0).contains(&beside) && (0.0..=1.0).contains(&below), "{beside} {below}");
}

#[gpui::test]
fn a_title_that_is_too_long_ends_before_its_buttons(cx: &mut TestAppContext) {
    let b = bench(cx);
    let long = format!("{COUNTER}#{}", "long-name-".repeat(30));
    b.put(COUNTER, Place::Closed).show(&long);
    let (apart, _) = gap(&b.page, &format!("name-{long}"), &format!("menu-{long}"));
    assert!((0.0..8.0).contains(&apart), "{apart}");
    b.page.resize(700.0, 500.0);
    assert_eq!(b.page.cut_off(), Vec::<String>::new());
    b.page.point_at(&format!("name-{long}"), 0.0, 0.0);
    b.cx.executor().advance_clock(Duration::from_secs(1));
    b.cx.run_until_parked();
    assert!(b.page.shows("whole-text"), "the whole title stands beside the pointer");
}

#[gpui::test]
fn the_buttons_in_a_title_close_a_side_and_enlarge_a_panel(cx: &mut TestAppContext) {
    let b = bench(cx);
    for (button, panel) in [("fold-left", "panel-sample.files"), ("fold-bottom", "panel-sample.log")] {
        b.page.click(button);
        assert!(!b.page.shows(panel), "{button}");
        // A closed side at the bottom is GPUI Kit's strip, with its own button.
        let again = if button == "fold-bottom" { "dock-toggle-Bottom" } else { button };
        b.page.click(again);
        assert!(b.page.shows(panel), "{button}");
    }
    assert!(!b.page.shows("fold-right"), "there is nothing at the right side");
    b.page.click("larger-sample.log");
    assert!(b.page.shows("panel-sample.log") && !b.page.shows("panel-sample.counter"));
    b.page.click("smaller-sample.log");
    assert!(b.page.shows("panel-sample.counter"));
}

/// A title takes what is dropped on it, and so do the tabs below. There the order changes too.
#[gpui::test]
fn a_panel_is_dragged_by_its_title_and_by_its_tab(cx: &mut TestAppContext) {
    let b = bench(cx);
    let drags = |what: &str, to: &str| {
        let [from, to] = [what, to].map(|name| b.page.bounds(name).unwrap().center());
        b.page.drag(what, (to.x - from.x).into(), (to.y - from.y).into());
    };
    b.show(TWO);
    drags("tab-sample.counter#two", "title-sample.files");
    assert!(
        b.page.shows("title-sample.counter") && b.page.shows("title-sample.counter#two"),
        "the one left behind is there too"
    );
    let after = |one: &str, other: &str| gap(&b.page, one, other).0 >= 0.0;
    assert!(after("tab-sample.files", "tab-sample.counter#two"), "it comes last");
    drags("tab-sample.counter#two", "tab-sample.files");
    assert!(
        after("tab-sample.counter#two", "tab-sample.files"),
        "it takes the place of the other"
    );
}

/// The part at the edge goes with its last panel, and another panel comes back to it. The middle keeps its last one.
#[gpui::test]
fn the_last_tool_of_an_edge_is_dragged_away_and_that_of_the_middle_is_not(cx: &mut TestAppContext) {
    let b = bench(cx);
    let drags = |what: &str, to: &str| {
        let [from, to] = [what, to].map(|name| b.page.bounds(name).unwrap().center());
        b.page.drag(what, (to.x - from.x).into(), (to.y - from.y).into());
    };
    let wide = |name: &str| b.width(name);
    let before = wide("panel-sample.counter");
    drags("title-sample.counter", "title-sample.files");
    assert!(!b.page.shows("tabs-below"), "the middle has its panel still");
    b.page.click("larger-sample.files");
    b.page.drag("title-sample.files", 200.0, 100.0);
    b.page.click("smaller-sample.files");
    assert!(b.page.shows("title-sample.counter") && !b.page.shows("tabs-below"));
    drags("title-sample.files", "title-sample.counter");
    assert!(b.page.shows("tab-sample.files") && b.page.shows("tab-sample.counter"));
    assert!(wide("tabs-below") > before + 200.0, "the left part is gone");
    assert!(!b.page.shows("fold-left"));
    // What is stored has no empty part either.
    let again = open(&b.cx, Some(b.save()));
    assert!(again.page.shows("tab-sample.files") && !again.page.shows("fold-left"));
    // Its old place is known: hidden and shown again it is where it was dragged to.
    b.put("sample.files", Place::Hidden).put("sample.files", Place::Docked);
    assert_eq!(b.place("sample.files"), Place::Docked);
}

/// A title may be as long as a path.
#[gpui::test]
fn a_long_title_leaves_room_for_the_other_tabs(cx: &mut TestAppContext) {
    let b = bench(cx);
    let long = format!("sample.draft#clean-{}", "long-name-".repeat(20));
    b.show(&long);
    assert!(b.width(&format!("tab-{long}")) <= 200.0);
    assert!(b.width(&format!("tab-{COUNTER}")) > 20.0);
}

/// The numbers of xorshift: the same ones in every run.
struct Numbers(u64);

impl Numbers {
    fn below(&mut self, most: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % most as u64) as usize
    }
}

/// The ids of the panels in this part of a saved dock. A group or a split without one is a fault.
fn ids_in(part: &Value, found: &mut Vec<String>) {
    if let Some(id) = part.pointer("/info/panel/id") {
        return found.push(id.as_str().unwrap().to_owned());
    }
    let children = part["children"].as_array().unwrap();
    assert!(!children.is_empty(), "an empty group: {part}");
    children.iter().for_each(|child| ids_in(child, found));
}

/// Every open panel stands exactly once, and no group is empty.
fn assert_rule(b: &Bench, ids: &[&str], after: &str) {
    let saved = b.save();
    let mut found = Vec::new();
    let center = &saved["dock"]["center"];
    // The middle is there also without a panel.
    if center.to_string().contains("\"id\":") {
        ids_in(center, &mut found);
    }
    for edge in ["left_dock", "right_dock", "bottom_dock"] {
        if !saved["dock"][edge].is_null() {
            ids_in(&saved["dock"][edge]["panel"], &mut found);
        }
    }
    let of = |list: &Value, id: &str| -> Vec<String> {
        let list = list.as_array().unwrap().iter();
        list.map(|one| one.pointer(id).unwrap().as_str().unwrap().to_owned()).collect()
    };
    found.extend(of(&saved["hidden"], "/panel/id"));
    for window in saved["windows"].as_array().unwrap() {
        ids_in(&window["dock"]["center"], &mut found);
    }
    let closed = of(&saved["closed"], "/id");
    for id in ids {
        let times = found.iter().filter(|f| f == id).count();
        let is_open = b.place(id) != Place::Closed;
        assert_eq!(times, usize::from(is_open), "{id} after {after}");
        assert!(!is_open || !closed.iter().any(|c| c == id), "{id} is open and closed after {after}");
    }
    assert_eq!(found.iter().filter(|f| !ids.contains(&f.as_str())).count(), 0, "{found:?}");
}

#[gpui::test]
fn after_every_change_each_panel_stands_once(cx: &mut TestAppContext) {
    let clean = "sample.draft#clean-one";
    let ids = [
        COUNTER,
        TWO,
        "sample.counter#three",
        "sample.files",
        "sample.log",
        "sample.hints",
        clean,
    ];
    let places = [Place::Docked, Place::Hidden, Place::PoppedOut, Place::Closed];
    let mut numbers = Numbers(0x2027_0101);
    let mut b = bench(cx);
    let mut done = String::new();
    let mut others = vec![b.save()];
    for n in 0..300 {
        let id = ids[numbers.below(ids.len())];
        let what = match numbers.below(22) {
            20 => {
                others.push(b.save());
                "remember".to_owned()
            }
            21 => {
                let other = numbers.below(others.len());
                b.act(|dock, window, cx| dock.rearrange(parts(), Some(&others[other]), window, cx));
                format!("arrangement {other}")
            }
            0 => {
                b.act(|dock, window, cx| dock.reset(window, cx));
                "reset".to_owned()
            }
            1 => {
                let saved = b.save();
                b.close();
                b = open(&b.cx, Some(saved));
                "a new start".to_owned()
            }
            2..8 => {
                b.act(|dock, window, cx| dock.show(id, window, cx));
                format!("show {id}")
            }
            _ => {
                let to = places[numbers.below(places.len())];
                b.put(id, to);
                format!("put {id} {to:?}")
            }
        };
        done = format!("{done}, {n}: {what}");
        assert_rule(&b, &ids, &done);
    }
}

/// The Window menu with the keys Mod+1, Mod+2 and so on for its lines, in their order. Gives their names.
fn window_menu(b: &Bench) -> Vec<String> {
    let lines = b.cx.read(|cx| dock::commands(&b.dock, cx)).into_iter();
    let mut names = Vec::new();
    let lines = lines.map(|line| match line {
        Entry::Command(command) => {
            names.push(format!("{command:?}"));
            Entry::Command(command.keys(format!("Mod+{}", names.len())))
        }
        other => other,
    });
    let menu = Menu::new("window", "Window", lines.collect::<Vec<_>>());
    b.cx.clone().update(|cx| menus::set("Sample", vec![menu], cx)).unwrap();
    b.act(|_, window, _| window.activate_window());
    names
}

/// Every tool and the document of the first arrangement has a line, and it opens where it last was, also from another window.
#[gpui::test]
fn the_window_menu_opens_each_panel_where_it_last_was(cx: &mut TestAppContext) {
    let b = bench(cx);
    let names = window_menu(&b);
    let ids = [COUNTER, MEMO, "sample.files", "sample.log", "sample.hints", WIDE];
    let mut lines: Vec<_> = ids.iter().map(|id| format!("panel.{id}")).collect();
    lines.extend(["panels.last-closed".to_owned(), "panels.reset".to_owned()]);
    assert_eq!(names, lines);
    b.popped_out("sample.log");
    b.put("sample.files", Place::Hidden);
    for (id, key, place) in [
        (COUNTER, "1", Place::Docked),
        ("sample.files", "3", Place::Hidden),
        ("sample.log", "4", Place::PoppedOut),
    ] {
        b.put(id, Place::Closed);
        b.act(|_, window, _| window.activate_window());
        b.page.press(&format!("secondary-{key}"));
        assert_eq!(b.place(id), place, "{id}");
    }
    let out = Page::new("log", b.window_of("sample.log").unwrap(), &b.cx);
    b.show("sample.log");
    let front = || b.cx.read(|cx| cx.active_window());
    assert_eq!(front(), Some(out.window()));
    out.press("secondary-1");
    assert!(b.page.shows("clicks-0"));
    assert_eq!(front(), Some(b.page.window()), "its window comes to the front");
}

/// Also a document, and one after the other. Without one the line is off.
#[gpui::test]
fn the_last_closed_panel_opens_again(cx: &mut TestAppContext) {
    let b = bench(cx);
    window_menu(&b);
    let clean = "sample.draft#clean-one";
    b.show(clean)
        .show(TWO)
        .put("sample.log", Place::Closed)
        .put(clean, Place::Closed)
        .put(TWO, Place::Closed);
    for id in [TWO, clean, "sample.log"] {
        assert_eq!(b.place(id), Place::Closed);
        b.page.press("secondary-7");
        assert_eq!(b.place(id), Place::Docked, "{id}");
    }
    b.page.press("secondary-7");
    assert!(b.question(b.page.window()).is_none());
}

#[gpui::test]
fn reset_from_the_menu_asks_first(cx: &mut TestAppContext) {
    let b = bench(cx);
    window_menu(&b);
    b.put("sample.files", Place::Closed);
    for (answer, place) in [("escape", Place::Closed), ("reset", Place::Docked)] {
        b.page.press("secondary-8");
        let question = b.question(b.page.window()).expect("it asks");
        match answer {
            "escape" => drop(question.press(answer)),
            button => drop(question.click(button)),
        }
        b.cx.run_until_parked();
        assert_eq!(b.place("sample.files"), place, "{answer}");
        b.act(|_, window, _| window.activate_window());
    }
}

/// Only the counter and a log beside it.
fn other_parts() -> Vec<Start> {
    parts()
        .into_iter()
        .filter(|part| part.area == Area::Center || part.area == Area::Bottom)
        .collect()
}

/// To another arrangement and back: each as it was left. What is open in both is the same panel, and what closes comes back with its text.
#[gpui::test]
fn another_arrangement_comes_into_the_open_window(cx: &mut TestAppContext) {
    let b = bench(cx);
    b.page.click("clicks-0");
    b.show(MEMO).page.click("text-none-");
    b.put("sample.log", Place::Hidden).popped_out("sample.files");
    let first = b.save();
    b.act(|dock, window, cx| dock.rearrange(other_parts(), None, window, cx));
    assert_eq!(b.cx.windows(), [b.page.window()]);
    let places = [COUNTER, "sample.log", "sample.files", "sample.hints", MEMO].map(|id| b.place(id));
    assert_eq!(places, [Place::Docked, Place::Docked, Place::Closed, Place::Closed, Place::Closed]);
    assert!(b.page.shows("clicks-1"), "the same panel");
    b.page.click("clicks-1");
    // Meanwhile the person goes on with the text, and the first arrangement still has the old one.
    b.show(MEMO).page.click("text-none-x");
    b.put(MEMO, Place::Closed);
    b.act(|dock, window, cx| dock.rearrange(parts(), Some(&first), window, cx));
    let places = ["sample.log", "sample.files", "sample.hints", MEMO].map(|id| b.place(id));
    assert_eq!(places, [Place::Hidden, Place::PoppedOut, Place::Hidden, Place::Docked]);
    assert!(b.page.shows("text-none-xx"), "the newest text");
    b.show(COUNTER);
    assert!(b.page.shows("clicks-2"));
    assert!(b.save().get("drafts").is_none(), "the open panel has it");
    assert_eq!(b.cx.windows().len(), 2);
}

#[gpui::test]
fn another_arrangement_docks_a_panel_that_had_its_own_window(cx: &mut TestAppContext) {
    let b = bench(cx);
    let docked = b.save();
    b.popped_out("sample.log");
    assert_eq!(b.cx.windows().len(), 2);
    b.act(|dock, window, cx| dock.rearrange(parts(), Some(&docked), window, cx));
    assert_eq!(b.place("sample.log"), Place::Docked);
    assert_eq!(b.cx.windows(), [b.page.window()]);
}

#[gpui::test]
fn a_panel_that_is_closed_in_both_arrangements_opens_as_it_was_last(cx: &mut TestAppContext) {
    let b = bench(cx);
    b.put(COUNTER, Place::Closed);
    let old = b.save();
    b.show(COUNTER).page.click("clicks-0");
    b.put(COUNTER, Place::Closed);
    b.act(|dock, window, cx| dock.rearrange(parts(), Some(&old), window, cx));
    assert_eq!(b.place(COUNTER), Place::Closed);
    b.show(COUNTER);
    assert!(b.page.shows("clicks-1"));
}

/// The other one doesn't know it: it opens where that has it at first, and not in the middle.
#[gpui::test]
fn a_closed_tool_that_another_arrangement_doesnt_know_opens_at_its_edge(cx: &mut TestAppContext) {
    let b = bench(cx);
    b.put("sample.files", Place::Closed);
    let mut other = b.save();
    assert!(other.as_object_mut().unwrap().remove("closed").is_some());
    b.act(|dock, window, cx| dock.rearrange(parts(), Some(&other), window, cx));
    assert_eq!(b.show("sample.files").place("sample.files"), Place::Docked);
    assert!(is_at_edge(&b, "panel-sample.files", Area::Left));
}

/// One question for what the other arrangement doesn't have. With "no" nothing has changed.
#[gpui::test]
fn another_arrangement_asks_about_unsaved_work(cx: &mut TestAppContext) {
    let b = bench(cx);
    b.show(ONE);
    let before = without_looks(b.save());
    let go = || b.act(|dock, window, cx| dock.rearrange(other_parts(), None, window, cx));
    go();
    b.question(b.page.window()).expect("it is unsaved").press("escape");
    b.cx.run_until_parked();
    assert_eq!(without_looks(b.save()), before);
    b.act(|dock, window, cx| dock.reset(window, cx));
    b.question(b.page.window()).expect("it is unsaved").press("escape");
    go();
    b.question(b.page.window()).expect("it is unsaved").click("discard-panels");
    b.cx.run_until_parked();
    assert_eq!(
        [ONE, "sample.files", "sample.log"].map(|id| b.place(id)),
        [Place::Closed, Place::Closed, Place::Docked]
    );
    // That is the first arrangement from now on.
    b.put("sample.log", Place::Closed).show("sample.files");
    b.act(|dock, window, cx| dock.reset(window, cx));
    assert_eq!(["sample.files", "sample.log"].map(|id| b.place(id)), [Place::Closed, Place::Docked]);
}

/// Who works in a panel that hides there goes on in the one used before, and not in one that is no longer seen.
#[gpui::test]
fn another_arrangement_gives_the_keyboard_of_a_hidden_panel_back(cx: &mut TestAppContext) {
    let b = bench(cx);
    b.act(|_, window, _| window.activate_window());
    b.put("sample.files", Place::Hidden);
    let hidden = b.save();
    b.put("sample.files", Place::Docked).show(COUNTER).show("sample.files");
    b.act(|dock, window, cx| dock.rearrange(parts(), Some(&hidden), window, cx));
    b.act(|dock, window, cx| assert!(dock.close_current(window, cx)));
    assert_eq!([COUNTER, "sample.files"].map(|id| b.place(id)), [Place::Closed, Place::Hidden]);
}

/// A draft counts how often it was looked at.
fn without_looks(saved: Value) -> String {
    let text = saved.to_string();
    let parts = text.split("\"looks\":").enumerate();
    parts
        .map(|(n, part)| {
            if n == 0 {
                part
            } else {
                part.trim_start_matches(|c: char| c.is_ascii_digit())
            }
        })
        .collect()
}

/// Its first arrangement comes instead, as at a start.
#[gpui::test]
fn another_arrangement_that_cant_be_read_gives_its_first_one(cx: &mut TestAppContext) {
    let b = bench(cx);
    b.page.click("clicks-0");
    b.act(|dock, window, cx| dock.rearrange(other_parts(), Some(&json!({ "version": 99 })), window, cx));
    assert_eq!(["sample.files", "sample.log"].map(|id| b.place(id)), [Place::Closed, Place::Docked]);
    assert!(b.page.shows("clicks-1"));
}

/// One that opened during the question is in no arrangement, and stays.
#[gpui::test]
fn a_panel_that_opened_during_the_question_stays_in_another_arrangement(cx: &mut TestAppContext) {
    let b = bench(cx);
    let first = b.save();
    b.show(ONE)
        .act(|dock, window, cx| dock.rearrange(parts(), Some(&first), window, cx));
    b.show(TWO);
    b.question(b.page.window()).expect("it is unsaved").click("discard-panels");
    b.cx.run_until_parked();
    assert_eq!(
        [ONE, TWO, COUNTER].map(|id| b.place(id)),
        [Place::Closed, Place::Docked, Place::Docked]
    );
}

/// The keys that are down while the lists are open.
const HELD: Modifiers = Modifiers {
    control: true,
    alt: false,
    shift: false,
    platform: false,
    function: false,
};

/// Ctrl goes down or up. A system says so before and after the other key.
fn ctrl(b: &Bench, is_down: bool) {
    let mut cx = VisualTestContext::from_window(b.page.window(), &b.cx);
    cx.simulate_modifiers_change(if is_down { HELD } else { Modifiers::default() });
    b.cx.run_until_parked();
}

/// The panel with the keyboard, which closes.
fn current(b: &Bench) -> &'static str {
    let ids = [
        CLEAN_ONE,
        CLEAN_TWO,
        CLEAN_THREE,
        COUNTER,
        "sample.files",
        "sample.log",
        "sample.hints",
    ];
    let is_open = |id: &&str| b.place(id) != Place::Closed;
    let open: Vec<_> = ids.into_iter().filter(is_open).collect();
    b.act(|dock, window, cx| assert!(dock.close_current(window, cx), "nobody has the keyboard"));
    open.into_iter().find(|id| !is_open(id)).expect("it closes")
}

const CLEAN_ONE: &str = "sample.draft#clean-one";
const CLEAN_TWO: &str = "sample.draft#clean-two";
const CLEAN_THREE: &str = "sample.draft#clean-three";

/// The documents used last stand first, and letting Ctrl go shows the chosen one. Tools have a list of their own.
#[gpui::test]
fn ctrl_and_tab_go_to_what_was_used_before(cx: &mut TestAppContext) {
    for (keys, chosen) in [
        ("ctrl-tab", CLEAN_ONE),
        ("ctrl-tab ctrl-tab", CLEAN_THREE),
        ("ctrl-shift-tab", CLEAN_THREE),
        ("ctrl-tab ctrl-shift-tab", CLEAN_TWO),
        ("ctrl-tab ctrl-right", "sample.log"),
        ("ctrl-tab ctrl-right ctrl-up", "sample.files"),
        ("ctrl-tab ctrl-right ctrl-left ctrl-down", CLEAN_THREE),
    ] {
        let b = bench(cx);
        b.act(|_, window, _| window.activate_window());
        b.show(CLEAN_THREE)
            .show("sample.log")
            .show("sample.files")
            .show(CLEAN_ONE)
            .show(CLEAN_TWO);
        ctrl(&b, true);
        b.page.press(keys);
        assert!(b.page.shows("dock-switcher"), "{keys}");
        ctrl(&b, false);
        assert!(!b.page.shows("dock-switcher"), "{keys}");
        assert_eq!(current(&b), chosen, "{keys}");
        b.close();
    }
}

/// Esc, a click elsewhere and another window in front choose nothing; Enter and a click on a line do.
#[gpui::test]
fn the_lists_close_without_a_choice_and_with_one(cx: &mut TestAppContext) {
    for (way, chosen) in [
        ("Esc", CLEAN_TWO),
        // It is a click on the files too.
        ("a click elsewhere", "sample.files"),
        ("another window", CLEAN_TWO),
        ("Enter", CLEAN_ONE),
        ("a click", "sample.log"),
        ("a click with the other button", "sample.log"),
    ] {
        let b = bench(cx);
        b.act(|_, window, _| window.activate_window());
        b.show(CLEAN_ONE).show(CLEAN_TWO);
        ctrl(&b, true);
        b.page.press("ctrl-tab");
        match way {
            "Esc" => drop(b.page.press("ctrl-escape")),
            "Enter" => drop(b.page.press("ctrl-enter")),
            "a click elsewhere" => drop(b.page.click_at(gpui::point(px(5.0), px(5.0)))),
            "a click" => drop(b.page.click_with("switch-sample.log", HELD)),
            "a click with the other button" => drop(b.page.click_other("switch-sample.log")),
            _ => {
                VisualTestContext::from_window(b.page.window(), &b.cx).deactivate_window();
                assert!(!b.page.shows("dock-switcher"), "{way}");
                b.act(|_, window, _| window.activate_window());
            }
        }
        assert!(!b.page.shows("dock-switcher"), "{way}");
        ctrl(&b, false);
        assert_eq!(current(&b), chosen, "{way}");
        b.close();
    }
}

/// They would take the keyboard from a menu, which stays open without it.
#[gpui::test]
fn the_lists_dont_open_over_a_menu(cx: &mut TestAppContext) {
    let b = bench(cx);
    b.act(|_, window, _| window.activate_window());
    b.page.click("menu-sample.files");
    ctrl(&b, true);
    b.page.press("ctrl-tab");
    assert!(!b.page.shows("dock-switcher"));
    b.page.press("escape").press("ctrl-tab");
    assert!(b.page.shows("dock-switcher"), "the menu is gone");
}

/// Ctrl goes up again before anything was drawn.
#[gpui::test]
fn a_quick_ctrl_and_tab_goes_to_the_one_before(cx: &mut TestAppContext) {
    let b = bench(cx);
    b.act(|_, window, _| window.activate_window());
    b.show(CLEAN_ONE).show(CLEAN_TWO);
    b.page.press("ctrl-tab");
    b.cx.run_until_parked();
    assert!(!b.page.shows("dock-switcher"));
    assert_eq!(current(&b), CLEAN_ONE);
}

/// Hidden ones show at their edge, and one in a window of its own comes to the front. One that closed meanwhile stays closed.
#[gpui::test]
fn the_lists_have_every_open_panel(cx: &mut TestAppContext) {
    let b = bench(cx);
    b.popped_out("sample.files");
    b.act(|_, window, _| window.activate_window());
    let goes = |id: &str| {
        ctrl(&b, true);
        b.page.press("ctrl-tab");
        b.page.click_with(&format!("switch-{id}"), HELD);
        ctrl(&b, false);
    };
    goes("sample.hints");
    assert!(b.page.shows("flyout"));
    goes("sample.files");
    let out = Page::new("files", b.window_of("sample.files").unwrap(), &b.cx);
    assert!(out.has_keyboard());
    out.press("ctrl-tab");
    assert!(!b.page.shows("dock-switcher"), "the key was for the other window");
    b.act(|_, window, _| window.activate_window());
    b.show("sample.log");
    ctrl(&b, true);
    b.page.press("ctrl-tab");
    b.put("sample.log", Place::Closed);
    b.page.click_with("switch-sample.log", HELD);
    assert_eq!(b.place("sample.log"), Place::Closed);
}

/// The person is in a window of its own: the lists open there, and lead to a panel of the main window and back.
#[gpui::test]
fn the_lists_open_in_the_window_that_the_person_is_in(cx: &mut TestAppContext) {
    let b = bench(cx);
    b.show("sample.log").popped_out("sample.files");
    b.show("sample.files");
    let out = Page::new("files", b.window_of("sample.files").unwrap(), &b.cx);
    let front = || b.cx.read(|cx| cx.active_window());
    assert_eq!(front(), Some(out.window()));
    let hold = |page: &Page, is_down: bool| {
        let held = if is_down { HELD } else { Modifiers::default() };
        VisualTestContext::from_window(page.window(), &b.cx).simulate_modifiers_change(held);
        b.cx.run_until_parked();
    };
    hold(&out, true);
    out.press("ctrl-tab");
    assert!(out.shows("dock-switcher") && !b.page.shows("dock-switcher"));
    out.press("ctrl-escape");
    assert!(!out.shows("dock-switcher"));
    assert_eq!(front(), Some(out.window()));
    out.press("ctrl-tab").click_with("switch-sample.log", HELD);
    b.cx.run_until_parked();
    assert!(!out.shows("dock-switcher"));
    hold(&out, false);
    assert_eq!(front(), Some(b.page.window()), "its window comes to the front");
    assert_eq!(current(&b), "sample.log");
    hold(&b.page, true);
    b.page.press("ctrl-tab").click_with("switch-sample.files", HELD);
    b.cx.run_until_parked();
    hold(&b.page, false);
    assert_eq!(front(), Some(out.window()));
    // A window that closes takes its lists along, and they open elsewhere.
    hold(&out, true);
    out.press("ctrl-tab");
    out.vanish();
    b.cx.run_until_parked();
    b.act(|_, window, _| window.activate_window());
    hold(&b.page, true);
    b.page.press("ctrl-tab");
    assert!(b.page.shows("dock-switcher"));
}

/// A page of a program with the panels, or another one.
struct Paged {
    dock: gpui::Entity<Dock>,
    is_there: bool,
}

impl Render for Paged {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().children(self.is_there.then(|| self.dock.clone()))
    }
}

/// On another page the key isn't for panels that nobody sees.
#[gpui::test]
fn ctrl_and_tab_is_for_panels_that_are_seen(cx: &mut TestAppContext) {
    let cx = started(cx);
    let page = Rc::new(Cell::new(None));
    let made = page.clone();
    drop(cx.clone().update(|cx| {
        windows::show("paged", WindowOptions::default(), cx, move |window, cx| {
            let dock = cx.new(|cx| Dock::new(parts(), None, window, cx));
            let paged = cx.new(|_| Paged { dock, is_there: true });
            made.set(Some(paged.clone()));
            paged
        })
    }));
    cx.run_until_parked();
    let (paged, window) = (page.take().unwrap(), cx.read(|cx| windows::get("paged", cx)).unwrap());
    let page = Page::new("paged", window, &cx);
    for is_there in [true, false] {
        cx.clone().update(|cx| {
            paged.update(cx, |paged, cx| {
                paged.is_there = is_there;
                cx.notify();
            });
        });
        let mut hand = VisualTestContext::from_window(window, &cx);
        hand.simulate_modifiers_change(HELD);
        page.press("ctrl-tab");
        // What stays open unseen would come up with the page.
        cx.clone().update(|cx| {
            paged.update(cx, |paged, cx| {
                paged.is_there = true;
                cx.notify();
            });
        });
        cx.run_until_parked();
        assert_eq!(page.shows("dock-switcher"), is_there);
        page.press("ctrl-escape");
    }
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
        json!({ "version": 2 }),
        json!({ "version": 2, "dock": [] }),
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
    first.put("sample.log", Place::Hidden);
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
    for to in [Place::Hidden, Place::PoppedOut] {
        bench.put("sample.counter#two", to).put("sample.counter#two", Place::Docked);
        assert_eq!(order(&bench), before, "{to:?}");
        assert!(
            bench.page.shows("clickstwo-0"),
            "in front of its tabs, for the person brought it: {to:?}"
        );
    }
    // Alone in its area: the area is as wide as before.
    let width = bench.width("panel-sample.files");
    bench.put("sample.files", Place::Hidden);
    assert!(
        bench.width("panel-sample.counter#two") > 1000.0,
        "the empty part gives its room away"
    );
    bench.put("sample.files", Place::Docked);
    assert_eq!(bench.width("panel-sample.files"), width);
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

/// It would cover the panel in which the person works now.
#[gpui::test]
fn a_shown_tool_hides_when_the_person_goes_to_another_panel(cx: &mut TestAppContext) {
    let b = bench(cx);
    b.act(|_, window, _| window.activate_window());
    b.show("sample.hints");
    assert!(b.page.shows("flyout"));
    ctrl(&b, true);
    b.page.press("ctrl-tab");
    ctrl(&b, false);
    assert!(!b.page.shows("flyout"), "Ctrl+Tab");
    b.show("sample.hints");
    assert!(b.page.shows("flyout"));
    b.show("sample.log");
    assert!(!b.page.shows("flyout"), "the menu");
}

/// A panel that somebody asks for is seen, also while another group fills the dock. What only comes back to that group leaves it large.
#[gpui::test]
fn a_panel_that_is_asked_for_ends_the_large_view_of_another(cx: &mut TestAppContext) {
    let b = bench(cx);
    b.act(|_, window, _| window.activate_window());
    b.page.click("larger-sample.log");
    b.show("sample.log");
    assert!(!b.page.shows("clicks-0"), "it is the large one");
    b.show(COUNTER);
    assert!(b.page.shows("clicks-0") && b.page.shows("panel-sample.log"));
    // Here the one behind it was used last.
    b.show(COUNTER).page.click("larger-sample.log");
    b.page.click("hidden-sample.hints").press("escape");
    assert!(!b.page.shows("flyout") && !b.page.shows("clicks-0"), "Esc ends only the shown tool");
    b.page.click("hidden-sample.hints").click("dock-sample.hints");
    assert!(
        b.page.shows("panel-sample.hints") && b.page.shows("clicks-0"),
        "the tool that came back"
    );
}

/// The next tab has the keyboard then, and not the panel that was used before behind the large group.
#[gpui::test]
fn a_tab_that_closes_in_the_large_view_leaves_it_large(cx: &mut TestAppContext) {
    let b = with_sides(cx, &[(Area::Left, 240.0, &TOOLS)]);
    b.act(|_, window, _| window.activate_window());
    b.show(COUNTER).show("sample.log").page.click("larger-sample.log");
    b.put("sample.log", Place::Closed);
    assert!(!b.page.shows("clicks-0"));
    assert!(TOOLS.contains(&current(&b)));
}

/// The three edges, and the part of the dock that stands there.
const EDGES: [(Area, &str); 3] = [(Area::Left, "left"), (Area::Right, "right"), (Area::Bottom, "bottom")];

const TOOLS: [&str; 3] = ["sample.files", "sample.log", "sample.hints"];

/// Whether this stands at the edge of the window.
fn is_at_edge(b: &Bench, name: &str, area: Area) -> bool {
    let (one, page) = (b.page.whole(name), gpui::size(px(1100.0), px(760.0)));
    match area {
        Area::Left => one.left() < px(40.0) && one.right() < page.width / 2.0,
        Area::Right => one.right() > page.width - px(40.0) && one.left() > page.width / 2.0,
        Area::Bottom => one.bottom() > page.height - px(40.0) && one.top() > page.height / 2.0,
        Area::Center => false,
    }
}

/// All tabs of the group go, and come back in their order, with their size; the program may end in between.
#[gpui::test]
fn a_group_of_tools_hides_at_its_edge_and_comes_back_whole(cx: &mut TestAppContext) {
    for (area, name) in EDGES {
        for restart in [false, true] {
            let mut b = with_sides(cx, &[(area, 240.0, &TOOLS)]);
            b.show("sample.log");
            let tabs = |b: &Bench| TOOLS.map(|id| b.page.bounds(&format!("tab-{id}")).unwrap().left());
            let (before, was) = (b.page.whole("panel-sample.log"), tabs(&b));
            b.page.click("hide-sample.log");
            assert_eq!(TOOLS.map(|id| b.place(id)), [Place::Hidden; 3], "{name}");
            assert!(!b.page.shows("panel-sample.log"));
            if restart {
                let saved = b.save();
                b.close();
                b = open(&b.cx, Some(serde_json::from_str(&saved.to_string()).unwrap()));
            }
            for id in TOOLS {
                assert!(is_at_edge(&b, &format!("hidden-{id}"), area), "{name}: {id}");
            }
            b.page.click("hidden-sample.hints").click("dock-sample.hints");
            assert_eq!(TOOLS.map(|id| b.place(id)), [Place::Docked; 3], "{name}");
            assert_eq!(tabs(&b), was, "{name}, restart: {restart}");
            assert_eq!(b.page.whole("panel-sample.hints"), before, "{name}, restart: {restart}");
            assert!(!b.page.shows("hidden-sample.files"));
            b.close();
        }
    }
}

/// At its own edge and as large as it was there. Its icon, Esc and a click elsewhere hide it again; another icon shows that panel instead.
#[gpui::test]
fn a_hidden_tool_shows_at_its_own_edge(cx: &mut TestAppContext) {
    for (area, name) in EDGES {
        let b = with_sides(cx, &[(area, 240.0, &TOOLS)]);
        b.put("sample.log", Place::Hidden).page.click("hidden-sample.files");
        assert!(is_at_edge(&b, "flyout", area), "{name}");
        let (width, height) = size_of(&b, "flyout");
        assert!(
            is_near(if area == Area::Bottom { height } else { width }, 240.0),
            "{name}: {width} {height}"
        );
        b.page.click("hidden-sample.log");
        assert!(b.page.shows("panel-sample.log") && !b.page.shows("panel-sample.files"), "{name}");
        b.page.click("hidden-sample.log");
        assert!(!b.page.shows("flyout"), "{name}: a second click");
        b.page.click("hidden-sample.log").press("escape");
        assert!(!b.page.shows("flyout"), "{name}: Esc");
        b.page.click("hidden-sample.log").click("clicks-0");
        assert!(!b.page.shows("flyout"), "{name}: a click elsewhere");
        // Behind the last icon there is nothing but the edge.
        b.page.click("hidden-sample.log");
        let last = b.page.whole("hidden-sample.hints").center();
        let (dx, dy) = if area == Area::Bottom { (80.0, 0.0) } else { (0.0, 80.0) };
        b.page.click_at(gpui::point(last.x + px(dx), last.y + px(dy)));
        assert!(!b.page.shows("flyout"), "{name}: a click beside the icons");
        assert_eq!(TOOLS.map(|id| b.place(id)), [Place::Hidden; 3], "{name}");
        b.close();
    }
}

/// Above another group at the left, whose height it had taken.
#[gpui::test]
fn a_hidden_group_goes_back_beside_its_neighbour(cx: &mut TestAppContext) {
    let first = with_sides(cx, &[(Area::Left, 240.0, &["sample.files", "sample.log"])]);
    let mut saved = first.save();
    let part = &mut saved["dock"]["left_dock"]["panel"];
    let group = part.take();
    let mut below = group.clone();
    below["children"] = json!([below["children"][0]]);
    let below: Value = serde_json::from_str(&below.to_string().replace("sample.files", "sample.hints")).unwrap();
    *part = json!({
        "panel_name": "StackPanel",
        "children": [group, below],
        "info": { "stack": { "sizes": [300.0, 200.0], "axis": 1 } }
    });
    let b = open(&first.cx, Some(saved));
    let both = || ["sample.files", "sample.hints"].map(|id| b.page.whole(&format!("panel-{id}")));
    let before = both();
    assert!(before[0].bottom() < before[1].top());
    b.page.click("hide-sample.files");
    assert_eq!(b.place("sample.hints"), Place::Docked);
    assert!(b.page.whole("panel-sample.hints").size.height > before[1].size.height * 2.0);
    b.page.click("hidden-sample.files").click("dock-sample.files");
    for (now, was) in both().iter().zip(&before) {
        let off = (now.top() - was.top()).abs().max((now.size.height - was.size.height).abs());
        assert!(off < px(3.0), "{now:?} {was:?}");
    }
}

/// Documents stay. The tool was in the middle, so it has no edge of its own and goes to the right.
#[gpui::test]
fn a_tool_among_documents_hides_alone(cx: &mut TestAppContext) {
    let b = bench(cx);
    b.show(ONE).put(COUNTER, Place::Hidden);
    assert_eq!([b.place(COUNTER), b.place(ONE)], [Place::Hidden, Place::Docked]);
    assert!(is_at_edge(&b, "hidden-sample.counter", Area::Right));
}

/// One that left the group meanwhile stays where it is now, and the others still belong together.
#[gpui::test]
fn who_left_a_hidden_group_stays_where_it_is(cx: &mut TestAppContext) {
    let b = with_sides(cx, &[(Area::Left, 240.0, &TOOLS)]);
    b.put("sample.files", Place::Hidden);
    b.put("sample.log", Place::PoppedOut);
    b.put("sample.files", Place::Docked);
    assert_eq!(TOOLS.map(|id| b.place(id)), [Place::Docked, Place::PoppedOut, Place::Docked]);
}

/// The group filled the whole dock. Nothing of that stays.
#[gpui::test]
fn a_group_that_fills_the_dock_hides_too(cx: &mut TestAppContext) {
    let b = with_sides(cx, &[(Area::Left, 240.0, &TOOLS)]);
    b.page.click("larger-sample.files");
    assert!(!b.page.shows("clicks-0"));
    b.page.click("hide-sample.files");
    assert!(b.page.shows("clicks-0"));
    b.page.click("hidden-sample.files").click("dock-sample.files");
    assert!(b.page.shows("clicks-0") && b.page.shows("larger-sample.files"));
}

/// Who types goes on in the panel used before, wherever that is: after the button, Esc, and the second click.
#[gpui::test]
fn a_tool_that_hides_gives_the_keyboard_to_the_panel_used_before(cx: &mut TestAppContext) {
    let b = with_sides(cx, &[(Area::Left, 240.0, &TOOLS), (Area::Right, 240.0, &[WIDE])]);
    b.act(|_, window, _| window.activate_window());
    for after in ["the button", "Esc", "the icon"] {
        for before in [COUNTER, WIDE] {
            b.put("sample.files", Place::Docked);
            if after != "the button" {
                b.put("sample.files", Place::Hidden);
            }
            // Both are there: GPUI Kit itself would take the one in the middle.
            b.show(COUNTER).show(WIDE).show(before).show("sample.files");
            match after {
                "the button" => drop(b.page.click("hide-sample.files")),
                "Esc" => drop(b.page.press("escape")),
                _ => drop(b.page.click("hidden-sample.files")),
            }
            assert!(!b.page.shows("panel-sample.files"), "{after}");
            b.act(|dock, window, cx| assert!(dock.close_current(window, cx), "nobody has the keyboard after {after}"));
            assert_eq!(b.place(before), Place::Closed, "after {after}");
            assert_eq!(TOOLS.map(|id| b.place(id)), [Place::Hidden; 3], "after {after}");
        }
    }
}

/// At a start nobody has used a panel yet. Then the command that closes the current one closes none, and not the one that is no longer seen.
#[gpui::test]
fn a_hidden_tool_keeps_no_keyboard(cx: &mut TestAppContext) {
    let b = bench(cx);
    b.page.click("hidden-sample.hints").press("escape");
    b.act(|dock, window, cx| assert!(!dock.close_current(window, cx)));
    assert_eq!(b.place("sample.hints"), Place::Hidden);
}

/// The menu of a docked panel, and the buttons of one that isn't docked.
#[gpui::test]
fn the_person_moves_panels_with_the_menu_and_the_buttons(cx: &mut TestAppContext) {
    let bench = bench(cx);
    bench.page.click("menu-sample.files").press("down down enter");
    assert_eq!(bench.place("sample.files"), Place::Hidden);
    bench.page.click("hidden-sample.files").click("pop-out-sample.files");
    assert_eq!(bench.place("sample.files"), Place::PoppedOut);
    bench.put("sample.files", Place::Hidden);
    bench.page.click("hidden-sample.files").click("dock-sample.files");
    assert_eq!(bench.place("sample.files"), Place::Docked);
    assert!(bench.changes.get() >= 4);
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
    let mut first = bench.save();
    bench.page.click("clicks-0");
    bench.popped_out(COUNTER);
    bench.put("sample.files", Place::Hidden).put("sample.log", Place::Closed);
    bench.act(|dock, window, cx| dock.show("sample.counter#two", window, cx));
    bench.act(|dock, window, cx| dock.reset(window, cx));
    assert!(bench.page.shows("clicks-1"));
    assert_eq!(bench.cx.windows(), [bench.page.window()]);
    let mut now = bench.save();
    // The one that isn't part of it is remembered without a place.
    let closed = now["closed"].take();
    first["closed"].take();
    assert_eq!(closed.as_array().map(Vec::len), Some(1), "{closed}");
    assert_eq!((&closed[0]["id"], &closed[0]["state"]), (&json!(TWO), &json!({ "clicks": 0 })));
    let clicked = first.to_string().replace("\"clicks\":0", "\"clicks\":1");
    assert_eq!(now.to_string(), clicked);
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
        for to in [Place::Hidden, Place::PoppedOut] {
            b.put(id, to).put(id, Place::Docked);
            for (now, was) in both().iter().zip(&before) {
                let off = (now.left() - was.left()).abs().max((now.size.width - was.size.width).abs());
                assert!(off < px(3.0), "{id} {to:?}: {now:?} {was:?}");
            }
        }
    }
}

/// A split one above the other, in the middle and in each area beside it.
#[gpui::test]
fn a_panel_goes_back_above_or_below_its_neighbour(cx: &mut TestAppContext) {
    let first = bench(cx);
    for (area, there) in [
        ("center", COUNTER),
        ("left_dock", "sample.files"),
        ("right_dock", "sample.hints"),
        ("bottom_dock", "sample.log"),
    ] {
        first.put("sample.hints", Place::Docked);
        let mut saved = first.save();
        let part = &mut saved["dock"][area];
        let part = if area == "center" { part } else { &mut part["panel"] };
        let group = if area == "center" {
            part["children"][0].take()
        } else {
            part.take()
        };
        let two: Value = serde_json::from_str(&group.to_string().replace(there, TWO)).unwrap();
        let sizes = if area == "bottom_dock" { [100.0, 60.0] } else { [300.0, 200.0] };
        *part = json!({
            "panel_name": "StackPanel",
            "children": [group, two],
            "info": { "stack": { "sizes": sizes, "axis": 1 } }
        });
        let b = open(&first.cx, Some(saved));
        let both = || [there, TWO].map(|id| b.page.bounds(&format!("panel-{id}")).unwrap());
        assert!(both()[0].bottom() < both()[1].top(), "{area}");
        for id in [TWO, there] {
            let before = both();
            for to in [Place::Hidden, Place::PoppedOut] {
                b.put(id, to).put(id, Place::Docked);
                for (now, was) in both().iter().zip(&before) {
                    let off = (now.top() - was.top()).abs().max((now.size.height - was.size.height).abs());
                    assert!(off < px(3.0), "{area} {id} {to:?}: {now:?} {was:?}");
                }
            }
        }
        b.close();
    }
}

/// Its own width, wherever it was, and below the middle its own height.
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
    assert!(is_near(size_of(&b, "flyout").1, 160.0));
}

#[gpui::test]
fn a_file_opens_no_more_windows_than_may(cx: &mut TestAppContext) {
    let first = bench(cx);
    first.popped_out("sample.log");
    let mut saved = first.save();
    let windows = saved["windows"].as_array_mut().unwrap();
    let one = windows[0].to_string();
    let more = (0..20).map(|n| serde_json::from_str(&one.replace("sample.log", &format!("{COUNTER}#{n}"))).unwrap());
    windows.extend(more);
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
        for to in [Place::Docked, Place::Hidden, Place::PoppedOut] {
            bench.put(COUNTER, to);
        }
        bench.close();
        assert_eq!(cx.windows(), []);
    });
}

/// A dock whose left side has a panel that says how much room it wants and needs.
fn measured(cx: &TestAppContext, named: f32, saved: Option<Value>) -> Bench {
    let cx = started(cx);
    let mut parts = parts();
    (parts[0].size, parts[0].panels) = (named, vec![WIDE]);
    open_with(&cx, parts, saved)
}

fn size_of(b: &Bench, name: &str) -> (f32, f32) {
    let size = b.page.whole(name).size;
    (size.width.into(), size.height.into())
}

fn is_near(a: f32, b: f32) -> bool {
    (a - b).abs() < 2.0
}

#[gpui::test]
fn a_side_opens_as_wide_as_its_panel_wants(cx: &mut TestAppContext) {
    for (named, wide) in [(0.0, 300.0), (220.0, 220.0), (60.0, 180.0)] {
        let b = measured(cx, named, None);
        let (width, _) = size_of(&b, "panel-sample.wide");
        assert!(is_near(width, wide), "{named}: {width}");
        b.close();
    }
}

#[gpui::test]
fn the_divider_of_a_side_stops_at_the_least_size_of_its_panel(cx: &mut TestAppContext) {
    let b = measured(cx, 0.0, None);
    b.page.drag("divider-left", 50.0, 0.0);
    assert!(is_near(size_of(&b, "panel-sample.wide").0, 350.0), "it goes with the pointer");
    b.page.hold("divider-left", -300.0, 0.0);
    assert!(is_near(size_of(&b, "panel-sample.wide").0, 180.0), "also while it is dragged");
    b.page.release();
    assert!(is_near(size_of(&b, "panel-sample.wide").0, 180.0));
    b.page.drag("divider-left", 2000.0, 0.0);
    assert!(size_of(&b, "panel-sample.counter").0 > 98.0, "the middle keeps its least size too");
}

#[gpui::test]
fn the_dividers_at_the_right_and_at_the_bottom_stop_too(cx: &mut TestAppContext) {
    // The least height is meant for the whole part, its title included.
    for (area, divider, by, least) in [
        (Area::Right, "divider-right", (900.0, 0.0), 180.0),
        (Area::Bottom, "divider-bottom", (0.0, 100.0), 250.0),
    ] {
        let of = |b: &Bench| {
            let (wide, high) = size_of(b, "panel-sample.wide");
            if area == Area::Right { wide } else { high }
        };
        let mut parts = parts();
        parts.retain(|part| part.area == Area::Center);
        parts.push(Start {
            area,
            size: 300.0,
            panels: vec![WIDE],
            hidden: false,
        });
        let b = open_with(&started(cx), parts, None);
        let before = of(&b);
        let (dx, dy) = if area == Area::Right { (-40.0, 0.0) } else { (0.0, -40.0) };
        b.page.drag(divider, dx, dy);
        assert!(
            is_near(of(&b), before + 40.0),
            "{divider} goes with the pointer: {before} {}",
            of(&b)
        );
        b.page.hold(divider, by.0, by.1);
        let held = of(&b);
        assert!(
            (least - 30.0..=least + 1.0).contains(&held),
            "{divider} while it is dragged: {held}"
        );
        b.page.release();
        let after = of(&b);
        assert!((least - 30.0..=least + 1.0).contains(&after), "{divider} after that: {after}");
        b.close();
    }
}

/// Holds a title or a tab over the middle of a panel, and then over this guide.
fn holds_over(b: &Bench, what: &str, over: &str, guide: &str) {
    holds_in(&b.page, &b.cx, what, over, guide);
}

/// As [`holds_over`], in the window of this page.
fn holds_in(page: &Page, cx: &TestAppContext, what: &str, over: &str, guide: &str) {
    let [from, to] = [what, over].map(|name| page.bounds(name).unwrap().center());
    page.hold(what, (to.x - from.x).into(), (to.y - from.y).into());
    let guide = page.bounds(guide).unwrap_or_else(|| panic!("{guide} is shown"));
    let way = guide.center() - to;
    moves_in(page, cx, way.x.into(), way.y.into());
}

fn docks(b: &Bench, what: &str, over: &str, guide: &str) {
    holds_over(b, what, over, guide);
    b.page.release();
}

/// Both have their least width.
fn side_and_middle_fit(b: &Bench) {
    let (side, middle) = (size_of(b, "panel-sample.wide").0, size_of(b, "panel-sample.counter").0);
    assert!(side >= 178.0 && middle >= 98.0, "{side} {middle}");
}

/// Puts the log below the wide panel, as a group of its own.
fn log_below_wide(b: &Bench) {
    docks(b, "title-sample.log", "panel-sample.wide", "guide-bottom");
}

fn heights(b: &Bench) -> (f32, f32) {
    (size_of(b, "panel-sample.wide").1, size_of(b, "panel-sample.log").1)
}

#[gpui::test]
fn the_divider_between_two_groups_stops_at_the_least_size_of_each(cx: &mut TestAppContext) {
    let b = measured(cx, 0.0, None);
    log_below_wide(&b);
    let heights = || heights(&b);
    let before = heights();
    b.page.drag("divider-below", 0.0, 40.0);
    let after = heights();
    assert!(
        is_near(after.0, before.0 + 40.0) && is_near(after.1, before.1 - 40.0),
        "{before:?} {after:?}"
    );
    for (by, what) in [(2000.0, "the lower one"), (-2000.0, "the upper one")] {
        let stops = |when: &str| {
            let (upper, lower) = heights();
            // A title stands above each panel.
            let (least, whole) = if by > 0.0 { (100.0, lower) } else { (250.0, upper) };
            assert!((least - 30.0..=least + 1.0).contains(&whole), "{what}, {when}: {upper} {lower}");
        };
        b.page.hold("divider-below", 0.0, by);
        stops("while it is dragged");
        b.page.release();
        stops("after that");
    }
}

#[gpui::test]
fn sizes_come_back_and_a_window_that_was_small_forgets_none(cx: &mut TestAppContext) {
    let b = measured(cx, 0.0, None);
    b.page.drag("divider-left", 100.0, 0.0);
    b.page.resize(360.0, 500.0);
    side_and_middle_fit(&b);
    let saved = b.save();
    b.page.resize(1100.0, 760.0);
    assert!(
        is_near(size_of(&b, "panel-sample.wide").0, 400.0),
        "the larger window has room again"
    );
    b.close();
    let b = measured(cx, 0.0, Some(saved));
    assert!(is_near(size_of(&b, "panel-sample.wide").0, 400.0), "and so has the next start");
    b.page.resize(150.0, 300.0);
    assert!(b.page.shows("panel-sample.wide"), "the side is still there");
}

#[gpui::test]
fn two_groups_keep_their_proportion_through_a_window_that_was_small(cx: &mut TestAppContext) {
    let b = measured(cx, 0.0, None);
    log_below_wide(&b);
    b.page.drag("divider-below", 0.0, -60.0);
    let before = heights(&b);
    b.page.resize(1100.0, 400.0);
    let small = heights(&b);
    assert!(
        small.0 >= 220.0 && small.0 < before.0,
        "the upper one has its least size: {small:?}"
    );
    let saved = b.save();
    b.page.resize(1100.0, 760.0);
    let after = heights(&b);
    assert!(is_near(after.0, before.0) && is_near(after.1, before.1), "{before:?} {after:?}");
    b.close();
    let after = heights(&measured(cx, 0.0, Some(saved)));
    assert!(is_near(after.0, before.0) && is_near(after.1, before.1), "{before:?} {after:?}");
}

#[gpui::test]
fn a_side_that_comes_into_a_small_window_leaves_the_middle_its_room(cx: &mut TestAppContext) {
    let b = measured(cx, 0.0, None);
    b.put(WIDE, Place::Hidden);
    b.page.resize(360.0, 500.0);
    b.put(WIDE, Place::Docked);
    side_and_middle_fit(&b);
}

/// The group that comes back brings its old height along, and in a small window that leaves the other one too little.
#[gpui::test]
fn a_group_that_comes_back_into_a_small_window_leaves_the_other_its_room(cx: &mut TestAppContext) {
    let b = measured(cx, 0.0, None);
    log_below_wide(&b);
    b.page.drag("divider-below", 0.0, -400.0);
    b.put("sample.log", Place::Hidden);
    b.page.resize(1100.0, 400.0);
    b.put("sample.log", Place::Docked);
    let (upper, lower) = heights(&b);
    assert!(upper >= 220.0 && lower > 40.0, "{upper} {lower}");
}

/// A dock with the middle and these sides, each with its panels.
fn with_sides(cx: &TestAppContext, sides: &[(Area, f32, &[&'static str])]) -> Bench {
    open_with(&started(cx), middle_and(sides), None)
}

fn middle_and(sides: &[(Area, f32, &[&'static str])]) -> Vec<Start> {
    let mut parts = parts();
    parts.retain(|part| part.area == Area::Center);
    parts.extend(sides.iter().map(|(area, size, panels)| Start {
        area: *area,
        size: *size,
        panels: panels.to_vec(),
        hidden: false,
    }));
    parts
}

/// Moves the pointer on by this much. The button stays down.
fn moves_on(b: &Bench, dx: f32, dy: f32) {
    moves_in(&b.page, &b.cx, dx, dy);
}

/// As [`moves_on`], in the window of this page.
fn moves_in(page: &Page, all: &TestAppContext, dx: f32, dy: f32) {
    let mut cx = VisualTestContext::from_window(page.window(), all);
    let at = cx.update(|window, _| window.mouse_position());
    cx.simulate_mouse_move(at + gpui::point(px(dx), px(dy)), MouseButton::Left, Modifiers::default());
    cx.update(|window, cx| window.render_frame(cx));
    all.run_until_parked();
}

#[gpui::test]
fn a_divider_lets_go_when_a_panel_beside_it_closes(cx: &mut TestAppContext) {
    let b = measured(cx, 0.0, None);
    log_below_wide(&b);
    b.show("sample.files");
    docks(&b, "tab-sample.files", "panel-sample.log", "guide-bottom");
    let heights = || [WIDE, "sample.log"].map(|id| size_of(&b, &format!("panel-{id}")).1);
    let tops = [WIDE, "sample.log", "sample.files"].map(|id| b.page.bounds(&format!("panel-{id}")).unwrap().top());
    assert!(tops[0] < tops[1] && tops[1] < tops[2], "three below each other: {tops:?}");
    b.page.hold("divider-below", 0.0, 10.0);
    b.act(|dock, window, cx| dock.close(&["sample.files".into()], window, cx));
    let closed = heights();
    for by in [40.0, 400.0, -700.0] {
        moves_on(&b, 0.0, by);
        assert_eq!(heights(), closed, "nobody holds it any more");
    }
    b.page.release();
    b.show("sample.files");
    b.page.hold("divider-below", 0.0, 10.0);
    b.act(|dock, window, cx| dock.close(&["sample.files".into()], window, cx));
    b.show("sample.files");
    let back = heights();
    moves_on(&b, 0.0, 40.0);
    assert_eq!(heights(), back, "three again, but not the same ones");
    b.page.release();
    b.act(|dock, window, cx| dock.close(&["sample.files".into()], window, cx));
    let before = heights();
    b.page.drag("divider-below", 0.0, 30.0);
    assert!(is_near(heights()[0], before[0] + 30.0), "it can be taken again");
}

/// The side goes with its last panel. The one that comes back is another, though it stands at the same place.
#[gpui::test]
fn the_divider_of_a_side_lets_go_when_the_side_is_gone(cx: &mut TestAppContext) {
    let b = bench(cx);
    b.page.hold("divider-left", 10.0, 0.0);
    b.act(|dock, window, cx| dock.close(&["sample.files".into()], window, cx));
    assert!(!b.page.shows("divider-left"));
    moves_on(&b, 20.0, 0.0);
    b.show("sample.files");
    let back = b.width("panel-sample.files");
    moves_on(&b, 60.0, 0.0);
    assert!(is_near(b.width("panel-sample.files"), back), "nobody holds it any more");
    b.page.release();
    b.page.drag("divider-left", 40.0, 0.0);
    assert!(is_near(b.width("panel-sample.files"), back + 40.0), "it can be taken again");
}

/// Panels that ask for no size stand where the arrangement puts them: the left part 220 wide, the lower one 160 high, and the middle has the rest.
#[gpui::test]
fn panels_without_sizes_stand_where_the_arrangement_says(cx: &mut TestAppContext) {
    let b = bench(cx);
    let at = |id: &str| {
        let at = group_of(&b, id);
        [at.left(), at.top(), at.size.width, at.size.height].map(f32::from)
    };
    assert_eq!(at("sample.files"), [0.0, 0.0, 220.0, 760.0]);
    assert_eq!(at("sample.counter"), [220.0, 0.0, 846.0, 600.0]);
    assert_eq!(at("sample.log"), [220.0, 600.0, 846.0, 160.0]);
}

/// "Larger" covers the other groups, and the window gets another size meanwhile.
#[gpui::test]
fn smaller_again_gives_each_group_its_least_size(cx: &mut TestAppContext) {
    let b = measured(cx, 0.0, None);
    log_below_wide(&b);
    b.page.drag("divider-below", 0.0, -60.0);
    let before = heights(&b);
    b.page.click("larger-sample.wide");
    b.page.resize(1100.0, 400.0);
    b.page.click("smaller-sample.wide");
    let small = heights(&b);
    assert!(small.0 >= 220.0, "the upper one has its least size: {small:?}");
    b.page.click("larger-sample.wide");
    b.page.resize(1100.0, 760.0);
    b.page.click("smaller-sample.wide");
    let after = heights(&b);
    assert!(is_near(after.0, before.0) && is_near(after.1, before.1), "{before:?} {after:?}");
}

#[gpui::test]
fn a_side_that_is_folded_in_a_small_window_forgets_nothing(cx: &mut TestAppContext) {
    let b = measured(cx, 0.0, None);
    log_below_wide(&b);
    b.page.drag("divider-below", 0.0, -60.0);
    b.page.drag("divider-left", 100.0, 0.0);
    let (wide, before) = (size_of(&b, "panel-sample.wide").0, heights(&b));
    b.page.resize(360.0, 400.0);
    b.page.click("fold-left");
    assert!(!b.page.shows("panel-sample.wide"));
    b.page.resize(370.0, 410.0);
    b.page.click("fold-left");
    let saved = b.save();
    b.page.resize(1100.0, 760.0);
    let same = |b: &Bench, when: &str| {
        let after = heights(b);
        assert!(is_near(size_of(b, "panel-sample.wide").0, wide), "{when}");
        assert!(
            is_near(after.0, before.0) && is_near(after.1, before.1),
            "{when}: {before:?} {after:?}"
        );
    };
    same(&b, "in the large window");
    b.close();
    same(&measured(cx, 0.0, Some(saved)), "after the next start");
}

#[gpui::test]
fn a_panel_that_leaves_in_a_small_window_comes_back_with_its_size(cx: &mut TestAppContext) {
    for to in [Place::Hidden, Place::PoppedOut, Place::Closed] {
        let b = measured(cx, 0.0, None);
        b.page.drag("divider-left", 100.0, 0.0);
        b.page.resize(360.0, 500.0);
        assert!(size_of(&b, "panel-sample.wide").0 < 300.0);
        b.put(WIDE, to);
        b.page.resize(1100.0, 760.0);
        if to == Place::Closed {
            b.show(WIDE);
        } else {
            b.put(WIDE, Place::Docked);
        }
        let now = size_of(&b, "panel-sample.wide").0;
        assert!(is_near(now, 400.0), "a side, {to:?}: {now}");
        b.close();
        let b = measured(cx, 0.0, None);
        log_below_wide(&b);
        b.page.drag("divider-below", 0.0, -60.0);
        let before = heights(&b);
        b.page.resize(1100.0, 400.0);
        b.put("sample.log", to);
        b.page.resize(1100.0, 760.0);
        if to == Place::Closed {
            b.show("sample.log");
        } else {
            b.put("sample.log", Place::Docked);
        }
        let after = heights(&b);
        assert!(
            is_near(after.0, before.0) && is_near(after.1, before.1),
            "a group, {to:?}: {before:?} {after:?}"
        );
        b.close();
    }
}

#[gpui::test]
fn the_divider_between_two_groups_beside_each_other_stops_too(cx: &mut TestAppContext) {
    let first = bench(cx);
    let mut saved = with_split(&first.save(), [500.0, 300.0]);
    let text = saved["dock"]["center"]["children"][1].to_string().replace(TWO, WIDE);
    saved["dock"]["center"]["children"][1] = serde_json::from_str(&text).unwrap();
    let b = open(&first.cx, Some(saved));
    let widths = || [COUNTER, WIDE].map(|id| size_of(&b, &format!("panel-{id}")).0);
    let before = widths();
    b.page.drag("divider-beside", -40.0, 0.0);
    let after = widths();
    assert!(
        is_near(after[0], before[0] - 40.0) && is_near(after[1], before[1] + 40.0),
        "{before:?} {after:?}"
    );
    b.page.drag("divider-beside", 2000.0, 0.0);
    assert!(is_near(widths()[1], 180.0), "{:?}", widths());
    b.page.drag("divider-beside", -2000.0, 0.0);
    assert!(is_near(widths()[0], 100.0), "{:?}", widths());
}

/// Nobody sees the one behind, but a click on its tab shows it.
#[gpui::test]
fn a_side_has_room_for_the_panel_behind_too(cx: &mut TestAppContext) {
    let b = with_sides(cx, &[(Area::Left, 300.0, &["sample.files", WIDE])]);
    assert!(b.page.shows("panel-sample.files") && !b.page.shows("panel-sample.wide"));
    b.page.drag("divider-left", -900.0, 0.0);
    assert!(is_near(size_of(&b, "panel-sample.files").0, 180.0));
}

#[gpui::test]
fn two_sides_share_a_small_window_as_they_shared_the_large_one(cx: &mut TestAppContext) {
    let b = with_sides(
        cx,
        &[(Area::Left, 400.0, &["sample.files"]), (Area::Right, 200.0, &["sample.hints"])],
    );
    let widths = || ["sample.files", "sample.hints"].map(|id| size_of(&b, &format!("panel-{id}")).0);
    let before = widths();
    assert!(is_near(before[0], 400.0) && is_near(before[1], 200.0), "{before:?}");
    b.page.resize(460.0, 500.0);
    let [left, right] = widths();
    let middle = size_of(&b, "panel-sample.counter").0;
    assert!(left > right + 40.0 && right >= 98.0 && middle >= 98.0, "{left} {right} {middle}");
    b.page.resize(1100.0, 760.0);
    assert_eq!(widths(), before);
}

/// Far below its least height it closes. Its strip follows the pointer, and only then it opens.
#[gpui::test]
fn the_part_at_the_bottom_closes_and_opens_with_its_divider(cx: &mut TestAppContext) {
    let b = bench(cx);
    let middle = || size_of(&b, "panel-sample.counter").1;
    let open = middle();
    b.page.drag("divider-bottom", 0.0, 155.0);
    assert!(!b.page.shows("panel-sample.log"), "it is closed");
    let closed = middle();
    assert!(closed > open + 100.0, "{open} {closed}");
    b.page.drag("divider-bottom", 0.0, -2.0);
    assert!(
        !b.page.shows("panel-sample.log") && (middle() - closed).abs() < 4.0,
        "a small step doesn't open it"
    );
    b.page.drag("divider-bottom", 0.0, -120.0);
    assert!(b.page.shows("panel-sample.log"));
    let now = middle();
    assert!(
        (closed - 130.0..closed - 110.0).contains(&now),
        "it goes with the pointer: {closed} {now}"
    );
}

#[gpui::test]
fn a_file_with_a_damaged_size_still_opens(cx: &mut TestAppContext) {
    let first = bench(cx);
    for sizes in [[0.0, 300.0], [-40.0, 300.0], [1e30, 1.0]] {
        let b = open(&first.cx, Some(with_split(&first.save(), sizes)));
        for id in [COUNTER, TWO] {
            let wide = size_of(&b, &format!("panel-{id}")).0;
            assert!((98.0..1100.0).contains(&wide), "{sizes:?} {id}: {wide}");
        }
        b.close();
    }
}

/// The place of a whole group, its title included.
fn group_of(b: &Bench, id: &str) -> gpui::Bounds<gpui::Pixels> {
    let [title, panel] = ["title", "panel"].map(|part| b.page.bounds(&format!("{part}-{id}")).unwrap());
    title.union(&panel)
}

fn is_there(a: gpui::Bounds<gpui::Pixels>, b: gpui::Bounds<gpui::Pixels>) -> bool {
    let near = |a: gpui::Pixels, b: gpui::Pixels| (a - b).abs() < px(3.0);
    near(a.left(), b.left()) && near(a.right(), b.right()) && near(a.top(), b.top()) && near(a.bottom(), b.bottom())
}

/// The shade is the place that the panel takes, for each guide, also beside the icons of a hidden tool.
#[gpui::test]
fn a_panel_docks_where_the_shade_was(cx: &mut TestAppContext) {
    for guide in [
        "guide-left",
        "guide-right",
        "guide-top",
        "guide-bottom",
        "guide-edge-left",
        "guide-edge-right",
        "guide-edge-top",
        "guide-edge-bottom",
    ] {
        // The group from which it comes stays, so the others keep their places.
        let b = with_sides(
            cx,
            &[
                (Area::Left, 300.0, &["sample.log"]),
                (Area::Right, 300.0, &["sample.hints", "sample.files"]),
            ],
        );
        b.put("sample.log", Place::Hidden);
        holds_over(&b, "tab-sample.files", "panel-sample.counter", guide);
        let shade = b.page.bounds("shade").unwrap();
        assert!(b.page.shows("dragged"), "{guide}");
        b.page.release();
        assert!(!b.page.shows("shade") && !b.page.shows("dragged"), "{guide}");
        let now = group_of(&b, "sample.files");
        assert!(is_there(now, shade), "{guide}: {shade:?} {now:?}");
        b.close();
    }
}

/// A part that is folded opens when something is let go at its edge, and there the shade was.
#[gpui::test]
fn a_panel_docks_in_a_folded_part_where_the_shade_was(cx: &mut TestAppContext) {
    for (area, edge) in [(Area::Left, "left"), (Area::Bottom, "bottom")] {
        let b = with_sides(
            cx,
            &[
                (area, 300.0, &["sample.log"]),
                (Area::Right, 300.0, &["sample.hints", "sample.files"]),
            ],
        );
        b.page.click(&format!("fold-{edge}"));
        assert!(!b.page.shows("panel-sample.log"), "{edge}");
        holds_over(&b, "tab-sample.files", "panel-sample.counter", &format!("guide-edge-{edge}"));
        let shade = b.page.bounds("shade").unwrap();
        b.page.release();
        let now = group_of(&b, "sample.files");
        assert!(is_there(now, shade), "{edge}: {shade:?} {now:?}");
        assert!(b.page.shows("panel-sample.log"), "{edge}");
        b.close();
    }
}

/// The program closes the other document while this one is dragged. The middle keeps its last panel then too.
#[gpui::test]
fn what_changed_during_the_drag_is_asked_again(cx: &mut TestAppContext) {
    let b = bench(cx);
    let [one, two] = ["sample.draft#clean1", "sample.draft#clean2"];
    b.show(one).show(two);
    b.act(|dock, window, cx| dock.close(&["sample.counter".into(), one.into()], window, cx));
    b.show(one);
    holds_over(&b, &format!("tab-{one}"), &format!("panel-{one}"), "guide-right");
    b.act(|dock, window, cx| dock.close(&[two.into()], window, cx));
    // Beside every guide: it would get a window.
    moves_on(&b, 60.0, 60.0);
    b.page.release();
    assert_eq!(b.place(one), Place::Docked);
}

/// The program gives the panel a window while the person drags it to an edge where nothing stands. It is in one place only then.
#[gpui::test]
fn a_panel_that_got_a_window_during_the_drag_stays_there(cx: &mut TestAppContext) {
    let b = bench(cx);
    holds_over(&b, "title-sample.files", "panel-sample.counter", "guide-edge-right");
    b.act(|dock, window, cx| dock.put("sample.files", Place::PoppedOut, window, cx));
    b.page.release();
    assert_eq!(b.place("sample.files"), Place::PoppedOut);
    assert!(!b.page.shows("panel-sample.files"), "not in the dock as well");
}

#[gpui::test]
fn a_title_takes_all_its_tabs_along_and_a_tab_goes_alone(cx: &mut TestAppContext) {
    let b = with_sides(cx, &[(Area::Left, 300.0, &["sample.files", "sample.log", "sample.hints"])]);
    b.page.click("tab-sample.log");
    docks(&b, "title-sample.log", "panel-sample.counter", "guide-right");
    assert!(!b.page.shows("fold-left"), "nothing is left at the left");
    assert!(b.page.shows("panel-sample.log"), "the one in front stays in front");
    let left = |id: &str| b.page.bounds(&format!("tab-{id}")).unwrap().left();
    assert!(left("sample.files") < left("sample.log") && left("sample.log") < left("sample.hints"));
    docks(&b, "tab-sample.files", "panel-sample.counter", "guide-edge-left");
    assert!(b.page.shows("panel-sample.files") && b.page.shows("fold-left"));
    assert!(
        b.page.shows("tab-sample.log") && b.page.shows("tab-sample.hints"),
        "the others stay"
    );
}

/// Documents stand in the middle only. Their tabs change their order along the row.
#[gpui::test]
fn a_document_docks_in_the_middle_only(cx: &mut TestAppContext) {
    let b = bench(cx);
    let [one, two] = ["sample.draft#clean1", "sample.draft#clean2"];
    b.show(one).show(two);
    let left = |id: &str| b.page.bounds(&format!("tab-{id}")).unwrap().left();
    assert!(left(one) < left(two));
    b.page.drag(&format!("tab-{two}"), f32::from(left(one) - left(two)), 4.0);
    assert!(left(two) < left(one), "along the row");
    let tab = format!("tab-{two}");
    let [from, to] = [&tab, "panel-sample.files"].map(|name| b.page.bounds(name).unwrap().center());
    b.page.hold(&tab, (to.x - from.x).into(), (to.y - from.y).into());
    assert!(!b.page.shows("guide-join") && !b.page.shows("guide-edge-left"), "not over a tool");
    b.page.press("escape").release();
    assert_eq!(b.place(two), Place::Docked);
    docks(&b, &tab, &format!("panel-{two}"), "guide-right");
    assert!(b.page.shows(&format!("panel-{one}")) && b.page.shows(&format!("panel-{two}")));
}

#[gpui::test]
fn escape_and_a_lost_button_change_nothing(cx: &mut TestAppContext) {
    let b = bench(cx);
    for way in ["escape", "lost"] {
        let before = b.save();
        holds_over(&b, "title-sample.files", "panel-sample.counter", "guide-left");
        if way == "escape" {
            b.page.press("escape");
        } else {
            let mut cx = VisualTestContext::from_window(b.page.window(), &b.cx);
            let at = cx.update(|window, _| window.mouse_position());
            cx.simulate_mouse_move(at, None, Modifiers::default());
        }
        assert!(!b.page.shows("shade") && !b.page.shows("dragged"), "{way}");
        b.page.release();
        assert_eq!(b.save(), before, "{way}");
    }
}

/// Beside the guides, and with the key also on one of them.
#[gpui::test]
fn a_panel_let_go_beside_the_guides_gets_a_window_there(cx: &mut TestAppContext) {
    let b = bench(cx);
    let main = b.page.frame();
    b.page.drag("title-sample.files", 250.0, 200.0);
    assert_eq!(b.place("sample.files"), Place::PoppedOut);
    let own = Page::new("own", b.window_of("sample.files").unwrap(), &b.cx).frame();
    assert!(
        own.left() > main.left() + px(200.0) && own.top() > main.top() + px(150.0),
        "{main:?} {own:?}"
    );
    b.put("sample.files", Place::Docked);
    holds_over(&b, "title-sample.files", "panel-sample.counter", "guide-left");
    let mut cx = VisualTestContext::from_window(b.page.window(), &b.cx);
    let key = b.cx.read(Modifiers::secondary_key);
    cx.simulate_modifiers_change(key);
    cx.update(|window, cx| window.render_frame(cx));
    assert!(!b.page.shows("guide-left") && !b.page.shows("shade"));
    let at = cx.update(|window, _| window.mouse_position());
    cx.simulate_mouse_up(at, MouseButton::Left, key);
    b.cx.run_until_parked();
    assert_eq!(b.place("sample.files"), Place::PoppedOut);
}

/// A double click of the left button, with these keys down.
fn clicks_twice(page: &Page, all: &TestAppContext, name: &str, key: Modifiers) {
    let at = page.bounds(name).unwrap().center();
    let mut cx = VisualTestContext::from_window(page.window(), all);
    for click_count in [1, 2] {
        cx.simulate_event(gpui::MouseDownEvent {
            button: MouseButton::Left,
            position: at,
            modifiers: key,
            click_count,
            first_mouse: false,
        });
        cx.simulate_event(gpui::MouseUpEvent {
            button: MouseButton::Left,
            position: at,
            modifiers: key,
            click_count,
        });
    }
    all.run_until_parked();
}

#[gpui::test]
fn a_double_click_with_the_key_gives_a_panel_its_window(cx: &mut TestAppContext) {
    let b = bench(cx);
    clicks_twice(&b.page, &b.cx, "name-sample.files", Modifiers::default());
    assert_eq!(b.place("sample.files"), Place::Docked, "a plain one does nothing");
    clicks_twice(&b.page, &b.cx, "name-sample.files", b.cx.read(Modifiers::secondary_key));
    assert_eq!(b.place("sample.files"), Place::PoppedOut);
}

const THREE: [&str; 3] = ["sample.files", "sample.log", "sample.hints"];

/// Three tools in one window: the files at the left and the two others, with the log in front, as tabs at the right.
fn two_groups(b: &Bench) -> Page {
    b.page.click("tab-sample.log");
    b.page.drag("title-sample.log", 400.0, 300.0);
    let out = Page::new("out", b.window_of("sample.log").expect("the group has a window"), &b.cx);
    holds_in(&out, &b.cx, "tab-sample.files", "panel-sample.log", "guide-left");
    out.release();
    b.cx.run_until_parked();
    out
}

/// Three tools as tabs at the left side.
const AT_LEFT: (Area, f32, &[&str]) = (Area::Left, 300.0, &THREE);

fn three(cx: &TestAppContext) -> Bench {
    with_sides(cx, &[AT_LEFT])
}

fn title_of(b: &Bench, page: &Page) -> String {
    VisualTestContext::from_window(page.window(), &b.cx)
        .window_title()
        .unwrap_or_default()
}

#[gpui::test]
fn a_title_let_go_beside_the_guides_gives_all_its_tabs_one_window(cx: &mut TestAppContext) {
    let b = three(cx);
    b.page.click("tab-sample.log");
    let before = b.save();
    b.page.drag("title-sample.log", 400.0, 300.0);
    let window = b.window_of("sample.log").expect("they have a window");
    assert_eq!(THREE.map(|id| b.window_of(id)), [Some(window); 3]);
    assert!(!b.page.shows("fold-left"), "nothing is left at the left");
    let out = Page::new("out", window, &b.cx);
    assert!(
        out.shows("panel-sample.log") && !out.shows("panel-sample.files"),
        "the one in front stays so"
    );
    let left = |id: &str| out.bounds(&format!("tab-{id}")).unwrap().left();
    assert!(left(THREE[0]) < left(THREE[1]) && left(THREE[1]) < left(THREE[2]));
    assert_eq!(title_of(&b, &out), "Log");
    assert!(!out.shows("title-sample.log"), "the title bar names it already");
    out.click("dock-window");
    b.cx.run_until_parked();
    assert_eq!(b.cx.windows(), [b.page.window()]);
    assert_eq!(b.save()["dock"], before["dock"], "all stand where they were");
}

#[gpui::test]
fn a_window_with_two_groups_comes_back_from_a_file(cx: &mut TestAppContext) {
    let b = three(cx);
    let out = two_groups(&b);
    assert!(out.shows("panel-sample.files") && out.shows("panel-sample.log"));
    assert_eq!(title_of(&b, &out), "Files, Log");
    let at = |page: &Page| ["sample.files", "sample.log"].map(|id| page.bounds(&format!("panel-{id}")).unwrap());
    let (was, saved) = (at(&out), b.save());
    assert!(was[0].right() <= was[1].left(), "{was:?}");
    let again = open(&b.cx, Some(saved.clone()));
    let window = again.window_of("sample.files").expect("it opens again");
    assert_eq!(THREE.map(|id| again.window_of(id)), [Some(window); 3]);
    let other = Page::new("again", window, &b.cx);
    assert_eq!((at(&other), other.frame()), (was, out.frame()));
    assert_eq!(again.save()["windows"], saved["windows"]);
    other.click("dock-window");
    b.cx.run_until_parked();
    assert_eq!(THREE.map(|id| again.place(id)), [Place::Docked; 3]);
}

/// One panel leaves, and the others stay. It comes back beside them, also after it was closed.
#[gpui::test]
fn a_panel_closes_and_opens_in_its_window_with_others(cx: &mut TestAppContext) {
    let b = three(cx);
    let out = two_groups(&b);
    let window = Some(out.window());
    let was = out.bounds("panel-sample.files").unwrap();
    let in_it = |f: &dyn Fn(&mut Dock, &mut Window, &mut Context<Dock>)| {
        let done =
            b.cx.clone()
                .update_window(out.window(), |_, window, cx| b.dock.update(cx, |dock, cx| f(dock, window, cx)));
        done.unwrap().unwrap();
        b.cx.run_until_parked();
    };
    in_it(&|_, window, _| window.activate_window());
    out.click("panel-sample.log").click("panel-sample.files");
    in_it(&|dock, window, cx| assert!(dock.close_current(window, cx)));
    assert_eq!(THREE.map(|id| b.window_of(id)), [None, window, window]);
    assert_eq!(b.place("sample.files"), Place::Closed);
    assert!(out.has_keyboard(), "the panel used before has it");
    b.show("sample.files");
    assert_eq!(b.window_of("sample.files"), window);
    assert_eq!(out.bounds("panel-sample.files"), Some(was));
    out.click("dock-sample.files");
    b.cx.run_until_parked();
    assert_eq!(THREE.map(|id| b.place(id)), [Place::Docked, Place::PoppedOut, Place::PoppedOut]);
    assert!(b.page.shows("panel-sample.files"));
}

/// The X asks once for everything in the window. With "no" nothing has changed.
#[gpui::test]
fn the_x_of_a_window_with_more_panels_asks_once_and_closes_them_all(cx: &mut TestAppContext) {
    let b = bench(cx);
    b.show(ONE).show(OTHER);
    b.act(|dock, window, cx| {
        dock.close(&[COUNTER.into()], window, cx);
        dock.put("sample.log", Place::PoppedOut, window, cx);
    });
    let out = Page::new("out", b.window_of("sample.log").unwrap(), &b.cx);
    // The dock doesn't put two documents into one window by a gesture of this step, so the file does.
    let mut saved = b.save();
    let tabs = saved["dock"]["center"]["children"][0]["children"].as_array().unwrap().clone();
    let drafts: Vec<_> = tabs.into_iter().filter(|tab| tab.to_string().contains("sample.draft#")).collect();
    assert_eq!(drafts.len(), 2, "{saved}");
    saved["windows"][0]["dock"]["center"]["children"][0]["children"] = json!(drafts);
    saved["dock"]["center"]["children"] = json!([]);
    out.vanish();
    let b = open(&b.cx, Some(saved));
    for answer in ["escape", "discard-panels"] {
        let window = b.window_of(ONE).expect("it is in the window");
        assert_eq!(b.window_of(OTHER), Some(window));
        let out = Page::new("both", window, &b.cx);
        let tabs = || [ONE, OTHER].map(|id| out.bounds(&format!("tab-{id}")).expect("its tab is seen"));
        let before = tabs();
        assert!(!out.click_close());
        let question = b.question(window).expect("both are unsaved");
        if answer == "escape" {
            question.press(answer);
        } else {
            question.click(answer);
        }
        b.cx.run_until_parked();
        assert!(b.question(window).is_none(), "one question");
        if answer == "escape" {
            assert_eq!([ONE, OTHER].map(|id| b.window_of(id)), [Some(window); 2]);
            assert_eq!(tabs(), before, "nothing has changed");
        }
    }
    assert_eq!([ONE, OTHER].map(|id| b.place(id)), [Place::Closed; 2]);
    b.show(ONE).show(OTHER);
    assert!(b.window_of(ONE).is_some());
    assert_eq!(b.window_of(ONE), b.window_of(OTHER), "each opens where it last was");
}

#[gpui::test]
fn a_window_that_the_system_closes_puts_all_its_panels_back(cx: &mut TestAppContext) {
    let b = three(cx);
    let before = b.save();
    let out = two_groups(&b);
    out.vanish();
    assert_eq!(THREE.map(|id| b.place(id)), [Place::Docked; 3]);
    let order = |saved: &Value| {
        let mut ids = Vec::new();
        ids_in(&saved["dock"]["left_dock"]["panel"], &mut ids);
        ids
    };
    assert_eq!(order(&b.save()), order(&before));
    assert_eq!(b.cx.windows(), [b.page.window()]);
}

#[gpui::test]
fn a_double_click_with_the_key_docks_what_was_pulled_out(cx: &mut TestAppContext) {
    let b = three(cx);
    let key = b.cx.read(Modifiers::secondary_key);
    let out = two_groups(&b);
    clicks_twice(&out, &b.cx, "tab-sample.hints", key);
    assert_eq!(THREE.map(|id| b.place(id)), [Place::PoppedOut, Place::PoppedOut, Place::Docked]);
    clicks_twice(&b.page, &b.cx, "name-sample.hints", key);
    assert_ne!(b.window_of("sample.hints"), Some(out.window()), "a window of its own");
    clicks_twice(&out, &b.cx, "name-sample.files", key);
    assert_eq!(THREE.map(|id| b.place(id)), [Place::Docked, Place::PoppedOut, Place::PoppedOut]);
}

/// The small button takes its whole group along, as the minus does in the main window. The one in the title bar takes all.
#[gpui::test]
fn a_group_goes_back_and_then_the_rest(cx: &mut TestAppContext) {
    let b = three(cx);
    let out = two_groups(&b);
    out.click("dock-sample.log");
    b.cx.run_until_parked();
    assert_eq!(THREE.map(|id| b.place(id)), [Place::PoppedOut, Place::Docked, Place::Docked]);
    assert!(b.page.shows("panel-sample.log"), "the one in front stays so");
    out.click("dock-window");
    b.cx.run_until_parked();
    assert_eq!(THREE.map(|id| b.place(id)), [Place::Docked; 3]);
}

/// Its groups move within the window, and one of them gets a window of its own.
#[gpui::test]
fn in_a_pulled_out_window_only_a_part_of_it_can_leave(cx: &mut TestAppContext) {
    let b = three(cx);
    let out = two_groups(&b);
    holds_in(&out, &b.cx, "title-sample.files", "panel-sample.log", "guide-join");
    assert!(!out.shows("guide-edge-left"), "it has no parts at its edges");
    out.release();
    b.cx.run_until_parked();
    assert!(out.shows("tab-sample.files") && out.shows("tab-sample.log"), "one group again");
    out.drag("tab-sample.files", 30.0, -90.0);
    b.cx.run_until_parked();
    let own = b.window_of("sample.files").expect("it has a window");
    assert!(own != out.window(), "another one");
    let own = Page::new("own", own, &b.cx);
    own.click("panel-sample.files");
    b.act(|dock, window, cx| dock.close(&["sample.hints".into()], window, cx));
    assert_eq!(b.window_of("sample.log"), Some(out.window()));
    assert_eq!(b.cx.windows().len(), 3);
}

/// The program takes a panel back before the window with it and two others is there.
#[gpui::test]
fn a_panel_that_leaves_while_its_window_opens_is_not_in_it(cx: &mut TestAppContext) {
    let b = three(cx);
    two_groups(&b);
    let saved = b.save();
    b.act(|dock, window, cx| {
        dock.rearrange(middle_and(&[AT_LEFT]), Some(&saved), window, cx);
        dock.put("sample.files", Place::Docked, window, cx);
    });
    b.cx.run_until_parked();
    assert_eq!(THREE.map(|id| b.place(id)), [Place::Docked, Place::PoppedOut, Place::PoppedOut]);
    assert_eq!(b.cx.windows().len(), 2);
    assert!(b.page.shows("panel-sample.files"));
    let out = Page::new("out", b.window_of("sample.log").unwrap(), &b.cx);
    assert!(out.shows("panel-sample.log") && !out.shows("panel-sample.files"));
    assert_eq!(title_of(&b, &out), "Log");
}

/// GPUI Kit gives the keyboard to the neighbour in the same tabs. The person used another group before.
#[gpui::test]
fn the_panel_used_before_in_the_same_window_gets_the_keyboard(cx: &mut TestAppContext) {
    let b = three(cx);
    let out = two_groups(&b);
    // GPUI tells of the keyboard only in the window in front.
    VisualTestContext::from_window(out.window(), &b.cx).update(|window, _| window.activate_window());
    out.click("panel-sample.files").click("panel-sample.log");
    let closes = |id: &str| {
        let done = b.cx.clone().update_window(out.window(), |_, window, cx| {
            b.dock.update(cx, |dock, cx| dock.close_current(window, cx))
        });
        assert!(done.unwrap().unwrap());
        b.cx.run_until_parked();
        assert_eq!(b.place(id), Place::Closed, "{id}");
    };
    closes("sample.log");
    closes("sample.files");
    assert_eq!(b.window_of("sample.hints"), Some(out.window()));
}

/// The person works in the window of a panel. A message for the window of its dock is seen from there, and one for another window isn't.
#[gpui::test]
fn the_window_of_a_panel_stands_for_the_window_of_its_dock(cx: &mut TestAppContext) {
    let bench = bench(cx);
    let other = open(&bench.cx, None);
    assert!(other.page.window() != bench.page.window());
    let system = Arc::new(notices::FakeToaster::default());
    let program = notices::Program {
        show: Box::new(|_| {}),
        actions: vec![],
        settings: notices::SharedOsSettings::new(notices::OsSettings::default()),
        list: None,
        file: None,
        clock: Arc::new(notices::SystemClock),
    };
    let toaster = system.clone();
    bench.cx.update(|cx| notices::start(program, toaster, cx));
    let panel = bench.popped_out("sample.log").window();
    bench
        .cx
        .update(|cx| panel.update(cx, |_, window, _| window.activate_window()))
        .unwrap();
    bench.cx.run_until_parked();
    for (window, shown) in [("main-0", 0), ("main-1", 1)] {
        let (scope, severity) = (notices::NoticeScope::App, notices::NoticeSeverity::Error);
        let new = notices::NewNotice::new(window, "app", severity, "It is done", scope);
        bench.cx.update(|cx| {
            let window = windows::opening(window, cx).unwrap();
            notices::post_in(window, new, cx);
        });
        assert_eq!(system.shown().len(), shown, "{window}");
    }
}
