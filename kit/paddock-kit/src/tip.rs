//! The small text under the pointer. `clippy.toml` refuses GPUI Kit's own, whose edge can't be seen well in more contrast.

use crate::theme::{Contrast, Theme};
use gpui::prelude::FluentBuilder;
use gpui::{AnyView, App, InteractiveElement, ParentElement, SharedString, Styled, Window, div, px};
#[expect(clippy::disallowed_types, reason = "the one place that makes them")]
use gpui_kit::component::tooltip::Tooltip;

/// The widest a hint is, in pixels: about 60 letters. A longer text goes on in the next line.
const WIDEST: f32 = 360.0;

/// For `tooltip`: this text.
pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    named("tip", text)
}

/// The whole of a text that is cut off, or may be.
pub fn whole(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    named("whole-text", text)
}

/// A hint with a name for tests.
pub(crate) fn named(name: &'static str, text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |window, cx| {
        let (text, look) = (text.clone(), Theme::get(cx));
        let edge = (look.look.contrast == Contrast::More).then_some(look.colors.border_strong);
        #[expect(clippy::disallowed_types, reason = "the one place that makes them")]
        let tip = Tooltip::element(move |_, _| div().debug_selector(|| name.into()).max_w(px(WIDEST)).child(text.clone()));
        tip.when_some(edge, |tip, edge| tip.border_color(edge)).build(window, cx)
    }
}
