//! A board in a window: arranged with the pointer and the keyboard, stored, and with a keeper of its own.

use gpui::component::IconName;
use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use gpui::{
    AnyElement, App, AppContext, Bounds, Context, Entity, InteractiveElement, IntoElement, ParentElement, Pixels, Render, SharedString,
    Styled, Task, TestAppContext, VisualTestContext, WeakEntity, Window, WindowOptions, div, px,
};
use jiff::tz::TimeZone;
use paddock_desktop::board::{Board, InView, Keeper, Options, Tiles, View};
use paddock_desktop::{dialogs, layout, windows};
use paddock_widgets::{
    Breakpoint, Catalogue, Cells, Dir, Edit, GridGesture, Kind, KindSpec, Placement, PlacementId, Preset, PresetId, Progress, Rect,
    Refresh, Size, SizeRule, Steps, Stored, Surface, Widget, WidgetAction, WidgetError, WidgetState, view,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
enum Part {
    Load,
    Memory,
    Note { name: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum PartKind {
    Load,
    Memory,
    Note,
}

impl Widget for Part {
    type Kind = PartKind;

    fn kind(&self) -> PartKind {
        match self {
            Self::Load => PartKind::Load,
            Self::Memory => PartKind::Memory,
            Self::Note { .. } => PartKind::Note,
        }
    }

    fn validate(&self) -> Result<(), String> {
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
enum OnlyOne {
    Dashboard,
}

struct Parts;

const fn kind(kind: PartKind, title: &'static str, max_instances: u8) -> Kind<Parts> {
    KindSpec {
        kind,
        title,
        summary: "",
        icon: "",
        size: SizeRule {
            widths: Steps::Range { min: 2, max: 12 },
            heights: Steps::Range { min: 2, max: 20 },
            default: Size { w: 4, h: 5 },
        },
        max_instances,
        refresh: Refresh::Live,
    }
}

const KINDS: &[Kind<Parts>] = &[
    kind(PartKind::Load, "Load", 1),
    kind(PartKind::Memory, "Memory", 1),
    kind(PartKind::Note, "Note", 40),
];

fn id(name: &str) -> PlacementId {
    PlacementId::new(name).unwrap()
}

fn note(name: &str) -> Part {
    Part::Note { name: name.into() }
}

fn placed(name: &str, x: u8, y: u16, widget: Part) -> Placement<Part, Cells> {
    let rect = Rect { x, y, w: 4, h: 5 };
    Placement {
        id: id(name),
        place: Cells { rect },
        widget,
    }
}

impl Catalogue for Parts {
    type SurfaceId = OnlyOne;
    type Widget = Part;
    type Place = Cells;

    const BREAKPOINTS: &'static [Breakpoint] = &[Breakpoint { min: 840, columns: 12 }, Breakpoint { min: 0, columns: 1 }];
    const SURFACE_ID: OnlyOne = OnlyOne::Dashboard;
    const SURFACE: Surface = Surface {
        noun: "dashboard",
        schema_version: 1,
        columns: 12,
        max_placements: 40,
        min_placements: 0,
        max_user_presets: 2,
        max_preset_placements: 40,
        max_bytes: 64 * 1024,
    };

    fn kinds() -> &'static [Kind<Self>] {
        KINDS
    }

    fn defaults() -> Vec<Placement<Part, Cells>> {
        vec![
            placed("load", 0, 0, Part::Load),
            placed("memory", 4, 0, Part::Memory),
            placed("note", 0, 5, note("A")),
        ]
    }

    fn presets() -> Vec<Preset<Part, Cells>> {
        vec![Preset {
            id: PresetId::new("only-load").unwrap(),
            name: "Only load".into(),
            builtin: true,
            placements: vec![placed("load", 0, 0, Part::Load)],
        }]
    }
}

type State = WidgetState<SharedString, &'static str>;

/// What the program would know, and what it was asked and told.
#[derive(Default)]
struct Known {
    states: RefCell<BTreeMap<String, State>>,
    asked: RefCell<Vec<String>>,
    acted: RefCell<Vec<&'static str>>,
    /// The height of what a widget draws.
    high: Cell<f32>,
    /// How often the pointer moved over what a widget draws.
    touched: Cell<u32>,
}

struct Program(Rc<Known>);

impl Tiles for Program {
    type Catalogue = Parts;
    type Value = SharedString;
    type Action = &'static str;

    fn icon(&self, _: PartKind) -> IconName {
        IconName::Info
    }

    fn title(&self, widget: &Part, usual: &str) -> SharedString {
        match widget {
            Part::Note { name } => format!("{usual} {name}").into(),
            _ => usual.to_owned().into(),
        }
    }

    fn state(&self, id: &PlacementId, _: &Part, _: &App) -> Option<State> {
        self.0.asked.borrow_mut().push(id.to_string());
        self.0.states.borrow().get(id.as_str()).cloned()
    }

    fn draw(&self, id: &PlacementId, _: &Part, value: &SharedString, _: &mut Window, _: &mut App) -> AnyElement {
        let name = format!("value-{id}");
        let high = px(self.0.high.get().max(20.0));
        let known = self.0.clone();
        div()
            .on_mouse_move(move |_, _, _| known.touched.set(known.touched.get() + 1))
            .debug_selector(move || name)
            .h(high)
            .child(value.clone())
            .into_any_element()
    }

    fn act(&mut self, action: &'static str, _: &mut Window, _: &mut Context<Board<Self>>) {
        self.0.acted.borrow_mut().push(action);
    }

    fn fresh(&self, kind: PartKind) -> Part {
        match kind {
            PartKind::Load => Part::Load,
            PartKind::Memory => Part::Memory,
            PartKind::Note => note("new"),
        }
    }

    fn has_options(&self, kind: PartKind) -> bool {
        kind == PartKind::Note
    }
}

struct Shown {
    cx: TestAppContext,
    page: Page,
    board: WeakEntity<Board<Program>>,
    known: Rc<Known>,
    in_view: Rc<RefCell<Vec<Vec<String>>>>,
    options: Rc<RefCell<Vec<String>>>,
}

/// A window has this place in it, as a frame brings it.
struct Whole(Entity<Board<Program>>);

impl Render for Whole {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(gpui::focus::base(window, cx)).child(self.0.clone())
    }
}

fn show(cx: &TestAppContext, make: impl FnOnce(Program, &mut Context<Board<Program>>) -> Board<Program> + 'static) -> Shown {
    let known = Rc::<Known>::default();
    let program = Program(known.clone());
    let place = Rc::new(RefCell::new(None));
    let made = place.clone();
    let cx = start(cx, Look::new(Accent::GRAPHITE), |cx| {
        cx.set_reduce_motion(true);
        drop(windows::show("main", WindowOptions::default(), cx, move |_, cx| {
            let board = cx.new(|cx| make(program, cx).in_zone(TimeZone::UTC));
            *made.borrow_mut() = Some(board.clone());
            cx.new(|_| Whole(board))
        }));
    });
    let board: Entity<Board<Program>> = place.borrow_mut().take().unwrap();
    let in_view = Rc::<RefCell<Vec<Vec<String>>>>::default();
    let options = Rc::<RefCell<Vec<String>>>::default();
    let (seen, chosen) = (in_view.clone(), options.clone());
    cx.update(|cx| {
        cx.subscribe(&board, move |_, InView(ids): &InView, _| {
            seen.borrow_mut().push(ids.iter().map(ToString::to_string).collect());
        })
        .detach();
        cx.subscribe(&board, move |_, Options(id): &Options, _| chosen.borrow_mut().push(id.to_string()))
            .detach();
    });
    cx.run_until_parked();
    let page = Page::new("main", cx.read(|cx| windows::get("main", cx)).unwrap(), &cx);
    page.resize(1000.0, 600.0);
    cx.update(|cx| windows::to_front("main", cx));
    cx.run_until_parked();
    Shown {
        cx,
        page,
        board: board.downgrade(),
        known,
        in_view,
        options,
    }
}

/// Kept with the windows, in this file or in none.
fn kept(cx: &TestAppContext, file: Option<&Path>) -> Shown {
    let file: Option<PathBuf> = file.map(Path::to_owned);
    show(cx, move |program, cx| {
        layout::start_with(file, cx);
        Board::kept("main", program, cx)
    })
}

impl Shown {
    fn at(&self, name: &str) -> Bounds<Pixels> {
        let found = self.page.bounds(&format!("board-widget-{name}"));
        found.unwrap_or_else(|| panic!("no widget {name}"))
    }

    /// The corner and size of a widget in cells, in a window of 1000 pixels.
    fn cells(&self, name: &str) -> (i32, i32, i32, i32) {
        let (at, all) = (self.at(name), self.page.bounds("board-scroll").unwrap());
        let gap = 16.0;
        let (column, row) = ((1000.0 - 11.0 * gap) / 12.0 + gap, 24.0 + gap);
        let cells = |v: Pixels, one: f32| (f32::from(v) / one).round() as i32;
        (
            cells(at.left() - all.left(), column),
            cells(at.top() - all.top(), row),
            cells(at.size.width + px(gap), column),
            cells(at.size.height + px(gap), row),
        )
    }

    fn edit(&self) {
        self.page.click("board-edit");
        assert!(self.page.shows("board-done"));
    }

    fn with(&self, does: impl FnOnce(&mut Board<Program>, &mut Context<Board<Program>>)) {
        self.cx.update(|cx| self.board.update(cx, does)).unwrap();
        self.cx.run_until_parked();
    }

    fn change(&self, edit: Edit<Part>) {
        self.with(|b, cx| b.edit(edit, cx));
    }

    fn say(&self, name: &str, state: State) {
        self.known.states.borrow_mut().insert(name.into(), state);
        self.with(|_, cx| cx.notify());
    }

    /// What a screen reader hears of the board, in one text.
    #[track_caller]
    fn hears(&self, words: &str) {
        let mut window = VisualTestContext::from_window(self.page.window(), &self.cx);
        window.simulate_accessibility_activation();
        self.page.shows("board");
        let heard = window.update(|w, _| w.debug_a11y_tree_json()).unwrap().to_string();
        assert!(heard.contains(words), "not {words:?}, but {heard}");
    }

    fn dialog(&self) -> Page {
        let dialog = self.cx.read(|cx| dialogs::blocking(self.page.window().window_id(), cx));
        Page::new("dialog", dialog.expect("no dialog"), &self.cx)
    }

    /// `n` more notes, three in a row.
    fn fill(&self, n: usize) {
        for _ in 0..n {
            let widget = note("more");
            self.change(Edit::Add {
                widget,
                span: None,
                at: None,
            });
        }
        self.page.scroll("board-scroll", 0.0, 100_000.0);
    }

    /// Time for a keeper that answers late.
    fn later(&self) {
        for _ in 0..4 {
            self.cx.executor().advance_clock(Duration::from_millis(100));
            self.cx.run_until_parked();
        }
    }
}

fn ready(text: &str) -> State {
    WidgetState::Ready {
        value: text.to_owned().into(),
        as_of: 0,
        stale_since: None,
    }
}

#[gpui::test(iterations = 20)]
fn the_keyboard_arranges_and_the_board_says_what_it_did(cx: &mut TestAppContext) {
    let app = kept(cx, None);
    assert_eq!(app.cells("load"), (0, 0, 4, 5));
    app.page.press("tab tab right");
    assert_eq!(app.cells("load").0, 0, "without the mode the keys do nothing");
    app.edit();
    // The first widget has the focus.
    app.page.press("right");
    assert_eq!((app.cells("memory"), app.cells("load")), ((0, 0, 4, 5), (4, 0, 4, 5)));
    app.hears("Load moved, after Memory. Position 2 of 3.");
    app.page.press("shift-down");
    assert_eq!(app.cells("load"), (4, 0, 4, 6));
    app.hears("Load is now 4 by 6.");
    app.page.press("home home");
    assert_eq!(app.cells("load").0, 0);
    app.hears("Load is already the first.");
    app.page.press("secondary-z secondary-z secondary-z");
    assert_eq!((app.cells("load"), app.cells("memory")), ((0, 0, 4, 5), (4, 0, 4, 5)));
    app.page.press("secondary-shift-z");
    assert_eq!(app.cells("load"), (4, 0, 4, 5));
    app.page.press("escape");
    assert!(app.page.shows("board-edit"));
}

#[gpui::test(iterations = 20)]
fn a_dragged_widget_takes_its_place_when_the_person_lets_go(cx: &mut TestAppContext) {
    let app = kept(cx, None);
    app.edit();
    app.page.hold("board-over-load", 340.0, 6.0);
    assert!(app.page.shows("board-goal") && app.page.shows("board-size-load"));
    assert_eq!(app.cells("memory").0, 0, "the other one gives way at once");
    let goal = app.page.bounds("board-goal").unwrap();
    app.page.release();
    assert_eq!(app.at("load"), goal);
    assert!(!app.page.shows("board-goal"));
    // Escape puts everything back.
    app.page.hold("board-over-load", -340.0, 6.0).press("escape").release();
    assert_eq!((app.cells("memory").0, app.cells("load").0), (0, 4));
    assert!(app.page.shows("board-done"), "only the drag ended");
    // A click and a small slip change nothing and say nothing.
    app.page.hold("board-over-load", 2.0, 1.0);
    assert!(!app.page.shows("board-goal"), "a click that slips a little takes nothing up");
    app.page.release().drag("board-over-load", 12.0, 5.0);
    assert!(!app.page.shows("board-said"));
    assert_eq!(app.cells("load").0, 4);
}

#[gpui::test(iterations = 20)]
fn a_widget_is_resized_at_its_edges_and_never_leaves_the_board(cx: &mut TestAppContext) {
    let app = kept(cx, None);
    app.edit();
    app.page.drag("board-corner-memory", 170.0, 80.0);
    assert_eq!(app.cells("memory"), (4, 0, 6, 7));
    app.page.drag("board-right-memory", 900.0, 300.0);
    assert_eq!(app.cells("memory"), (4, 0, 8, 7));
    app.page.drag("board-bottom-memory", 300.0, -120.0);
    assert_eq!(app.cells("memory"), (4, 0, 8, 4));
    // Never smaller than its kind can be.
    app.page.drag("board-corner-memory", -900.0, -900.0);
    assert_eq!(app.cells("memory"), (4, 0, 2, 2));
}

#[gpui::test(iterations = 20)]
fn a_drag_ends_when_nobody_heard_the_button(cx: &mut TestAppContext) {
    let app = kept(cx, None);
    app.edit();
    app.page.hold("board-over-load", 340.0, 6.0).point_at("board-widget-note", 0.0, 0.0);
    assert!(!app.page.shows("board-goal"));
    assert_eq!(app.cells("load").0, 4);
}

#[gpui::test(iterations = 20)]
fn only_a_widget_in_view_is_drawn_and_asked_for(cx: &mut TestAppContext) {
    let app = kept(cx, None);
    app.fill(27);
    for n in 2..=28 {
        app.known.states.borrow_mut().insert(format!("note-{n}"), ready("x"));
    }
    app.known.asked.borrow_mut().clear();
    app.with(|_, cx| cx.notify());
    assert!(!app.page.shows("value-note-28"));
    let mut first = app.in_view.borrow().last().unwrap().clone();
    let mut asked = app.known.asked.borrow().clone();
    asked.sort();
    asked.dedup();
    first.sort();
    assert_eq!(asked, first);
    assert!(first.contains(&"load".into()) && first.len() < 15, "{first:?}");
    // Its place is there, for the keyboard and a screen reader.
    assert!(app.page.bounds("board-widget-note-28").is_some());
    app.hears("position 30 of 30");
    app.page.scroll("board-scroll", 0.0, -100_000.0);
    assert!(app.page.shows("value-note-28"));
    let last = app.in_view.borrow().last().unwrap().clone();
    assert!(last.contains(&"note-28".into()) && !last.contains(&"load".into()), "{last:?}");
    // When the board is shorter it is not scrolled beyond its end, not even for a moment.
    app.in_view.borrow_mut().clear();
    app.change(Edit::ResetToDefaults);
    assert_eq!(*app.in_view.borrow(), [["load", "memory", "note"]]);
    assert_eq!(app.cells("load").1, 0);
}

#[gpui::test]
fn the_keyboard_reaches_a_widget_out_of_sight(cx: &mut TestAppContext) {
    let app = kept(cx, None);
    app.fill(27);
    app.page.press("shift-tab");
    let view = app.page.bounds("board-scroll").unwrap();
    let last = app.at("note-28");
    assert!(
        last.bottom() <= view.bottom() + px(1.0) && last.top() >= view.top(),
        "{last:?} {view:?}"
    );
    assert!(app.page.shows("focus-ring"));
}

#[gpui::test]
fn near_the_edge_the_board_goes_along_with_the_drag(cx: &mut TestAppContext) {
    let app = kept(cx, None);
    app.fill(27);
    app.edit();
    let view = app.page.bounds("board-scroll").unwrap();
    let from = app.page.bounds("board-over-load").unwrap().center().y;
    app.page.hold("board-over-load", 0.0, f32::from(view.bottom() - from) - 2.0);
    let before = app.at("note-28").top();
    for _ in 0..20 {
        app.cx.executor().advance_clock(Duration::from_millis(40));
        app.page.shows("board");
    }
    let moved = before - app.at("note-28").top();
    // 20 times 40 ms, at almost full speed.
    assert!(moved > px(500.0) && moved < px(800.0), "{moved:?}");
    app.page.release().scroll("board-scroll", 0.0, 100_000.0);
    assert!(app.cells("load").1 > 20, "{:?}", app.cells("load"));
}

#[gpui::test(iterations = 20)]
fn a_narrow_window_has_one_column_and_says_why_nothing_can_be_arranged(cx: &mut TestAppContext) {
    let app = kept(cx, None);
    app.edit();
    app.page.resize(500.0, 600.0);
    assert!(!app.page.shows("board-done") && app.page.shows("board-too-narrow"));
    let (load, memory) = (app.at("load"), app.at("memory"));
    assert!(memory.top() >= load.bottom(), "{load:?} {memory:?}");
    assert_eq!((load.left(), load.right()), (memory.left(), memory.right()));
    assert!(load.left() >= px(0.0) && load.right() <= px(500.0), "{load:?}");
    app.page.click_off("board-edit");
    assert!(!app.page.shows("board-done"));
    app.page.resize(1000.0, 600.0);
    assert!(!app.page.shows("board-too-narrow"));
    app.edit();
}

/// Waits until the layout is written.
fn stored(app: &Shown) {
    app.cx.executor().advance_clock(Duration::from_secs(1));
    app.cx.run_until_parked();
}

#[gpui::test]
fn what_the_person_arranged_is_there_after_a_restart(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let file = folder.path().join("layout.json");
    let app = kept(cx, Some(&file));
    app.edit();
    app.page.press("right");
    stored(&app);
    let app = kept(cx, Some(&file));
    assert_eq!((app.cells("memory").0, app.cells("load").0), (0, 4));
    // A window that closes takes nothing with it.
    app.edit();
    app.page.press("end").vanish();
    app.cx.run_until_parked();
    let app = kept(cx, Some(&file));
    assert_eq!(app.cells("memory").0, 8, "it was the first, and is the last now");
}

/// The value of this name, however deep.
fn find<'a>(all: &'a mut Value, name: &str) -> Option<&'a mut Value> {
    let map = all.as_object_mut()?;
    if map.contains_key(name) {
        return map.get_mut(name);
    }
    map.values_mut().find_map(|v| find(v, name))
}

/// A file that the program wrote, and that was changed then as a newer version or a fault would do it.
fn changed(cx: &TestAppContext, file: &Path, change: impl FnOnce(&mut Value)) {
    let app = kept(cx, Some(file));
    app.change(Edit::Remove { id: id("note") });
    stored(&app);
    let mut all: Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    change(find(&mut all, "board:main").expect("the board is in the file"));
    std::fs::write(file, all.to_string()).unwrap();
}

#[gpui::test]
fn an_arrangement_of_a_newer_version_is_left_alone(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let file = folder.path().join("layout.json");
    changed(cx, &file, |board| {
        assert_eq!(board["version"], json!(1), "{board}");
        board["version"] = json!(7);
    });
    let app = kept(cx, Some(&file));
    assert!(
        app.page.shows("board-note") && app.page.shows("board-widget-note"),
        "the usual one, and why"
    );
    app.page.click_off("board-edit");
    assert!(!app.page.shows("board-done"));
    app.page.vanish();
    stored(&app);
    let mut all: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(find(&mut all, "board:main").unwrap()["version"], json!(7));
}

#[gpui::test]
fn one_damaged_widget_takes_no_other_with_it(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let file = folder.path().join("layout.json");
    changed(cx, &file, |board| board["placements"][0]["widget"] = json!({ "kind": "gone" }));
    let app = kept(cx, Some(&file));
    assert!(app.page.shows("board-note"), "the person hears of it");
    assert!(!app.page.shows("board-widget-load") && app.page.shows("board-widget-memory"));
    // Something else altogether.
    changed(cx, &file, |board| *board = json!([1, 2]));
    let app = kept(cx, Some(&file));
    assert!(app.page.shows("board-widget-load") && app.page.shows("board-widget-note"));
}

fn act(label: &str, action: &'static str) -> Option<WidgetAction<&'static str>> {
    let label = label.into();
    Some(WidgetAction { label, action })
}

#[gpui::test(iterations = 20)]
fn a_widget_that_fails_says_why_and_leaves_the_others_alone(cx: &mut TestAppContext) {
    let app = kept(cx, None);
    app.say("memory", ready("12 GB"));
    let error = WidgetState::Error {
        title: "No reading".into(),
        cause: Some("The sensor does not answer.".into()),
        next: act("Try again", "retry"),
    };
    app.say("load", error);
    assert!(app.page.shows("value-memory") && !app.page.shows("value-load"));
    app.hears("No reading. The sensor does not answer.");
    app.page.click("board-act-load");
    let working = WidgetState::Working {
        title: "Scanning".into(),
        phase: "Reading folders".into(),
        progress: Progress::Fraction {
            done: 1,
            total: 4,
            unit: "disks".into(),
        },
        last: Some("before".into()),
        cancel: act("Cancel", "cancel"),
    };
    app.say("load", working);
    assert!(app.page.shows("value-load") && app.page.shows("board-bar-load"));
    app.hears("Scanning. Reading folders, 1 of 4 disks");
    app.page.click("board-act-load");
    let old = WidgetState::Ready {
        value: "old".into(),
        as_of: 1_798_444_800_000,
        stale_since: Some(1),
    };
    app.say("load", old);
    assert!(app.page.shows("board-old-load"));
    // While they are arranged, the pointer takes the widget and not what is in it.
    app.page.point_at("value-load", 1.0, 0.0);
    assert!(app.known.touched.replace(0) > 0);
    app.edit();
    app.page.point_at("value-load", 1.0, 0.0);
    assert_eq!(app.known.touched.get(), 0);
    let empty = WidgetState::Empty {
        title: "Nothing here".into(),
        detail: "No disk is connected.".into(),
        next: act("Look again", "look"),
        calm: false,
    };
    app.say("load", empty);
    assert!(app.page.shows("Nothing here. No disk is connected."));
    app.page.click_off("board-act-load");
    assert_eq!(*app.known.acted.borrow(), ["retry", "cancel"]);
}

#[gpui::test(iterations = 20)]
fn the_wheel_moves_what_is_in_a_widget_first(cx: &mut TestAppContext) {
    let app = kept(cx, None);
    app.fill(27);
    app.known.high.set(300.0);
    app.say("load", ready("long"));
    let inside = || app.page.bounds("value-load").unwrap().top();
    let (board, value) = (app.at("load").top(), inside());
    app.page.scroll("board-inside-load", 0.0, -40.0);
    assert_eq!((app.at("load").top(), inside()), (board, value - px(40.0)));
    app.page
        .scroll("board-inside-load", 0.0, -5000.0)
        .scroll_here(0.0, -40.0, Default::default());
    assert!(app.at("load").top() < board, "at its end the board goes on");
}

/// Without the wheel nothing else shows that a widget has more: its scroll bar may be hidden.
#[gpui::test]
fn a_widget_shows_that_more_follows_until_its_end(cx: &mut TestAppContext) {
    let app = kept(cx, None);
    app.say("load", ready("text"));
    let fades = || app.page.bounds("more-below-load");
    assert_eq!(fades(), None, "all of it is in view");
    app.known.high.set(900.0);
    app.with(|_, cx| cx.notify());
    app.cx.run_until_parked();
    let (fade, inside) = (fades().unwrap(), app.page.bounds("board-inside-load").unwrap());
    assert_eq!(
        (fade.left(), fade.right(), fade.bottom()),
        (inside.left(), inside.right(), inside.bottom())
    );
    app.page.scroll("board-inside-load", 0.0, -40.0);
    assert!(fades().is_some(), "in the middle");
    app.page.scroll("board-inside-load", 0.0, -5000.0);
    assert_eq!(fades(), None, "at its end");
}

/// Whoever has no wheel reaches the end of it too. Only a widget with more than it shows is a stop.
#[gpui::test(iterations = 20)]
fn the_keys_move_what_is_in_a_widget(cx: &mut TestAppContext) {
    let app = kept(cx, None);
    for name in ["load", "memory", "note"] {
        app.say(name, ready("text"));
    }
    // Whether the keyboard comes to what is in "Load" with the next few tabs.
    let comes_in = || {
        (0..6).any(|_| {
            app.page.press("tab");
            let ring = app.page.bounds("focus-ring");
            let load = app.at("load");
            // The ring of the widget itself begins at its top.
            ring.is_some_and(|ring| load.contains(&ring.center()) && ring.top() > load.top() + px(20.0))
        })
    };
    assert!(!comes_in(), "all of it is in view");
    app.known.high.set(900.0);
    app.with(|_, cx| cx.notify());
    app.cx.run_until_parked();
    assert!(comes_in());
    let inside = || app.page.bounds("value-load").unwrap().top();
    let start = inside();
    app.page.press("down");
    assert_eq!(inside(), start - px(40.0));
    app.page.press("up up");
    assert_eq!(inside(), start, "not above its beginning");
    app.page.press("end");
    let end = inside();
    app.page.press("down pagedown");
    assert_eq!(inside(), end, "not below its end");
    app.page.press("pageup");
    assert!(inside() > end && inside() < start);
    app.page.press("home");
    assert_eq!(inside(), start);
}

/// The arrow keys move what is in a widget only while the keyboard is on that, not on a button in it.
#[gpui::test]
fn the_keys_on_a_button_do_not_move_its_widget(cx: &mut TestAppContext) {
    let app = kept(cx, None);
    app.known.high.set(900.0);
    let working = WidgetState::Working {
        title: "Scanning".into(),
        phase: String::new(),
        progress: Progress::Unknown,
        last: Some("long".into()),
        cancel: act("Cancel", "cancel"),
    };
    app.say("load", working);
    let comes_to = |what: &str| {
        (0..20).any(|_| {
            app.page.press("tab");
            let (ring, place) = (app.page.bounds("focus-ring"), app.page.bounds(what));
            ring.zip(place).is_some_and(|(ring, place)| {
                let apart = ring.center() - place.center();
                apart.x.abs() < px(2.0) && apart.y.abs() < px(2.0)
            })
        })
    };
    let inside = || app.page.bounds("value-load").unwrap().top();
    let start = inside();
    assert!(comes_to("board-inside-load"));
    app.page.press("down");
    assert_eq!(inside(), start - px(40.0), "there is more than fits");
    app.page.press("home");
    assert_eq!(inside(), start);
    assert!(comes_to("board-act-load"));
    app.page.press("down end");
    assert_eq!(inside(), start);
    app.page.press("enter");
    assert_eq!(*app.known.acted.borrow(), ["cancel"]);
}

/// A line above the widgets, such as that the keeper is away, may come at any moment.
#[gpui::test]
fn a_line_above_the_widgets_takes_no_click_away(cx: &mut TestAppContext) {
    let keeper = Away::default();
    let app = keeper.show(cx);
    app.later();
    let button = WidgetState::Empty {
        title: "Nothing here".into(),
        detail: String::new(),
        next: act("Look again", "look"),
        calm: false,
    };
    app.say("load", button);
    let at = app.page.bounds("board-act-load");
    app.page.hold("board-act-load", 0.0, 0.0);
    keeper.down.set(true);
    app.with(Board::reload);
    app.later();
    assert_eq!(app.page.bounds("board-act-load"), at);
    app.page.release();
    assert_eq!(*app.known.acted.borrow(), ["look"]);
    assert!(app.page.shows("board-said"));
}

#[gpui::test(iterations = 20)]
fn widgets_come_and_go_and_the_keyboard_stays_with_them(cx: &mut TestAppContext) {
    let app = kept(cx, None);
    app.edit();
    app.page.press("delete");
    assert!(!app.page.shows("board-widget-load"));
    app.hears("Load is removed.");
    // Now "Memory" has the focus.
    app.page.press("shift-down");
    assert_eq!(app.cells("memory").3, 6);
    app.page.click("board-undo").click("board-undo");
    assert_eq!((app.cells("load").0, app.cells("memory")), (0, (4, 0, 4, 5)));
    app.page.click("board-redo");
    assert!(!app.page.shows("board-widget-load"));
    // "Load" is the first in the menu.
    app.page.click("board-add").press("down enter");
    assert!(app.page.shows("board-widget-load"));
    app.page.press("home");
    assert_eq!((app.cells("load").0, app.cells("load").1), (0, 0), "the new one has the focus");
    // What is there already can't be added again: the first that can is a note.
    app.page.click("board-add").press("down enter");
    assert!(app.page.shows("board-widget-note-2"));
    for name in ["load", "memory", "note", "note-2"] {
        app.change(Edit::Remove { id: id(name) });
    }
    assert!(app.page.shows("board-empty") && app.in_view.borrow().last().unwrap().is_empty());
    app.page.press("escape").click("board-add").press("down enter");
    assert!(app.page.shows("board-widget-load") && app.page.shows("board-done"));
}

#[gpui::test(iterations = 20)]
fn a_widgets_menu_moves_it_and_opens_its_options(cx: &mut TestAppContext) {
    let app = kept(cx, None);
    app.edit();
    // The note is at the left: "Move left" is off.
    app.page.click("board-menu-note").press("down enter");
    assert_eq!(app.cells("note").0, 1);
    app.page.click("board-menu-note").press("up up enter");
    assert_eq!(*app.options.borrow(), ["note"]);
    app.page.click("board-menu-note").press("up enter");
    assert!(!app.page.shows("board-widget-note"));
}

#[gpui::test(iterations = 20)]
fn a_preset_is_applied_saved_and_deleted(cx: &mut TestAppContext) {
    let app = kept(cx, None);
    app.edit();
    app.page.click("board-more").press("down enter");
    assert!(app.page.shows("board-widget-load") && !app.page.shows("board-widget-memory"));
    app.hears("Only load is applied.");
    app.page.click("board-more").press("down down enter");
    app.cx.run_until_parked();
    app.dialog().type_text("Mine").press("enter");
    app.cx.run_until_parked();
    app.hears("Saved as Mine.");
    app.page.click("board-more").press("up enter");
    assert!(app.page.shows("board-widget-memory"), "as at the start");
    app.page.click("board-more").press("down down enter");
    assert!(!app.page.shows("board-widget-memory"));
    let ask = || {
        app.page.click("board-more").press("up up enter enter");
        app.cx.run_until_parked();
    };
    ask();
    app.dialog().press("escape");
    app.cx.run_until_parked();
    ask();
    app.dialog().click("delete");
    app.cx.run_until_parked();
    app.hears("The preset Mine is deleted.");
}

/// Another program that keeps the arrangement: it answers late, and somebody else changes it too.
#[derive(Clone, Default)]
struct Away {
    stored: Rc<RefCell<Stored<Parts>>>,
    down: Rc<Cell<bool>>,
    /// How much longer than usual the next answers take, in milliseconds.
    slow: Rc<Cell<u64>>,
    /// How long an answer that is made already is still on its way.
    late: Rc<Cell<u64>>,
    /// Somebody else changes something before each of the next edits arrives.
    meanwhile: Rc<Cell<u32>>,
    edits: Rc<Cell<u32>>,
}

impl Away {
    fn grow_note(&self) {
        let gesture = GridGesture::Grow {
            id: id("note"),
            dir: Dir::Down,
        };
        self.stored.borrow_mut().edit(Edit::Arrange { gesture }).unwrap();
    }

    fn answer<R: 'static>(&self, cx: &App, what: impl FnOnce(&Self) -> Result<R, WidgetError> + 'static) -> Task<Result<R, WidgetError>> {
        let (this, wait) = (
            self.clone(),
            cx.background_executor().timer(Duration::from_millis(100 + self.slow.get())),
        );
        cx.spawn(async move |cx| {
            wait.await;
            if this.down.get() {
                return Err(WidgetError::Invalid("The agent is not running.".into()));
            }
            let answer = what(&this);
            let late = cx.background_executor().timer(Duration::from_millis(this.late.get()));
            late.await;
            answer
        })
    }

    fn show(&self, cx: &TestAppContext) -> Shown {
        let keeper = self.clone();
        show(cx, move |program, cx| Board::new(keeper, program, cx))
    }
}

impl Keeper<Parts> for Away {
    fn read(&self, cx: &mut App) -> Task<Result<View<Parts>, WidgetError>> {
        self.answer(cx, |this| Ok(view(&this.stored.borrow())))
    }

    fn edit(&self, edit: Edit<Part>, revision: u64, cx: &mut App) -> Task<Result<View<Parts>, WidgetError>> {
        self.edits.set(self.edits.get() + 1);
        if let Some(left) = self.meanwhile.get().checked_sub(1) {
            self.meanwhile.set(left);
            self.grow_note();
        }
        self.answer(cx, move |this| this.stored.borrow_mut().edit_at(revision, edit))
    }
}

#[gpui::test(iterations = 20)]
fn a_keeper_that_is_down_is_said_and_can_be_asked_again(cx: &mut TestAppContext) {
    let keeper = Away::default();
    keeper.down.set(true);
    let app = keeper.show(cx);
    assert!(app.page.shows("board-waiting"));
    app.later();
    assert!(app.page.shows("board-trouble"));
    app.hears("The agent is not running.");
    keeper.down.set(false);
    app.page.click("board-again");
    app.later();
    assert_eq!(app.cells("load"), (0, 0, 4, 5));
    // An edit that doesn't arrive leaves all as it was, and the next one goes.
    app.edit();
    keeper.down.set(true);
    app.page.press("right");
    app.later();
    assert_eq!(app.cells("load").0, 0);
    app.hears("The agent is not running.");
    app.page.drag("board-over-load", 340.0, 0.0);
    app.later();
    assert_eq!(app.cells("load").0, 0, "what was dropped goes back");
    keeper.down.set(false);
    app.page.press("right");
    // Nothing can be taken up, and nothing is asked, until the answer has come.
    app.with(Board::reload);
    app.page.hold("board-over-memory", 0.0, 100.0);
    assert!(!app.page.shows("board-goal"));
    app.page.release();
    app.later();
    assert_eq!(app.cells("load").0, 4);
    // "Memory" has the focus since it was pressed.
    app.page.press("right");
    app.later();
    assert_eq!(app.cells("load").0, 0);
}

#[gpui::test(iterations = 20)]
fn an_edit_on_an_old_arrangement_is_tried_once_more_on_the_new_one(cx: &mut TestAppContext) {
    let keeper = Away::default();
    let app = keeper.show(cx);
    app.later();
    app.edit();
    keeper.meanwhile.set(1);
    // What is pressed while the first one is on its way doesn't count.
    app.page.press("right right delete");
    app.later();
    assert_eq!((app.cells("memory"), app.cells("load")), ((0, 0, 4, 5), (4, 0, 4, 5)));
    assert_eq!(keeper.edits.get(), 2);
    keeper.meanwhile.set(2);
    app.page.press("left");
    app.later();
    assert_eq!(keeper.edits.get(), 4);
    app.hears("The layout changed in another window; it was reloaded.");
    assert_eq!(app.cells("note").3, 8, "what is shown is the newest");
    // Where it was dropped it stays, also before the answer comes.
    app.page.drag("board-over-load", -340.0, 0.0);
    assert_eq!(app.cells("load").0, 0);
    app.later();
    assert_eq!(app.cells("load").0, 0);
}

/// A dialog that closes only when its change is stored.
#[gpui::test(iterations = 20)]
fn whoever_changes_a_widget_hears_what_became_of_it(cx: &mut TestAppContext) {
    let keeper = Away::default();
    let app = keeper.show(cx);
    type Told = (String, Result<(), SharedString>);
    let told: Rc<RefCell<Vec<Told>>> = Rc::default();
    let tries = |name: &str| {
        let (told, widget, name) = (told.clone(), note(name), name.to_owned());
        let edit = Edit::Replace { id: id("note"), widget };
        app.with(move |board, cx| {
            let told_later = board.edit_or_why(edit, cx);
            cx.spawn(async move |_, _| {
                let how = told_later.await;
                told.borrow_mut().push((name, how));
            })
            .detach();
        });
    };
    let why = |n: usize| {
        let (name, how) = told.borrow()[n].clone();
        format!("{name}: {}", how.unwrap_err())
    };
    tries("too early");
    assert_eq!(why(0), "too early: Another change is still being stored. Try again.");
    app.later();
    // Somebody else was first, so it is tried once more on the new arrangement.
    keeper.meanwhile.set(1);
    tries("B");
    assert_eq!(told.borrow().len(), 1, "nothing is said before it is stored");
    tries("C");
    assert_eq!(why(1), "C: Another change is still being stored. Try again.");
    app.later();
    assert_eq!(told.borrow()[2], ("B".into(), Ok(())));
    keeper.down.set(true);
    tries("D");
    app.later();
    assert_eq!(why(3), "D: The agent is not running.");
    keeper.down.set(false);
    tries("E");
    app.later();
    assert_eq!(told.borrow()[4], ("E".into(), Ok(())));
}

/// A page with the button beside its title.
struct Titled(Entity<Board<Program>>);

impl Render for Titled {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let edit = self.0.update(cx, |board, cx| board.edit_button(cx));
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().debug_selector(|| "title".into()).children(edit))
            .child(div().flex_1().min_h(px(0.0)).child(self.0.clone()))
    }
}

