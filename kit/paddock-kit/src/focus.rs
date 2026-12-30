//! Where the keyboard goes when the thing that had it is gone.
//!
//! A button disappears because it was pressed, a widget because another window removed it, a menu because it closed. GPUI leaves the keyboard
//! on the thing that is gone then, and no key does anything. [`watch`] stands once in every window, and hands the keyboard to the nearest
//! layer around that thing that is still drawn. A layer is an element with a focus of its own (`track_focus`) around things that come and go,
//! such as a list or a board: more than that a part has to do nothing.
//!
//! When nothing around it is left, the content of the window has the keyboard ([`base`]): the next Tab goes to the first thing in it.
//!
//! What opens over the window, such as a menu, takes the keyboard with [`enter`] and gives it back with [`leave`].

use crate::button::own_focus;
use gpui::{App, Entity, FocusHandle, Global, InteractiveElement, IntoElement, Styled, WeakFocusHandle, Window, div};

#[derive(Default)]
struct Layers {
    /// What stands over a window with the keyboard in it, the newest last.
    over: Vec<Layer>,
    /// The content of each window.
    bases: Vec<WeakFocusHandle>,
}

struct Layer {
    layer: WeakFocusHandle,
    /// What had the keyboard when it opened.
    before: Option<FocusHandle>,
}

impl Global for Layers {}

impl Layers {
    /// Takes the layer out. What opened over it gives the keyboard back to where this one had it from.
    fn take(&mut self, layer: &FocusHandle) -> Option<FocusHandle> {
        let at = self.over.iter().position(|l| l.layer == *layer)?;
        let before = self.over.remove(at).before;
        for other in &mut self.over {
            if other.before.as_ref() == Some(layer) {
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

/// The place of a window's content for the keyboard. Nobody sees it; it stands before everything else in the content.
pub fn base(window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
    let focus = own_focus(&"focus-base".into(), window, cx);
    let bases = &mut cx.default_global::<Layers>().bases;
    bases.retain(|base| base.upgrade().is_some());
    if !bases.iter().any(|base| *base == focus) {
        bases.push(focus.downgrade());
    }
    div().absolute().size_0().track_focus(&focus)
}

/// `layer` opens over the window: the keyboard goes to `first`, which is in it or is the layer itself.
pub fn enter(layer: &FocusHandle, first: &FocusHandle, window: &mut Window, cx: &mut App) {
    let had = window.focused(cx);
    let layers = cx.default_global::<Layers>();
    layers.over.retain(|l| l.layer.upgrade().is_some());
    // One that is open already and shows something else keeps what it knew.
    let known = layers.over.iter().any(|l| l.layer == *layer);
    if !known || !(layer.contains_focused(window, cx) || first.is_focused(window)) {
        let layers = cx.default_global::<Layers>();
        layers.take(layer);
        layers.over.push(Layer {
            layer: layer.downgrade(),
            before: had,
        });
    }
    first.focus(window, cx);
}

/// `layer` closes: the keyboard goes back to what had it before. Whoever took it meanwhile keeps it.
pub fn leave(layer: &FocusHandle, window: &mut Window, cx: &mut App) {
    let before = cx.default_global::<Layers>().take(layer);
    if let Some(before) = before.filter(|_| layer.contains_focused(window, cx)) {
        before.focus(window, cx);
    }
}
