//! What stands in the place of something that isn't there, in a page that reads.

use gpui::button::{Button, Kind};
use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use gpui::{
    AppContext, Context, InteractiveElement, IntoElement, ParentElement, Render, SharedString, Styled, TestAppContext, WeakEntity, Window,
    div,
};
use jiff::civil::date;
use paddock_desktop::frame::{Frame, window_options};
use paddock_desktop::state::{Instead, Reading, Said, Trouble, Ways};
use paddock_desktop::windows;
use std::cell::Cell;
use std::rc::Rc;

#[derive(Default)]
struct Reports {
    read: Reading<&'static str>,
    tries: usize,
    /// The page has a button of its own for a trouble.
    helps: bool,
    helped: bool,
    /// The answer takes so long that the page lets the person stop it.
    stops: bool,
    /// There is no such page yet.
    later: Option<&'static str>,
    /// A button stands under what is read, which is as high as it needs to be.
    under: bool,
}

impl Render for Reports {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let again = cx.listener(|page: &mut Self, _: &_, _, cx| {
            page.tries += 1;
            page.read.asks();
            cx.notify();
        });
        let stop = cx.listener(|page: &mut Self, _: &_, _, cx| {
            page.read.troubled(Said::new("You stopped it", "").again("Run it again").into());
            cx.notify();
        });
        let help = self
            .helps
            .then(|| Button::new("help", Kind::Ordinary, "Open the settings").on_click(cx.listener(|page, _, _, _| page.helped = true)));
        let value = |value: &&'static str| div().debug_selector(|| "value".into()).child(*value);
        let content = match self.later {
            Some(why) => {
                let button = Button::new("other", Kind::Ordinary, "Show another page").on_click(cx.listener(|page, _, _, cx| {
                    page.later = None;
                    page.read.asks();
                    cx.notify();
                }));
                Instead::away("page", "Comes later", why).button(button).into_any_element()
            }
            None => {
                let ways = Ways::again(again).step(help);
                let ways = if self.stops { ways.cancel(stop) } else { ways };
                self.read.draw("page", ways, value, cx)
            }
        };
        let below = self.under.then(|| Button::new("below", Kind::Ordinary, "Below"));
        let place = if self.under { div().flex_none() } else { div().size_full() };
        Frame::new("Test").child(div().size_full().child(place.child(content)).children(below))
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
    let all = ["page", "page-waiting", "page-above", "value", "page-again", "page-cancel", "help"];
    all.into_iter().filter(|name| page.shows(name)).collect()
}

