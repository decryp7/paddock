use gpui::Window;
use gpui::{
    AnyWindowHandle, Bounds, KeyUpEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point, ScrollDelta,
    ScrollEvent, TestAppContext, VisualTestContext,
};
use gpui::{point, px, size};
use gpui_kit::test::{ElementSnapshot, TestQueryExt, TestWindowExt};
use paddock_testkit::wait::wait_for_seen;
use std::cell::Cell;

thread_local! {
    static ONLY_LOOKS: Cell<bool> = const { Cell::new(false) };
}

/// Runs `look`, which a test asks again and again until it holds. A click or a key in it fails the test: what it does can come later than the
/// next question, and then the test acts twice. Act once, and wait for what comes of it.
pub fn only_looks<T>(look: impl FnOnce() -> T) -> T {
    struct Before(bool);
    impl Drop for Before {
        fn drop(&mut self) {
            ONLY_LOOKS.set(self.0);
        }
    }
    let _before = Before(ONLY_LOOKS.replace(true));
    look()
}

/// Ends the test when this is done inside a wait.
#[track_caller]
pub(super) fn refuses_in_a_look(what: &str) {
    let why = "inside a wait it can come twice: act once before it, and wait for what comes of it";
    assert!(!ONLY_LOOKS.get(), "{what}: {why}");
}

/// Where the one part of GPUI Kit's with this id or label is, and whether it says that it is off. An id of one and the label of another are two
/// as well: on Windows the title bar has a button with the id "close". Two are a fault in the test: it would use the first and prove nothing
/// about the other.
fn named(w: &Window, window: &str, name: &str) -> Option<(Bounds<Pixels>, bool)> {
    let path = |e: &ElementSnapshot| e.path().iter().map(ToString::to_string).collect::<Vec<_>>();
    let is = |e: &ElementSnapshot| e.label() == Some(name) || e.path().last().is_some_and(|id| id.to_string() == name);
    let all = w.elements().into_iter().filter(|e| e.visible() && is(e));
    let found: Vec<_> = all.map(|e| (path(&e), (e.bounds(), e.disabled() == Some(true)))).collect();
    // A part and what it is made of can have one label; the part counts.
    let whole = |p: &[String]| !found.iter().any(|(other, _)| other.len() < p.len() && p.starts_with(other));
    let mut parts = found.iter().filter(|(p, _)| whole(p));
    let first = parts.next()?;
    let rest: Vec<_> = parts.map(|(p, _)| p.join("/")).collect();
    assert!(
        rest.is_empty(),
        "the {window} has {name:?} more than once; use the id of one:\n  {}\n  {}",
        first.0.join("/"),
        rest.join("\n  ")
    );
    Some(first.1)
}

/// Where the element with this name is in a window that was drawn, and whether it says that it is off: one of GPUI Kit's parts, or an element
/// of our own.
pub(super) fn find_in(cx: &mut VisualTestContext, window: &str, name: &str) -> Option<(Bounds<Pixels>, bool)> {
    let kit = cx.update(|w, _| named(w, window, name));
    // GPUI wants a name that lives as long as the program; a test has a few dozen.
    kit.or_else(|| {
        [false, true]
            .into_iter()
            .find_map(|off| Some((cx.debug_bounds(crate::menu::said(name, off).leak())?, off)))
    })
}

