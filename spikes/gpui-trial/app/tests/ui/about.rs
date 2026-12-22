use crate::page::{Folder, TestApp};
use gpui::TestAppContext;
use gpui_trial::about::About;
use std::time::Duration;

#[gpui::test]
fn the_trial_window_counts_frames_and_memory(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let app = TestApp::start(cx, &folder.0);
    app.command("page.open:trial");
    let (page, view) = app.page("trial");
    assert!(page.shows("about-trial"));
    app.wait(Duration::from_secs(1));
    let about = view.downcast::<About>().unwrap();
    let (fps, memory) = app.cx.read(|cx| (about.read(cx).fps, about.read(cx).memory));
    assert!(
        fps.is_some_and(|f| f > 0.0) && memory.is_some_and(|m| m > 10_000_000),
        "{fps:?} {memory:?}"
    );
}

#[gpui::test]
fn without_a_main_window_the_app_says_why(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let app = TestApp::start(cx, &folder.0);
    app.cx
        .update(|cx| gpui_trial::shell::failed("The main window did not open: no adapter.", cx));
    let told = app.told.borrow();
    assert!(
        told.len() == 1 && told[0].contains("no adapter") && told[0].contains("trial.log"),
        "{told:?}"
    );
}
