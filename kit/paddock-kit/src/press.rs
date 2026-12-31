//! Between press and release nothing may move away under the pointer.
//!
//! A click counts when the button goes up over the same thing that it went down on. A line that comes or goes in between moves what stands
//! below it, and the click is lost. Often the press itself is the cause: it takes the keyboard from a field, the field's value is stored, and
//! that shows.
//!
//! - [`after`]: what a field does because it lost the keyboard waits for the release.
//! - [`steady`]: a line that comes and goes by itself, such as "Read at 09:21.", stays as it is until the release.
//! - [`Still`]: a block whose content comes by itself keeps its size until the release, whatever it shows by then.
//!
//! Every window hears the button through [`crate::focus::base`]. In a window without it these act at once.
//!
//! - [`Clicks`]: a click belongs to the thing that was pressed, also when that moved away meanwhile. It needs no more than itself.
//!
//! Between the two clicks of a double click something may well move: the first one opens details or another page. The second click counts only
//! for a thing that the first one hit, so that it never presses what has come under the pointer since. This holds within one window. Of a window
//! that opened under the pointer, such as a dialog, it can press something: on Windows GPUI counts the clicks of each window on their own.

use gpui::{
    AnyElement, App, Bounds, ClickEvent, ContentMask, Context, DispatchPhase, Div, Element, ElementId, Entity, Global, GlobalElementId,
    Hitbox, HitboxBehavior, InspectorElementId, IntoElement, LayoutId, MouseButton, MouseClickEvent, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement, Pixels, Position, RenderOnce, SharedString, Size, Stateful, StatefulInteractiveElement, Style, Styled,
    Window, WindowId, canvas, px,
};
use gpui_kit::base::Button as Plain;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

type Then = Box<dyn FnOnce(&mut Window, &mut App)>;

/// A button that is down in a window.
#[derive(Default)]
struct Press {
    waits: Vec<Then>,
    /// The window was in front since. When it no longer is, nobody may tell it of the release.
    was_in_front: bool,
}

#[derive(Default)]
struct Presses(HashMap<WindowId, Press>);

impl Global for Presses {}

/// What the last single press hit in each window: the thing itself, and whatever it stands in that hears a press too.
#[derive(Default)]
struct Firsts(HashMap<WindowId, Vec<String>>);

impl Global for Firsts {}

/// Whether the press counts for `thing`. A single press counts for whatever it hits. The second one of a double click, and each that follows
/// as quickly, counts only for what the single one hit. The system takes presses at different places for single ones.
pub(crate) fn counts(press: &MouseDownEvent, thing: String, window: &Window, cx: &mut App) -> bool {
    let id = window.window_handle().window_id();
    // Nobody hears the button for a window without a base.
    let Some(first) = cx.default_global::<Firsts>().0.get_mut(&id) else {
        return true;
    };
    if press.click_count > 1 {
        return first.contains(&thing) && !crate::red::red("second-never");
    }
    first.push(thing);
    true
}

fn is_down(window: &Window, cx: &App) -> bool {
    let id = window.window_handle().window_id();
    cx.try_global::<Presses>().is_some_and(|p| p.0.contains_key(&id))
}

/// The view does it once no mouse button is down: now, or at the release and before the click that comes of it.
pub fn after<V: 'static>(
    view: &mut V,
    window: &mut Window,
    cx: &mut Context<V>,
    then: impl FnOnce(&mut V, &mut Window, &mut Context<V>) + 'static,
) {
    let (id, this) = (window.window_handle().window_id(), cx.weak_entity());
    match cx.default_global::<Presses>().0.get_mut(&id) {
        Some(press) => press.waits.push(Box::new(move |window, cx| {
            crate::if_there(this.update(cx, |view, cx| then(view, window, cx)));
        })),
        None => then(view, window, cx),
    }
}

/// What to draw for something that comes and goes above things to click: `now`, or while a mouse button is down what was drawn before.
pub fn steady<T: Clone + 'static>(id: impl Into<ElementId>, now: T, window: &mut Window, cx: &mut App) -> T {
    let is_down = is_down(window, cx);
    let first = now.clone();
    let drawn = window.use_keyed_state(id, cx, |_, _| first);
    if !is_down {
        drawn.update(cx, |drawn, _| *drawn = now);
    }
    drawn.read(cx).clone()
}

/// A block that keeps its size while a mouse button is down, so that what stands below it stays under the pointer. It shows what is so now:
/// what no longer fits is cut off until the release, and what is less leaves room. One that is new since the press takes no room until then.
#[derive(IntoElement)]
pub struct Still {
    id: ElementId,
    inside: AnyElement,
}

impl Still {
    /// `id` is the block's own in its window: two with one name would take each other's size.
    pub fn new(id: impl Into<ElementId>, inside: impl IntoElement) -> Self {
        Self {
            id: id.into(),
            inside: inside.into_any_element(),
        }
    }
}

impl RenderOnce for Still {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let before = window.use_keyed_state(self.id, cx, |_, _| Size::default());
        let kept = is_down(window, cx).then(|| *before.read(cx));
        KeptSize {
            inside: self.inside,
            before,
            kept,
        }
    }
}

