//! Between press and release nothing may move away under the pointer.
//!
//! A click counts when the button goes up over the same thing that it went down on. A line that comes or goes in between moves what stands
//! below it, and the click is lost. Often the press itself is the cause: it takes the keyboard from a field, the field's value is stored, and
//! that shows.
//!
//! - [`after`]: what a field does because it lost the keyboard waits for the release.
//! - [`steady`]: a line that comes and goes by itself, such as "Read at 09:21.", stays as it is until the release.
//!
//! Every window hears the button through [`crate::focus::base`]. In a window without it both act at once.

use gpui::{
    App, Context, DispatchPhase, ElementId, Global, IntoElement, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Styled, Window, WindowId,
    canvas,
};
use std::collections::HashMap;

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
            window.on_mouse_event(move |_: &MouseDownEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    let open: Vec<_> = cx.windows().into_iter().map(|w| w.window_id()).collect();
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
