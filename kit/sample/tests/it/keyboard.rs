//! A walk through the sample: whatever goes away with the keyboard on it, the keyboard is somewhere afterwards.

use super::{named, started};
use gpui::TestAppContext;
use gpui::test_support::Page as Window;
use paddock_desktop::{dialogs, windows};
use std::time::Duration;

/// Something answers: the keyboard is on what the window shows, before and after Esc and an arrow, and Tab leads on from there.
fn answers(window: &Window, after: &str) {
    assert!(window.has_keyboard(), "nowhere after {after}");
    window.press("escape down");
    assert!(window.has_keyboard(), "nowhere after {after}, Esc and an arrow");
    window.press("tab");
    assert!(window.shows("focus-ring"), "Tab shows nothing after {after}");
}

const PLACES: [&str; 11] = [
    "parts",
    "tables",
    "workbench",
    "editor",
    "dialogs",
    "notices",
    "past",
    "charts",
    "health-place",
    "icons",
    "board",
];

/// The place goes away as a whole, from every element in it that Tab reaches.
#[gpui::test]
fn a_place_that_goes_leaves_the_keyboard_in_the_window(cx: &mut TestAppContext) {
    let main = started(cx);
    main.resize(1200.0, 900.0);
    let mut inside = 0;
    for from in PLACES {
        for tabs in 1..=14 {
            main.click("dialogs").click(from);
            // Past the rest of the activity bar.
            let first = PLACES.len() - PLACES.iter().position(|p| *p == from).unwrap();
            main.press(&vec!["tab"; first + tabs].join(" "));
            inside += usize::from(main.shows("focus-ring"));
            cx.update(paddock_sample::notices::show_past);
            answers(&main, &format!("{from}, {tabs} tabs"));
        }
    }
    assert!(inside > 100, "only {inside} were on something");
}

#[gpui::test]
fn a_button_that_goes_leaves_the_keyboard_in_the_window(cx: &mut TestAppContext) {
    let main = started(cx);
    main.resize(1200.0, 900.0);
    cx.update(|cx| windows::to_front("main", cx));
    main.click("health-place").click("copy").click("job-cancel-1");
    cx.executor().advance_clock(Duration::from_secs(1));
    assert!(!main.shows("job-cancel-1"));
    answers(&main, "Cancel");
    // Restart does its work on a thread of its own, which a test in memory cannot follow: `escape_after_a_repair_by_keyboard` has it.
    main.click("stop-store").click("health-status").press("tab escape");
    assert!(!main.shows("health-status-panel"));
    answers(&main, "the panel of the parts");
    main.click("copy").click("jobs-status").press("tab enter");
    cx.executor().advance_clock(Duration::from_secs(1));
    answers(&main, "Cancel in the panel");
    assert!(!main.shows("jobs-status-panel"));
}

#[gpui::test]
fn a_message_that_goes_leaves_the_keyboard_in_the_window(cx: &mut TestAppContext) {
    let main = started(cx);
    main.resize(1200.0, 900.0);
    cx.update(|cx| {
        windows::to_front("main", cx);
        paddock_sample::notices::post("copied", cx);
        paddock_sample::notices::post("space", cx);
    });
    main.click("past");
    for place in ["last", "only"] {
        let id = (1..=9).rev().find(|id| main.shows(&format!("list-remove-{id}"))).unwrap();
        main.click(&format!("list-remove-{id}"));
        answers(&main, &format!("the {place} message"));
    }
    assert!((1..=9).all(|id| !main.shows(&format!("list-row-{id}"))));
}

#[gpui::test]
fn a_widget_that_goes_leaves_the_keyboard_on_the_board(cx: &mut TestAppContext) {
    let main = started(cx);
    main.resize(1200.0, 900.0);
    main.click("board").click("board-edit");
    main.press("delete");
    answers(&main, "a widget");
    assert!(!main.shows("board-done"), "Esc ended the editing");
}

#[gpui::test]
fn a_panel_that_goes_leaves_the_keyboard_in_the_workbench(cx: &mut TestAppContext) {
    let main = started(cx);
    main.resize(1200.0, 900.0);
    main.click("workbench").click("hidden-sample.hints").click("pop-out-sample.hints");
    cx.run_until_parked();
    answers(&main, "a panel that has a window of its own");
    super::resets(&main, cx);
    cx.update(|cx| main.window().update(cx, |_, w, _| w.activate_window())).unwrap();
    answers(&main, "Reset");
}

#[gpui::test]
fn what_opens_over_the_window_gives_the_keyboard_back(cx: &mut TestAppContext) {
    let main = started(cx);
    main.resize(1200.0, 900.0);
    let front = || cx.update(|cx| main.window().update(cx, |_, w, _| w.activate_window())).unwrap();
    front();
    main.click("dialogs").click("rename");
    cx.run_until_parked();
    let dialog = cx.read(|cx| dialogs::blocking(main.window().window_id(), cx)).unwrap();
    Window::new("dialog", dialog, cx).press("escape");
    front();
    answers(&main, "a dialog");
    main.press("secondary-shift-p").press("escape");
    answers(&main, "the command palette");
    main.click("tables").click_with("title-number", gpui::Modifiers::default());
    answers(&main, "a table's title");
    cx.update(paddock_sample::pages::show);
    let pages = named("pages", cx);
    pages.resize(500.0, 600.0);
    pages.click("sidebar");
    pages.press("escape");
    answers(&pages, "the sidebar over the page");
}

#[gpui::test]
fn a_panel_that_closed_itself_takes_no_keyboard_later(cx: &mut TestAppContext) {
    let main = started(cx);
    main.resize(1200.0, 900.0);
    cx.update(|cx| windows::to_front("main", cx));
    main.click("health-place").click("stop-store").click("health-status");
    assert!(main.shows("health-status-panel"), "the panel is open");
    main.press("shift-tab shift-tab");
    assert!(!main.shows("health-status-panel"), "it closed itself");
    main.click("copy").click("job-cancel-1");
    cx.executor().advance_clock(Duration::from_secs(1));
    assert!(!main.shows("job-cancel-1"), "the job ended");
    main.press("enter");
    assert!(!main.shows("health-status-panel"), "the keyboard went to the status bar");
}
