mod choice;
mod standing;
mod unloaded;

use crate::open;
use gpui::menu;
use gpui::table::{
    Branch, COPY_MOST, Choice, Column, Event, Order, PAD, Part, Rows, Scroll, Sort, State, THUMB, Table, Width, fit, side_by_side,
};
use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Density, Look, Theme, apply};
use gpui::tip::tip;
use gpui::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, Modifiers, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, TestAppContext, Window, WindowOptions, div, px,
};
use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;

const MANY: u64 = 50_000_000;

fn fifty_million() -> Scroll {
    Scroll {
        count: MANY,
        view: 600.0,
        ..Scroll::new(24.0)
    }
}

#[test]
fn one_pixel_is_one_pixel_everywhere() {
    let mut s = fifty_million();
    // In 32 bits steps of one pixel begin to get lost at row 699,051.
    for place in [0, 699_051, 25_000_000, 49_999_900] {
        s.to(place as f64 * s.row);
        for step in 1..=48 {
            let before = s.y(place);
            s.by(1.0);
            assert_eq!(before - s.y(place), 1.0, "row {place}, step {step}");
        }
    }
}

#[test]
fn the_thumb_reaches_both_ends_and_every_part() {
    let mut s = fifty_million();
    assert_eq!(s.thumb(), Some((0.0, THUMB)));
    s.thumb_to(1e9);
    assert!(s.at_end());
    assert_eq!(s.visible().end, MANY);
    s.thumb_to(-5.0);
    assert_eq!(s.top, 0.0);
    s.thumb_to((s.view - THUMB) / 2.0);
    assert_eq!(s.visible().start, 24_999_987);
    s.to(f64::NAN);
    assert_eq!(s.visible().start, 24_999_987);
    s.count = 3;
    assert_eq!(s.thumb(), None);
}

#[test]
fn a_row_is_revealed_with_the_least_movement() {
    let mut s = fifty_million();
    for (place, top) in [(10, 0.0), (25, 24.0), (1, 24.0), (0, 0.0)] {
        s.reveal(place);
        assert_eq!(s.top, top, "row {place}");
    }
    s.centre(1000);
    assert_eq!(s.y(1000), 288.0);
}

#[test]
fn columns_fit_the_room() {
    let share = |share, least| Width::Share { share, least };
    let columns = [
        Column::new("name", "Name").always().width(share(2.0, 100.0)),
        Column::new("user", "User").width(share(1.0, 80.0)),
        Column::new("size", "Size").width(Width::Fixed(60.0)),
        Column::new("path", "Path").from_width(700.0).width(Width::Fixed(100.0)),
        Column::new("rare", "Rare").off(),
    ];
    let wanted = |c: &Column| c.id != "rare";
    let shown = |room| {
        fit(&columns, wanted, room)
            .into_iter()
            .map(|(i, width)| (columns[i].id, width.round()))
            .collect::<Vec<_>>()
    };
    assert_eq!(shown(900.0), [("name", 477.0), ("user", 239.0), ("size", 72.0), ("path", 112.0)]);
    assert_eq!(shown(500.0), [("name", 285.0), ("user", 143.0), ("size", 72.0)]);
    // A share that would be too small keeps its least width.
    assert_eq!(shown(310.0), [("name", 146.0), ("user", 92.0), ("size", 72.0)]);
    // What doesn't fit goes from the right; what is always shown stays, and gets smaller only when it is alone.
    assert_eq!(shown(290.0), [("name", 193.0), ("user", 97.0)]);
    assert_eq!(shown(150.0), [("name", 150.0)]);
    assert_eq!(shown(50.0), [("name", 50.0)]);
    // A width in pixels is that width, for one that is always shown too.
    let narrow = [
        Column::new("row", "Row").always().width(Width::Fixed(60.0)),
        Column::new("name", "Name"),
    ];
    assert_eq!(fit(&narrow, |_| true, 600.0), [(0, 72.0), (1, 528.0)]);
    for room in 1..1200 {
        let sum: f32 = fit(&columns, wanted, room as f32).iter().map(|c| c.1).sum();
        assert!((sum - room as f32).abs() < 0.01, "{sum} in {room}");
    }
    assert_eq!(PAD, 6.0);
}

/// A table that scrolls sideways keeps every column, and each one its width.
#[test]
fn no_column_goes_away_in_a_table_that_scrolls_sideways() {
    let share = |share, least| Width::Share { share, least };
    let columns = [
        Column::new("name", "Name").always().width(share(2.0, 100.0)),
        Column::new("user", "User").width(share(1.0, 80.0)),
        Column::new("size", "Size").width(Width::Fixed(60.0)),
        Column::new("path", "Path").from_width(700.0).width(Width::Fixed(100.0)),
        Column::new("rare", "Rare").off(),
    ];
    let shown = |room| {
        side_by_side(&columns, |c| c.id != "rare", room)
            .into_iter()
            .map(|(i, width)| (columns[i].id, width.round()))
            .collect::<Vec<_>>()
    };
    let own = [("name", 140.0), ("user", 92.0), ("size", 72.0), ("path", 112.0)];
    for room in [1.0, 150.0, 415.0] {
        assert_eq!(shown(room), own, "in {room}");
    }
    assert_eq!(shown(500.0), [("name", 211.0), ("user", 105.0), ("size", 72.0), ("path", 112.0)]);
    assert_eq!(shown(900.0), [("name", 477.0), ("user", 239.0), ("size", 72.0), ("path", 112.0)]);
}

/// Made-up rows: a row is its number, and nothing is stored.
struct Numbers {
    count: u64,
    down: bool,
    asked: RefCell<Vec<u64>>,
    /// The rows whose menu entry was clicked.
    acted: Rc<RefCell<Vec<u64>>>,
}

impl Rows for Numbers {
    type Key = u64;
    const MENU: bool = true;

