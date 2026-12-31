//! Between press and release nothing moves away under the pointer.

use gpui::button::{Button, Kind};
use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use gpui::{Context, InteractiveElement, IntoElement, Modifiers, ParentElement, Render, Styled, TestAppContext, VisualTestContext};
use gpui::{Window, WindowHandle, div, point, px};

/// A line that comes and goes above a button.
#[derive(Default)]
struct Lines {
    line: Option<&'static str>,
    did: Vec<&'static str>,
}

impl Render for Lines {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let line = gpui::press::steady("line", self.line, window, cx);
        let click = cx.listener(|lines: &mut Self, _, _, _| lines.did.push("click"));
        div()
            .size_full()
            .child(gpui::focus::base(window, cx))
            .children(line.map(|line| div().debug_selector(move || line.into()).h(px(40.0)).child(line)))
            .child(Button::new("go", Kind::Ordinary, "Go").on_click(click))
    }
}

struct Shown {
    page: Page,
    window: WindowHandle<Lines>,
    cx: TestAppContext,
}

impl Shown {
    fn new(cx: &TestAppContext) -> Self {
        let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
        let window = super::open(&cx, |_| Lines::default());
        cx.update(|cx| window.update(cx, |_, window, _| window.activate_window())).unwrap();
        cx.run_until_parked();
        let page = Page::new("lines", window.into(), &cx);
        Self { page, window, cx }
    }

    fn says(&self, line: Option<&'static str>) {
        let set = |lines: &mut Lines, cx: &mut Context<Lines>| {
            lines.line = line;
            cx.notify();
        };
        self.cx.update(|cx| self.window.update(cx, |lines, _, cx| set(lines, cx))).unwrap();
        self.cx.run_until_parked();
    }

    fn waits(&self, did: &'static str) {
        let then = |lines: &mut Lines, window: &mut Window, cx: &mut Context<Lines>| {
            gpui::press::after(lines, window, cx, move |lines, _, _| lines.did.push(did));
        };
        self.cx.update(|cx| self.window.update(cx, then)).unwrap();
        self.cx.run_until_parked();
    }

    fn did(&self) -> Vec<&'static str> {
        self.window.read_with(&self.cx, |lines, _| lines.did.clone()).unwrap()
    }

    fn mouse(&self) -> VisualTestContext {
        VisualTestContext::from_window(self.window.into(), &self.cx)
    }
}

#[gpui::test]
fn a_line_that_comes_or_goes_waits_for_the_release(cx: &mut TestAppContext) {
    let app = Shown::new(cx);
    let at = app.page.bounds("go");
    app.page.hold("go", 0.0, 0.0);
    app.says(Some("first"));
    app.says(Some("newest"));
    assert_eq!(app.page.bounds("go"), at);
    app.page.release();
    assert_eq!(app.did(), ["click"]);
    assert!(app.page.shows("newest") && app.page.bounds("go") != at);
    // It goes.
    app.page.hold("go", 0.0, 0.0);
    app.says(None);
    assert!(app.page.shows("newest"));
    app.page.release();
    assert_eq!(app.did(), ["click", "click"]);
    assert!(!app.page.shows("newest") && app.page.bounds("go") == at);
    app.says(Some("first"));
    assert!(app.page.shows("first"), "at once without a press");
}

#[gpui::test]
fn what_waits_for_the_release_is_done_before_the_click(cx: &mut TestAppContext) {
    let app = Shown::new(cx);
    app.waits("now");
    assert_eq!(app.did(), ["now"]);
    app.page.hold("go", 0.0, 0.0);
    app.waits("one");
    app.waits("two");
    assert_eq!(app.did(), ["now"]);
    app.page.release();
    assert_eq!(app.did(), ["now", "one", "two", "click"]);
}

/// The button may go up where the window doesn't hear it.
#[gpui::test]
fn a_press_that_is_never_let_go_here_ends_too(cx: &mut TestAppContext) {
    let app = Shown::new(cx);
    app.page.hold("go", 0.0, 0.0);
    app.says(Some("first"));
    app.waits("moved");
    assert!(!app.page.shows("first"));
    let mut mouse = app.mouse();
    mouse.simulate_mouse_move(point(px(300.0), px(300.0)), None, Modifiers::default());
    assert!(app.page.shows("first"));
    assert_eq!(app.did(), ["moved"]);
    // Another program comes in front.
    app.page.hold("go", 0.0, 0.0);
    app.says(None);
    app.waits("left");
    assert!(app.page.shows("first"));
    mouse.deactivate_window();
    assert!(!app.page.shows("first"));
    assert_eq!(app.did(), ["moved", "left"]);
}
