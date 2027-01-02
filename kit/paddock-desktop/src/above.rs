//! Something in the status bar that opens a small panel above it, and a button over a list that opens one below it.

use gpui::base::Button as Plain;
use gpui::base::ElementExt;
use gpui::button::focus_ring;
use gpui::focus::{self, Held};
use gpui::prelude::FluentBuilder;
use gpui::press::Clicks;
use gpui::theme::{Contrast, Theme};
use gpui::tip::tip;
use gpui::{
    Anchor, AnyElement, App, Bounds, Context, Div, FocusHandle, InteractiveElement, KeyDownEvent, ParentElement, Pixels, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, anchored, deferred, div, point, px,
};
use std::cell::Cell;
use std::rc::Rc;

/// The panel's width where the window has room for it.
const WIDTH: Pixels = px(380.0);
/// The same for a panel below its button.
const WIDTH_BELOW: Pixels = px(240.0);
/// A window narrower than this shows short words in its status bar.
const NARROW: Pixels = px(640.0);

/// Whether the window has room for short words only.
pub(crate) fn is_narrow(window: &Window) -> bool {
    window.viewport_size().width < NARROW
}

/// Whether the panel is open, and where the keyboard goes.
pub(crate) struct Above {
    id: &'static str,
    /// It stands over a list, and the panel opens downwards.
    below: bool,
    open: Option<Held>,
    button: FocusHandle,
    panel: FocusHandle,
    /// Closes the panel when the keyboard leaves it.
    left: Option<Subscription>,
    /// Where the button stands.
    at: Rc<Cell<Bounds<Pixels>>>,
}

impl Above {
    pub fn new(id: &'static str, cx: &App) -> Self {
        Self {
            id,
            below: false,
            open: None,
            button: cx.focus_handle(),
            panel: cx.focus_handle(),
            left: None,
            at: Rc::default(),
        }
    }

    /// One whose panel opens below it.
    pub fn below(id: &'static str, cx: &App) -> Self {
        Self {
            below: true,
            ..Self::new(id, cx)
        }
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Closes it.
    pub fn close(&mut self) {
        self.open = None;
        self.left = None;
    }

    fn turn<V: 'static>(&mut self, mine: fn(&mut V) -> &mut Self, window: &mut Window, cx: &mut Context<V>) {
        if self.is_open() {
            self.close();
        } else {
            self.open = Some(focus::enter(None, &self.panel, &self.panel, window, cx));
            self.left = Some(cx.on_focus_out(&self.panel, window, move |view, _, window, cx| {
                let above = mine(view);
                // It is still in the panel when only the window went to the back, or when a button in it is gone. The button closes it itself.
                let here = |focus: &FocusHandle| focus.contains_focused(window, cx);
                if above.is_open() && !here(&above.panel) && !here(&above.button) {
                    above.close();
                    cx.notify();
                }
            }));
        }
        cx.notify();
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
        let turns = cx.listener(move |view, _: &gpui::ClickEvent, window, cx| {
            mine(view).turn(mine, window, cx);
        });
        let button = Plain::new(id)
            .accessibility_label(says)
            .debug_selector(move || id.into())
            .relative()
            .rounded(theme.radius.control)
            .map(|b| match self.below {
                true => b
                    .h(theme.density.button_height)
                    .px(theme.space.s3)
                    .border_1()
                    .border_color(c.border_strong)
                    .bg(c.surface_2),
                false => b.h(theme.layout.statusbar_height - px(4.0)).px(theme.space.s1),
            })
            .when(self.is_open(), |b| b.bg(c.pressed))
            .hover(|s| s.bg(c.hover))
            .track_focus(&self.button)
            .clicks(id, turns)
            .child(face)
            .children(ring)
            .when(!self.is_open(), |b| b.tooltip(tip(tip_text)));
        let panel = inside.filter(|_| self.is_open()).map(|inside| {
            let button = self.at.clone();
            let most = window.viewport_size();
            let panel = div()
                .id("above")
                .debug_selector(move || format!("{id}-panel"))
                .occlude()
                .track_focus(&self.panel)
                .w(if self.below { WIDTH_BELOW } else { WIDTH }.min(most.width - theme.space.s2 * 2.0))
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
                .on_mouse_down_out(cx.listener(move |view, event: &gpui::MouseDownEvent, window, cx| {
                    // The button closes it itself.
                    if !button.get().contains(&event.position) {
                        mine(view).turn(mine, window, cx);
                    }
                }))
                .child(inside);
            let (at, gap) = (self.at.get(), theme.space.s1);
            let (anchor, place) = match self.below {
                true => (Anchor::TopRight, point(at.right(), at.bottom() + gap)),
                false => (Anchor::BottomRight, point(at.right(), at.top() - gap)),
            };
            let above = anchored()
                .anchor(anchor)
                .position(place)
                .snap_to_window_with_margin(theme.space.s2)
                .child(panel);
            deferred(above).with_priority(1)
        });
        div()
            .on_prepaint(move |bounds, _, _| at.set(bounds))
            .on_key_down(cx.listener(move |view, event: &KeyDownEvent, window, cx| {
                let above = mine(view);
                if above.is_open() && event.keystroke.key == "escape" {
                    above.turn(mine, window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(button)
            .children(panel)
    }
}