    fn count(&self) -> u64 {
        self.count
    }
    fn key(&self, place: u64) -> Option<u64> {
        (place < self.count).then(|| if self.down { self.count - 1 - place } else { place })
    }
    fn place(&self, key: &u64) -> Option<u64> {
        self.key(*key)
    }
    fn text(&self, place: u64, column: &'static str, _: &App) -> SharedString {
        self.asked.borrow_mut().push(place);
        let key = self.key(place).unwrap();
        // A text from outside may hold anything.
        if key == 8 && column == "name" {
            return "a long text ".repeat(50).into();
        }
        if key == 7 {
            "a\r\nb\tc".into()
        } else {
            format!("{column} {key}").into()
        }
    }
    fn sort(&mut self, by: Sort, _: &mut App) {
        self.down = by.order == Order::Down;
    }
    fn menu_of(&self, key: &u64, choice: &Choice<u64>, cx: &App) -> Vec<menu::Entry> {
        match choice.parts[..] {
            [Part::Between(a, b)] => vec![menu::Entry::new(format!("menu-of-{a}-to-{b}"), |_, _| {})],
            _ => self.menu(key, cx),
        }
    }
    fn menu(&self, key: &u64, _: &App) -> Vec<menu::Entry> {
        // One row without a menu.
        if *key == 9 {
            return Vec::new();
        }
        let (key, acted) = (*key, self.acted.clone());
        vec![menu::Entry::new(format!("menu-of-{key}"), move |_, _| acted.borrow_mut().push(key))]
    }
}

type Said = Rc<RefCell<Vec<Event<u64>>>>;

struct Shown {
    page: Page,
    table: Entity<Table<Numbers>>,
    said: Said,
    cx: TestAppContext,
}

impl Shown {
    fn read<T>(&self, f: impl FnOnce(&Table<Numbers>) -> T) -> T {
        self.cx.read(|cx| f(self.table.read(cx)))
    }
    fn selected(&self) -> Option<u64> {
        self.read(|t| t.selected().copied())
    }
    fn update(&self, f: impl FnOnce(&mut Table<Numbers>, &mut Context<Table<Numbers>>)) {
        let mut cx = self.cx.clone();
        self.table.update(&mut cx, f);
        cx.run_until_parked();
    }
}

fn columns() -> Vec<Column> {
    vec![
        Column::new("name", "Name").always().sorts(Order::Up),
        Column::new("size", "Size").number().sorts(Order::Down),
        Column::new("rare", "Rare").off(),
    ]
}

fn show(cx: &mut TestAppContext, count: u64, with: impl FnOnce(Table<Numbers>) -> Table<Numbers> + 'static) -> Shown {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    let rows = Numbers {
        count,
        down: false,
        asked: RefCell::default(),
        acted: Rc::default(),
    };
    let window = open(&cx, |cx| with(Table::new(rows, columns(), cx)));
    let table = cx.update(|cx| window.entity(cx)).unwrap();
    let said = Said::default();
    let heard = said.clone();
    cx.update(|cx| {
        cx.subscribe(&table, move |_, e: &Event<u64>, _| heard.borrow_mut().push(e.clone()))
            .detach()
    });
    let page = Page::new("table", window.into(), &cx);
    page.resize(600.0, 28.0 + 320.0);
    cx.run_until_parked();
    Shown { page, table, said, cx }
}

#[gpui::test]
fn the_last_of_50_million_rows_is_reached(cx: &mut TestAppContext) {
    let s = show(cx, MANY, |t| t);
    // Ten rows of 32 pixels are in view.
    assert!(s.page.shows("row-9") && !s.page.shows("row-10"));
    s.page.click("row-0").press("end");
    assert_eq!(s.selected(), Some(MANY - 1));
    let (row, table) = (
        s.page.bounds(&format!("row-{}", MANY - 1)).unwrap(),
        s.page.bounds("table").unwrap(),
    );
    assert_eq!(row.bottom(), table.bottom());
    s.read(|t| t.rows().asked.borrow_mut().clear());
    s.page.scroll("table-rows", 0.0, 1.0);
    let moved = s.page.bounds(&format!("row-{}", MANY - 1)).unwrap();
    assert_eq!(moved.top() - row.top(), px(1.0));
    // Only the rows in view are ever asked for.
    let asked = s.read(|t| t.rows().asked.borrow().clone());
    assert!(!asked.is_empty() && asked.iter().all(|p| *p >= MANY - 11), "{asked:?}");

    // The thumb goes to both ends, also when the pointer leaves the bar.
    s.page.drag("table-thumb", 200.0, -1000.0);
    assert!(s.page.shows("row-0"));
    s.page.drag("table-thumb", 0.0, 1000.0);
    assert!(s.page.shows(&format!("row-{}", MANY - 1)));
}

#[gpui::test]
fn the_keyboard_moves_the_selection_and_the_view_follows(cx: &mut TestAppContext) {
    let s = show(cx, 100, |t| t);
    s.page.click("row-3");
    let places = [
        ("down", 4),
        ("up", 3),
        ("pagedown", 12),
        ("pageup", 3),
        ("end", 99),
        ("down", 99),
        ("up", 98),
        ("pagedown", 99),
        ("home", 0),
        ("up", 0),
    ];
    for (key, place) in places {
        s.page.press(key);
        assert_eq!(s.selected(), Some(place), "{key}");
        assert!(s.page.shows(&format!("row-{place}")), "{key}");
    }
    for key in ["enter", "space"] {
        s.said.borrow_mut().clear();
        s.page.press(key);
        assert_eq!(s.said.borrow()[..], [Event::Opened(0)], "{key}");
    }
    // Without ranges Shift selects one row too.
    s.page.press("shift-down").press("shift-down");
    assert_eq!(s.read(Table::range), Some(2..=2));
}