#[gpui::test]
fn the_button_to_arrange_can_stand_in_the_title_of_the_page(cx: &mut TestAppContext) {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |cx| {
        drop(windows::show("main", WindowOptions::default(), cx, |_, cx| {
            let board = cx.new(|cx| Board::kept("main", Program(Rc::default()), cx).with_edit_outside());
            cx.new(|cx| {
                cx.observe(&board, |_, _, cx| cx.notify()).detach();
                Titled(board)
            })
        }));
    });
    cx.run_until_parked();
    let page = Page::new("main", cx.read(|cx| windows::get("main", cx)).unwrap(), &cx);
    page.resize(1000.0, 600.0);
    let (title, button) = (page.bounds("title").unwrap(), page.bounds("board-edit").unwrap());
    assert!(title.contains(&button.center()));
    assert_eq!(page.bounds("board-scroll").unwrap().top(), title.bottom(), "no row of its own");
    page.click("board-edit");
    assert!(page.shows("board-done") && !page.shows("board-edit"));
    page.press("escape");
    assert!(!page.shows("board-done") && page.shows("board-edit"));
    // The keyboard is on the button again.
    page.press("enter");
    assert!(page.shows("board-done"));
}

#[gpui::test(iterations = 20)]
fn an_answer_to_an_earlier_question_does_not_count(cx: &mut TestAppContext) {
    let keeper = Away::default();
    let app = keeper.show(cx);
    app.later();
    keeper.slow.set(200);
    keeper.down.set(true);
    app.with(Board::reload);
    keeper.slow.set(0);
    keeper.down.set(false);
    app.with(Board::reload);
    app.cx.executor().advance_clock(Duration::from_millis(100));
    app.cx.run_until_parked();
    keeper.down.set(true);
    app.later();
    assert!(!app.page.shows("board-said"), "the late one says that the keeper is down");
}

