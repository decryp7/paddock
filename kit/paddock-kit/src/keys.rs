//! Keys that a layer over a window takes first: a menu, the command palette. GPUI runs the key bindings of everything around it before an
//! element hears a key, so without this Enter in the menu of a field would confirm the whole form.

use gpui::{Context, FocusHandle, Keystroke, Subscription, Window};

/// While the keyboard is in `focus`, `take` gets each key before any binding. With `true` the key is taken, and nobody else hears it.
/// It ends when the subscription is dropped.
pub fn first<V: 'static>(
    focus: &FocusHandle,
    window: &Window,
    cx: &mut Context<V>,
    take: fn(&mut V, &Keystroke, &mut Window, &mut Context<V>) -> bool,
) -> Subscription {
    let (view, focus, mine) = (cx.weak_entity(), focus.clone(), window.window_handle());
    cx.intercept_keystrokes(move |event, window, cx| {
        if window.window_handle() != mine || !focus.contains_focused(window, cx) {
            return;
        }
        // conformance: dropped-error — a view that is gone takes no key
        if let Ok(true) = view.update(cx, |view, cx| take(view, &event.keystroke, window, cx)) {
            cx.stop_propagation();
        }
    })
}