#[gpui::test]
fn a_page_shows_what_it_knows_and_why_it_knows_no_more(cx: &mut TestAppContext) {
    let app = Seen::new(cx);
    let at = date(2026, 12, 30).at(14, 28, 0, 0);
    assert!(
        parts(&app.page).is_empty(),
        "nobody has asked, so it doesn't say that it is being read"
    );
    app.change(|page| page.read.asks());
    assert_eq!(parts(&app.page), ["page", "page-waiting"]);
    app.change(|page| page.read.troubled(Trouble::Failed("The file is locked.".into())));
    assert_eq!(parts(&app.page), ["page", "page-again"]);
    app.page.click("page-again");
    assert_eq!(app.tries(), 1);
    assert!(app.page.shows("It is being read"), "words say that it is tried again");
    app.page.click_off("page-again");
    assert_eq!(app.tries(), 1, "it is asked already");
    app.change(|page| page.read.came("42", at));
    assert_eq!(parts(&app.page), ["value"]);
    app.change(|page| page.read.asks());
    assert_eq!(
        parts(&app.page),
        ["page-above", "value"],
        "it is being read again, and the value stays"
    );
    app.change(|page| page.read.troubled(Trouble::Away("The program that measures doesn't run.".into())));
    assert_eq!(
        parts(&app.page),
        ["page-above", "value", "page-again"],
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

/// A reason of 1,560 letters in a small window, in every state that has one: it covers nothing, and all of it can be read.
#[gpui::test]
fn a_long_reason_covers_nothing_and_can_be_read_to_its_end(cx: &mut TestAppContext) {
    let kinds: [fn(SharedString) -> Trouble; 3] = [Trouble::Failed, Trouble::Away, Trouble::Never];
    for (kind, name) in kinds.into_iter().zip(["failed", "away", "never"]) {
        for (old, asks) in [(false, false), (false, true), (true, false), (true, true)] {
            let app = Seen::new(cx);
            app.page.resize(360.0, 300.0);
            app.change(|page| {
                page.helps = true;
                if old {
                    page.read.came("42", date(2026, 12, 30).at(14, 28, 0, 0));
                }
                page.read
                    .troubled(kind("The file is locked by another program. ".repeat(40).into()));
                if asks {
                    page.read.asks();
                }
            });
            let state = format!("{name}, old {old}, asks {asks}");
            let (page, bounds) = (&app.page, |name| {
                app.page.bounds(name).unwrap_or_else(|| panic!("{state}: no {name}"))
            });
            let (place, scrolls) = if old {
                assert!(bounds("page-above").bottom() <= bounds("value").top(), "{state}");
                assert!(bounds("page-above").right() <= page.frame().right(), "{state}");
                (bounds("page-reason"), "page-reason")
            } else {
                (bounds("page"), "page")
            };
            assert!(
                place.right() <= page.frame().right() && place.bottom() <= page.frame().bottom(),
                "{state}"
            );
            assert!(
                bounds("page-reason-text").bottom() > place.bottom(),
                "{state}: it is longer than its place"
            );
            page.scroll(scrolls, 0.0, -5000.0);
            let last = if old { "page-reason-text" } else { "help" };
            assert!(bounds(last).bottom() <= place.bottom(), "{state}: its end can be reached");
            assert!(page.shows("help"), "{state}");
            assert_eq!(page.shows("page-again"), name != "never", "{state}");
        }
    }
}

#[gpui::test]
fn what_this_computer_does_not_have_is_not_tried_again(cx: &mut TestAppContext) {
    let app = Seen::new(cx);
    app.change(|page| page.read.troubled(Trouble::Never("This computer has no battery.".into())));
    assert_eq!(parts(&app.page), ["page"]);
    app.change(|page| page.helps = true);
    assert_eq!(parts(&app.page), ["page", "help"], "a button of the page's own stays");
    app.page.click("help");
    assert!(app.cx.read(|cx| app.reports.upgrade().unwrap().read(cx).helped));
}

/// Somebody who asks for help wants to send the words.
#[gpui::test]
fn a_reason_can_be_copied(cx: &mut TestAppContext) {
    for old in [false, true] {
        let app = Seen::new(cx);
        let why = "The file is locked.";
        app.change(|page| {
            if old {
                page.read.came("42", date(2026, 12, 30).at(14, 28, 0, 0));
            }
            page.read.troubled(Trouble::Failed(why.into()));
        });
        app.page.drag("page-reason-text", -600.0, 0.0).press("secondary-c");
        let text = app.cx.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default();
        assert!(why.contains(&text) && !text.is_empty(), "old {old}: {text:?}");
    }
}

/// A page asks again when it opens, and the answer comes at once. A click in between hits what the person pointed at only when nothing moves.
#[gpui::test]
fn a_value_stays_in_its_place_while_a_newer_one_is_read(cx: &mut TestAppContext) {
    let app = Seen::new(cx);
    let at = date(2026, 12, 31).at(14, 28, 0, 0);
    app.change(|page| page.read.came("42", at));
    let before = app.page.bounds("value").unwrap();
    app.change(|page| page.read.asks());
    assert_eq!(app.page.bounds("value"), Some(before));
    let words = app.page.bounds("page-above").unwrap();
    assert!(words.top() >= before.bottom(), "they cover nothing");
    assert!(words.bottom() <= app.page.frame().bottom());
    app.change(|page| page.read.came("43", at));
    assert_eq!(app.page.bounds("value"), Some(before));
}

/// The line that says why a value is old comes above it, and not under a button that is just being pressed.
#[gpui::test]
fn the_reason_of_an_old_value_waits_for_the_release(cx: &mut TestAppContext) {
    let app = Seen::new(cx);
    app.cx
        .update(|cx| app.page.window().update(cx, |_, window, _| window.activate_window()))
        .unwrap();
    let at = date(2026, 12, 31).at(14, 28, 0, 0);
    app.change(|page| page.read.came("42", at));
    let before = app.page.bounds("value").unwrap();
    app.page.hold("value", 0.0, 0.0);
    app.change(|page| page.read.troubled(Trouble::Failed("The file is locked.".into())));
    assert_eq!(app.page.bounds("value"), Some(before));
    app.page.release();
    assert!(app.page.shows("page-above"));
    assert!(
        app.page.bounds("value").unwrap().top() > before.top(),
        "the reason has its room now"
    );
}

/// What stands below doesn't move away under a button that is just being pressed when a longer value comes.
#[gpui::test]
fn a_higher_value_waits_for_the_release(cx: &mut TestAppContext) {
    let app = Seen::new(cx);
    app.cx
        .update(|cx| app.page.window().update(cx, |_, window, _| window.activate_window()))
        .unwrap();
    let at = date(2026, 12, 31).at(14, 28, 0, 0);
    app.change(|page| {
        page.under = true;
        page.read.came("42", at);
    });
    let before = app.page.bounds("below").unwrap();
    app.page.hold("below", 0.0, 0.0);
    app.change(|page| page.read.came("42\n43\n44", at));
    assert_eq!(app.page.bounds("below"), Some(before));
    app.page.release();
    assert!(app.page.bounds("below").unwrap().top() > before.top(), "it has its room now");
}

/// Every state of a page: what is in sight, and the words on the button that asks again.
#[gpui::test]
fn each_state_has_its_words_and_its_ways(cx: &mut TestAppContext) {
    let at = date(2027, 1, 2).at(14, 28, 0, 0);
    let stopped = || Trouble::from(Said::new("You stopped it", "").again("Try again"));
    let gone = || Trouble::from(Said::new("The logs have changed since then", "").again("Run it again"));
    let damaged = || Trouble::from(Said::fault("The store is damaged", "Open the log files again."));
    type Change = Box<dyn Fn(&mut Reading<&'static str>)>;
    let old = |why: Trouble, asks: fn(&mut Reading<&'static str>)| -> Change {
        Box::new(move |r| {
            r.came("42", at);
            r.troubled(why.clone());
            asks(r);
        })
    };
    let rows: Vec<(&str, Change, &[&str], Option<&str>)> = vec![
        ("waiting", Box::new(|r| r.asks()), &["page", "page-waiting", "page-cancel"], None),
        (
            "read again",
            Box::new(move |r| {
                r.came("42", at);
                r.asks();
            }),
            &["page-above", "value", "page-cancel"],
            None,
        ),
        (
            "more is read",
            Box::new(move |r| {
                r.came("42", at);
                r.asks_more();
            }),
            &["value", "page-cancel"],
            None,
        ),
        (
            "stopped",
            Box::new(move |r| r.troubled(stopped())),
            &["page", "page-again", "help"],
            Some("Try again"),
        ),
        (
            "stopped, with an older value",
            old(stopped(), |_| {}),
            &["page-above", "value", "page-again", "help"],
            Some("Try again"),
        ),
        (
            "gone",
            old(gone(), |_| {}),
            &["page-above", "value", "page-again", "help"],
            Some("Run it again"),
        ),
        (
            "gone, and read again",
            old(gone(), Reading::asks),
            &["page-above", "value", "page-again", "page-cancel", "help"],
            Some("It is being read"),
        ),
        ("damaged", Box::new(move |r| r.troubled(damaged())), &["page", "help"], None),
        (
            "damaged, with an older value",
            old(damaged(), |_| {}),
            &["page-above", "value", "help"],
            None,
        ),
    ];
    for (name, change, seen, again) in rows {
        let app = Seen::new(cx);
        app.change(|page| {
            (page.helps, page.stops) = (true, true);
            change(&mut page.read);
        });
        assert_eq!(parts(&app.page), seen, "{name}");
        for words in ["Try again", "Run it again", "It is being read"] {
            let is_there = app.page.shows("page-again") && app.page.shows(words);
            assert_eq!(is_there, again == Some(words), "{name}: {words}");
        }
    }
}

#[gpui::test]
fn a_person_stops_what_takes_long_and_runs_it_again(cx: &mut TestAppContext) {
    let app = Seen::new(cx);
    app.change(|page| {
        page.stops = true;
        page.read.asks();
    });
    app.page.click("page-cancel");
    assert_eq!(parts(&app.page), ["page", "page-again"]);
    app.page.click("Run it again");
    assert_eq!((app.tries(), parts(&app.page)), (1, vec!["page", "page-again", "page-cancel"]));
}
