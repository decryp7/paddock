//! What a program adds to a row: a mark with its colour, and what is dragged.

use super::PAD;
use crate::theme::Theme;
use crate::tip::tip;
use gpui::{
    App, AppContext, Context, Entity, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels, Point, Render,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};

/// The room for the sign of a mark.
pub(super) const ROOM: f32 = 22.0;
/// How much of the colour lies behind the row: its text stays readable on it.
const TINT: f32 = 0.12;

/// The mark of a row: a colour, and a sign that says the same to somebody who doesn't see the colour.
#[derive(Debug, Clone, PartialEq)]
pub struct Mark {
    /// Its colour.
    pub color: Hsla,
    /// One or two letters.
    pub sign: SharedString,
    /// What it means, for the tooltip of the sign: "Rule: slow queries".
    pub name: SharedString,
}

impl Mark {
    /// The colour behind the row.
    pub(super) fn tint(&self) -> impl IntoElement + use<> {
        div().absolute().inset_0().bg(self.color.opacity(TINT))
    }

    /// The bar at the left edge beside the one of a selected row, and the sign.
    pub(super) fn sign(&self, place: u64, theme: &Theme) -> impl IntoElement + use<> {
        div()
            .id("mark")
            .debug_selector(move || format!("mark-{place}"))
            .absolute()
            .left(px(2.0))
            .top_0()
            .bottom_0()
            .w(px(ROOM + PAD - 2.0))
            .flex()
            .items_center()
            .child(div().h_full().w(px(4.0)).flex_none().bg(self.color))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_center()
                    .text_size(theme.text.label.size)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.sign.clone()),
            )
            .tooltip(tip(self.name.clone()))
    }
}

/// A row on its way to another place. Whoever takes it asks for this type with `on_drop`.
#[derive(Debug, Clone, PartialEq)]
pub struct Dragged<K> {
    /// The row.
    pub key: K,
    /// What stands at the pointer.
    pub words: SharedString,
}

impl<K> Dragged<K> {
    pub(super) fn show(&self, at: Point<Pixels>, cx: &mut App) -> Entity<AtPointer> {
        let words = self.words.clone();
        cx.new(|_| AtPointer { words, at })
    }
}

/// What a person sees of a row that they drag.
pub(super) struct AtPointer {
    words: SharedString,
    /// Where in the row the pointer took it.
    at: Point<Pixels>,
}

impl Render for AtPointer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        // The row is as wide as the table. So the words stand beside the pointer, and not where the row began.
        div().pl(self.at.x + px(12.0)).pt(self.at.y + px(4.0)).child(
            div()
                .debug_selector(|| "dragged".into())
                .max_w(px(320.0))
                .truncate()
                .px(t.space.s2)
                .py(t.space.s1)
                .rounded(t.radius.control)
                .border_1()
                .border_color(t.colors.border_strong)
                .bg(t.colors.surface_3)
                .text_color(t.colors.text)
                .text_size(t.text.label.size)
                .child(self.words.clone()),
        )
    }
}