#[gpui::test]
fn selected_rows_are_copied_as_they_show_and_not_too_many(cx: &mut TestAppContext) {
    let s = show(cx, MANY, Table::ranges);
    s.page.click("row-1").click_with("row-2", Modifiers::shift()).press("secondary-c");
    let copied = || s.cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(copied().as_deref(), Some("name 1\tsize 1\nname 2\tsize 2"));
    assert!(!s.page.shows("table-said"));
    s.page.click("row-7").press("secondary-c");
    assert_eq!(copied().as_deref(), Some("a  b c\ta  b c"));
    s.page.press("secondary-a").press("secondary-c");
    assert_eq!(s.read(Table::range), Some(0..=MANY - 1));
    // The keyboard goes on from the row where it was.
    assert_eq!((s.said.borrow().last(), s.selected()), (Some(&Event::Chosen), Some(7)));
    assert!(s.page.shows("table-said"), "it has to say that nothing was copied");
    assert_eq!(copied().as_deref(), Some("a  b c\ta  b c"));
    // It goes with the next thing the person does.
    let next: [fn(&Page); 3] = [
        |p| {
            p.scroll("table-rows", 0.0, -40.0);
        },
        |p| {
            p.click("title-size");
        },
        |p| {
            p.click("table-columns").press("down").press("enter");
        },
    ];
    for (i, act) in next.iter().enumerate() {
        act(&s.page);
        assert!(!s.page.shows("table-said"), "act {i}");
        s.page.press("secondary-c");
        assert!(s.page.shows("table-said"), "after act {i}");
    }
    s.page.click("table-columns").press("down").press("enter").click("title-name");
    // The most that go.
    s.update(|t, cx| t.change(cx, |r| r.count = COPY_MOST));
    s.page.press("home").press("secondary-a").press("secondary-c");
    assert_eq!(copied().unwrap().lines().count() as u64, COPY_MOST);
    assert!(!s.page.shows("table-said"));
}

#[gpui::test]
fn keys_do_no_harm_in_a_small_or_an_empty_table(cx: &mut TestAppContext) {
    let s = show(cx, 0, Table::ranges);
    s.page.press("tab down end secondary-a secondary-c x");
    assert_eq!((s.selected(), s.cx.read_from_clipboard().is_none()), (None, true));
    s.update(|t, cx| t.change(cx, |r| r.count = 100));
    s.page.click("row-5").press("x");
    assert_eq!(s.selected(), Some(5));
    // The row with the selection is gone: the keys begin at what is in view.
    s.update(|t, cx| t.change(cx, |r| r.count = 3));
    s.page.press("down");
    assert_eq!(s.selected(), Some(0));
    // A view that is lower than a row still moves by one.
    s.page.resize(600.0, 28.0 + 20.0).press("pagedown");
    assert_eq!(s.selected(), Some(1));
}

/// What a later press on a row does must not move the view.
#[gpui::test]
fn the_thumb_is_let_go_also_outside_the_window(cx: &mut TestAppContext) {
    let s = show(cx, MANY, |t| t);
    let at = || s.page.bounds("table-thumb").unwrap().top();
    let first = at();
    for outside in [false, true] {
        s.page.hold("table-thumb", 0.0, 40.0);
        let there = at();
        assert!(there > first);
        if outside {
            // The pointer comes back without its button.
            s.page.point_at("title-name", 0.0, 0.0);
        } else {
            s.page.release();
        }
        s.page.hold("title-name", 0.0, 60.0);
        assert_eq!(at(), there, "outside: {outside}");
        s.page.release();
        s.page.press("home");
    }
}

/// A page that scrolls, with a table on it.
struct Around(Entity<Table<Numbers>>, Rc<RefCell<usize>>);

impl Render for Around {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let heard = self.1.clone();
        div()
            .size_full()
            .on_scroll(move |_, _, _| *heard.borrow_mut() += 1)
            .child(self.0.clone())
    }
}

#[gpui::test]
#[expect(clippy::disallowed_methods, reason = "a window in memory, below the crate that opens windows")]
fn at_its_end_the_wheel_moves_the_page(cx: &mut TestAppContext) {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    let heard = Rc::<RefCell<usize>>::default();
    let rows = Numbers {
        count: 100,
        down: false,
        asked: RefCell::default(),
        acted: Rc::default(),
    };
    let counts = heard.clone();
    let build = move |cx: &mut App| {
        let table = cx.new(|cx| Table::new(rows, columns(), cx));
        cx.new(|_| Around(table, counts))
    };
    cx.update(|cx| cx.open_window(WindowOptions::default(), |_, cx| build(cx)).detach());
    cx.run_until_parked();
    let page = Page::new("page", cx.windows()[0], &cx);
    page.scroll("table-rows", 0.0, -40.0);
    assert_eq!(*heard.borrow(), 0);
    page.scroll_here(0.0, 40.0, Modifiers::default())
        .scroll_here(0.0, 40.0, Modifiers::default());
    assert_eq!(*heard.borrow(), 1);
}

#[gpui::test]
fn a_title_sorts_and_the_selection_stays_with_its_row(cx: &mut TestAppContext) {
    let s = show(cx, 100, |t| t);
    s.page.click("row-2").click("title-size");
    let by = |column, order| Event::Sorted(Sort { column, order });
    assert_eq!(s.said.borrow().last(), Some(&by("size", Order::Down)));
    assert_eq!((s.selected(), s.read(Table::range)), (Some(2), Some(97..=97)));
    assert!(s.page.shows("sorted-size") && !s.page.shows("sorted-name"));
    s.page.click("title-size");
    assert_eq!(s.said.borrow().last(), Some(&by("size", Order::Up)));
    s.page.click("title-name");
    assert_eq!(s.said.borrow().last(), Some(&by("name", Order::Up)));
}

#[gpui::test]
fn a_view_at_the_end_follows_new_rows_until_the_person_leaves_it(cx: &mut TestAppContext) {
    let s = show(cx, 100, Table::follow);
    assert!(s.page.shows("row-99"));
    s.update(|t, cx| t.change(cx, |r| r.count = 200));
    assert!(s.page.shows("row-199"));
    s.page.scroll("table-rows", 0.0, 64.0);
    assert!(!s.read(Table::is_following));
    let before = s.page.bounds("row-190").unwrap();
    s.update(|t, cx| t.change(cx, |r| r.count = 300));
    assert_eq!(s.page.bounds("row-190"), Some(before));
    s.update(Table::to_end);
    assert!(s.read(Table::is_following) && s.page.shows("row-299"));
    // Fewer rows than before: the view stays inside.
    s.update(|t, cx| t.change(cx, |r| r.count = 5));
    assert!(s.page.shows("row-0") && s.page.shows("row-4"));
}

