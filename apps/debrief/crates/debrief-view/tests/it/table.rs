use debrief_view::prepared_rows::{Lines, A_SECOND, ROWS, SECONDS};
use gpui::table::{Column, Table};
use gpui::test_support::{start, Page};
use gpui::theme::{Accent, Look};
use gpui::{AppContext, TestAppContext, WindowOptions};

/// Ten minutes of new rows, without waiting for them: what counts is each of the 600 changes, not the time between them.
#[gpui::test]
fn the_row_in_view_stays_while_ten_minutes_of_rows_come(cx: &mut TestAppContext) {
    for newest_first in [true, false] {
        let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
        let build = move |cx: &mut gpui::Context<Table<Lines>>| {
            let columns = vec![Column::new("number", "Number"), Column::new("message", "Message")];
            Table::new(Lines::new(newest_first), columns, cx).hold()
        };
        cx.update(|cx| cx.open_window(WindowOptions::default(), move |_, cx| cx.new(build)).detach());
        cx.run_until_parked();
        let window = cx.windows()[0].downcast::<Table<Lines>>().unwrap();
        let table = window.entity(&cx).unwrap();
        let page = Page::new("rows", window.into(), &cx);
        page.resize(800.0, 600.0);
        // The line in the middle of the log, and a part of a row beside it, so that no edge fits by chance.
        let line = ROWS / 2;
        table.update(&mut cx.clone(), |table, cx| table.select(Some(line), cx));
        cx.run_until_parked();
        page.scroll("table-rows", 0.0, -13.0);
        let y = || {
            let place = cx.read(|cx| gpui::table::Rows::place(table.read(cx).rows(), &line)).unwrap();
            page.bounds(&format!("row-{place}")).map(|row| row.top())
        };
        let before = y();
        assert!(before.is_some(), "the line is in view");
        for second in 1..=SECONDS {
            table.update(&mut cx.clone(), |table, cx| table.change(cx, |rows| rows.count += A_SECOND));
            cx.run_until_parked();
            assert_eq!(y(), before, "after {second} s, newest first: {newest_first}");
        }
        assert_eq!(cx.read(|cx| table.read(cx).rows().count), ROWS + A_SECOND * SECONDS);
    }
}
