//! Several rows chosen, the columns that a person adds, the marks of rows, and a row that is dragged to another place.

use super::*;
use gpui::select::selectable;
use gpui::table::{Dragged, Mark};
use gpui::{Pixels, red};

impl Shown {
    /// The chosen ones of the first 20 rows, as "2-4 7".
    fn chosen(&self) -> String {
        self.read(|t| {
            let mut words: Vec<(u64, u64)> = Vec::new();
            for n in (0..20).filter(|n| t.is_chosen(n)) {
                match words.last_mut() {
                    Some((_, to)) if *to + 1 == n => *to = n,
                    _ => words.push((n, n)),
                }
            }
            let word = |(from, to): &(u64, u64)| if from == to { from.to_string() } else { format!("{from}-{to}") };
            words.iter().map(word).collect::<Vec<_>>().join(" ")
        })
    }

    fn copied(&self) -> String {
        self.cx.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default()
    }
}

/// Every step of the old program's list: a click, one with Ctrl or Cmd, one with Shift, and the keys.
#[gpui::test]
fn rows_are_chosen_one_by_one_and_in_parts(cx: &mut TestAppContext) {
    let s = show(cx, 100, Table::ranges);
    let (shift, turns) = (Modifiers::shift(), s.cx.read(Modifiers::secondary_key));
    for (row, with, want, focus) in [
        ("row-2", Modifiers::default(), "2", Some(2)),
        ("row-5", shift, "2-5", Some(5)),
        ("row-3", shift, "2-3", Some(3)),
        ("row-7", turns, "2-3 7", Some(7)),
        ("row-9", shift, "2-3 7-9", Some(9)),
        // It takes one out of the middle, and the keys go on from there though it isn't chosen.
        ("row-8", turns, "2-3 7 9", None),
        ("row-8", turns, "2-3 7-9", Some(8)),
        ("row-1", Modifiers::default(), "1", Some(1)),
    ] {
        s.said.borrow_mut().clear();
        s.page.click_with(row, with);
        assert_eq!((s.chosen().as_str(), s.selected()), (want, focus), "{row} {with:?}");
        assert!(s.said.borrow().contains(&Event::Chosen), "{row} {with:?}");
        // A row that was only taken out isn't shown anywhere as the selected one.
        let selected = s.said.borrow().iter().any(|e| matches!(e, Event::Selected(_)));
        assert_eq!(selected, focus.is_some(), "{row} {with:?}");
    }
    for (keys, want) in [
        ("shift-down", "1-2"),
        ("shift-down", "1-3"),
        ("shift-up", "1-2"),
        ("down", "3"),
        ("shift-home", "0-3"),
        ("secondary-a", "0-19"),
    ] {
        s.page.press(keys);
        assert_eq!(s.chosen(), want, "{keys}");
    }
    s.page.click_with("row-4", turns);
    assert_eq!(s.chosen(), "0-3 5-19");
    let all_without = Choice {
        parts: vec![Part::All],
        without: vec![4],
    };
    assert_eq!(s.read(Table::choice), all_without);
    assert_eq!(s.read(Table::range), None, "it isn't one piece");
    s.page.press("down");
    assert_eq!(s.chosen(), "5");
}

#[gpui::test]
fn without_ranges_every_click_chooses_one_row(cx: &mut TestAppContext) {
    let s = show(cx, 100, |t| t);
    s.page.click("row-2").click_with("row-5", s.cx.read(Modifiers::secondary_key));
    assert_eq!(s.chosen(), "5");
    s.page.press("secondary-a");
    assert_eq!(s.chosen(), "5");
    assert!(!s.said.borrow().contains(&Event::Chosen));
}

#[gpui::test]
fn rows_in_several_parts_are_copied_in_the_order_of_the_list(cx: &mut TestAppContext) {
    let s = show(cx, MANY, Table::ranges);
    let (shift, turns) = (Modifiers::shift(), s.cx.read(Modifiers::secondary_key));
    s.page.click("row-5").click_with("row-6", shift).click_with("row-1", turns);
    // A row that stands in two parts goes once.
    s.page.click_with("row-5", shift).click_with("row-3", turns).press("secondary-c");
    let names: Vec<String> = s.copied().lines().map(|l| l.split('\t').next().unwrap().to_string()).collect();
    assert_eq!(names, ["name 1", "name 2", "name 4", "name 5", "name 6"]);
    // One row that was taken out again is copied as nothing, and the clipboard keeps what it has.
    s.page.click("row-4").click_with("row-4", turns).press("secondary-c");
    assert_eq!(s.copied().lines().count(), 5);
}