/// The lines of a log, each known by its number, in any order.
struct Lines(Vec<u64>);

impl Rows for Lines {
    type Key = u64;
    fn count(&self) -> u64 {
        self.0.len() as u64
    }
    fn key(&self, place: u64) -> Option<u64> {
        self.0.get(place as usize).copied()
    }
    fn place(&self, key: &u64) -> Option<u64> {
        self.0.iter().position(|k| k == key).map(|p| p as u64)
    }
    fn text(&self, place: u64, _: &'static str, _: &App) -> SharedString {
        format!("line {}", self.0[place as usize]).into()
    }
}

/// A table of lines, ten of 32 pixels in view.
struct Log {
    page: Page,
    table: Entity<Table<Lines>>,
    cx: TestAppContext,
}

impl Log {
    fn new(cx: &TestAppContext, lines: impl IntoIterator<Item = u64>, with: fn(Table<Lines>) -> Table<Lines>) -> Self {
        let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
        let lines = Lines(lines.into_iter().collect());
        let window = open(&cx, move |cx| with(Table::new(lines, vec![Column::new("name", "Name")], cx)));
        let table = cx.update(|cx| window.entity(cx)).unwrap();
        let page = Page::new("log", window.into(), &cx);
        page.resize(600.0, 28.0 + 320.0);
        cx.run_until_parked();
        Self { page, table, cx }
    }
    fn now(&self, lines: impl IntoIterator<Item = u64>) {
        let mut cx = self.cx.clone();
        let lines = lines.into_iter().collect();
        self.table.update(&mut cx, |t, cx| t.change(cx, |l| l.0 = lines));
        cx.run_until_parked();
    }
    /// Where a line stands below the titles, when it is in view.
    fn y(&self, line: u64) -> Option<f32> {
        let place = self.cx.read(|cx| self.table.read(cx).rows().place(&line))?;
        let row = self.page.bounds(&format!("row-{place}"))?;
        Some(f32::from(row.top() - self.page.bounds("table-rows").unwrap().top()))
    }
}

/// Lines come above the view when the newest stand first, and when a second log brings older ones.
#[gpui::test]
fn a_view_keeps_the_lines_of_a_log(cx: &mut TestAppContext) {
    let up = || (1000..1200).collect::<Vec<u64>>();
    let down = || (1000..1200).rev().collect::<Vec<u64>>();
    // 1,605 pixels down, the lines at the places 50 to 60 are in view.
    for (case, before, after, line, y) in [
        ("newer lines above", down(), (1000..1250).rev().collect(), 1149, -5.0),
        ("newer lines below", up(), (1000..1250).collect(), 1050, -5.0),
        ("older lines above", up(), (960..1200).collect(), 1050, -5.0),
        ("the lines above are gone", up(), (1030..1200).collect(), 1050, -5.0),
        (
            "lines above and the first three in view are gone",
            up(),
            (1000..1020).chain(1053..1200).collect(),
            1053,
            91.0,
        ),
        ("every second line is hidden", up(), (1001..1200).step_by(2).collect(), 1051, 27.0),
        ("the same lines", down(), down(), 1149, -5.0),
    ] {
        let log = Log::new(cx, before, |t| t);
        log.page.scroll("table-rows", 0.0, -1605.0);
        assert_eq!(log.y(line), Some(y), "before: {case}");
        log.now(after);
        assert_eq!(log.y(line), Some(y), "{case}");
    }
}

#[gpui::test]
fn a_view_of_a_log_shows_new_lines_at_the_end_where_they_come(cx: &mut TestAppContext) {
    // The newest first: at the top the new ones come into view.
    let log = Log::new(cx, (0..100).rev(), |t| t);
    log.now((0..150).rev());
    assert_eq!(log.y(149), Some(0.0));

    // The newest last: a view that follows stays at the end, also when the oldest lines go.
    let log = Log::new(cx, 100..200, Table::follow);
    log.now(120..250);
    assert_eq!(log.y(249), Some(288.0));
    // Once the person is at its top, older lines come above the view.
    log.page.scroll("table-rows", 0.0, 1e6);
    assert_eq!(log.y(120), Some(0.0));
    log.now(90..260);
    assert_eq!(log.y(120), Some(0.0));
}

#[gpui::test]
fn a_view_of_a_log_stays_inside_when_its_lines_are_gone(cx: &mut TestAppContext) {
    let log = Log::new(cx, 0..200, |t| t);
    log.page.scroll("table-rows", 0.0, -1600.0);
    log.now(500..520);
    assert_eq!(log.y(519), Some(288.0), "the last line stands at the lower edge");
    log.now([]);
    log.now(0..5);
    assert_eq!(log.y(0), Some(0.0));
}

/// A list that sorts itself again keeps its place, not one of its rows.
#[gpui::test]
fn a_view_of_a_log_stays_at_its_place_in_another_order(cx: &mut TestAppContext) {
    let log = Log::new(cx, 0..200, |t| t);
    log.page.scroll("table-rows", 0.0, -1605.0);
    log.now((0..200).rev());
    assert_eq!((log.y(149), log.y(50)), (Some(-5.0), None));
}

/// Whether the newest rows come last, and the view follows them, or first, and it stands at the top.
#[gpui::test]
fn a_lower_window_keeps_the_newest_row_in_view(cx: &mut TestAppContext) {
    for first in [false, true] {
        let s = show(cx, 100, move |t| if first { t } else { t.follow() });
        s.update(|t, cx| t.change(cx, |r| r.down = first));
        let place = |newest: u64| if first { 0 } else { newest };
        let is_in_view = |newest: u64| {
            let rows = s.page.bounds("table-rows").unwrap();
            let row = s.page.bounds(&format!("row-{}", place(newest)));
            row.is_some_and(|row| row.top() >= rows.top() && row.bottom() <= rows.bottom())
        };
        assert!(is_in_view(99), "newest first: {first}");
        let before = s.page.bounds("table-rows").unwrap();
        s.page.resize(f32::from(before.size.width), 200.0);
        assert!(s.page.whole("table-rows").size.height < before.size.height);
        assert!(is_in_view(99), "newest first: {first}");
        s.update(|t, cx| t.change(cx, |r| r.count = 200));
        assert!(is_in_view(199), "newest first: {first}");
    }
}

