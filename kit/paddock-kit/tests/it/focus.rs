//! The keyboard after the thing that had it is gone.

use gpui::focus::{self, Held};
use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use gpui::{
    AppContext, Context, FocusHandle, InteractiveElement, IntoElement, ParentElement, Render, Styled, TestAppContext, Window, WindowHandle,
    WindowOptions, div,
};
use std::collections::HashMap;

const THINGS: [&str; 6] = ["list", "row", "alone", "first", "second", "third"];

/// A list with a row, something beside it, and three layers that open one over the other.
struct Main {
    things: Vec<(&'static str, FocusHandle)>,
    gone: Vec<&'static str>,
    base: bool,
    drawn: u32,
    open: HashMap<&'static str, Held>,
}

impl Main {
    fn focus(&self, name: &str) -> &FocusHandle {
        &self.things.iter().find(|(n, _)| *n == name).unwrap().1
    }

    fn thing(&self, name: &'static str) -> Option<gpui::Div> {
        (!self.gone.contains(&name)).then(|| div().size_full().track_focus(self.focus(name)))
    }
}

impl Render for Main {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drawn += 1;
        let base = self.base.then(|| focus::base(window, cx));
        let page = div().size_full().children(base);
        let page = page.children(self.thing("list").map(|list| list.children(self.thing("row"))));
        page.children(
            ["alone", "first", "second", "third"]
                .map(|name| self.thing(name))
                .into_iter()
                .flatten(),
        )
    }
}

struct Seen {
    cx: TestAppContext,
    main: WindowHandle<Main>,
    page: Page,
}

impl Seen {
    fn new(cx: &TestAppContext, base: bool) -> Self {
        let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
        #[expect(clippy::disallowed_methods, reason = "the kit has no windows of its own")]
        cx.update(|cx| {
            cx.open_window(WindowOptions::default(), move |window, cx| {
                let main = cx.new(|cx| Main {
                    things: THINGS.map(|name| (name, cx.focus_handle())).into(),
                    gone: Vec::new(),
                    base,
                    drawn: 0,
                    open: HashMap::new(),
                });
                focus::watch(&main, window, cx);
                main
            })
            .detach();
        });
        cx.run_until_parked();
        let window = cx.windows()[0];
        let page = Page::new("main", window, &cx);
        page.has_keyboard();
        Self {
            main: window.downcast().unwrap(),
            cx,
            page,
        }
    }

    fn with(&self, f: impl FnOnce(&mut Main, &mut Window, &mut Context<Main>)) -> &Self {
        let change = |main: &mut Main, window: &mut Window, cx: &mut Context<Main>| {
            f(main, window, cx);
            cx.notify();
        };
        self.cx.clone().update(|cx| self.main.update(cx, change)).unwrap();
        self.page.has_keyboard();
        self
    }

    fn enter(&self, layer: &'static str) -> &Self {
        self.with(|main, window, cx| {
            let held = main.open.remove(layer);
            let held = focus::enter(held, main.focus(layer), main.focus(layer), window, cx);
            main.open.insert(layer, held);
        })
    }

    fn leave(&self, layer: &str) -> &Self {
        self.with(|main, window, cx| main.open.remove(layer).unwrap().close(window, cx))
    }

    /// The layer goes, and nobody says so.
    fn forget(&self, layer: &str) -> &Self {
        self.with(|main, _, _| drop(main.open.remove(layer)))
    }

    fn go(&self, name: &str) -> &Self {
        self.with(|main, window, cx| main.focus(name).focus(window, cx))
    }

    fn lose(&self, name: &'static str) -> &Self {
        self.with(|main, _, _| main.gone.push(name))
    }

    /// The thing that has the keyboard and is drawn.
    fn at(&self) -> &'static str {
        let at = |main: &mut Main, window: &mut Window, _: &mut Context<Main>| {
            let at = main.things.iter().find(|(_, focus)| focus.is_focused(window));
            at.map_or("somewhere else", |(name, _)| name)
        };
        let at = self.cx.clone().update(|cx| self.main.update(cx, at)).unwrap();
        if self.page.has_keyboard() { at } else { "nowhere" }
    }
}

#[gpui::test]
fn the_nearest_layer_around_gets_the_keyboard(cx: &mut TestAppContext) {
    let seen = Seen::new(cx, true);
    assert_eq!(seen.go("row").lose("row").at(), "list");
    // Nothing is around the list but the content of the window.
    assert_eq!(seen.lose("list").at(), "somewhere else");
    assert_eq!(seen.go("alone").lose("alone").at(), "somewhere else");
    // Without a frame there is nothing to go to. The window has it, as when it opened.
    let seen = Seen::new(cx, false);
    assert_eq!(seen.go("alone").lose("alone").at(), "nowhere");
}

/// GPUI alone doesn't do that. Without it the ring of the keyboard comes with the next key only.
#[gpui::test]
fn the_window_is_drawn_again_with_the_keyboard_in_its_new_place(cx: &mut TestAppContext) {
    let seen = Seen::new(cx, true);
    seen.go("row");
    let drawn = |main: &mut Main, _: &mut Window, _: &mut Context<Main>| main.drawn;
    let drawn = || seen.cx.clone().update(|cx| seen.main.update(cx, drawn)).unwrap();
    let draws = |name: &'static str| {
        let before = drawn();
        let change = |main: &mut Main, _: &mut Window, cx: &mut Context<Main>| {
            main.gone.push(name);
            cx.notify();
        };
        seen.cx.clone().update(|cx| seen.main.update(cx, change)).unwrap();
        seen.cx.run_until_parked();
        drawn() - before
    };
    assert_eq!(draws("alone"), 1, "nothing is lost");
    assert_eq!(draws("row"), 2);
}

#[gpui::test]
fn a_layer_gives_the_keyboard_back_to_whoever_had_it(cx: &mut TestAppContext) {
    let seen = Seen::new(cx, true);
    seen.go("row").enter("first").enter("second").enter("third");
    assert_eq!(seen.leave("third").at(), "second");
    // The first one closes below the second.
    assert_eq!(seen.leave("first").at(), "second");
    assert_eq!(seen.leave("second").at(), "row");
    // One that shows something else meanwhile keeps what it knew.
    assert_eq!(seen.enter("first").enter("first").leave("first").at(), "row");
    // Whoever took the keyboard keeps it.
    assert_eq!(seen.enter("first").go("alone").leave("first").at(), "alone");
    // Open once more, it knows the new place.
    assert_eq!(seen.enter("first").go("row").enter("first").leave("first").at(), "row");
}

#[gpui::test]
fn a_layer_that_is_gone_unasked_gives_it_back_too(cx: &mut TestAppContext) {
    let seen = Seen::new(cx, true);
    assert_eq!(seen.go("row").enter("first").lose("first").at(), "row");
    // Only its owner forgot it, and it is still drawn.
    let seen = Seen::new(cx, true);
    assert_eq!(seen.go("row").enter("first").forget("first").at(), "row");
    // One that went while the keyboard was elsewhere has no say later.
    seen.enter("first").go("alone").forget("first");
    assert_eq!(seen.at(), "alone");
    assert_eq!(seen.lose("alone").at(), "somewhere else");
    // It opens again before it was seen to go.
    seen.go("row").enter("first").with(|main, window, cx| {
        drop(main.open.remove("first"));
        let held = focus::enter(None, main.focus("first"), main.focus("first"), window, cx);
        main.open.insert("first", held);
    });
    assert_eq!(seen.at(), "first");
    seen.go("row");
    // What had it before is gone as well.
    seen.enter("second").lose("row");
    assert_eq!(seen.leave("second").at(), "somewhere else");
}