/// Ends the test and says what the window shows instead.
pub(super) fn missing(w: &Window, window: &str, name: &str) -> ! {
    let said = |e: ElementSnapshot| {
        let id = e.path().last().map(ToString::to_string).unwrap_or_default();
        format!("{id} {:?}", e.label().unwrap_or(""))
    };
    let mut known: Vec<_> = w.elements().into_iter().filter(|e| e.visible()).map(said).collect();
    known.dedup();
    panic!(
        "the {window} has no {name:?}. It shows, of GPUI Kit's parts:\n  {}",
        known.join("\n  ")
    )
}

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

    /// For what a person does with the window.
    fn hand(&self) -> VisualTestContext {
        let why = "a click or a key inside a wait can come twice: act once before it, and wait for what comes of it";
        assert!(!ONLY_LOOKS.get(), "in the {}: {why}", self.name);
        self.visual()
    }

    /// As [`Page::hand`], once nothing is on its way to the windows.
    #[track_caller]
    fn hand_at_rest(&self) -> VisualTestContext {
        let hand = self.hand();
        super::news::rests(&self.cx);
        hand
    }

    /// As [`Page::hand`], on the window as it is now.
    fn hand_when_drawn(&self) -> VisualTestContext {
        self.hand();
        self.drawn()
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

    /// Where the element is, or `None` when the window doesn't show it. Outside a wait everything is let in first, because a place that is
    /// measured while an answer is on its way is another one a moment later.
    #[track_caller]
    pub fn bounds(&self, name: &str) -> Option<Bounds<Pixels>> {
        self.rests_first();
        self.find(name).map(|(at, _)| at)
    }

    /// Where the element is that a person sees whole. Whoever measures a size asks here: what has no room often keeps its size, and stands
    /// beyond the window's edge. Of one that is scrolled out of sight, [`Page::bounds`] says the place.
    #[track_caller]
    pub fn whole(&self, name: &str) -> Bounds<Pixels> {
        let at = self.bounds(name).unwrap_or_else(|| self.missing(name));
        let window = self.drawn().update(|w, _| w.viewport_size());
        let is_inside =
            at.left() >= px(-1.0) && at.top() >= px(-1.0) && at.right() <= window.width + px(1.0) && at.bottom() <= window.height + px(1.0);
        assert!(
            is_inside
                || std::thread::current()
                    .name()
                    .is_some_and(|n| n.ends_with("what_stands_beyond_the_edge_is_not_measured")),
            "{name:?} in the {} stands beyond the window's edge: {at:?} in {window:?}",
            self.name
        );
        at
    }

    /// Outside of a wait nothing is on its way at a look for something that an answer can change.
    #[track_caller]
    fn rests_first(&self) {
        if !ONLY_LOOKS.get() {
            super::news::rests(&self.cx);
        }
    }

    /// Where the element is, and whether it says that it is off.
    fn find(&self, name: &str) -> Option<(Bounds<Pixels>, bool)> {
        find_in(&mut self.drawn(), &self.name, name)
    }

    /// Whether the window shows the element.
    pub fn shows(&self, name: &str) -> bool {
        self.find(name).is_some()
    }

    /// What a person can't see whole or can't tell apart: a part of GPUI Kit's that leaves the window at a side or is cut off there, a field
    /// that is too narrow for the example in it, and two buttons that lie over each other. What is further down is no fault, because one scrolls
    /// to it, and neither is a notice over a button: it goes away.
    pub fn cut_off(&self) -> Vec<String> {
        self.drawn().update(|w, cx| {
            let (scale, width) = (w.scale_factor(), w.viewport_size().width);
            let quads = w.painted_quads();
            let all: Vec<_> = w.elements().into_iter().filter(|e| e.visible()).collect();
            let name = |e: &ElementSnapshot| e.path().iter().map(ToString::to_string).collect::<Vec<_>>().join("/");
            let near = |a: Pixels, b: Pixels| (a - b).abs() < px(0.6);
            // An edge is painted in pieces, each with a mask of its own. So all of them together show how much is seen.
            let seen = |place: Bounds<Pixels>| {
                let own = quads
                    .iter()
                    .map(|q| (q.bounds.map(|n| px(n.0 / scale)), q.content_mask.bounds.map(|n| px(n.0 / scale))));
                let is_its =
                    |q: &Bounds<Pixels>| near(q.left(), place.left()) && near(q.right(), place.right()) && near(q.top(), place.top());
                own.filter(|(quad, _)| is_its(quad))
                    .map(|(_, mask)| mask)
                    .reduce(|a, b| a.union(&b))
            };
            let mut found = Vec::new();
            for e in &all {
                let place = e.bounds();
                if place.left() < px(-0.6) || place.right() > width + px(0.6) {
                    found.push(format!("{} leaves the window: {place:?}", name(e)));
                }
                let seen = seen(place);
                let is_cut = seen.is_some_and(|seen| seen.left() > place.left() + px(0.6) || seen.right() < place.right() - px(0.6));
                if is_cut {
                    found.push(format!("{} is cut off at a side: {place:?}", name(e)));
                }
                if let Some(example) = e.placeholder().filter(|_| e.value().is_none_or(str::is_empty)) {
                    let size = crate::theme::Theme::get(cx).text.body.size;
                    let run = w.text_style().to_run(example.len());
                    let wants = w.text_system().shape_line(example.to_owned().into(), size, &[run], None).width();
                    if wants > place.size.width + px(0.6) {
                        found.push(format!("{} has no room for {example:?}: {wants:?} in {place:?}", name(e)));
                    }
                }
            }
            let is_notice = |e: &ElementSnapshot| e.path().iter().any(|id| id.to_string() == "notices");
            let is_button = |e: &&ElementSnapshot| e.role() == Some(gpui::Role::Button) && !is_notice(e);
            let buttons: Vec<_> = all.iter().filter(is_button).collect();
            for (n, one) in buttons.iter().enumerate() {
                for other in &buttons[n + 1..] {
                    let inside = one.path().starts_with(other.path()) || other.path().starts_with(one.path());
                    // What is scrolled out of sight lies over nothing.
                    let part = |e: &ElementSnapshot| seen(e.bounds()).map_or(e.bounds(), |seen| seen.intersect(&e.bounds()));
                    let both = part(one).intersect(&part(other));
                    if !inside && both.size.width > px(0.6) && both.size.height > px(0.6) {
                        found.push(format!("{} lies over {}: {both:?}", name(one), name(other)));
                    }
                }
            }
            found
        })
    }

    fn at(&self, name: &str) -> Point<Pixels> {
        self.find(name).unwrap_or_else(|| self.missing(name)).0.center()
    }

    fn missing(&self, name: &str) -> ! {
        self.drawn().update(|w, _| missing(w, &self.name, name))
    }

    /// The middle of an element, once it is on. A button is off while the change before it is on its way, and the answer to that comes from
    /// another thread: a click before it does nothing, and the test would wait in vain for what it does.
    fn at_when_on(&self, name: &str) -> Point<Pixels> {
        let look = || {
            let (at, is_off) = self.find(name).unwrap_or_else(|| self.missing(name));
            if is_off {
                // What turns it on may stand at the gate.
                super::news::lets_all_in(&self.cx);
                Err("it is there and off")
            } else {
                Ok(at.center())
            }
        };
        look().unwrap_or_else(|_| wait_for_seen(&format!("{name:?} in the {} to be on, for a click", self.name), look))
    }

    /// Whether the window shows the element and it isn't off. Outside of a wait everything is let in first. So a button that is off only until
    /// an answer comes is on again here, at every run, unless the test holds the answer back; see [`super::news::meanwhile`].
    #[track_caller]
    pub fn is_on(&self, name: &str) -> bool {
        self.rests_first();
        self.find(name).is_some_and(|(_, is_off)| !is_off)
    }

    /// Clicks an element that is off, for a test that nothing happens then. One that is off only until an answer comes, see [`Page::is_on`].
    #[track_caller]
    pub fn click_off(&self, name: &str) -> &Self {
        self.rests_first();
        let (at, is_off) = self.find(name).unwrap_or_else(|| self.missing(name));
        assert!(is_off, "{name:?} in the {} is not off", self.name);
        self.hand().simulate_click(at.center(), Modifiers::default());
        self
    }

    /// Clicks the middle of an element. One that is off is waited for; [`Page::click_off`] is for a test that means it.
    pub fn click(&self, name: &str) -> &Self {
        self.click_with(name, Modifiers::default())
    }

    /// Clicks with keys held down.
    pub fn click_with(&self, name: &str, modifiers: Modifiers) -> &Self {
        let mut hand = self.hand_at_rest();
        hand.simulate_click(self.at_when_on(name), modifiers);
        self
    }

    /// Clicks the middle of an element with the right button.
    pub fn click_other(&self, name: &str) -> &Self {
        let mut cx = self.hand_at_rest();
        let (at, button) = (self.at(name), MouseButton::Right);
        cx.simulate_mouse_down(at, button, Modifiers::default());
        cx.simulate_mouse_up(at, button, Modifiers::default());
        self
    }

    /// Clicks a place in the window.
    pub fn click_at(&self, at: Point<Pixels>) -> &Self {
        self.hand_at_rest().simulate_click(at, Modifiers::default());
        self
    }

    /// Clicks a place once more, so soon that the system counts it as the second click of a double click.
    pub fn click_again_at(&self, at: Point<Pixels>) -> &Self {
        // Directly after the first click: nothing is let in between the two.
        let (mut cx, button, modifiers) = (self.hand_when_drawn(), MouseButton::Left, Modifiers::default());
        cx.simulate_event(MouseDownEvent {
            button,
            position: at,
            modifiers,
            click_count: 2,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            button,
            position: at,
            modifiers,
            click_count: 2,
        });
        self
    }

    /// Presses keys and lets them go, one after the other: `"cmd-a backspace"`. `secondary` is Command on macOS and
    /// Ctrl elsewhere, as in GPUI's key bindings. Nothing is waited for: Enter in a form that is still saving does nothing.
    pub fn press(&self, keys: &str) -> &Self {
        let secondary = if cfg!(target_os = "macos") { "cmd-" } else { "ctrl-" };
        // GPUI wants keys that live as long as the program, as with the names in `bounds`.
        for key in keys.replace("secondary-", secondary).leak().split_whitespace() {
            drop(self.hand_at_rest());
            self.hand_when_drawn().simulate_keystrokes(key);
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
        drop(self.hand_at_rest());
        self.hand_when_drawn().simulate_input(text);
        self
    }

    /// Drags from the middle of an element by (`dx`, `dy`), in steps, as a hand does.
    pub fn drag(&self, name: &str, dx: f32, dy: f32) -> &Self {
        self.hold(name, dx, dy).release()
    }

    /// The first part of a drag: the button stays down until [`Page::release`].
    pub fn hold(&self, name: &str, dx: f32, dy: f32) -> &Self {
        let mut cx = self.hand_at_rest();
        let from = self.at_when_on(name);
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
        let mut cx = self.hand_when_drawn();
        let at = cx.update(|w, _| w.mouse_position());
        cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
        self
    }

    /// Moves the pointer to (`dx`, `dy`) from the middle of an element.
    pub fn point_at(&self, name: &str, dx: f32, dy: f32) -> &Self {
        let mut cx = self.hand_at_rest();
        let to = self.at(name) + point(px(dx), px(dy));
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
        drop(self.hand_at_rest());
        let mut cx = self.hand_when_drawn();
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
        let closes = self.hand_at_rest().simulate_close();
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
