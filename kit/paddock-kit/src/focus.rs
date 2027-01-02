//! Where the keyboard goes when the thing that had it is gone.
//!
//! A button disappears because it was pressed, a widget because another window removed it, a menu because it closed. GPUI leaves the keyboard
//! on the thing that is gone then, and no key does anything. [`watch`] stands once in every window, and hands the keyboard to the nearest
//! layer around that thing that is still drawn. A layer is an element with a focus of its own (`track_focus`) around things that come and go,
//! such as a list or a board: more than that a part has to do nothing.
//!
//! When nothing around it is left, the content of the window has the keyboard ([`base`]): the next Tab goes to the first thing in it.
//!
//! What opens over the window, such as a menu, takes the keyboard with [`enter`] and keeps the [`Held`] as long as it is open.

use crate::button::own_focus;
use crate::press;
use gpui::{
    App, AsyncWindowContext, Entity, FocusHandle, Global, InteractiveElement, IntoElement, ParentElement, Styled, WeakFocusHandle, Window,
    div,
};

#[derive(Default)]
struct Layers {
    /// What stands over a window with the keyboard in it, the newest last.
    over: Vec<Layer>,
    /// The number of the newest one.
    last: u64,
    /// The content of each window.
    bases: Vec<WeakFocusHandle>,
}

struct Layer {
    id: u64,
    layer: WeakFocusHandle,
    /// What had the keyboard when it opened.
    before: Option<FocusHandle>,
}

impl Global for Layers {}

impl Layers {
    /// Takes the layer out. What opened over it gives the keyboard back to where this one had it from.
    fn take(&mut self, id: u64) -> Option<FocusHandle> {
        let at = self.over.iter().position(|l| l.id == id)?;
        let Layer { layer, before, .. } = self.over.remove(at);
        for other in &mut self.over {
            if other.before.as_ref().is_some_and(|before| layer == *before) {
                other.before.clone_from(&before);
            }
        }
        before
    }
}

/// From now on the keyboard is never left on something that is gone from this window.
pub fn watch<V: 'static>(view: &Entity<V>, window: &mut Window, cx: &mut App) {
    view.update(cx, |_, cx| cx.on_focus_lost(window, |_, window, cx| lost(window, cx)).detach());
}

fn lost(window: &mut Window, cx: &mut App) {
    if window.focused(cx).is_some_and(|focus| focus.is_rendered(window)) {
        // Somebody else has handed it on already.
        return;
    }
    let around = window.focus_lost_restore_target(cx);
    let nearest = around.or_else(|| {
        let layers = cx.try_global::<Layers>()?;
        let before = layers.over.iter().rev().filter_map(|l| l.before.clone());
        let bases = layers.bases.iter().filter_map(WeakFocusHandle::upgrade);
        before.chain(bases).find(|focus| focus.is_rendered(window))
    });
    if let Some(nearest) = nearest {
        nearest.focus(window, cx);
        // GPUI doesn't draw again for this alone.
        window.defer(cx, |window, _| window.refresh());
    }
}

/// The place of a window's content for the keyboard, which also hears the mouse button for [`press`]. Nobody sees it; it stands before everything else in the content.
pub fn base(window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
    let focus = own_focus(&"focus-base".into(), window, cx);
    let bases = &mut cx.default_global::<Layers>().bases;
    bases.retain(|base| base.upgrade().is_some());
    if !bases.iter().any(|base| *base == focus) {
        bases.push(focus.downgrade());
    }
    div().absolute().size_0().track_focus(&focus).child(press::hears(window, cx))
}

/// `layer` opens over the window: the keyboard goes to `first`, which is in it or is the layer itself. The layer is open as long as the
/// result lives. `held` is that of a layer which is open already and shows something else: it keeps what it knew.
#[must_use = "the layer closes when this goes"]
pub fn enter(held: Option<Held>, layer: &FocusHandle, first: &FocusHandle, window: &mut Window, cx: &mut App) -> Held {
    let before = window.focused(cx);
    let inside = layer.contains_focused(window, cx) || first.is_focused(window);
    first.focus(window, cx);
    let layers = cx.default_global::<Layers>();
    if let Some(mut held) = held {
        if inside {
            return held;
        }
        held.closed = true;
        layers.take(held.id);
    }
    layers.last += 1;
    let id = layers.last;
    layers.over.push(Layer {
        id,
        layer: layer.downgrade(),
        before,
    });
    Held {
        id,
        layer: layer.clone(),
        window: window.to_async(cx),
        closed: false,
    }
}

/// Whether the keyboard is in something that opened over this window, such as a menu or the command palette.
pub fn is_over(window: &Window, cx: &App) -> bool {
    let layers = cx.try_global::<Layers>().into_iter().flat_map(|layers| &layers.over);
    let mut open = layers.filter_map(|l| l.layer.upgrade());
    open.any(|layer| layer.contains_focused(window, cx))
}

/// A layer that is open. When it closes or goes, the keyboard is back where it was before, unless somebody took it meanwhile.
pub struct Held {
    id: u64,
    layer: FocusHandle,
    window: AsyncWindowContext,
    closed: bool,
}

impl Held {
    /// Closes it now, for work that needs the keyboard in its old place. Without this it happens a moment after the value goes.
    pub fn close(mut self, window: &mut Window, cx: &mut App) {
        self.closed = true;
        leave(self.id, &self.layer, window, cx);
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        if self.closed {
            return;
        }
        let (id, layer, mut window) = (self.id, self.layer.clone(), self.window.clone());
        let back = async move {
            // Without its window there is no keyboard to give back.
            crate::if_there(window.update(|window, cx| leave(id, &layer, window, cx)));
        };
        self.window.foreground_executor().spawn(back).detach();
    }
}

fn leave(id: u64, layer: &FocusHandle, window: &mut Window, cx: &mut App) {
    let layers = cx.default_global::<Layers>();
    let before = layers.take(id);
    // The same layer may be open again by now.
    let closed = !layers.over.iter().any(|l| l.layer == *layer);
    if let Some(before) = before.filter(|_| closed && layer.contains_focused(window, cx)) {
        before.focus(window, cx);
    }
}
