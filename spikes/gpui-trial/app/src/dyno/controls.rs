//! Dyno's buttons, switches and badges in its own colours. The Kit's controls take one accent for the whole program, and this
//! page has another one than the trial's windows.

use crate::theme::Pd;
use gpui::{
    App, ClickEvent, Div, ElementId, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px, svg,
};
use gpui_kit::component::h_flex;
use gpui_kit::component::tooltip::Tooltip;

pub const STRONG: FontWeight = FontWeight::BOLD;

/// One of Dyno's icons, in a square of `size` px.
pub fn icon(name: impl AsRef<str>, size: f32, colour: Hsla) -> impl IntoElement {
    svg()
        .path(SharedString::from(format!("dyno/{}.svg", name.as_ref())))
        .size(px(size))
        .flex_none()
        .text_color(colour)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Filled,
    Outlined,
    Text,
}

/// A button 32 px high. Its name is the id a test clicks.
pub fn button(id: impl Into<SharedString>, look: Look, enabled: bool, t: &Pd) -> Stateful<Div> {
    let id: SharedString = id.into();
    let (text, back) = match look {
        Look::Filled => (t.on_accent, t.accent_fill),
        Look::Outlined => (t.text, t.surface_2),
        Look::Text => (t.text, gpui::transparent_black()),
    };
    let (hover, pressed) = if look == Look::Filled {
        (back.opacity(0.9), back.opacity(0.8))
    } else {
        (t.hover, t.pressed)
    };
    h_flex()
        .id(ElementId::from(id.clone()))
        .debug_selector(move || id.to_string())
        .h(px(32.0))
        .px(px(if look == Look::Text { 12.0 } else { 24.0 }))
        .gap(px(4.0))
        .justify_center()
        .flex_none()
        .rounded(px(6.0))
        .whitespace_nowrap()
        .text_color(text)
        .bg(back)
        .when(look == Look::Outlined, |b| b.border_1().border_color(t.border_strong))
        .when(!enabled, |b| b.opacity(0.4))
        .when(enabled, |b| {
            b.tab_index(0)
                .hover(|s| s.bg(hover))
                .active(|s| s.bg(pressed))
                .focus_visible(|s| s.border_2().border_color(t.accent))
        })
}

/// A square button with an icon only; the tooltip says what it does.
pub fn icon_button(id: &'static str, name: &str, tip: &'static str, t: &Pd) -> Stateful<Div> {
    button(id, Look::Text, true, t)
        .px_0()
        .w(px(32.0))
        .tooltip(tip_of(tip))
        .child(icon(name, 16.0, t.text_muted))
}

pub fn tip_of(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView {
    let text = text.into();
    move |w, cx| Tooltip::new(text.clone()).build(w, cx)
}

/// A row of choices of which one is on. `pick` gets the index.
pub fn segments(
    id: &'static str,
    labels: impl IntoIterator<Item = &'static str>,
    on: usize,
    t: &Pd,
    pick: impl Fn(usize, &ClickEvent, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let t = *t;
    h_flex()
        .h(px(32.0))
        .flex_none()
        .rounded(px(6.0))
        .border_1()
        .border_color(t.border_strong)
        .children(labels.into_iter().enumerate().map(move |(i, label)| {
            let pick = pick.clone();
            let name = SharedString::from(format!("{id}-{label}"));
            h_flex()
                .id(ElementId::from(name.clone()))
                .debug_selector(move || name.to_string())
                .h_full()
                .px(px(12.0))
                .tab_index(0)
                .when(i > 0 && i != on && i != on + 1, |s| s.border_l_1().border_color(t.border_strong))
                .when(i == on, |s| {
                    s.border_1().border_color(t.accent).bg(t.accent_tint()).font_weight(STRONG)
                })
                .when(i != on, |s| s.text_color(t.text_muted).hover(|s| s.bg(t.hover)))
                .focus_visible(|s| s.border_2().border_color(t.accent))
                .child(label)
                .on_click(move |e, w, cx| pick(i, e, w, cx))
        }))
}

pub fn badge(text: impl Into<SharedString>, colour: Hsla, tint: Hsla) -> impl IntoElement {
    div()
        .flex_none()
        .h(px(20.0))
        .px(px(8.0))
        .rounded(px(10.0))
        .bg(tint)
        .text_color(colour)
        .text_size(px(11.0))
        .line_height(px(20.0))
        .child(text.into())
}

/// A box with a tick.
pub fn check(on: bool, t: &Pd) -> impl IntoElement {
    div().size(px(18.0)).flex_none().rounded(px(2.0)).map(|b| {
        if on {
            b.bg(t.accent).child(icon("check", 18.0, t.bg))
        } else {
            b.border_2().border_color(t.border_control)
        }
    })
}