/// The keeper stored the edit, somebody else changed it again, and only then the answer to the edit came.
#[gpui::test(iterations = 20)]
fn what_somebody_else_changed_while_an_edit_was_on_its_way_shows(cx: &mut TestAppContext) {
    let keeper = Away::default();
    let app = keeper.show(cx);
    app.later();
    app.edit();
    keeper.late.set(200);
    app.page.press("right");
    app.cx.executor().advance_clock(Duration::from_millis(150));
    app.cx.run_until_parked();
    keeper.grow_note();
    app.with(Board::reload);
    app.later();
    app.later();
    assert_eq!((app.cells("load").0, app.cells("note").3), (4, 6));
}

#[gpui::test(iterations = 20)]
fn what_somebody_else_changed_ends_a_drag(cx: &mut TestAppContext) {
    let keeper = Away::default();
    let app = keeper.show(cx);
    app.later();
    app.edit();
    app.page.hold("board-over-load", 340.0, 0.0);
    assert!(app.page.shows("board-goal"));
    keeper.grow_note();
    app.with(Board::reload);
    app.later();
    assert!(!app.page.shows("board-goal"));
    app.page.release();
    app.later();
    assert_eq!((app.cells("load").0, app.cells("note").3, keeper.edits.get()), (0, 6, 0));
}

