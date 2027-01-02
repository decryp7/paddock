//! Main windows in memory, over an app like the real one.

use super::*;
use crate::desk::Opening;
use crate::test_support::test_app_on;
use crate::windows::{Windows, MAIN};
use gpui::test_support::Page;
use gpui::theme::{Accent, Look as Colours};
use gpui::TestAppContext;
use paddock_desktop::layout;

/// The program with what `orders` ordered before the window's thread came to it.
fn started(cx: &TestAppContext, orders: impl FnOnce(&Debrief)) -> (Debrief, TestAppContext) {
    let (desk, ordered) = desk::new();
    let app = test_app_on(desk);
    orders(&app);
    let of = app.clone();
    let cx = gpui::test_support::start(cx, Colours::new(Accent::GRAPHITE), move |cx| {
        layout::start_with(None, cx);
        pages::start(cx);
        drop(desk::start(of, ordered, cx));
    });
    (app, cx)
}

fn shown(app: &Debrief) {
    app.desk().open(MAIN, Opening::Shown).unwrap();
}

/// The drawn window that is remembered under `place`.
fn drawn(place: &str, cx: &TestAppContext) -> Option<Page> {
    let window = cx.read(|cx| windows::get(place, cx))?;
    Some(Page::new(place, window, cx))
}

fn work(app: &Debrief, label: &str) -> bool {
    app.state::<Windows>().get(label).is_some()
}

#[gpui::test]
fn the_first_window_is_there_with_its_pages_and_each_says_that_it_comes_later(cx: &mut TestAppContext) {
    let (app, cx) = started(cx, shown);
    assert!(drawn("main", &cx).unwrap().shows("Comes later"));
    assert_eq!(app.desk().look(MAIN).map(|look| look.visible), Some(true));
}

#[gpui::test]
fn a_start_in_the_tray_draws_nothing_until_the_window_is_asked_for(cx: &mut TestAppContext) {
    let (app, cx) = started(cx, |app| app.desk().open(MAIN, Opening::Hidden).unwrap());
    assert!(drawn("main", &cx).is_none());
    app.desk().reveal(MAIN).unwrap();
    cx.run_until_parked();
    assert!(drawn("main", &cx).is_some());
    assert!(app.desk().look(MAIN).unwrap().visible);
}

#[gpui::test]
fn a_hidden_window_goes_from_the_screen_and_its_work_comes_back_with_it(cx: &mut TestAppContext) {
    let (app, cx) = started(cx, shown);
    window_manager::open_new(&app, Vec::new()).unwrap();
    cx.run_until_parked();
    let before = app.state::<Windows>().get("w-2").unwrap();
    app.desk().hide("w-2").unwrap();
    cx.run_until_parked();
    assert!(drawn("main-2", &cx).is_none());
    assert_eq!(app.desk().look("w-2"), Some(Look::default()));
    app.desk().reveal("w-2").unwrap();
    cx.run_until_parked();
    assert!(drawn("main-2", &cx).is_some());
    assert!(std::sync::Arc::ptr_eq(&before, &app.state::<Windows>().get("w-2").unwrap()));
}

#[gpui::test]
fn the_work_of_a_closed_window_goes_and_that_of_the_last_one_stays(cx: &mut TestAppContext) {
    let (app, cx) = started(cx, shown);
    window_manager::open_new(&app, Vec::new()).unwrap();
    cx.run_until_parked();
    drawn("main-2", &cx).unwrap().vanish();
    assert_eq!(app.desk().windows(), [MAIN]);
    assert!(!work(&app, "w-2"));
    drawn("main", &cx).unwrap().vanish();
    assert_eq!(app.desk().look(MAIN), Some(Look::default()), "hidden, not gone");
    assert!(work(&app, MAIN));
}

/// Two windows that close together must not each count the other as still there.
#[gpui::test]
fn of_two_windows_that_close_in_one_step_one_keeps_its_work(cx: &mut TestAppContext) {
    let (app, cx) = started(cx, shown);
    window_manager::open_new(&app, Vec::new()).unwrap();
    cx.run_until_parked();
    cx.update(|cx| ["main", "main-2"].map(|place| windows::close(place, cx)));
    cx.run_until_parked();
    assert_eq!(
        [MAIN, "w-2"].map(|label| work(&app, label)).iter().filter(|stays| **stays).count(),
        1
    );
}

#[gpui::test]
fn a_window_takes_the_lowest_free_place_and_never_an_old_name(cx: &mut TestAppContext) {
    let (app, cx) = started(cx, shown);
    let open = || {
        let label = window_manager::open_new(&app, Vec::new()).unwrap();
        cx.run_until_parked();
        label
    };
    assert_eq!([open(), open()], ["w-2", "w-3"]);
    drawn("main-2", &cx).unwrap().vanish();
    assert_eq!(open(), "w-4");
    assert!(drawn("main-2", &cx).is_some() && drawn("main-3", &cx).is_some() && drawn("main-4", &cx).is_none());
}

#[gpui::test]
fn a_new_title_stands_in_its_window_and_is_still_there_after_hiding(cx: &mut TestAppContext) {
    let (app, cx) = started(cx, shown);
    app.state::<Windows>().get(MAIN).unwrap().set_title("Incident 12");
    app.desk().set_title(MAIN, "Incident 12").unwrap();
    cx.run_until_parked();
    let title = || cx.read(|cx| desk::title_of(MAIN, cx));
    assert_eq!(title(), "Incident 12");
    assert!(drawn("main", &cx).unwrap().shows("Incident 12"));
    app.desk().hide(MAIN).unwrap();
    cx.run_until_parked();
    app.desk().reveal(MAIN).unwrap();
    cx.run_until_parked();
    assert!(drawn("main", &cx).unwrap().shows("Incident 12"));
}