#[gpui::test]
fn what_is_too_much_to_copy_can_go_to_a_file(cx: &mut TestAppContext) {
    let s = show(cx, MANY, |t| t.ranges().saves());
    s.page.click("row-3").press("secondary-a secondary-c").click("table-save");
    assert_eq!(s.said.borrow().last(), Some(&Event::Save));
    assert!(s.read(|t| t.is_chosen(&(MANY / 2))), "the click is none on a row");
}

#[gpui::test]
fn rows_that_come_into_a_chosen_part_belong_to_it(cx: &mut TestAppContext) {
    let s = show(cx, 100, Table::ranges);
    s.page.click("row-2").click_with("row-6", Modifiers::shift());
    // Turned around, the same rows lie between the same two.
    s.page.click("title-size");
    assert_eq!(s.chosen(), "2-6");
    assert_eq!(s.read(Table::range), Some(93..=97));
}

#[gpui::test]
fn a_menu_acts_on_all_chosen_rows_or_on_the_one_outside(cx: &mut TestAppContext) {
    let s = show(cx, 100, Table::ranges);
    s.page.click("row-2").click_with("row-4", Modifiers::shift());
    s.page.click_other("row-3");
    assert_eq!(s.chosen(), "2-4");
    assert!(s.page.shows("menu-of-2-to-4") && !s.page.shows("menu-of-3"));
    s.page.press("escape").click_other("row-6");
    assert_eq!(s.chosen(), "6");
    assert!(s.page.shows("menu-of-6"));
}

#[gpui::test]
fn a_list_of_which_every_row_was_taken_out_again_copies_nothing(cx: &mut TestAppContext) {
    let s = show(cx, 1, Table::ranges);
    let turns = s.cx.read(Modifiers::secondary_key);
    s.page
        .click("row-0")
        .press("secondary-a")
        .click_with("row-0", turns)
        .press("secondary-c");
    assert_eq!(s.copied(), "");
    assert!(!s.page.shows("table-said"), "no row is missing");
}

#[gpui::test]
fn a_person_adds_columns_and_takes_them_away(cx: &mut TestAppContext) {
    let s = show(cx, 100, |t| t);
    let with = |name: &str| {
        let mut all = columns();
        all.push(Column::named(name, name.to_string()).sorts(Order::Up).removable());
        all
    };
    s.page.click("table-columns").press("down").press("enter");
    assert!(!s.page.shows("title-size"));
    s.update(|t, cx| t.set_columns(with("http.status"), cx));
    assert!(s.page.shows("title-http.status") && s.page.shows("remove-http.status"));
    assert!(
        !s.page.shows("title-size") && !s.page.shows("remove-name"),
        "what was hidden stays so"
    );
    s.said.borrow_mut().clear();
    s.page.click("remove-http.status");
    assert_eq!(s.said.borrow()[..], [Event::Remove("http.status")]);
    s.update(|t, cx| t.set_columns(columns(), cx));
    assert!(!s.page.shows("title-http.status"));
}

#[test]
fn a_name_from_the_data_is_kept_once() {
    let (one, two) = (Column::named("user.id", "User"), Column::named(&["user", ".id"].concat(), "User"));
    assert!(std::ptr::eq(one.id, two.id));
}

/// Rows with a mark at each third one, that can be dragged, but for row 1.
struct Marked;

impl Rows for Marked {
    type Key = u64;
    fn count(&self) -> u64 {
        100
    }
    fn key(&self, place: u64) -> Option<u64> {
        Some(place)
    }
    fn place(&self, key: &u64) -> Option<u64> {
        Some(*key)
    }
    fn text(&self, place: u64, column: &'static str, _: &App) -> SharedString {
        format!("{column} {place}").into()
    }
    fn cell(&self, place: u64, column: &'static str, _: &mut Window, _: &mut App) -> Option<AnyElement> {
        (column == "size").then(|| selectable("size", format!("a message of row {place}")).into_any_element())
    }
    fn mark(&self, place: u64, _: &App) -> Option<Mark> {
        place.is_multiple_of(3).then(|| Mark {
            color: red(),
            sign: "S".into(),
            name: "Rule: slow queries".into(),
        })
    }
    fn drag(&self, place: u64, _: &App) -> Option<SharedString> {
        (place != 1).then(|| format!("Row {place}").into())
    }
}