#[gpui::test]
fn the_others_glide_to_their_places_unless_the_person_wants_no_motion(cx: &mut TestAppContext) {
    let app = kept(cx, None);
    app.edit();
    app.cx.update(|cx| cx.set_reduce_motion(false));
    app.page.press("right");
    let start = app.at("memory").left();
    app.cx.executor().advance_clock(Duration::from_millis(60));
    let on_the_way = app.at("memory").left();
    app.cx.executor().advance_clock(Duration::from_secs(1));
    let there = app.at("memory").left();
    assert!(start > on_the_way && on_the_way > there, "{start:?} {on_the_way:?} {there:?}");
    assert_eq!(app.cells("memory").0, 0);
    // Another width of the window is no reason to glide.
    app.page.resize(1400.0, 600.0);
    let there = app.at("load");
    app.cx.executor().advance_clock(Duration::from_secs(1));
    assert_eq!(app.at("load"), there);
}

#[gpui::test]
fn a_full_board_and_a_full_list_of_presets_take_no_more(cx: &mut TestAppContext) {
    let app = kept(cx, None);
    app.fill(37);
    app.edit();
    app.page.click("board-add").press("down enter escape");
    assert!(!app.page.shows("board-said"), "nothing was tried");
    for name in ["One", "Two"] {
        app.change(Edit::SavePreset { name: name.into() });
    }
    // Behind the three presets comes "Delete preset", because "Save as preset" is off.
    app.page.click("board-more").press("down down down down enter");
    app.cx.run_until_parked();
    let asks = app.cx.read(|cx| dialogs::blocking(app.page.window().window_id(), cx));
    assert!(asks.is_none());
}

