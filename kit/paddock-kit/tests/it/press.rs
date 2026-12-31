//! Between press and release nothing moves away under the pointer.

use gpui::button::{Button, Kind};
use gpui::press::Still;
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

/// Blocks above a button, each as high as it says. One of them has a button of its own at its lower end.
#[derive(Default)]
struct Blocks {
    high: Vec<Option<f32>>,
    did: usize,
}

impl Render for Blocks {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let click = cx.listener(|blocks: &mut Self, _, _, _| blocks.did += 1);
        let block = |(n, high): (usize, &Option<f32>)| {
            let part = |high: f32| div().debug_selector(move || format!("part-{n}")).flex_none().h(px(high));
            Still::new(("block", n), div().flex_none().children(high.map(part)))
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(gpui::focus::base(window, cx))
            .children(self.high.iter().enumerate().map(block))
            .child(Button::new("go", Kind::Ordinary, "Go").on_click(click))
    }
}

#[gpui::test]
fn a_block_keeps_its_size_until_the_release(cx: &mut TestAppContext) {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    let window = super::open(&cx, |_| Blocks::default());
    cx.update(|cx| window.update(cx, |_, window, _| window.activate_window())).unwrap();
    let page = Page::new("blocks", window.into(), &cx);
    let says = |high: &[Option<f32>]| {
        let set = |blocks: &mut Blocks, _: &mut Window, cx: &mut Context<Blocks>| {
            blocks.high = high.to_vec();
            cx.notify();
        };
        cx.update(|cx| window.update(cx, set)).unwrap();
        cx.run_until_parked();
    };
    let clicks = || window.read_with(&cx, |blocks, _| blocks.did).unwrap();
    let top = || page.bounds("go").unwrap().top();
    let before: &[_] = &[Some(100.0), None];
    // One grows, one shrinks, one goes away, one comes, and one is new in the window.
    let after: [&[_]; 5] = [
        &[Some(300.0), None],
        &[Some(20.0), None],
        &[None, None],
        &[Some(100.0), Some(40.0)],
        &[Some(100.0), None, Some(40.0)],
    ];
    for (n, after) in after.into_iter().enumerate() {
        says(before);
        assert_eq!(top(), px(100.0));
        page.hold("go", 0.0, 0.0);
        says(after);
        assert_eq!(top(), px(100.0), "{after:?}");
        page.release();
        assert_eq!(clicks(), n + 1, "{after:?}");
        assert_eq!(top(), px(after.iter().flatten().sum()), "{after:?}: it has its own size again");
    }
    // At once without a press.
    says(before);
    assert_eq!(top(), px(100.0));
}

/// What doesn't fit is cut off: it doesn't lie over the button, which would take no click then.
#[gpui::test]
fn a_block_that_grew_is_cut_off_until_the_release(cx: &mut TestAppContext) {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    let window = super::open(&cx, |_| Over { grown: false, did: vec![] });
    let page = Page::new("over", window.into(), &cx);
    page.hold("under", 0.0, 0.0);
    let grows = |over: &mut Over, _: &mut Window, cx: &mut Context<Over>| {
        over.grown = true;
        cx.notify();
    };
    cx.update(|cx| window.update(cx, grows)).unwrap();
    cx.run_until_parked();
    page.release();
    assert_eq!(window.read_with(&cx, |over, _| over.did.clone()).unwrap(), ["under"]);
}

/// A button in a block, and one under it that is drawn before the block.
struct Over {
    grown: bool,
    did: Vec<&'static str>,
}

impl Render for Over {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let button = |id: &'static str, cx: &mut Context<Self>| {
            let click = cx.listener(move |over: &mut Self, _, _, _| over.did.push(id));
            Button::new(id, Kind::Ordinary, id).on_click(click)
        };
        let high = if self.grown { 200.0 } else { 40.0 };
        let block = div().flex_none().h(px(high)).w(px(200.0)).occlude().child(button("inside", cx));
        div()
            .size_full()
            .child(gpui::focus::base(window, cx))
            .child(div().absolute().top(px(60.0)).child(button("under", cx)))
            .child(div().absolute().top_0().child(Still::new("block", block)))
    }
}

/// The two buttons of a dialog. The right one says how far it is.
struct Row {
    says: &'static str,
    did: usize,
}

impl Render for Row {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let click = cx.listener(|row: &mut Self, _, _, _| row.did += 1);
        div()
            .size_full()
            .flex()
            .justify_end()
            .child(gpui::focus::base(window, cx))
            .child(Button::new("cancel", Kind::Quiet, "Cancel").on_click(click))
            .child(Button::new("save", Kind::Main, self.says))
    }
}

/// The person presses near the edge of "Cancel", and the button beside it gets other words before the release.
#[gpui::test]
fn a_button_that_gets_other_words_moves_nothing_under_a_press(cx: &mut TestAppContext) {
    const WORDS: [&str; 2] = ["Saving...", "Save all the changes"];
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    let window = super::open(&cx, |_| Row { says: WORDS[0], did: 0 });
    cx.update(|cx| window.update(cx, |_, window, _| window.activate_window())).unwrap();
    let page = Page::new("row", window.into(), &cx);
    let says = |words: &'static str| {
        let set = |row: &mut Row, _: &mut Window, cx: &mut Context<Row>| {
            row.says = words;
            cx.notify();
        };
        cx.update(|cx| window.update(cx, set)).unwrap();
        cx.run_until_parked();
    };
    for (n, [before, after]) in [WORDS, [WORDS[1], WORDS[0]]].into_iter().enumerate() {
        says(before);
        let place = page.bounds("cancel").unwrap();
        // It would move to the left when the other one grows, else to the right.
        let edge = place.size.width.as_f32() / 2.0 - 3.0;
        page.hold("cancel", if n == 0 { edge } else { -edge }, 0.0);
        says(after);
        assert_eq!(page.bounds("cancel").unwrap(), place, "{after}");
        page.release();
        assert_eq!(window.read_with(&cx, |row, _| row.did).unwrap(), n + 1, "{after}");
        assert_ne!(
            page.bounds("cancel").unwrap(),
            place,
            "{after}: the words have their own room again"
        );
    }
}
