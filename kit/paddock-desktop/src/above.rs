//! Something in the status bar that opens a small panel above it.

use gpui::base::Button as Plain;
use gpui::base::ElementExt;
use gpui::button::focus_ring;
use gpui::prelude::FluentBuilder;
use gpui::theme::{Contrast, Theme};
use gpui::tip::tip;
use gpui::{
    Anchor, AnyElement, App, Bounds, Context, Div, FocusHandle, InteractiveElement, KeyDownEvent, ParentElement, Pixels, SharedString,
    StatefulInteractiveElement, Styled, Window, anchored, deferred, div, point, px,
};
use std::cell::Cell;
use std::rc::Rc;

/// The panel's width where the window has room for it.
const WIDTH: Pixels = px(380.0);
/// A window narrower than this shows short words in its status bar.
const NARROW: Pixels = px(640.0);

/// Whether the window has room for short words only.
pub(crate) fn is_narrow(window: &Window) -> bool {
    window.viewport_size().width < NARROW
}

/// Whether the panel is open, and where the keyboard goes.
pub(crate) struct Above {
    id: &'static str,
    open: bool,
    button: FocusHandle,
    panel: FocusHandle,
    /// Where the button stands.
    at: Rc<Cell<Bounds<Pixels>>>,
}

impl Above {
    pub fn new(id: &'static str, cx: &App) -> Self {
        Self {
            id,
            open: false,
            button: cx.focus_handle(),
            panel: cx.focus_handle(),
            at: Rc::default(),
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    /// The button with `face`, and the panel with `inside` when it is open. `says` is all of it in words. `mine` finds this in the view.
    pub fn draw<V: 'static>(
        &self,
        face: Div,
        says: impl Into<SharedString>,
        inside: Option<AnyElement>,
        mine: fn(&mut V) -> &mut Self,
        window: &Window,
        cx: &Context<V>,
    ) -> Div {
        let theme = *Theme::get(cx);
        let (id, c, says) = (self.id, theme.colors, says.into());
        let tip_text = says.clone();
        let ring = focus_ring(&self.button, px(0.0), window, cx);
        let at = self.at.clone();
        let button = Plain::new(id)
            .accessibility_label(says)
            .debug_selector(move || id.into())
            .relative()
            .h(theme.layout.statusbar_height - px(4.0))
            .px(theme.space.s1)
            .rounded(theme.radius.control)
            .when(self.open, |b| b.bg(c.pressed))
            .hover(|s| s.bg(c.hover))
            .track_focus(&self.button)
            .on_click(cx.listener(move |view, _, window, cx| {
                let above = mine(view);
                above.open = !above.open;
                let focus = if above.open { &above.panel } else { &above.button };
                focus.focus(window, cx);
                cx.notify();
            }))
            .child(face)
            .children(ring)
            .when(!self.open, |b| b.tooltip(tip(tip_text)));
        let panel = inside.filter(|_| self.open).map(|inside| {
            let button = self.at.clone();
            let most = window.viewport_size();
            let panel = div()
                .id("above")
                .debug_selector(move || format!("{id}-panel"))
                .occlude()
                .track_focus(&self.panel)
                .w(WIDTH.min(most.width - theme.space.s2 * 2.0))
                .max_h((most.height * 0.7).min(px(480.0)))
                .flex()
                .flex_col()
                .p(theme.space.s3)
                .rounded(theme.radius.card)
                .border_1()
                .border_color(if theme.look.contrast == Contrast::More {
                    c.border_strong
                } else {
                    c.hairline
                })
                .bg(c.surface_3)
                .shadow_lg()
                .text_color(c.text)
                .text_size(theme.text.body.size)
                .line_height(theme.text.body.line)
                .on_key_down(cx.listener(move |view, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        let above = mine(view);
                        above.open = false;
                        above.button.focus(window, cx);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .on_mouse_down_out(cx.listener(move |view, event: &gpui::MouseDownEvent, _, cx| {
                    // The button closes it itself.
                    if !button.get().contains(&event.position) {
                        mine(view).open = false;
                        cx.notify();
                    }
                }))
                .child(inside);
            let above = anchored()
                .anchor(Anchor::BottomRight)
                .position(point(self.at.get().right(), self.at.get().top() - theme.space.s1))
                .snap_to_window_with_margin(theme.space.s2)
                .child(panel);
            deferred(above).with_priority(1)
        });
        div().on_prepaint(move |bounds, _, _| at.set(bounds)).child(button).children(panel)
    }
}
