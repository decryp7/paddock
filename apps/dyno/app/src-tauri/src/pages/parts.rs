//! What the pages are made of. These parts move into the kit when others need them.

use gpui::component::{Icon, IconName};
use gpui::theme::{TextSize, Theme};
use gpui::{
    div, px, AnyElement, App, Div, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels, SharedString, Stateful, Styled,
};

/// Text in a size of the design guide.
pub(crate) fn text(size: TextSize) -> Div {
    div().text_size(size.size).line_height(size.line)
}

/// A column with this distance between its children.
pub(crate) fn column(gap: Pixels) -> Div {
    div().flex().flex_col().gap(gap)
}

/// A row with its children centred.
pub(crate) fn row(gap: Pixels) -> Div {
    div().flex().items_center().gap(gap)
}

/// Words that a test finds by themselves.
pub(crate) fn said(size: TextSize, words: impl Into<SharedString>) -> Div {
    let words = words.into();
    let name = words.clone();
    text(size).debug_selector(move || name.to_string()).child(words)
}

/// The title of a page, with a line of words below it.
#[expect(dead_code, reason = "the first page that uses it takes this line away")]
pub(crate) fn heading(title: &'static str, about: impl Into<SharedString>, cx: &App) -> Div {
    let t = Theme::get(cx);
    column(t.space.s0)
        .min_w(px(200.0))
        .child(text(t.text.title).font_weight(FontWeight::SEMIBOLD).child(title))
        .child(said(t.text.body, about).text_color(t.colors.text_muted))
}

/// A frame around a part of a page.
#[expect(dead_code, reason = "the first page that uses it takes this line away")]
pub(crate) fn card(cx: &App) -> Div {
    let t = Theme::get(cx);
    column(t.space.s3)
        .p(t.density.card_padding)
        .rounded(t.radius.card)
        .border_1()
        .border_color(t.colors.hairline)
        .bg(t.colors.surface_1)
}

/// The title of a part of a page.
#[expect(dead_code, reason = "the first page that uses it takes this line away")]
pub(crate) fn title(words: impl Into<SharedString>, cx: &App) -> Div {
    let t = Theme::get(cx);
    said(t.text.subtitle, words).font_weight(FontWeight::SEMIBOLD)
}

/// What a line is about: the icon says it as well as the colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tone {
    Info,
    Good,
    Warning,
    Danger,
}

impl Tone {
    /// Its icon, its colour and what is behind it.
    fn look(self, cx: &App) -> (IconName, Hsla, Hsla) {
        let c = Theme::get(cx).colors;
        match self {
            Tone::Info => (IconName::Info, c.text_muted, c.surface_2),
            Tone::Good => (IconName::CircleCheck, c.success, c.success_tint),
            Tone::Warning => (IconName::TriangleAlert, c.warning, c.warning_tint),
            Tone::Danger => (IconName::CircleX, c.danger, c.danger_tint),
        }
    }
}

/// A line across the page: something that happened or that the person should know. `id` names it.
pub(crate) fn note(id: &'static str, tone: Tone, words: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    let t = Theme::get(cx);
    let (icon, color, back) = tone.look(cx);
    row(t.space.s2)
        .id(id)
        .debug_selector(move || id.into())
        .flex_none()
        .px(t.space.s3)
        .py(t.space.s2)
        .rounded(t.radius.control)
        .bg(back)
        .child(Icon::new(icon).flex_none().size(px(16.0)).text_color(color))
        .child(said(t.text.body, words).flex_1().min_w(px(0.0)))
}

/// A short word with a back of its own.
pub(crate) fn badge(words: impl Into<SharedString>, tone: Tone, cx: &App) -> Div {
    let t = Theme::get(cx);
    let (_, color, back) = tone.look(cx);
    said(t.text.caption, words)
        .flex_none()
        .px(t.space.s1)
        .rounded(t.radius.tag)
        .bg(back)
        .text_color(color)
        .font_weight(FontWeight::MEDIUM)
}

/// `drawn` as high as its value, or `high` as long as something stands in the place of the value.
pub(super) fn in_place(is_there: bool, high: Pixels, drawn: AnyElement) -> AnyElement {
    let body = div().flex_none().w_full().min_h(px(0.0)).child(drawn);
    let body = if is_there { body } else { body.h(high) };
    body.into_any_element()
}