type Taken = Rc<RefCell<Vec<Dragged<u64>>>>;

/// A table above a place that takes its rows.
struct Takes(Entity<Table<Marked>>, Taken);

impl Render for Takes {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let taken = self.1.clone();
        let here = div().id("here").debug_selector(|| "here".into()).h(px(60.0)).w_full();
        div()
            .size_full()
            .child(div().h(px(28.0 + 320.0)).child(self.0.clone()))
            .child(here.on_drop(move |row: &Dragged<u64>, _, _| taken.borrow_mut().push(row.clone())))
    }
}

#[expect(clippy::disallowed_methods, reason = "a window in memory, below the crate that opens windows")]
fn marked(cx: &mut TestAppContext, marks: bool) -> (Page, Entity<Table<Marked>>, Taken, TestAppContext) {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    let taken = Taken::default();
    let here = taken.clone();
    // As a program opens one: only there a text can be selected.
    let table = cx.clone().update(|cx| {
        let table = cx.new(|cx| {
            let columns = vec![
                Column::new("name", "Name").always(),
                Column::new("size", "Size").selects_text().width(Width::Fixed(200.0)),
            ];
            let table = Table::new(Marked, columns, cx);
            if marks { table.marks() } else { table }
        });
        let shown = cx.new(|_| Takes(table.clone(), here));
        gpui::open_window(WindowOptions::default(), cx, move |_, _| shown).detach();
        table
    });
    cx.run_until_parked();
    let page = Page::new("marks", cx.windows()[0], &cx);
    page.resize(600.0, 420.0);
    (page, table, taken, cx)
}

#[gpui::test]
fn a_mark_has_its_own_room_and_stays_on_a_chosen_row(cx: &mut TestAppContext) {
    let (page, table, _, cx) = marked(cx, true);
    assert!(page.shows("mark-0") && !page.shows("mark-1") && page.shows("mark-3"));
    let text_at = |page: &Page| page.bounds("title-name").unwrap().left();
    let (sign, text) = (page.bounds("mark-3").unwrap(), text_at(&page));
    assert!(sign.right() <= text + Pixels::from(0.5), "{sign:?} before {text:?}");
    page.click("row-3");
    assert!(cx.read(|cx| table.read(cx).is_chosen(&3)) && page.shows("mark-3"));
}

#[gpui::test]
fn without_the_switch_a_table_has_no_marks(cx: &mut TestAppContext) {
    let (page, ..) = marked(cx, false);
    assert!(!page.shows("mark-0") && page.bounds("title-name").unwrap().left() < px(10.0));
}

#[gpui::test]
fn a_row_is_dragged_to_another_place(cx: &mut TestAppContext) {
    let (page, table, taken, cx) = marked(cx, false);
    let far = |page: &Page, row: &str| f32::from(page.bounds("here").unwrap().center().y - page.bounds(row).unwrap().center().y);
    let down = far(&page, "row-3");
    page.hold("row-3", 0.0, down);
    assert!(page.shows("dragged"));
    page.release();
    let dropped = Dragged {
        key: 3,
        words: "Row 3".into(),
    };
    assert_eq!(taken.borrow()[..], [dropped]);
    assert!(!page.shows("dragged"));
    // The press chose it, as every press does.
    assert!(cx.read(|cx| table.read(cx).is_chosen(&3)));
    page.drag("row-1", 0.0, far(&page, "row-1"));
    assert_eq!(taken.borrow().len(), 1, "the program lets this row stay");
}

/// As in the old program: over a message a drag selects its text, and elsewhere it takes the row along. A click chooses the row in both places.
#[gpui::test]
fn over_a_text_that_can_be_selected_a_drag_selects_it(cx: &mut TestAppContext) {
    let (page, table, taken, cx) = marked(cx, false);
    let words = "a message of row 4";
    let down = f32::from(page.bounds("here").unwrap().center().y - page.bounds("row-4").unwrap().center().y);
    page.hold(words, 30.0, 0.0);
    assert!(!page.shows("dragged"));
    page.release().press("secondary-c");
    assert!(cx.read(|cx| table.read(cx).is_chosen(&4)));
    let copied = cx.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default();
    assert!(!copied.is_empty() && words.contains(&copied), "{copied}");
    page.drag(words, 0.0, down);
    assert!(taken.borrow().is_empty());
}