#[gpui::test]
fn a_menu_belongs_to_its_row_and_gives_the_keyboard_back(cx: &mut TestAppContext) {
    let s = show(cx, 100, |t| t);
    s.page.click("more-4");
    assert!(s.page.shows("menu-of-4"));
    assert_eq!(s.selected(), Some(4));
    s.page.press("escape");
    assert!(!s.page.shows("menu-of-4"));
    s.page.press("down").press("shift-f10");
    assert!(s.page.shows("menu-of-5"));
    s.page.press("escape").press("down");
    assert_eq!(s.selected(), Some(6));
}

/// Numbers end at the right edge of their column, and so does their title.
#[gpui::test]
fn the_arrow_of_a_number_column_stands_before_its_title(cx: &mut TestAppContext) {
    let s = show(cx, 5, |t| t);
    s.page.click("title-size");
    let [title, arrow] = ["title-size", "sorted-size"].map(|name| s.page.bounds(name).unwrap());
    assert!(title.right() - arrow.right() > px(20.0), "{title:?} {arrow:?}");
}

/// A live list sorts again while its menu is open.
#[gpui::test]
fn a_menu_acts_on_the_row_it_was_opened_for(cx: &mut TestAppContext) {
    let s = show(cx, 100, |t| t);
    s.page.click("more-5");
    s.update(|t, cx| t.change(cx, |r| r.down = true));
    s.page.click("menu-of-5");
    assert_eq!(s.read(|t| t.rows().acted.borrow().clone()), [5]);
}

/// Its menu would take the keyboard and show nothing.
#[gpui::test]
fn a_row_with_an_empty_menu_opens_none(cx: &mut TestAppContext) {
    let s = show(cx, 100, |t| t);
    s.page.click("row-9").press("shift-f10").press("down");
    assert_eq!(s.selected(), Some(10));
}

/// Without a selection a page key counts from what is in view, and the scroll bar selects nothing.
#[gpui::test]
fn a_page_key_goes_on_from_the_view(cx: &mut TestAppContext) {
    let s = show(cx, MANY, |t| t);
    s.page.click("table-bar");
    assert_eq!(s.selected(), None);
    s.page.press("pagedown");
    let first = s.selected().unwrap();
    assert!(first.abs_diff(MANY / 2) < 20, "row {first}");
    s.update(|t, cx| t.select(None, cx));
    s.page.press("pageup");
    assert!(s.selected().unwrap().abs_diff(MANY / 2) < 20);
}

#[gpui::test]
fn the_button_of_a_row_keeps_the_selected_rows(cx: &mut TestAppContext) {
    let s = show(cx, 100, Table::ranges);
    s.page.click("row-3").click_with("row-6", Modifiers::shift()).click("more-4");
    assert!(s.page.shows("menu-of-3-to-6"));
    assert_eq!(s.read(Table::range), Some(3..=6));
}

#[gpui::test]
fn a_row_chosen_before_the_first_drawing_stands_in_the_middle(cx: &mut TestAppContext) {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    let window = open(&cx, |cx| {
        let rows = Numbers {
            count: 1000,
            down: false,
            asked: RefCell::default(),
            acted: Rc::default(),
        };
        let mut table = Table::new(rows, columns(), cx).follow();
        table.select(Some(500), cx);
        table
    });
    let page = Page::new("table", window.into(), &cx);
    let (row, table) = (page.bounds("row-500").unwrap(), page.bounds("table").unwrap());
    let middle = (table.top() + px(28.0) + table.bottom()) / 2.0;
    assert!((row.center().y - middle).abs() <= px(1.0), "{row:?} in {table:?}");
}

#[gpui::test]
fn the_person_chooses_the_columns(cx: &mut TestAppContext) {
    let s = show(cx, 100, |t| t);
    assert!(s.page.shows("title-size") && !s.page.shows("title-rare"));
    assert_eq!(s.read(Table::hidden), None);
    // The first entry is "Size": "Name" is always shown and is not in the menu.
    s.page.click("table-columns").press("down").press("enter");
    assert!(!s.page.shows("title-size"));
    assert_eq!(s.said.borrow().last(), Some(&Event::Columns));
    assert_eq!(s.read(Table::hidden), Some(vec!["rare", "size"]));
}

#[gpui::test]
fn kept_columns_are_used_again(cx: &mut TestAppContext) {
    let s = show(cx, 100, |t| t.with_hidden(&["size".into(), "gone in this version".into()]));
    assert!(s.page.shows("title-rare") && !s.page.shows("title-size"));
    assert_eq!(s.read(Table::hidden), Some(vec!["size"]));
}

#[gpui::test]
fn without_rows_it_says_why(cx: &mut TestAppContext) {
    let s = show(cx, 10, |t| t);
    s.page.click("row-3");
    s.update(|t, cx| t.change(cx, |r| r.count = 0));
    assert!(s.page.shows("table-message") && !s.page.shows("table-retry"));
    s.update(|t, cx| {
        t.change(cx, |r| r.count = 10);
        t.set_state(State::Loading, cx);
    });
    assert!(s.page.shows("table-loading") && !s.page.shows("table-message"));
    // Nobody sees a row now, so no key acts on one.
    s.page.press("down secondary-c");
    assert_eq!((s.selected(), s.cx.read_from_clipboard()), (Some(3), None));
    s.update(|t, cx| t.set_state(State::Failed("The service doesn't answer.".into()), cx));
    s.page.click("table-retry");
    assert_eq!(s.said.borrow().last(), Some(&Event::Retry));
    // A key does nothing, until there are rows.
    s.update(|t, cx| {
        t.change(cx, |r| r.count = 0);
        t.select(None, cx);
        t.set_state(State::Ready, cx);
    });
    s.page.click("table-message").press("down");
    assert_eq!(s.selected(), None);
    s.update(|t, cx| t.change(cx, |r| r.count = 5));
    s.page.press("down");
    assert_eq!(s.selected(), Some(0));
}

