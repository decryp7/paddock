use crate::page::{Folder, TestApp};
use gpui::TestAppContext;
use gpui_trial::tray::FakeTray;

#[gpui::test]
fn closing_the_window_keeps_the_app_in_the_tray_which_opens_it_again(cx: &mut TestAppContext) {
    let data = Folder::new();
    let app = TestApp::start(cx, &data.0);
    app.main().click("show-notes");
    assert!(app.main().click_close());
    assert_eq!((app.windows(), app.has_main()), (0, false));
    app.click_tray_menu("Show Paddock trial");
    assert_eq!((app.windows(), app.has_main()), (1, true));
    assert!(app.main().shows("panel-notes"), "the view in front comes back");
}

/// A window can always go without our close path (found by the Linux tray self-test, run 11759): Show must open a new one, never do
/// nothing because the app still believes the old one is there.
#[gpui::test]
fn a_window_that_vanished_behind_the_apps_back_is_opened_again_by_show(cx: &mut TestAppContext) {
    let data = Folder::new();
    let app = TestApp::start(cx, &data.0);
    app.main().vanish();
    assert_eq!(app.windows(), 0, "the window is gone");
    app.click_tray_menu("Show Paddock trial");
    assert_eq!(app.windows(), 1, "Show opens a new window");
    assert!(app.has_main());
}

#[gpui::test]
fn quit_in_the_tray_menu_takes_the_icon_away(cx: &mut TestAppContext) {
    let data = Folder::new();
    let app = TestApp::start(cx, &data.0);
    app.click_tray_menu("Quit");
    assert!(app.tray.shown.borrow().is_none());
}

#[gpui::test]
fn without_a_tray_the_app_does_not_stay_behind(cx: &mut TestAppContext) {
    let data = Folder::new();
    // Even a start in the tray opens the window: there is no other way in.
    let app = TestApp::start_with(
        cx,
        &data.0,
        FakeTray {
            missing: true,
            ..Default::default()
        },
        true,
    );
    assert!(app.has_main());
    assert!(!app.main().click_close(), "the close button quits instead of hiding");
}

#[gpui::test]
fn a_hidden_start_opens_no_window(cx: &mut TestAppContext) {
    let data = Folder::new();
    let app = TestApp::start_with(cx, &data.0, FakeTray::default(), true);
    assert_eq!(app.windows(), 0);
    app.click_tray_menu("Show Paddock trial");
    assert!(app.has_main());
}

#[gpui::test]
fn the_icon_opens_and_closes_the_popover(cx: &mut TestAppContext) {
    let data = Folder::new();
    let app = TestApp::start_with(cx, &data.0, FakeTray::default(), true);
    app.click_tray_icon();
    let popover = app.popover().expect("the popover opens");
    let icon = gpui_trial::tray::Tray::rect(&*app.tray).unwrap();
    let frame = popover.frame();
    assert!(f64::from(frame.origin.y) >= icon.y + icon.h, "below the icon: {frame:?}");
    popover.click("popover-show");
    assert!(app.popover().is_none() && app.has_main());
}

#[gpui::test]
fn the_tray_shows_what_the_app_does(cx: &mut TestAppContext) {
    let data = Folder::new();
    let app = TestApp::start(cx, &data.0);
    app.click_tray_menu("Set busy");
    assert_eq!(app.tray.shown.borrow().as_ref().unwrap().icon, "busy");
    app.click_tray_menu("Set idle");
    assert_eq!(app.tray.shown.borrow().as_ref().unwrap().icon, "idle");
}