/// Without a kept size it is not there for the layout: what is inside stands in its place.
struct KeptSize {
    inside: AnyElement,
    before: Entity<Size<Pixels>>,
    kept: Option<Size<Pixels>>,
}

impl Element for KeptSize {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let inside = self.inside.request_layout(window, cx);
        let Some(kept) = self.kept else { return (inside, ()) };
        let style = Style {
            display: gpui::Display::Flex,
            flex_direction: gpui::FlexDirection::Column,
            flex_grow: 0.0,
            flex_shrink: 0.0,
            size: kept.map(Into::into),
            ..Style::default()
        };
        (window.request_layout(style, [inside], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if self.kept.is_none() {
            // Nothing is drawn because of it, so nobody has to hear.
            self.before.update(cx, |before, _| *before = bounds.size);
        }
        let mask = self.kept.map(|_| ContentMask { bounds });
        window.with_content_mask(mask, |window| self.inside.prepaint(window, cx));
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let mask = self.kept.map(|_| ContentMask { bounds });
        window.with_content_mask(mask, |window| self.inside.paint(window, cx));
    }
}

/// The button is up, or it went up where this window doesn't hear it.
fn ends(window: &mut Window, cx: &mut App) {
    if !is_down(window, cx) {
        return;
    }
    let id = window.window_handle().window_id();
    if let Some(press) = cx.default_global::<Presses>().0.remove(&id) {
        for then in press.waits {
            then(window, cx);
        }
        window.refresh();
    }
}

/// Hears the mouse button for its window.
pub(crate) fn hears(window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
    let id = window.window_handle().window_id();
    let in_front = window.is_window_active();
    let is_left = cx.default_global::<Presses>().0.get_mut(&id).is_some_and(|press| {
        press.was_in_front |= in_front;
        press.was_in_front && !in_front
    });
    if is_left {
        window.defer(cx, ends);
    }
    canvas(
        |_, _, _| {},
        move |_, (), window, _| {
            window.on_mouse_event(move |e: &MouseDownEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    let open: Vec<_> = cx.windows().into_iter().map(|w| w.window_id()).collect();
                    let firsts = &mut cx.default_global::<Firsts>().0;
                    firsts.retain(|w, _| *w == id || open.contains(w));
                    let first = firsts.entry(id).or_default();
                    if e.click_count < 2 && !crate::red::red("first-kept") {
                        first.clear();
                    }
                    let presses = &mut cx.default_global::<Presses>().0;
                    // A window may close under a button that is down.
                    presses.retain(|w, _| *w == id || open.contains(w));
                    presses.entry(id).or_default();
                }
            });
            window.on_mouse_event(|_: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture {
                    ends(window, cx);
                }
            });
            window.on_mouse_event(|e: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && e.pressed_button.is_none() {
                    ends(window, cx);
                }
            });
        },
    )
    .absolute()
    .size_0()
}

/// So far a hand may shake between press and release: the pointer still stands where it was pressed.
const SHAKES: Pixels = px(4.0);

type Does = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// What is kept from picture to picture for the things with one id, as long as one of them is there.
#[derive(Default)]
struct Pressed {
    /// How many have been drawn in this picture. The id should be the thing's own; where it isn't, they are told apart by their order.
    drawn: usize,
    /// Which of them was pressed, and what a click on it meant then.
    one: Option<(usize, SharedString, MouseDownEvent)>,
}

