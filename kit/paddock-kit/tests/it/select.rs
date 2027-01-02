//! Text that a person may select and copy. It is only where a part says so.

use gpui::component::input;
use gpui::select::selectable;
use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use gpui::{
    AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement, ParentElement, Render, Styled, TestAppContext, Window,
    WindowOptions, div, px,
};
use std::cell::Cell;
use std::rc::Rc;

const PATH: &str = "/var/log/system.log";
const TWICE: &str = "Said twice";
const NEXT: &str = "Another program has the file open.";

/// Something like a table with chosen rows: it has the keyboard and copies them itself.
struct Texts {
    rows: FocusHandle,
    /// Room above everything.
    above: f32,
    copied: Rc<Cell<usize>>,
}

impl Render for Texts {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // As wide as its words.
        let line = || div().h(px(40.0)).flex();
        let rows = line()
            .debug_selector(|| "rows".into())
            .track_focus(&self.rows)
            .on_action(cx.listener(|texts, _: &input::Copy, _, _| texts.copied.set(texts.copied.get() + 1)))
            .child("Rows");
        div()
            .size_full()
            .pt(px(self.above))
            .child(rows)
            .child(line().debug_selector(|| "plain".into()).child("Read just now"))
            // In one element and with one id, by mistake.
            .child(
                div()
                    .child(line().child(selectable("path", PATH)))
                    .child(line().child(selectable("path", NEXT))),
            )
            .child(line().child(selectable("path", TWICE)))
            .child(line().child(selectable("path", TWICE)))
    }
}

#[expect(clippy::disallowed_methods, reason = "a window in memory, below the crate that opens windows")]
fn shown_with_texts(cx: &TestAppContext) -> (Page, Entity<Texts>, TestAppContext) {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    let texts = cx.clone().update(|cx| {
        let texts = cx.new(|cx| Texts {
            rows: cx.focus_handle(),
            above: 0.0,
            copied: Rc::default(),
        });
        let shown = texts.clone();
        gpui::open_window(WindowOptions::default(), cx, move |_, _| shown).detach();
        texts
    });
    cx.run_until_parked();
    (Page::new("texts", cx.windows()[0], &cx), texts, cx)
}

/// With a count of how often the rows were copied.
fn shown(cx: &TestAppContext) -> (Page, Rc<Cell<usize>>, TestAppContext) {
    let (page, texts, cx) = shown_with_texts(cx);
    let copied = texts.read_with(&cx, |texts, _| texts.copied.clone());
    (page, copied, cx)
}

fn copied(cx: &TestAppContext) -> Option<String> {
    let text = cx.read_from_clipboard().and_then(|c| c.text());
    cx.write_to_clipboard(gpui::ClipboardItem::new_string(String::new()));
    text.filter(|t| !t.is_empty())
}

#[gpui::test]
fn text_is_selected_only_where_switched_on(cx: &mut TestAppContext) {
    let (page, _, cx) = shown(cx);
    // Ordinary text of a window.
    page.drag("plain", 200.0, 0.0).press("secondary-c");
    assert_eq!(copied(&cx), None);
    // From the middle to far beyond the end.
    page.drag(PATH, 400.0, 0.0).press("secondary-c");
    let half = copied(&cx).unwrap();
    assert!(PATH.ends_with(&half) && half.len() < PATH.len(), "{half}");
    // Into ordinary text: only what may be selected is.
    page.drag(PATH, 0.0, -40.0).press("secondary-c");
    let start = copied(&cx).unwrap();
    assert!(PATH.contains(&start), "{start}");
    // A click elsewhere ends it.
    page.click("plain").press("secondary-c");
    assert_eq!(copied(&cx), None);
}

/// A drag from one into the next selects the end of the one and the beginning of the other.
#[gpui::test]
fn a_selection_goes_on_in_the_next_text(cx: &mut TestAppContext) {
    let (page, _, cx) = shown(cx);
    page.drag(PATH, 0.0, 40.0).press("secondary-c");
    let both = copied(&cx).unwrap();
    let (end, begin) = both.split_once('\n').unwrap();
    assert!(PATH.ends_with(end) && NEXT.starts_with(begin), "{both}");
}

/// The same words twice with one id: they share a selection, and the window comes to rest.
#[gpui::test]
fn one_id_for_two_texts_does_not_draw_the_window_without_end(cx: &mut TestAppContext) {
    let (page, _, cx) = shown(cx);
    // Down into the first, then into the second of the two.
    for down in [80.0, 120.0] {
        page.drag(PATH, 0.0, down).press("secondary-c");
        assert!(copied(&cx).unwrap().contains(NEXT));
    }
}

