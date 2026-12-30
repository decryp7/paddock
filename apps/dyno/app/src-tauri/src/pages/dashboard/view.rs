use super::model::{figures, Figure};
use crate::data::Live;
use dyno_core::metrics::SystemSample;
use dyno_core::protocol::LiveDetail;
use gpui::number::Region;
use gpui::theme::Theme;
use gpui::{div, px, App, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Render, SharedString, Styled, Window};

/// The dashboard.
pub struct Dashboard {
    now: Live<SystemSample>,
}

impl Dashboard {
    /// It watches the readings as long as it is there.
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            now: Live::new(
                LiveDetail::Summary,
                cx,
                |page: &mut Self| &mut page.now,
                |update| Some(update.system.clone()),
            ),
        }
    }
}

impl Render for Dashboard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let draw = |sample: &SystemSample| {
            div()
                .flex()
                .flex_wrap()
                .gap(t.density.card_gap)
                .children(figures(sample, Region::get(cx)).map(|f| card(f, cx)))
        };
        div().size_full().p(t.space.s6).child(self.now.draw("now", draw, cx))
    }
}

fn card(figure: Figure, cx: &App) -> impl IntoElement + use<> {
    let t = Theme::get(cx);
    let (value, muted) = (SharedString::from(figure.value), t.colors.text_muted);
    let found = SharedString::from(format!("{}: {value}", figure.title));
    div()
        .debug_selector(move || found.to_string())
        .w(px(220.0))
        .flex()
        .flex_col()
        .gap(t.space.s2)
        .p(t.density.card_padding)
        .rounded(t.radius.card)
        .border_1()
        .border_color(t.colors.hairline)
        .bg(t.colors.surface_1)
        .child(div().text_size(t.text.label.size).text_color(muted).child(figure.title))
        .child(
            div()
                .text_size(t.text.display.size)
                .line_height(t.text.display.line)
                .font_weight(FontWeight::SEMIBOLD)
                .child(value),
        )
        .child(div().text_size(t.text.body.size).text_color(muted).child(figure.note))
}
