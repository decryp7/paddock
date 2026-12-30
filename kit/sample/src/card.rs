//! The parts of the first page. They move into the kit when its parts are built (roadmap 1928, piece 5).

use gpui::component::{Icon, IconName};
use gpui::theme::{TextSize, Theme};
use gpui::{App, Div, FontWeight, Hsla, IntoElement, ParentElement, SharedString, Styled, div, px};

/// Text in a size of the design guide.
pub fn text(size: TextSize) -> Div {
    div().text_size(size.size).line_height(size.line)
}

/// A column with this distance between its children.
pub fn column(gap: gpui::Pixels) -> Div {
    div().flex().flex_col().gap(gap)
}

/// A row with its children centred.
pub fn row(gap: gpui::Pixels) -> Div {
    div().flex().items_center().gap(gap)
}

/// A card: its title, then what it holds.
pub fn card(title: &'static str, cx: &App) -> Div {
    let t = Theme::get(cx);
    column(t.space.s3)
        .p(t.density.card_padding)
        .rounded(t.radius.card)
        .border_1()
        .border_color(t.colors.hairline)
        .bg(t.colors.surface_1)
        .child(
            text(t.text.label)
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.colors.text_muted)
                .child(title),
        )
}

/// A state: never by its colour alone, always with its icon and its word.
pub fn status(word: &'static str, icon: IconName, color: Hsla, tint: Hsla, cx: &App) -> impl IntoElement {
    let t = Theme::get(cx);
    row(t.space.s1)
        .px(t.space.s2)
        .py(t.space.s0)
        .rounded(t.radius.pill)
        .bg(tint)
        .text_color(color)
        .child(Icon::new(icon).size(px(12.0)))
        .child(text(t.text.label).font_weight(FontWeight::MEDIUM).child(word))
}

/// The one number of a card, with its unit smaller beside it.
pub fn hero(number: impl Into<SharedString>, unit: &'static str, cx: &App) -> impl IntoElement {
    let t = Theme::get(cx);
    div()
        .flex()
        .items_baseline()
        .gap(t.space.s1)
        .child(text(t.text.display).font_weight(FontWeight::SEMIBOLD).child(number.into()))
        .child(text(t.text.body).text_color(t.colors.text_muted).child(unit))
}
