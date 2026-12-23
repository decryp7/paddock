use crate::page::{Folder, TestApp};
use gpui::TestAppContext;

/// The name the live view has now.
fn live_name(app: &TestApp) -> String {
    app.bench(|b, cx| b.panel("live", cx).unwrap().read(cx).title_text().to_string())
}

#[gpui::test]
fn enter_answers_with_the_typed_text(cx: &mut TestAppContext) {
    let data = Folder::new();
    let app = TestApp::start(cx, &data.0);
    app.main().press("secondary-r");
    app.dialog().press("secondary-a").type_text("Requests").press("enter");
    assert!(app.dialog_of(&app.main()).is_none());
    assert_eq!(live_name(&app), "Requests");
}

#[gpui::test]
fn escape_and_the_close_button_change_nothing(cx: &mut TestAppContext) {
    let data = Folder::new();
    let app = TestApp::start(cx, &data.0);
    app.main().press("secondary-r");
    app.dialog().press("secondary-a").type_text("Requests").press("escape");
    assert!(app.dialog_of(&app.main()).is_none());
    app.main().press("secondary-r");
    app.dialog().type_text("x").click_close();
    assert!(app.dialog_of(&app.main()).is_none());
    assert_eq!(live_name(&app), "Live log");
}

#[gpui::test]
fn a_dialog_blocks_its_parent_and_no_other_window(cx: &mut TestAppContext) {
    let data = Folder::new();
    let app = TestApp::start(cx, &data.0);
    app.command("view.pop-out:notes");
    app.command("app.about");
    let main = app.main();
    // Clicks, keys and the close button of the parent do nothing; its dialog stays.
    main.click("show-live").press("secondary-shift-l");
    assert!(!main.click_close());
    assert_eq!((app.where_is("live"), app.windows()), ("dock", 3));
    assert!(!main.shows("panel-live") && main.shows("dialog-shield"));
    // The popped-out view is not the parent: it takes text.
    let notes = app.popped("notes");
    assert!(!notes.shows("dialog-shield"));
    notes.click("panel-notes").type_text("free ");
    let text = app.bench(|b, cx| b.panel("notes", cx).unwrap().read(cx).notes().unwrap().read(cx).value().to_string());
    assert!(text.contains("free "), "{text}");
    app.dialog().press("enter");
    main.click("show-live");
    assert!(main.shows("panel-live"), "the parent works again");
}

#[gpui::test]
fn enter_on_the_focused_cancel_button_cancels(cx: &mut TestAppContext) {
    let data = Folder::new();
    let app = TestApp::start(cx, &data.0);
    app.command("view.float:live");
    app.command("layout.reset");
    // Tab goes from the main button (last) to Cancel (first).
    app.dialog().press("tab").press("enter");
    assert_eq!(app.where_is("live"), "floating");
    app.command("layout.reset");
    app.dialog().press("enter");
    assert_eq!(app.where_is("live"), "dock");
}

#[gpui::test]
fn the_menu_in_the_window_opens_a_dialog(cx: &mut TestAppContext) {
    let data = Folder::new();
    let app = TestApp::start(cx, &data.0);
    app.command("view.in-window-menu");
    let main = app.main();
    main.click("File");
    main.click("Rename live view...");
    assert!(app.dialog().shows("rename"));
}

#[gpui::test]
fn a_dialog_is_as_high_as_its_content_and_over_its_parent(cx: &mut TestAppContext) {
    let data = Folder::new();
    let app = TestApp::start(cx, &data.0);
    app.command("app.about");
    // The first frame measures the content, the second has its size.
    app.dialog().shows("ok");
    let (parent, dialog) = (app.main().frame(), app.dialog().frame());
    assert!(
        parent.contains(&dialog.origin) && parent.contains(&dialog.bottom_right()),
        "{dialog:?} in {parent:?}"
    );
    let button = app.dialog().bounds("ok").unwrap();
    let below = dialog.size.height - button.bottom();
    assert!((12.0..=20.0).contains(&f32::from(below)), "{below} below the button");
}
