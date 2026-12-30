use futures::FutureExt;
use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use gpui::{
    AnyWindowHandle, App, AppContext, Context, InteractiveElement, IntoElement, MouseButton, Render, Styled, TestAppContext, Window,
    WindowOptions, div,
};
use paddock_desktop::windows::{self, Showing};

/// A window whose content shows the main window again when it is clicked.
struct Content;

impl Render for Content {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .debug_selector(|| "content".into())
            .on_mouse_down(MouseButton::Left, |_, _, cx| drop(show(cx)))
            .on_mouse_down(MouseButton::Right, |_, _, cx| windows::close("main", cx))
    }
}

fn show(cx: &mut App) -> Showing {
    windows::show("main", WindowOptions::default(), cx, |_, cx| cx.new(|_| Content))
}

fn app(cx: &TestAppContext) -> TestAppContext {
    start(cx, Look::new(Accent::GRAPHITE), |_| {})
}

fn shown(cx: &TestAppContext) -> AnyWindowHandle {
    drop(cx.update(show));
    cx.run_until_parked();
    cx.read(|cx| windows::get("main", cx)).expect("the main window is open")
}

#[gpui::test]
fn showing_a_window_twice_gives_the_same_one(cx: &mut TestAppContext) {
    let cx = app(cx);
    // The second time while it opens, the third when it is open.
    drop(cx.update(|cx| [show(cx), show(cx)]));
    cx.run_until_parked();
    let first = cx.windows();
    assert_eq!(first.len(), 1);
    assert_eq!((shown(&cx), cx.windows().len()), (first[0], 1));
}

#[gpui::test]
fn a_window_that_shows_itself_opens_no_second_one(cx: &mut TestAppContext) {
    let cx = app(cx);
    let window = shown(&cx);
    Page::new("main window", window, &cx).click("content");
    cx.run_until_parked();
    assert_eq!(cx.windows(), [window]);
}

#[gpui::test]
fn show_opens_a_window_that_vanished(cx: &mut TestAppContext) {
    let cx = app(cx);
    let first = shown(&cx);
    Page::new("main window", first, &cx).vanish();
    assert_eq!((cx.windows().len(), cx.read(|cx| windows::get("main", cx))), (0, None));
    let second = shown(&cx);
    assert_ne!(first, second);
    assert_eq!(cx.windows(), [second]);
}

#[gpui::test]
fn a_window_closes_also_while_it_opens(cx: &mut TestAppContext) {
    let cx = app(cx);
    let showing = cx.update(|cx| {
        let showing = show(cx);
        windows::close("main", cx);
        showing
    });
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 0);
    drop(showing);
    // Closed and shown in one step: the new one stays.
    cx.update(|cx| {
        drop(show(cx));
        windows::close("main", cx);
        drop(show(cx));
    });
    cx.run_until_parked();
    assert_eq!(cx.windows(), [cx.read(|cx| windows::get("main", cx)).unwrap()]);
}

#[gpui::test]
fn a_window_can_close_itself(cx: &mut TestAppContext) {
    let mut cx = app(cx);
    let window = shown(&cx);
    cx.update_window(window, |_, _, cx| windows::close_window(cx.windows()[0], cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 0);
}

#[gpui::test]
fn opened_windows_stand_beside_each_other(cx: &mut TestAppContext) {
    let cx = app(cx);
    let [a, b] = cx.update(|cx| [0, 1].map(|_| windows::open(WindowOptions::default(), cx, |_, cx| cx.new(|_| Content))));
    cx.run_until_parked();
    let [a, b] = [a, b].map(|t| t.now_or_never().expect("it is open").unwrap().window);
    assert_ne!(a, b);
    assert_eq!(cx.windows().len(), 2);
}