#[gpui::test]
fn undo_by_key_goes_on_after_a_widget_went(cx: &mut TestAppContext) {
    let app = kept(cx, None);
    app.edit();
    app.page.press("right");
    app.page.click("board-add").press("down enter");
    assert!(app.page.shows("board-widget-note-2"));
    app.page.press("secondary-z");
    assert!(!app.page.shows("board-widget-note-2"));
    app.page.press("secondary-z");
    assert_eq!(app.cells("load").0, 0, "the second undo is done too");
}

#[gpui::test]
fn undo_by_key_brings_back_the_last_widget(cx: &mut TestAppContext) {
    let app = kept(cx, None);
    app.edit();
    app.page.press("delete delete delete");
    assert!(app.page.shows("board-empty"));
    app.page.press("secondary-z");
    assert!(!app.page.shows("board-empty"));
}

#[gpui::test]
fn escape_leaves_only_the_mode_after_the_last_widget_went(cx: &mut TestAppContext) {
    let app = kept(cx, None);
    app.edit();
    app.page.press("delete delete delete escape");
    assert!(!app.page.shows("board-done"));
}

#[gpui::test]
fn undo_during_a_drag(cx: &mut TestAppContext) {
    let app = kept(cx, None);
    app.edit();
    app.page.press("right");
    app.page.hold("board-over-note", 340.0, 6.0).press("secondary-z");
    assert!(!app.page.shows("board-goal"), "the drag ended");
    app.page.release();
    assert_eq!((app.cells("load").0, app.cells("note").0), (0, 0));
}

