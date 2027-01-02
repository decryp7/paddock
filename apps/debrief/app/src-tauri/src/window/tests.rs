//! Main windows in memory, over an app like the real one.

use super::*;
use crate::desk::Opening;
use crate::test_support::test_app_on;
use crate::windows::{Windows, MAIN};
use gpui::test_support::Page;
use gpui::theme::{Accent, Look as Colours};
use gpui::TestAppContext;
use paddock_desktop::layout;
use paddock_desktop::notices::{self, FakeClock, FakeToaster, SharedOsSettings};
use std::sync::Arc;

/// The program with what `orders` ordered before the window's thread came to it.
fn started(cx: &TestAppContext, orders: impl FnOnce(&Debrief)) -> (Debrief, TestAppContext) {
    let (desk, ordered) = desk::new();
    let app = test_app_on(desk);
    orders(&app);
    let of = app.clone();
    let cx = gpui::test_support::start(cx, Colours::new(Accent::GRAPHITE), move |cx| {
        layout::start_with(None, cx);
        pages::start(cx);
        start_messages(cx);
        drop(desk::start(of, ordered, cx));
    });
    (app, cx)
}

fn start_messages(cx: &mut App) {
    let messages = notices::Program {
        show: Box::new(|_| {}),
        actions: Vec::new(),
        settings: SharedOsSettings::default(),
        list: None,
        file: None,
        clock: Arc::new(FakeClock::at_wall_ms(0)),
    };
    notices::start(messages, Arc::new(FakeToaster::default()), cx);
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
    assert!(Arc::ptr_eq(&before, &app.state::<Windows>().get("w-2").unwrap()));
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

/// Runs a line of a menu and waits for what it does.
fn choose(id: &str, label: &str, cx: &TestAppContext) {
    cx.update(|cx| menus::run(id, label, cx));
    cx.run_until_parked();
}

fn is_open(page: &str, label: &str, cx: &TestAppContext) -> bool {
    cx.read(|cx| desk::main(label, cx).unwrap().read(cx).open_pages(cx).contains(page))
}

/// Nothing that a person knows from the old menus may be missing, and no keys may mean two things.
#[gpui::test]
fn the_kit_takes_the_menus_of_each_system_and_every_command_is_in_them(cx: &mut TestAppContext) {
    let (_app, cx) = started(cx, shown);
    for mac in [false, true] {
        let (menus, there) = cx.read(|cx| menus::all(mac, cx));
        cx.update(|cx| paddock_desktop::menus::set("Debrief", menus, cx)).unwrap();
        let missing: Vec<&str> = debrief_view::commands::all()
            .map(|c| c.id)
            .filter(|id| !there.contains(*id))
            .collect();
        // The kit has the palette's own line.
        assert_eq!(missing, ["palette.open"], "on macOS: {mac}");
    }
}

#[gpui::test]
fn a_page_opens_from_view_and_from_the_command_that_shows_it_in_the_window_in_front(cx: &mut TestAppContext) {
    let (app, cx) = started(cx, shown);
    window_manager::open_new(&app, Vec::new()).unwrap();
    cx.run_until_parked();
    app.desk().reveal(MAIN).unwrap();
    cx.run_until_parked();
    for (id, page) in [("view:markers", "markers"), ("jobs.show", "jobs")] {
        assert!(!is_open(page, MAIN, &cx));
        choose(id, page, &cx);
        assert!(is_open(page, MAIN, &cx) && !is_open(page, "w-2", &cx), "{id}");
    }
    choose("view.resetLayout", "Reset layout", &cx);
    assert!(!is_open("markers", MAIN, &cx));
}

/// macOS keeps the menus when no window is drawn.
#[gpui::test]
fn a_page_that_is_chosen_while_the_window_is_hidden_brings_the_window_back(cx: &mut TestAppContext) {
    let (app, cx) = started(cx, shown);
    app.desk().hide(MAIN).unwrap();
    cx.run_until_parked();
    choose("view:markers", "Markers", &cx);
    assert!(drawn("main", &cx).is_some());
    assert!(is_open("markers", MAIN, &cx));
}

#[gpui::test]
fn the_window_menu_leads_to_each_window_and_opens_another(cx: &mut TestAppContext) {
    let (app, cx) = started(cx, shown);
    choose("window.new", "New window", &cx);
    let front = || cx.read(|cx| desk::front(cx).to_string());
    assert_eq!(app.desk().windows().len(), 2);
    choose("win:main", "Debrief", &cx);
    assert_eq!(front(), MAIN);
    choose("window.next", "Switch to next window", &cx);
    assert_eq!(front(), "w-2");
}

#[gpui::test]
fn a_command_that_is_not_built_says_so_by_its_name(cx: &mut TestAppContext) {
    let (_app, cx) = started(cx, shown);
    choose("video.open", "Open video…", &cx);
    assert!(drawn("main", &cx).unwrap().shows("“Open video” isn't there yet."));
}