#[gpui::test]
fn another_density_keeps_the_first_row(cx: &mut TestAppContext) {
    let s = show(cx, MANY, |t| t);
    s.update(|t, cx| t.select(Some(30_000_000), cx));
    let top = |s: &Shown| (29_999_980..30_000_010).find(|p| s.page.shows(&format!("row-{p}")));
    let before = top(&s);
    let cx = s.cx.clone();
    cx.update(|cx| {
        let look = Theme::get(cx).look;
        apply(
            Look {
                density: Density::Compact,
                ..look
            },
            cx,
        );
    });
    cx.run_until_parked();
    assert!(before.is_some());
    assert_eq!(top(&s), before);
    assert_eq!(s.page.whole("row-30000000").size.height, px(24.0));
}

/// Two programs with two connections each.
struct Tree {
    open: [bool; 2],
}

impl Tree {
    fn all(&self) -> Vec<(usize, Option<usize>)> {
        let kids = |i: usize| (0..2).filter(move |_| self.open[i]).map(move |k| (i, Some(k)));
        (0..2).flat_map(|i| std::iter::once((i, None)).chain(kids(i))).collect()
    }
}

impl Rows for Tree {
    type Key = (usize, Option<usize>);
    fn count(&self) -> u64 {
        self.all().len() as u64
    }
    fn key(&self, place: u64) -> Option<Self::Key> {
        self.all().get(place as usize).copied()
    }
    fn place(&self, key: &Self::Key) -> Option<u64> {
        self.all().iter().position(|k| k == key).map(|p| p as u64)
    }
    fn text(&self, place: u64, _: &'static str, _: &App) -> SharedString {
        format!("{:?}", self.key(place)).into()
    }
    fn branch(&self, place: u64) -> Option<Branch> {
        self.key(place).map(|(i, kid)| Branch {
            level: usize::from(kid.is_some()),
            open: kid.is_none().then(|| self.open[i]),
            heading: false,
        })
    }
    fn toggle(&mut self, place: u64, _: &mut App) {
        if let Some((i, _)) = self.key(place) {
            self.open[i] = !self.open[i];
        }
    }
}

#[gpui::test]
fn a_tree_folds_with_the_keyboard_and_the_pointer(cx: &mut TestAppContext) {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    let window = open(&cx, |cx| {
        Table::new(Tree { open: [true, false] }, vec![Column::new("name", "Name").always()], cx)
    });
    let page = Page::new("tree", window.into(), &cx);
    let selected = || window.read_with(&cx, |t, _| t.selected().copied()).unwrap();
    let count = || window.read_with(&cx, |t, _| t.rows().count()).unwrap();
    page.click("row-2");
    let steps = [
        ("left", (0, None), 4),
        ("left", (0, None), 2),
        ("right", (0, None), 4),
        ("right", (0, Some(0)), 4),
        ("right", (0, Some(0)), 4),
        ("end", (1, None), 4),
        ("left", (1, None), 4),
        ("right", (1, None), 6),
    ];
    for (i, (key, row, rows)) in steps.into_iter().enumerate() {
        page.press(key);
        assert_eq!((selected(), count()), (Some(row), rows), "step {i}: {key}");
    }
    // The sign folds and doesn't select.
    page.click("fold-0");
    assert_eq!((selected(), count()), (Some((1, None)), 4));
    assert!(!page.shows("fold-2"));
}

#[gpui::test]
fn a_heading_takes_the_whole_row_and_has_no_menu(cx: &mut TestAppContext) {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    let window = open(&cx, |cx| Table::new(Heading, columns(), cx));
    let page = Page::new("heading", window.into(), &cx);
    assert!(page.shows("name-1") && page.shows("size-1") && page.shows("more-1"));
    assert!(page.shows("name-0") && !page.shows("size-0") && !page.shows("more-0"));
    let [heading, last] = ["name-0", "size-1"].map(|cell| page.whole(cell));
    assert!(heading.right() >= last.right(), "{heading:?} {last:?}");
    page.click("name-0").press("shift-f10").press("down");
    assert_eq!(window.read_with(&cx, |t, _| t.selected().copied()).unwrap(), Some(1));
}

/// A heading and a row below it.
struct Heading;

impl Rows for Heading {
    type Key = u64;
    const MENU: bool = true;
    fn menu(&self, _: &u64, _: &App) -> Vec<menu::Entry> {
        vec![menu::Entry::new("Open", |_, _| {})]
    }
    fn count(&self) -> u64 {
        2
    }
    fn key(&self, place: u64) -> Option<u64> {
        Some(place)
    }
    fn place(&self, key: &u64) -> Option<u64> {
        Some(*key)
    }
    fn text(&self, _: u64, _: &'static str, _: &App) -> SharedString {
        SharedString::default()
    }
    fn cell(&self, place: u64, column: &'static str, _: &mut Window, _: &mut App) -> Option<AnyElement> {
        let cell = div().w_full().h(px(10.0)).debug_selector(move || format!("{column}-{place}"));
        Some(cell.into_any_element())
    }
    fn branch(&self, place: u64) -> Option<Branch> {
        Some(Branch {
            level: place as usize,
            open: (place == 0).then_some(true),
            heading: place == 0,
        })
    }
}

