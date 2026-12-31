//! The panel with one socket.

use super::facts::{Named, Socket, PRIVATE};
use super::view::Network;
use crate::data;
use crate::pages::parts::{column, row, said, text};
use dyno_core::time::Timestamp;
use gpui::button::{Button, IconButton, Kind};
use gpui::component::scroll::ScrollableElement;
use gpui::component::IconName;
use gpui::select::selectable;
use gpui::theme::Theme;
use gpui::{div, px, ClipboardItem, Context, Div, FontWeight, InteractiveElement, ParentElement, Styled};

/// What is known of the socket, and what can be done about it. `at`: when it was read.
pub(super) fn details(of: &Socket, named: &Named, at: Timestamp, cx: &Context<Network>) -> Div {
    let t = *Theme::get(cx);
    let line = |(name, value): (&'static str, String)| {
        let named = format!("{name}: {value}");
        div()
            .debug_selector(move || named)
            .flex()
            .gap(t.space.s3)
            .py(t.space.s0)
            .child(div().w(px(96.0)).flex_none().text_color(t.colors.text_muted).child(name))
            .child(div().flex_1().min_w(px(0.0)).child(selectable(name, value)))
    };
    let title = said(t.text.subtitle, of.title())
        .flex_1()
        .min_w(px(0.0))
        .font_weight(FontWeight::SEMIBOLD);
    let close = IconButton::new("socket-close", IconName::Close, "Close details").on_click(cx.listener(|page, _, window, cx| {
        page.close(window, cx);
    }));
    let copied = of.line();
    let copy = Button::new("socket-copy", Kind::Ordinary, "Copy").on_click(move |_, _, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
    });
    let mut buttons = Vec::new();
    let mut why = None;
    if let Socket::To(c) = of {
        let off = !c.lookup_ok || data::standing(cx).away().is_some();
        why = (!c.lookup_ok).then_some(PRIVATE);
        let (looked, asked) = (of.clone(), of.clone());
        buttons.push(
            Button::new("look-up", Kind::Ordinary, "Look up in the browser")
                .off(off)
                .on_click(cx.listener(move |page, _, _, cx| page.look_up(&looked, cx))),
        );
        buttons.push(
            Button::new("resolve", Kind::Ordinary, "Ask for the host name")
                .off(off || *named == Named::IsAsked)
                .on_click(cx.listener(move |page, _, _, cx| page.resolve(&asked, cx))),
        );
    }
    let facts = text(t.text.label).children(of.facts(named, at).into_iter().map(line));
    let inside = column(t.space.s2)
        .child(facts)
        .child(row(t.space.s2).flex_wrap().children(buttons).child(copy))
        .children(why.map(|why| said(t.text.label, why).text_color(t.colors.text_muted)));
    column(t.space.s2)
        .p(t.density.card_padding)
        .rounded(t.radius.card)
        .border_1()
        .border_color(t.colors.hairline)
        .bg(t.colors.surface_1)
        .child(div().flex().flex_none().items_start().gap(t.space.s2).child(title).child(close))
        .child(div().flex_1().min_h(px(0.0)).overflow_y_scrollbar().child(inside))
}
