//! Rows come and go above the view, and what the person reads stays where it is.

use super::*;

/// Rows with a number each. Row 0 holds as many rows below it as the second number says.
struct Few(Vec<u64>, u64);

impl Rows for Few {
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
    fn text(&self, place: u64, column: &'static str, _: &App) -> SharedString {
        format!("{column} {}", self.0[place as usize]).into()
    }
    fn branch(&self, place: u64) -> Option<Branch> {
        Some(Branch {
            level: 0,
            open: (self.key(place) == Some(0)).then(|| self.0.contains(&1)),
            heading: false,
        })
    }
    fn toggle(&mut self, _: u64, _: &mut App) {
        let held = self.1;
        self.0.retain(|key| !(1..=held).contains(key));
    }
}

struct Stands {
    table: Entity<Table<Few>>,
    page: Page,
    cx: TestAppContext,
}

impl Stands {
    /// 1,000 rows, with row 300 at the top, 8 pixels of it cut off.
    fn new(cx: &mut TestAppContext) -> Self {
        Self::that_holds(99, cx)
    }

    fn that_holds(held: u64, cx: &mut TestAppContext) -> Self {
        let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
        let window = open(&cx, move |cx| Table::new(Few((0..1_000).collect(), held), columns(), cx));
        let table = cx.update(|cx| window.entity(cx)).unwrap();
        let page = Page::new("table", window.into(), &cx);
        page.resize(600.0, 28.0 + 320.0);
        page.scroll("table-rows", 0.0, -(300.0 * 32.0 + 8.0));
        let s = Self { table, page, cx };
        assert_eq!(s.at(300), Some(-8.0));
        s
    }

    fn change(&self, f: impl FnOnce(&mut Vec<u64>)) {
        let mut cx = self.cx.clone();
        self.table.update(&mut cx, |t, cx| t.change(cx, |rows| f(&mut rows.0)));
        cx.run_until_parked();
    }

    fn change_keeping_view(&self, f: impl FnOnce(&mut Vec<u64>)) {
        let mut cx = self.cx.clone();
        self.table.update(&mut cx, |t, cx| t.change_keeping_view(cx, |rows| f(&mut rows.0)));
        cx.run_until_parked();
    }

    /// Where the row with this number stands, from the top of the view.
    fn at(&self, key: u64) -> Option<f32> {
        let place = self.cx.read(|cx| self.table.read(cx).rows().place(&key))?;
        let view = self.page.bounds("table-rows")?;
        Some(f32::from(self.page.bounds(&format!("row-{place}"))?.top() - view.top()))
    }
}

#[gpui::test]
fn rows_that_come_and_go_above_leave_the_view_where_it_is(cx: &mut TestAppContext) {
    let s = Stands::new(cx);
    s.change(|rows| drop(rows.splice(0..0, 5_000..5_070)));
    assert_eq!(s.at(300), Some(-8.0), "70 more");
    s.change(|rows| drop(rows.drain(0..170)));
    assert_eq!(s.at(300), Some(-8.0), "170 fewer");
    s.change(|rows| rows.retain(|k| k % 3 == 0));
    assert_eq!((s.at(300), s.at(303)), (Some(-8.0), Some(24.0)), "a filter that leaves it");
    s.change(|rows| rows.retain(|k| *k != 300));
    assert_eq!(s.at(303), Some(24.0), "the next one that is still there");
}

#[gpui::test]
fn when_no_row_in_view_is_left_the_nearest_one_is_shown(cx: &mut TestAppContext) {
    let s = Stands::new(cx);
    s.change(|rows| rows.retain(|k| !(290..400).contains(k)));
    assert_eq!(s.at(289), Some(0.0));
}

/// A list that is sorted by a number that rises and falls.
#[gpui::test]
fn another_order_moves_the_rows_and_not_the_view(cx: &mut TestAppContext) {
    let s = Stands::new(cx);
    s.change(|rows| {
        let first = rows.remove(300);
        rows.push(first);
    });
    assert_eq!((s.at(300), s.at(301)), (None, Some(-8.0)));
    s.change(|rows| rows.reverse());
    // The list begins with 300 and then 999 now.
    assert_eq!(s.at(700), Some(-8.0));
}

#[gpui::test]
fn a_row_that_climbs_takes_nobody_along(cx: &mut TestAppContext) {
    let s = Stands::new(cx);
    s.change(|rows| {
        let first = rows.remove(300);
        rows.insert(5, first);
        rows.push(5_000);
    });
    assert_eq!((s.at(300), s.at(301)), (None, Some(24.0)));
}

/// The newest row comes first, and the oldest one goes, so there are as many rows as before.
#[gpui::test]
fn a_full_list_leaves_the_view_at_its_rows(cx: &mut TestAppContext) {
    let s = Stands::new(cx);
    s.change(|rows| {
        rows.insert(0, 5_000);
        rows.pop();
    });
    assert_eq!(s.at(300), Some(-8.0));
}

#[gpui::test]
fn what_is_folded_with_all_that_is_in_view_is_shown(cx: &mut TestAppContext) {
    let s = Stands::that_holds(900, cx);
    let down = 300.0 * 32.0 + 8.0;
    s.page.scroll("table-rows", 0.0, down).click("row-0");
    s.page.scroll("table-rows", 0.0, -down).press("left");
    assert_eq!(s.at(0), Some(0.0));
}

#[gpui::test]
fn a_part_that_is_folded_above_the_view_moves_nothing_in_it(cx: &mut TestAppContext) {
    let s = Stands::new(cx);
    let down = 300.0 * 32.0 + 8.0;
    s.page.scroll("table-rows", 0.0, down).click("row-0");
    s.page.scroll("table-rows", 0.0, -down).press("left");
    assert_eq!(s.cx.read(|cx| s.table.read(cx).rows().count()), 901);
    assert_eq!(s.at(300), Some(-8.0));
}

#[gpui::test]
fn a_view_at_the_top_shows_what_comes_first(cx: &mut TestAppContext) {
    let s = Stands::new(cx);
    s.page.scroll("table-rows", 0.0, 1e6);
    s.change(|rows| rows.insert(0, 7_000));
    assert_eq!(s.at(7_000), Some(0.0));
}

/// Older rows come above somebody who reads the first one. Only the program knows that this isn't a list with the newest row first.
#[gpui::test]
fn who_reads_at_the_top_sees_the_same_rows_or_what_comes_first_as_the_program_says(cx: &mut TestAppContext) {
    let s = Stands::new(cx);
    let older = |rows: &mut Vec<u64>, first: u64| drop(rows.splice(0..0, first..first + 10));
    s.page.scroll("table-rows", 0.0, 1e6);
    s.change(|rows| older(rows, 7_000));
    assert_eq!((s.at(7_000), s.at(0)), (Some(0.0), None), "the newest first");
    s.change_keeping_view(|rows| older(rows, 8_000));
    assert_eq!((s.at(7_000), s.at(8_009)), (Some(0.0), None), "the oldest first");
    // Rows that stood above come back with a filter that goes, and the view is no longer at the top.
    s.change_keeping_view(|rows| older(rows, 9_000));
    assert_eq!(s.at(7_000), Some(0.0));
}
