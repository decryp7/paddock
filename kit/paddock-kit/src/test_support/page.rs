use gpui::Window;
use gpui::{
    AnyWindowHandle, Bounds, KeyUpEvent, Keystroke, Modifiers, MouseButton, Pixels, Point, ScrollDelta, ScrollEvent, TestAppContext,
    VisualTestContext,
};
use gpui::{point, px, size};
use gpui_kit::test::{ElementSnapshot, TestQueryExt, TestWindowExt};

/// One window of the program, as a person uses it: `main.click("save")`, `main.shows("saved")`.
///
/// An element is found by its name: the id of one of GPUI Kit's parts, its label, or the `debug_selector` of an element of our own. Each
/// step draws the window first, and a missing element says what the window shows instead.
pub struct Page {
    name: String,
    window: AnyWindowHandle,
    cx: TestAppContext,
}

impl Page {
    /// A window; `name` stands in the messages of a failed test.
    pub fn new(name: impl Into<String>, window: AnyWindowHandle, cx: &TestAppContext) -> Self {
        Self {
            name: name.into(),
            window,
            cx: cx.clone(),
        }
    }

    /// The window's handle.
    pub fn window(&self) -> AnyWindowHandle {
        self.window
    }

    fn visual(&self) -> VisualTestContext {
        VisualTestContext::from_window(self.window, &self.cx)
    }

    fn drawn(&self) -> VisualTestContext {
        self.cx.run_until_parked();
        let mut cx = self.visual();
        cx.update(|w, cx| w.render_frame(cx));
        // A window in memory doesn't tell GPUI when the program resizes it, as a system does.
        let size = |w: &mut Window| (w.bounds().size != w.viewport_size()).then(|| w.bounds().size);
        self.cx.run_until_parked();
        if let Some(size) = cx.update(|w, _| size(w)) {
            cx.simulate_resize(size);
            cx.update(|w, cx| w.render_frame(cx));
        }
        cx
    }

    /// Whether something that the window shows has the keyboard.
    pub fn has_keyboard(&self) -> bool {
        let focused = |w: &mut Window, cx: &mut gpui::App| w.focused(cx).is_some_and(|focus| focus.is_rendered(w));
        self.drawn().update(focused)
    }

    /// Where the element is, or `None` when the window doesn't show it.
    pub fn bounds(&self, name: &str) -> Option<Bounds<Pixels>> {
        let mut cx = self.drawn();
        let kit = cx.update(|w, _| {
            let all: Vec<_> = w.elements().into_iter().filter(|e| e.visible()).collect();
            // An id of one and the label of another are two as well: on Windows the title bar has a button with the id "close".
            let named = |e: &ElementSnapshot| e.label() == Some(name) || e.path().last().is_some_and(|id| id.to_string() == name);
            self.only_one(name, &all, named)
        });
        // GPUI wants a name that lives as long as the program; a test has a few dozen.
        kit.or_else(|| cx.debug_bounds(String::from(name).leak()))
    }

    /// The place of the one element that `is` finds. Two are a fault in the test: it would use the first and prove nothing about the other.
    fn only_one(&self, name: &str, all: &[ElementSnapshot], is: impl Fn(&ElementSnapshot) -> bool) -> Option<Bounds<Pixels>> {
        let path = |e: &ElementSnapshot| e.path().iter().map(ToString::to_string).collect::<Vec<_>>();
        let found: Vec<_> = all.iter().filter(|e| is(e)).map(|e| (path(e), e.bounds())).collect();
        // A part and what it is made of can have one label; the part counts.
        let whole = |p: &[String]| !found.iter().any(|(other, _)| other.len() < p.len() && p.starts_with(other));
        let mut parts = found.iter().filter(|(p, _)| whole(p));
        let first = parts.next()?;
        let rest: Vec<_> = parts.map(|(p, _)| p.join("/")).collect();
        assert!(
            rest.is_empty(),
            "the {} has {name:?} more than once; use the id of one:\n  {}\n  {}",
            self.name,
            first.0.join("/"),
            rest.join("\n  ")
        );
        Some(first.1)
    }

    /// Whether the window shows the element.
    pub fn shows(&self, name: &str) -> bool {
        self.bounds(name).is_some()
    }

    fn at(&self, name: &str) -> Point<Pixels> {
        self.bounds(name).unwrap_or_else(|| self.missing(name)).center()
    }

    fn missing(&self, name: &str) -> ! {
        let mut known = self.drawn().update(|w, _| {
            let shown = w.elements().into_iter().filter(|e| e.visible());
            shown
                .map(|e| {
                    format!(
                        "{} {:?}",
                        e.path().last().map(ToString::to_string).unwrap_or_default(),
                        e.label().unwrap_or("")
                    )
                })
                .collect::<Vec<_>>()
        });
        known.dedup();
        panic!(
            "the {} has no {name:?}. It shows, of GPUI Kit's parts:\n  {}",
            self.name,
            known.join("\n  ")
        )
    }