/// The board's part of the stored file.
fn on_disk(file: &Path) -> Value {
    let mut all: Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    find(&mut all, "board:main").unwrap().clone()
}

#[gpui::test]
fn a_board_that_was_only_opened_keeps_a_widget_it_does_not_know(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let file = folder.path().join("layout.json");
    changed(cx, &file, |board| board["placements"][0]["widget"] = json!({ "kind": "gone" }));
    let app = kept(cx, Some(&file));
    assert!(app.page.shows("board-note"));
    app.page.vanish();
    stored(&app);
    let now = on_disk(&file);
    assert!(now.to_string().contains("gone"), "only opened, and the file is now {now}");
}

#[gpui::test]
fn the_reason_is_the_edge_and_not_the_size(cx: &mut TestAppContext) {
    let app = kept(cx, None);
    app.edit();
    app.page.press("end");
    app.page.press("right right right right right right right right right right");
    assert_eq!((app.cells("load").0, app.cells("load").2), (8, 4), "{:?}", app.cells("load"));
    app.page.press("shift-right");
    assert_eq!(app.cells("load").2, 4);
    app.hears("Load is already at the right edge.");
}

#[gpui::test]
fn removed_by_its_menu_the_next_one_has_the_focus(cx: &mut TestAppContext) {
    let app = kept(cx, None);
    app.edit();
    app.page.click("board-menu-load").press("up enter");
    assert!(!app.page.shows("board-widget-load"));
    app.page.press("shift-down");
    assert_eq!(app.cells("memory").3, 6);
}

