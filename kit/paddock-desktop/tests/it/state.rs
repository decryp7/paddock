//! What stands in the place of something that isn't there, in a page that reads.

use gpui::button::{Button, Kind};
use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use gpui::{AppContext, Context, InteractiveElement, IntoElement, ParentElement, Render, Styled, TestAppContext, WeakEntity, Window, div};
use jiff::civil::date;
use paddock_desktop::frame::{Frame, window_options};
use paddock_desktop::state::{Instead, Reading, Trouble};
use paddock_desktop::windows;
use std::cell::Cell;
use std::rc::Rc;

#[derive(Default)]
struct Reports {
    read: Reading<&'static str>,
    tries: usize,
    /// There is no such page yet.
    later: Option<&'static str>,
}

impl Render for Reports {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let again = cx.listener(|page: &mut Self, _: &_, _, cx| {
            page.tries += 1;
            page.read.asks();
            cx.notify();
        });
        let value = |value: &&'static str| div().debug_selector(|| "value".into()).child(*value);
        let content = match self.later {
            Some(why) => {
                let button = Button::new("other", Kind::Ordinary, "Show another page").on_click(cx.listener(|page, _, _, cx| {
                    page.later = None;
                    cx.notify();
                }));
                Instead::away("page", "Comes later", why).button(button).into_any_element()
            }
            None => self.read.draw("page", again, value, cx),
        };
        Frame::new("Test").child(div().size_full().child(content))
    }
}

struct Seen {
    cx: TestAppContext,
    page: Page,
    reports: WeakEntity<Reports>,
}

impl Seen {
    fn new(cx: &TestAppContext) -> Self {
        let made = Rc::new(Cell::new(None));
        let keep = made.clone();
        let cx = start(cx, Look::new(Accent::GRAPHITE), |cx| {
            drop(windows::show("main", window_options(), cx, move |_, cx| {
                let reports = cx.new(|_| Reports::default());
                keep.set(Some(reports.downgrade()));
                reports
            }));
        });
        cx.run_until_parked();
        let page = Page::new("main", cx.read(|cx| windows::get("main", cx)).unwrap(), &cx);
        Self {
            reports: made.take().unwrap(),
            cx,
            page,
        }
    }

    fn change(&self, f: impl FnOnce(&mut Reports)) {
        let mut cx = self.cx.clone();
        let change = |page: &mut Reports, cx: &mut Context<Reports>| {
            f(page);
            cx.notify();
        };
        self.reports.update(&mut cx, change).unwrap();
        self.cx.run_until_parked();
    }

    fn tries(&self) -> usize {
        self.cx.read(|cx| self.reports.upgrade().unwrap().read(cx).tries)
    }
}

/// Which of the parts are in sight.
fn parts(page: &Page) -> Vec<&'static str> {
    let all = ["page", "page-waiting", "page-old", "value", "page-again"];
    all.into_iter().filter(|name| page.shows(name)).collect()
}

#[gpui::test]
fn a_page_shows_what_it_knows_and_why_it_knows_no_more(cx: &mut TestAppContext) {
    let app = Seen::new(cx);
    let at = date(2026, 12, 30).at(14, 28, 0, 0);
    assert_eq!(parts(&app.page), ["page", "page-waiting"]);
    app.change(|page| page.read.troubled(Trouble::Failed("The file is locked.".into())));
    assert_eq!(parts(&app.page), ["page", "page-again"]);
    app.page.click("page-again");
    assert_eq!(app.tries(), 1);
    app.page.click("page-again");
    assert_eq!(app.tries(), 1, "it is asked already");
    app.change(|page| page.read.came("42", at));
    assert_eq!(parts(&app.page), ["value"]);
    app.change(|page| page.read.troubled(Trouble::Away("The program that measures doesn't run.".into())));
    assert_eq!(
        parts(&app.page),
        ["page-old", "value", "page-again"],
        "the old value stays in sight"
    );
    app.page.click("page-again");
    assert_eq!(app.tries(), 2);
    app.change(|page| page.read.came("43", at));
    assert_eq!(parts(&app.page), ["value"]);
}

#[gpui::test]
fn the_button_works_with_the_keyboard_and_hands_it_on(cx: &mut TestAppContext) {
    let app = Seen::new(cx);
    app.change(|page| page.later = Some("This page is not built yet."));
    assert!(app.page.shows("page"));
    while !app.page.shows("focus-ring") {
        app.page.press("tab");
    }
    app.page.press("enter");
    assert_eq!(parts(&app.page), ["page", "page-waiting"]);
    assert!(
        app.page.has_keyboard(),
        "the button is gone, and the window still hears the keyboard"
    );
}

#[gpui::test]
fn a_long_reason_stays_inside_and_can_be_read_to_its_end(cx: &mut TestAppContext) {
    let app = Seen::new(cx);
    app.page.resize(360.0, 300.0);
    app.change(|page| {
        page.read
            .troubled(Trouble::Failed("The file is locked by another program. ".repeat(40).into()))
    });
    let place = app.page.bounds("page").unwrap();
    assert!(!app.page.shows("page-again"), "the text is longer than its place");
    app.page.scroll("page", 0.0, -5000.0);
    let button = app.page.bounds("page-again").unwrap();
    assert!(button.bottom() <= place.bottom(), "{button:?} in {place:?}");
    assert!(place.right() <= app.page.frame().right());
}