    /// Clicks the middle of an element.
    pub fn click(&self, name: &str) -> &Self {
        self.click_with(name, Modifiers::default())
    }

    /// Clicks with keys held down.
    pub fn click_with(&self, name: &str, modifiers: Modifiers) -> &Self {
        self.visual().simulate_click(self.at(name), modifiers);
        self
    }

    /// Clicks the middle of an element with the right button.
    pub fn click_other(&self, name: &str) -> &Self {
        let (at, button) = (self.at(name), MouseButton::Right);
        let mut cx = self.visual();
        cx.simulate_mouse_down(at, button, Modifiers::default());
        cx.simulate_mouse_up(at, button, Modifiers::default());
        self
    }

    /// Clicks a place in the window.
    pub fn click_at(&self, at: Point<Pixels>) -> &Self {
        self.visual().simulate_click(at, Modifiers::default());
        self
    }

    /// Presses keys and lets them go, one after the other: `"cmd-a backspace"`. `secondary` is Command on macOS and
    /// Ctrl elsewhere, as in GPUI's key bindings.
    pub fn press(&self, keys: &str) -> &Self {
        let secondary = if cfg!(target_os = "macos") { "cmd-" } else { "ctrl-" };
        // GPUI wants keys that live as long as the program, as with the names in `bounds`.
        for key in keys.replace("secondary-", secondary).leak().split_whitespace() {
            self.drawn().simulate_keystrokes(key);
            // A key may close its window, and then nobody hears it go up.
            if self.cx.windows().contains(&self.window) {
                let keystroke = Keystroke::parse(key).unwrap_or_else(|e| panic!("{key:?} is no key: {e}"));
                self.visual().simulate_event(KeyUpEvent { keystroke });
            }
        }
        self
    }

    /// Types a text into whatever has the focus.
    pub fn type_text(&self, text: &str) -> &Self {
        self.drawn().simulate_input(text);
        self
    }

    /// Drags from the middle of an element by (`dx`, `dy`), in steps, as a hand does.
    pub fn drag(&self, name: &str, dx: f32, dy: f32) -> &Self {
        self.hold(name, dx, dy).release()
    }

    /// The first part of a drag: the button stays down until [`Page::release`].
    pub fn hold(&self, name: &str, dx: f32, dy: f32) -> &Self {
        let from = self.at(name);
        let mut cx = self.visual();
        cx.simulate_mouse_move(from, None, Modifiers::default());
        cx.update(|w, cx| w.render_frame(cx));
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        for part in [0.25, 0.5, 0.75, 1.0] {
            // The window draws between two moves, as on a screen.
            cx.update(|w, cx| w.render_frame(cx));
            let to = from + point(px(dx * part), px(dy * part));
            cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::default());
        }
        cx.update(|w, cx| w.render_frame(cx));
        self
    }

    /// Lets the button go where the pointer is.
    pub fn release(&self) -> &Self {
        let mut cx = self.drawn();
        let at = cx.update(|w, _| w.mouse_position());
        cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
        self
    }

    /// Moves the pointer to (`dx`, `dy`) from the middle of an element.
    pub fn point_at(&self, name: &str, dx: f32, dy: f32) -> &Self {
        let to = self.at(name) + point(px(dx), px(dy));
        let mut cx = self.visual();
        cx.simulate_mouse_move(to, None, Modifiers::default());
        cx.update(|w, cx| w.render_frame(cx));
        self
    }

    /// Turns the wheel over the middle of an element; a positive `dy` is up.
    pub fn scroll(&self, name: &str, dx: f32, dy: f32) -> &Self {
        self.point_at(name, 0.0, 0.0).scroll_here(dx, dy, Modifiers::default())
    }

    /// Turns the wheel where the pointer is.
    pub fn scroll_here(&self, dx: f32, dy: f32, modifiers: Modifiers) -> &Self {
        let mut cx = self.drawn();
        let position = cx.update(|w, _| w.mouse_position());
        cx.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(dx), px(dy))),
            modifiers,
            ..Default::default()
        });
        cx.update(|w, cx| w.render_frame(cx));
        self
    }

    /// Changes the size of the window.
    pub fn resize(&self, width: f32, height: f32) -> &Self {
        self.cx.simulate_window_resize(self.window, size(px(width), px(height)));
        self.cx.run_until_parked();
        self
    }

    /// The window's place and size.
    pub fn frame(&self) -> Bounds<Pixels> {
        self.drawn().update(|w, _| w.bounds())
    }

    /// The person's click on the window's close button. Says whether the window closed.
    pub fn click_close(&self) -> bool {
        let closes = self.visual().simulate_close();
        if closes {
            // The system closes the window then; a window in memory has no system.
            self.vanish();
        }
        self.cx.run_until_parked();
        closes
    }

    /// The window goes and nobody asks the program first, as when the system ends it.
    pub fn vanish(&self) {
        self.visual().update(|w, _| w.remove_window());
        self.cx.run_until_parked();
    }
}
