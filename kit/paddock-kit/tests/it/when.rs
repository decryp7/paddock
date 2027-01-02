//! The field for a day and a time in a window: when it takes what was typed, and what happens to a text that is no moment.

use gpui::field::Field;
use gpui::field::when::{Clock, Set, When};
use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use gpui::{App, AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, TestAppContext, Window, WindowOptions, div};
use jiff::Timestamp;
use jiff::tz::TimeZone;

/// A time range, as at an import.
struct Range {
    from: Entity<When>,
    to: Entity<When>,
    told: Vec<Option<Timestamp>>,
}

impl Render for Range {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(Field::when("from", "From", &self.from, cx))
            .child(Field::when("to", "To", &self.to, cx))
    }
}

fn at(utc: &str) -> Timestamp {
    utc.parse().unwrap()
}

#[expect(clippy::disallowed_methods, reason = "a window in memory, below the crate that opens windows")]
fn open(cx: &mut App) {
    let clock = || Clock::of(TimeZone::get("Europe/Berlin").unwrap());
    cx.open_window(WindowOptions::default(), move |window, cx| {
        let from = cx.new(|cx| When::new(Some(at("2027-01-01T14:04:30Z")), clock(), window, cx));
        let to = cx.new(|cx| When::new(None, clock(), window, cx));
        cx.new(|cx: &mut Context<Range>| {
            cx.subscribe(&from, |range, _, set: &Set, _| range.told.push(set.0)).detach();
            Range {
                from,
                to,
                told: Vec::new(),
            }
        })
    })
    .detach();
}

#[gpui::test]
fn a_moment_is_taken_when_the_person_goes_on(cx: &mut TestAppContext) {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    cx.update(open);
    cx.run_until_parked();
    let window = cx.windows()[0];
    // GPUI tells of the keyboard only in the window in front.
    cx.update(|cx| window.update(cx, |_, window, _| window.activate_window())).unwrap();
    let page = Page::new("range", window, &cx);
    let range = window.downcast::<Range>().unwrap();
    let told = || range.read_with(&cx, |r, _| r.told.clone()).unwrap();
    let now = || {
        range
            .read_with(&cx, |r, cx| (r.from.read(cx).at(), r.from.read(cx).is_wrong()))
            .unwrap()
    };
    let first = Some(at("2027-01-01T14:04:30Z"));

    // Only looked at: the seconds that it doesn't show are still there.
    page.click("from").press("enter").click("to");
    assert_eq!((now(), told()), ((first, false), vec![]));

    page.click("from").press("secondary-a").type_text("2027-02-30 10:00").click("to");
    assert!(page.shows("from-wrong"));
    assert_eq!((now(), told()), ((first, true), vec![]), "the moment before it still holds");

    let second = Some(at("2027-02-28T09:00:00Z"));
    page.click("from").press("secondary-a").type_text("2027-02-28 10:00");
    assert!(!page.shows("from-wrong"), "the person repairs it");
    page.click("to");
    assert_eq!((now(), told()), ((second, false), vec![second]));

    page.click("from").press("secondary-a backspace enter");
    assert_eq!((now(), told()), ((None, false), vec![second, None]));
}

/// What a person types or pastes may be anything.
#[test]
fn no_text_stops_the_program() {
    let clock = Clock::of(TimeZone::get("Europe/Berlin").unwrap());
    for text in ["2026-10-25 02:30 +01", "-9999-12-31 23:59:59"] {
        let odd = paddock_testkit::never_panics(&paddock_testkit::corpus(text.as_bytes()), |typed| {
            clock.read(&String::from_utf8_lossy(typed))
        });
        assert!(odd.is_empty(), "{odd:?}");
    }
}