#[gpui::test]
fn a_text_that_is_cut_shows_itself_whole(cx: &mut TestAppContext) {
    let s = show(cx, 100, |t| t);
    let whole = |s: &Shown, row: &str| {
        s.page.point_at(row, -200.0, 0.0);
        s.cx.executor().advance_clock(std::time::Duration::from_secs(2));
        s.cx.run_until_parked();
        s.page.shows("whole-text")
    };
    assert!(!whole(&s, "row-3"));
    // Row 8 holds a long text.
    assert!(whole(&s, "row-8"));
    // It doesn't cover an open menu.
    s.page.click_other("row-3");
    assert!(s.page.shows("menu-0"));
    assert!(!whole(&s, "row-8"));
    s.page.press("escape");
    assert!(whole(&s, "row-8"));
}

/// Two cells that draw the same sign, as a value does that nobody knows. Each has its own reason.
struct Signs;

impl Rows for Signs {
    type Key = u64;
    fn count(&self) -> u64 {
        2
    }
    fn key(&self, place: u64) -> Option<u64> {
        Some(place)
    }
    fn place(&self, key: &u64) -> Option<u64> {
        Some(*key)
    }
    fn text(&self, _: u64, _: &'static str, _: &App) -> SharedString {
        SharedString::default()
    }
    fn cell(&self, place: u64, column: &'static str, _: &mut Window, _: &mut App) -> Option<AnyElement> {
        let sign = div()
            .id("sign")
            .w_full()
            .h(px(10.0))
            .debug_selector(move || format!("{column}-{place}"));
        Some(sign.tooltip(tip(format!("Why {column} is not known."))).into_any_element())
    }
}

/// A page gives its sign one name. The table keeps the cells apart, so that no page has to think of it.
#[gpui::test]
fn each_sign_of_a_row_says_its_own_reason(cx: &mut TestAppContext) {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    let columns = vec![Column::new("first", "First"), Column::new("second", "Second")];
    let window = open(&cx, |cx| Table::new(Signs, columns, cx));
    let page = Page::new("signs", window.into(), &cx);
    page.resize(600.0, 200.0);
    for sign in ["first-0", "second-0", "second-1", "first-1"] {
        page.point_at(sign, 0.0, 0.0);
        cx.executor().advance_clock(std::time::Duration::from_secs(2));
        cx.run_until_parked();
        assert!(page.shows("tip"), "{sign} says nothing");
        // Away from every cell, so that the next one can't live on this tip.
        page.point_at("table-head", 0.0, 0.0);
        cx.executor().advance_clock(std::time::Duration::from_secs(2));
        cx.run_until_parked();
        assert!(!page.shows("tip"), "{sign}: it stays");
    }
}

/// A hundred rows with six columns of 212 pixels each.
struct Wide {
    /// Whether the rows are branches of a tree, and how often one was folded.
    tree: Option<usize>,
}

impl Rows for Wide {
    type Key = u64;

    fn count(&self) -> u64 {
        100
    }
    fn key(&self, place: u64) -> Option<u64> {
        (place < 100).then_some(place)
    }
    fn place(&self, key: &u64) -> Option<u64> {
        Some(*key)
    }
    fn text(&self, place: u64, column: &'static str, _: &App) -> SharedString {
        format!("{column} {place}").into()
    }
    fn cell(&self, place: u64, column: &'static str, _: &mut Window, _: &mut App) -> Option<AnyElement> {
        let mark = div().debug_selector(move || format!("{column}-{place}"));
        Some(mark.w_full().h(px(10.0)).into_any_element())
    }
    fn branch(&self, _: u64) -> Option<Branch> {
        self.tree.map(|_| Branch {
            open: Some(false),
            ..Branch::default()
        })
    }
    fn toggle(&mut self, _: u64, _: &mut App) {
        self.tree = self.tree.map(|times| times + 1);
    }
}

const WIDE: [&str; 6] = ["a", "b", "c", "d", "e", "f"];
/// What each column takes.
const EACH: f32 = 200.0 + 2.0 * PAD;
/// What the scroll bar at the side and the button for the columns take from the room of the columns.
const BESIDE: f32 = 12.0 + 28.0;

/// A window of 600 pixels; `sideways`: the switch of the table.
fn wide(cx: &mut TestAppContext, sideways: bool, tree: Option<usize>) -> (Page, Entity<Table<Wide>>, TestAppContext) {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    let columns = WIDE.map(|id| Column::new(id, id).width(Width::Fixed(200.0)).sorts(Order::Up));
    let window = open(&cx, move |cx| {
        let table = Table::new(Wide { tree }, columns.to_vec(), cx);
        if sideways { table.sideways() } else { table }
    });
    let table = cx.update(|cx| window.entity(cx)).unwrap();
    let page = Page::new("table", window.into(), &cx);
    page.resize(600.0, 348.0);
    (page, table, cx)
}

/// Where the titles in view begin, by their column.
fn titles(page: &Page) -> Vec<(&'static str, f32)> {
    let at = |id| Some((id, f32::from(page.bounds(&format!("title-{id}"))?.left())));
    WIDE.into_iter().filter_map(at).collect()
}

#[gpui::test]
fn the_titles_and_the_rows_move_sideways_together(cx: &mut TestAppContext) {
    let (page, table, cx) = wide(cx, true, None);
    assert_eq!(titles(&page), [("a", PAD), ("b", PAD + EACH), ("c", PAD + 2.0 * EACH)]);
    page.scroll("table-rows", -300.0, -1.0);
    let now = titles(&page);
    assert_eq!(
        now,
        [
            ("b", PAD + EACH - 300.0),
            ("c", PAD + 2.0 * EACH - 300.0),
            ("d", PAD + 3.0 * EACH - 300.0),
            ("e", PAD + 4.0 * EACH - 300.0)
        ]
    );
    for (id, left) in now {
        let cell = page.bounds(&format!("{id}-0")).unwrap();
        assert_eq!(f32::from(cell.left()), left + PAD, "{id}");
    }
    assert!(
        page.shows("row-0") && !page.shows("a-0"),
        "nothing moved down, and what is out of view is not made"
    );
    // Where a cell stands now is the title of its column.
    let (cell, head) = (page.bounds("d-0").unwrap(), page.bounds("table-head").unwrap());
    page.click_at(gpui::point(cell.center().x, head.center().y));
    let sorted = cx.read(|cx| table.read(cx).selected().copied());
    assert!(page.shows("sorted-d") && sorted.is_none());
}