#[gpui::test]
fn after_a_preset_by_the_menu_escape_ends_the_mode(cx: &mut TestAppContext) {
    let app = kept(cx, None);
    app.edit();
    app.page.press("right");
    app.page.click("board-more").press("down enter");
    assert!(!app.page.shows("board-widget-memory"));
    app.page.press("escape");
    assert!(!app.page.shows("board-done"));
}

#[gpui::test]
fn after_escape_in_a_menu_the_keys_work_again(cx: &mut TestAppContext) {
    let app = kept(cx, None);
    app.edit();
    app.page.click("board-menu-load").press("escape");
    app.page.press("right");
    assert_eq!(app.cells("load").0, 4);
}

#[gpui::test]
fn after_a_move_by_the_menu_the_keys_work_again(cx: &mut TestAppContext) {
    let app = kept(cx, None);
    app.edit();
    app.page.click("board-menu-note").press("down enter");
    assert_eq!(app.cells("note").0, 1);
    app.page.press("right");
    assert_eq!(app.cells("note").0, 2);
}

#[gpui::test]
fn after_a_move_by_the_menu_undo_by_key_works(cx: &mut TestAppContext) {
    let app = kept(cx, None);
    app.edit();
    app.page.click("board-menu-note").press("down enter");
    app.page.press("secondary-z");
    assert_eq!(app.cells("note").0, 0);
}