/// Copy acts on what the person selected last, not on the rows that had the keyboard before.
#[gpui::test]
fn copy_takes_the_text_and_not_the_rows_beside_it(cx: &mut TestAppContext) {
    let (page, of_the_rows, cx) = shown(cx);
    page.click("rows").press("secondary-c");
    assert_eq!((copied(&cx), of_the_rows.get()), (None, 1));
    page.drag(PATH, 400.0, 0.0).press("secondary-c");
    assert!(copied(&cx).is_some());
    assert_eq!(of_the_rows.get(), 1);
}

/// From the line above down into the words, or from beside them: the most natural way.
#[gpui::test]
fn a_drag_that_begins_beside_the_words_takes_the_keyboard_too(cx: &mut TestAppContext) {
    let (page, of_the_rows, cx) = shown(cx);
    page.resize(600.0, 400.0);
    page.click("rows").press("secondary-c");
    assert_eq!(of_the_rows.get(), 1);
    page.drag("plain", -240.0, 40.0).press("secondary-c");
    let begin = copied(&cx).expect("the words are copied");
    assert!(PATH.starts_with(&begin) || PATH.ends_with(&begin), "{begin}");
    // Down into the last one.
    page.click("rows").drag("plain", -240.0, 160.0).press("secondary-c");
    let all = copied(&cx).expect("the words are copied");
    assert!(all.contains(PATH) && all.contains(NEXT) && all.contains(TWICE), "{all}");
    assert_eq!(of_the_rows.get(), 1, "the rows were not meant");
}

/// A page that reads anew moves its text, and somebody may be typing by then.
#[gpui::test]
fn a_selection_that_only_stands_takes_no_keyboard(cx: &mut TestAppContext) {
    let (page, texts, cx) = shown_with_texts(cx);
    page.drag(PATH, 400.0, 0.0);
    // As with the Tab key: no click, so the selection stays.
    let rows = texts.read_with(&cx, |texts, _| texts.rows.clone());
    let window = page.window();
    window.update(&mut cx.clone(), |_, window, cx| rows.focus(window, cx)).unwrap();
    let stays = |what: &str| {
        page.shows(PATH);
        assert!(
            window.update(&mut cx.clone(), |_, window, _| rows.is_focused(window)).unwrap(),
            "{what}"
        );
    };
    stays("before");
    window.update(&mut cx.clone(), |_, window, _| window.refresh()).unwrap();
    stays("the window is drawn anew");
    let place = page.bounds(PATH);
    cx.clone().update(|cx| {
        texts.update(cx, |texts, cx| {
            texts.above = 60.0;
            cx.notify();
        });
    });
    stays("the page has other rows above");
    assert_ne!(page.bounds(PATH), place, "the text moved");
    page.resize(600.0, 400.0);
    stays("the window has another size");
    page.press("secondary-c");
    let of_the_rows = texts.read_with(&cx, |texts, _| texts.copied.get());
    assert_eq!((of_the_rows, copied(&cx)), (1, None));
}

/// The menu belongs to the text under the pointer.
#[gpui::test]
fn the_menu_of_one_text_copies_no_other(cx: &mut TestAppContext) {
    let (page, _, cx) = shown(cx);
    page.drag(PATH, 400.0, 0.0);
    cx.write_to_clipboard(gpui::ClipboardItem::new_string("From elsewhere".into()));
    page.click_other(NEXT);
    page.click_off("Copy");
    assert_eq!(copied(&cx).as_deref(), Some("From elsewhere"));
    page.press("escape");
    // Of both, when both are selected.
    page.drag(PATH, 0.0, 40.0).click_other(NEXT);
    page.click("Copy");
    assert!(copied(&cx).unwrap().contains('\n'));
}

#[gpui::test]
fn the_other_button_offers_copy(cx: &mut TestAppContext) {
    let (page, _, cx) = shown(cx);
    cx.write_to_clipboard(gpui::ClipboardItem::new_string("From elsewhere".into()));
    page.click_other(PATH);
    // Nothing is selected yet: the entry is there and takes nothing away.
    page.click_off("Copy");
    assert_eq!(copied(&cx).as_deref(), Some("From elsewhere"));
    page.press("escape");
    page.drag(PATH, 400.0, 0.0);
    page.click_other(PATH);
    page.click("Copy");
    assert!(PATH.ends_with(&copied(&cx).unwrap()));
}