#[gpui::test]
fn a_key_shows_the_next_column_whole(cx: &mut TestAppContext) {
    let (page, ..) = wide(cx, true, None);
    page.click("row-1");
    let right = 600.0 - BESIDE;
    let whole = |id: &str| {
        let at = page.bounds(&format!("title-{id}")).unwrap();
        (f32::from(at.left()), f32::from(at.right()))
    };
    for id in ["c", "d", "e", "f", "f"] {
        page.press("right");
        assert_eq!(whole(id), (right - EACH, right), "{id}");
    }
    for id in ["d", "c", "b", "a", "a"] {
        page.press("left");
        assert_eq!(whole(id), (PAD, PAD + EACH), "{id}");
    }
}

/// In a window without room for a column, moved to where a later one begins.
#[gpui::test]
fn a_table_without_any_room_shows_the_column_at_its_edge(cx: &mut TestAppContext) {
    let (page, ..) = wide(cx, true, None);
    page.click("row-1").press("end");
    while !page.shows("title-f") {
        page.press("right");
    }
    page.press("left");
    let first = titles(&page)[0].0;
    assert_ne!(first, "a");
    page.resize(46.0, 348.0);
    assert_eq!(titles(&page), [(first, PAD)]);
}

/// A page that scrolls itself, with all of the table in it. It notes how high it makes the table.
struct Whole(Entity<Table<Wide>>, Rc<Cell<gpui::Pixels>>);

impl gpui::Render for Whole {
    fn render(&mut self, _: &mut gpui::Window, cx: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
        let high = self.0.read(cx).whole_height(cx);
        self.1.set(high);
        div().child(div().h(high).child(self.0.clone()))
    }
}

/// Whether there is a scroll bar below is known only once the table was drawn, and then the page makes room for it by itself.
#[gpui::test]
fn the_whole_height_has_room_for_the_bar_below(cx: &mut TestAppContext) {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    let (high, seen) = (Rc::new(Cell::new(px(0.0))), Rc::new(OnceCell::new()));
    let (given, made) = (high.clone(), seen.clone());
    let window = open(&cx, move |cx| {
        let columns = WIDE.map(|id| Column::new(id, id).width(Width::Fixed(200.0)));
        let table = cx.new(|cx| Table::new(Wide { tree: None }, columns.to_vec(), cx).sideways());
        drop(made.set(table.downgrade()));
        Whole(table, given)
    });
    let wants = || cx.read(|cx| seen.get().unwrap().upgrade().unwrap().read(cx).whole_height(cx));
    let hand = gpui::VisualTestContext::from_window(window.into(), &cx);
    hand.simulate_resize(gpui::size(px(2000.0), px(600.0)));
    cx.run_until_parked();
    let without = high.get();
    assert_eq!(without, wants());
    hand.simulate_resize(gpui::size(px(600.0), px(600.0)));
    cx.run_until_parked();
    assert_eq!(high.get(), wants());
    assert!(high.get() > without);
}

/// In a tree the arrows fold, and with Shift they move to the columns.
#[gpui::test]
fn the_arrows_fold_a_tree_and_with_shift_move_it_sideways(cx: &mut TestAppContext) {
    let (page, table, cx) = wide(cx, true, Some(0));
    let folded = || cx.read(|cx| table.read(cx).rows().tree);
    page.click("row-1").press("right");
    assert_eq!((folded(), titles(&page)[0]), (Some(1), ("a", PAD)));
    page.press("shift-right");
    assert_eq!((folded(), titles(&page)[2]), (Some(1), ("c", 600.0 - BESIDE - EACH)));
}

#[gpui::test]
fn a_wider_view_never_stands_beyond_the_last_column(cx: &mut TestAppContext) {
    let (page, ..) = wide(cx, true, None);
    page.scroll("table-rows", -5000.0, 0.0);
    for width in [600.0, 900.0] {
        page.resize(width, 348.0);
        assert_eq!(f32::from(page.bounds("title-f").unwrap().right()), width - BESIDE, "{width}");
    }
    // Here there is room for all of them.
    page.resize(1400.0, 348.0);
    assert_eq!(titles(&page).first(), Some(&("a", PAD)));
    assert!(!page.shows("table-bar-below"));
}

#[gpui::test]
fn the_bar_below_moves_the_columns_and_covers_no_row(cx: &mut TestAppContext) {
    let (page, ..) = wide(cx, true, None);
    page.click("row-1").press("end");
    let (row, bar) = (page.bounds("row-99").unwrap(), page.bounds("table-bar-below").unwrap());
    assert_eq!((row.bottom(), bar.bottom()), (bar.top(), px(348.0)));
    page.hold("table-thumb-below", 5000.0, 0.0).release();
    assert_eq!(f32::from(page.bounds("title-f").unwrap().right()), 600.0 - BESIDE);
    assert!(page.shows("row-99"), "the rows stay where they are");
    // The wheel of a mouse goes sideways with Shift, and up and down without it.
    page.point_at("table-rows", 0.0, 0.0);
    page.scroll_here(0.0, 5000.0, Modifiers::shift());
    assert!(page.shows("row-99") && titles(&page)[0] == ("a", PAD));
    page.scroll_here(0.0, 5000.0, Modifiers::default());
    assert!(page.shows("row-0") && titles(&page)[0] == ("a", PAD));
}

/// Without the switch a column goes away where there is no room for it, and nothing moves sideways.
#[gpui::test]
fn a_table_without_the_switch_never_moves_sideways(cx: &mut TestAppContext) {
    let (page, ..) = wide(cx, false, None);
    let all = titles(&page);
    assert_eq!(all, [("a", PAD), ("b", PAD + EACH)]);
    assert!(!page.shows("table-bar-below"));
    page.click("row-1").press("right shift-right");
    page.scroll("table-rows", -300.0, 0.0);
    assert_eq!(titles(&page), all);
}