#[gpui::test]
fn after_the_last_undo_by_its_button_escape_works(cx: &mut TestAppContext) {
    let app = kept(cx, None);
    app.edit();
    app.page.press("right");
    app.page.click("board-undo").press("escape");
    assert!(!app.page.shows("board-done"));
}

#[gpui::test]
fn while_editing_the_keyboard_presses_no_button_in_a_widget(cx: &mut TestAppContext) {
    let app = kept(cx, None);
    let error = WidgetState::Error {
        title: "No reading".into(),
        cause: None,
        next: act("Try again", "retry"),
    };
    app.say("load", error);
    app.edit();
    app.page.press("tab enter");
    assert!(app.known.acted.borrow().is_empty(), "{:?}", app.known.acted.borrow());
}

#[gpui::test]
fn when_somebody_else_removed_the_widget_the_keys_go_on(cx: &mut TestAppContext) {
    let keeper = Away::default();
    let app = keeper.show(cx);
    app.later();
    app.edit();
    keeper.stored.borrow_mut().edit(Edit::Remove { id: id("load") }).unwrap();
    app.page.press("right");
    app.later();
    app.later();
    assert!(!app.page.shows("board-widget-load"), "the new arrangement is shown");
    app.page.press("escape");
    assert!(!app.page.shows("board-done"));
}

#[gpui::test]
fn when_somebody_else_removed_it_a_reload_leads_the_keys_on(cx: &mut TestAppContext) {
    let keeper = Away::default();
    let app = keeper.show(cx);
    app.later();
    app.edit();
    keeper.stored.borrow_mut().edit(Edit::Remove { id: id("load") }).unwrap();
    app.with(Board::reload);
    app.later();
    app.page.press("escape");
    assert!(!app.page.shows("board-done"));
}

#[gpui::test]
fn undo_by_the_button_leaves_the_keyboard_on_it(cx: &mut TestAppContext) {
    let app = kept(cx, None);
    app.edit();
    app.page.press("right");
    app.page.click("board-add").press("down enter");
    app.page.click("board-undo").press("enter");
    assert_eq!(app.cells("load").0, 0, "Enter pressed it again");
}

#[gpui::test]
fn the_last_one_removed_by_its_menu_and_undone_by_key(cx: &mut TestAppContext) {
    let app = kept(cx, None);
    app.edit();
    app.page.press("delete delete");
    app.page.click("board-menu-note").press("up enter");
    assert!(app.page.shows("board-empty"));
    app.page.press("secondary-z");
    assert!(app.page.shows("board-widget-note"));
}

#[gpui::test]
fn somebody_else_removed_it_while_its_menu_is_open(cx: &mut TestAppContext) {
    let keeper = Away::default();
    let app = keeper.show(cx);
    app.later();
    app.edit();
    app.page.click("board-menu-load");
    keeper.stored.borrow_mut().edit(Edit::Remove { id: id("load") }).unwrap();
    app.with(Board::reload);
    app.later();
    app.page.press("escape");
    app.page.press("escape");
    assert!(!app.page.shows("board-done"), "Esc does nothing any more");
}

/// How much room a title has depends on what stands beside it, so its hint is always there, but not over the place where a widget is moved to.
#[gpui::test]
fn a_title_that_is_cut_off_is_whole_beside_the_pointer(cx: &mut TestAppContext) {
    let app = kept(cx, None);
    let widget = note("with a name that is far too long for the widget it stands in, and for the one beside it");
    app.change(Edit::Replace { id: id("note"), widget });
    let title = app.page.bounds("board-title-note").unwrap();
    assert!(title.right() < app.at("note").right(), "cut off: {title:?}");
    let points = || {
        app.page.point_at("board-title-note", 0.0, 0.0);
        app.cx.executor().advance_clock(Duration::from_secs(1));
        app.cx.run_until_parked();
        app.page.bounds("whole-text")
    };
    let hint = points().expect("the whole title");
    assert!(hint.size.height > title.size.height * 1.5, "{hint:?}");
    let window = app.page.frame().size;
    assert!(hint.left() >= px(0.0) && hint.right() <= window.width, "{hint:?} in {window:?}");
    app.edit();
    assert_eq!(points(), None, "nothing stands over a widget that can be moved");
}
