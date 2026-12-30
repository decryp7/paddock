use futures::FutureExt;
use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use gpui::{
    AnyWindowHandle, App, AppContext, Context, InteractiveElement, IntoElement, MouseButton, Render, Styled, TestAppContext, Window,
    WindowOptions, div,
};
use paddock_desktop::windows::{self, OpenError, Showing};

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

#[gpui::test(iterations = 20)]
fn showing_a_window_twice_gives_the_same_one(cx: &mut TestAppContext) {
    let cx = app(cx);
    // The second time while it opens, the third when it is open.
    drop(cx.update(|cx| [show(cx), show(cx)]));
    cx.run_until_parked();
    let first = cx.windows();
    assert_eq!(first.len(), 1);
    assert_eq!((shown(&cx), cx.windows().len()), (first[0], 1));
}

#[gpui::test(iterations = 20)]
fn a_window_that_shows_itself_opens_no_second_one(cx: &mut TestAppContext) {
    let cx = app(cx);
    let window = shown(&cx);
    Page::new("main window", window, &cx).click("content");
    cx.run_until_parked();
    assert_eq!(cx.windows(), [window]);
}

#[gpui::test(iterations = 20)]
fn show_opens_a_window_that_vanished(cx: &mut TestAppContext) {
    let cx = app(cx);
    let first = shown(&cx);
    Page::new("main window", first, &cx).vanish();
    assert_eq!((cx.windows().len(), cx.read(|cx| windows::get("main", cx))), (0, None));
    let second = shown(&cx);
    assert_ne!(first, second);
    assert_eq!(cx.windows(), [second]);
}

#[gpui::test(iterations = 20)]
fn a_window_closes_also_while_it_opens(cx: &mut TestAppContext) {
    let cx = app(cx);
    let showing = cx.update(|cx| {
        let showing = show(cx);
        windows::close("main", cx);
        showing
    });
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 0);
    assert!(matches!(showing.now_or_never(), Some(Err(OpenError::Closed))));
    // Closed and shown in one step: the new one stays.
    cx.update(|cx| {
        drop(show(cx));
        windows::close("main", cx);
        drop(show(cx));
    });
    cx.run_until_parked();
    assert_eq!(cx.windows(), [cx.read(|cx| windows::get("main", cx)).unwrap()]);
}

/// Nobody holds the answer of `show`, and the window is closed after each number of steps while it opens.
#[gpui::test(iterations = 20)]
fn a_window_closed_while_it_opens_never_stays(cx: &mut TestAppContext) {
    let cx = app(cx);
    for steps in 0..10 {
        drop(cx.update(show));
        for _ in 0..steps {
            cx.executor().tick();
        }
        cx.update(|cx| windows::close("main", cx));
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 0, "after {steps} steps");
    }
}

#[test]
fn a_failure_keeps_its_cause() {
    let failed = OpenError::Failed(std::sync::Arc::new(anyhow::anyhow!("no display")));
    assert_eq!(std::error::Error::source(&failed).unwrap().to_string(), "no display");
}

#[gpui::test(iterations = 20)]
fn a_name_belongs_to_one_type_of_view(cx: &mut TestAppContext) {
    struct Other;
    impl Render for Other {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }
    let cx = app(cx);
    let window = shown(&cx);
    let other = cx.update(|cx| windows::show("main", WindowOptions::default(), cx, |_, cx| cx.new(|_| Other)));
    cx.run_until_parked();
    assert!(matches!(other.now_or_never(), Some(Err(OpenError::OtherView(name))) if name == "main"));
    assert_eq!(cx.windows(), [window]);
}

#[gpui::test(iterations = 20)]
fn a_window_can_close_itself(cx: &mut TestAppContext) {
    let mut cx = app(cx);
    let window = shown(&cx);
    cx.update_window(window, |_, _, cx| windows::close_window(cx.windows()[0], cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 0);
}

#[gpui::test(iterations = 20)]
fn opened_windows_stand_beside_each_other(cx: &mut TestAppContext) {
    let cx = app(cx);
    let [a, b] = cx.update(|cx| [0, 1].map(|_| windows::open(WindowOptions::default(), cx, |_, cx| cx.new(|_| Content))));
    cx.run_until_parked();
    let [a, b] = [a, b].map(|t| t.now_or_never().expect("it is open").unwrap().window);
    assert_ne!(a, b);
    assert_eq!(cx.windows().len(), 2);
}

/// What a window does before it closes is forgotten with the window, however it went.
#[gpui::test]
fn a_closed_window_leaves_no_question_behind(cx: &mut TestAppContext) {
    let cx = app(cx);
    let window = shown(&cx);
    let kept = std::rc::Rc::new(());
    let seen = std::rc::Rc::downgrade(&kept);
    let ask = move |window: &mut gpui::Window, cx: &mut gpui::App| {
        windows::before_close(window, cx, move |_, _| {
            let _ = &kept;
            None
        });
    };
    cx.update(|cx| window.update(cx, |_, window, cx| ask(window, cx))).unwrap();
    cx.update(|cx| window.update(cx, |_, window, _| window.remove_window())).unwrap();
    cx.run_until_parked();
    shown(&cx);
    assert!(seen.upgrade().is_none());
}

/// Red when a closed window leaves its view, its entry or a handle behind.
#[cfg(feature = "leak-detection")]
#[gpui::test]
fn a_window_opens_and_closes_100_times(cx: &mut TestAppContext) {
    let cx = app(cx);
    gpui::test_support::leaks::assert_nothing_stays(&cx, 100, || {
        shown(&cx);
        cx.update(|cx| windows::close("main", cx));
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 0);
    });
}

/// What counts as staying: without this the test above could be blind.
#[cfg(feature = "leak-detection")]
#[gpui::test]
#[should_panic(expected = "leak")]
fn a_view_that_somebody_keeps_is_seen(cx: &mut TestAppContext) {
    let mut kept = Vec::new();
    gpui::test_support::leaks::assert_nothing_stays(cx, 2, || kept.push(cx.update(|cx| cx.new(|_| Content))));
}