/// What can be clicked. `clippy.toml` refuses GPUI's own `on_click`, so that every click is one of these.
pub trait Clicks: ParentElement + Sized {
    /// The keys and a screen reader do this.
    #[doc(hidden)]
    fn others(self, does: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self;

    /// A click does this, and it belongs to the thing that was pressed.
    ///
    /// It counts when the pointer still stands where it was pressed, also when the thing itself has moved away, or when it is on the thing
    /// as before. It doesn't count when the pointer left it, when the thing is gone, or when it means something else now: `means` says what
    /// a click does, in the words that stand there or by a name. One press is never two clicks. Whoever is off doesn't call this. The second
    /// click of a double click counts only when the first one hit the same thing.
    ///
    /// The thing is known by its id, with those of the things around it. In a list these are the names of what stands there, never places.
    fn clicks(self, means: impl Into<SharedString>, does: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.clicks_with_edge(px(0.0), means, does)
    }

    /// As [`Clicks::clicks`], for a thing with an edge this wide around it.
    fn clicks_with_edge(
        self,
        edge: Pixels,
        means: impl Into<SharedString>,
        does: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        let (others, ear) = click(means, does);
        self.others(others).child(Ear { edge, ..ear })
    }

    /// As [`Clicks::clicks`], for one of several of which the next comes to where the last one went, such as the crosses of messages: with quick
    /// clicks on one spot the person means them one after the other. Those with the same `row` count as one for the second click.
    fn clicks_in_a_row(
        self,
        row: &'static str,
        means: impl Into<SharedString>,
        does: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        let (others, ear) = click(means, does);
        self.others(others).child(Ear {
            row: Some(row).filter(|_| !crate::red::red("cross-own")),
            ..ear
        })
    }
}

impl Clicks for Stateful<Div> {
    #[expect(clippy::disallowed_methods, reason = "this is the one place")]
    fn others(self, does: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click(does)
    }
}

impl Clicks for Plain {
    #[expect(clippy::disallowed_methods, reason = "this is the one place")]
    fn others(self, does: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click(does)
    }
}

/// The two parts of [`Clicks::clicks`]: what hears the keys and a screen reader, and what hears the mouse.
pub(crate) fn click(
    means: impl Into<SharedString>,
    does: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> (impl Fn(&ClickEvent, &mut Window, &mut App) + 'static, Ear) {
    let ear = Ear {
        means: means.into(),
        does: Rc::new(does),
        by_mouse: Rc::default(),
        edge: px(0.0),
        row: None,
    };
    let (does, by_mouse) = (ear.does.clone(), ear.by_mouse.clone());
    let others = move |e: &ClickEvent, window: &mut Window, cx: &mut App| {
        if !by_mouse.get() {
            does(e, window, cx);
        }
    };
    (others, ear)
}

/// It is as large as what it stands in.
pub(crate) struct Ear {
    means: SharedString,
    does: Does,
    /// The mouse button goes up just now.
    by_mouse: Rc<Cell<bool>>,
    edge: Pixels,
    /// For the second click it is one with the others of this row.
    row: Option<&'static str>,
}

fn pressed(id: &GlobalElementId, window: &mut Window) -> Rc<RefCell<Pressed>> {
    window.with_element_state(id, |kept: Option<Rc<RefCell<Pressed>>>, _| {
        let kept = kept.unwrap_or_default();
        (kept.clone(), kept)
    })
}

#[cfg(feature = "test-support")]
#[derive(Default)]
struct Twins(std::collections::BTreeSet<String>);

#[cfg(feature = "test-support")]
impl Global for Twins {}

/// The ids that two things to click had at the same time, since the last question. In a list that moves, a click could belong to the wrong one.
#[cfg(feature = "test-support")]
pub fn twins(cx: &mut App) -> Vec<String> {
    std::mem::take(&mut cx.default_global::<Twins>().0).into_iter().collect()
}

impl Element for Ear {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some("pressed".into())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style {
            position: Position::Absolute,
            ..Style::default()
        };
        style.inset = gpui::Edges::all((-self.edge).into());
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        _: &mut App,
    ) -> Hitbox {
        if let Some(id) = id {
            // All of a picture is laid out before any of it is drawn.
            pressed(id, window).borrow_mut().drawn = 0;
        }
        window.insert_hitbox(bounds, HitboxBehavior::Normal)
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        hitbox: &mut Hitbox,
        window: &mut Window,
        #[cfg_attr(not(feature = "test-support"), expect(unused_variables, reason = "for tests only"))] cx: &mut App,
    ) {
        let Some(id) = id else { return };
        let pressed = pressed(id, window);
        let nth = pressed.borrow().drawn;
        pressed.borrow_mut().drawn += 1;
        #[cfg(feature = "test-support")]
        if nth > 0 {
            cx.default_global::<Twins>().0.insert(id.to_string());
        }
        let (was, means, at) = (pressed.clone(), self.means.clone(), hitbox.clone());
        let thing = self.row.map_or_else(|| format!("{id} {nth}"), String::from);
        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| match phase {
            DispatchPhase::Capture => was.borrow_mut().one = None,
            DispatchPhase::Bubble if e.button == MouseButton::Left && at.is_hovered(window) => {
                if crate::red::red("thing-any") || counts(e, thing.clone(), window, cx) {
                    was.borrow_mut().one = Some((nth, means.clone(), e.clone()));
                }
            }
            DispatchPhase::Bubble => {}
        });
        let was = pressed.clone();
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
            // What is dragged is no click, and neither is a button that went up where nobody heard it.
            if phase == DispatchPhase::Capture && (e.pressed_button.is_none() || cx.has_active_drag()) {
                was.borrow_mut().one = None;
            }
        });
        let (means, does, by_mouse, at) = (self.means.clone(), self.does.clone(), self.by_mouse.clone(), hitbox.clone());
        let mut counts = None;
        window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
            if e.button != MouseButton::Left {
                return;
            }
            if phase == DispatchPhase::Capture {
                by_mouse.set(true);
                let by_mouse = by_mouse.clone();
                window.defer(cx, move |_, _| by_mouse.set(false));
                let mut pressed = pressed.borrow_mut();
                counts = pressed.one.take_if(|(which, ..)| *which == nth).filter(|(_, meant, down)| {
                    let stands = (e.position - down.position).magnitude() <= f64::from(f32::from(SHAKES));
                    *meant == means && !cx.has_active_drag() && (stands || at.is_hovered(window))
                });
            } else if let Some((_, _, down)) = counts.take() {
                let click = MouseClickEvent { down, up: e.clone() };
                does(&ClickEvent::Mouse(click), window, cx);
                cx.stop_propagation();
            }
        });
    }
}
