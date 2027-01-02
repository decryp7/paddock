//! The heading over a group in a list.

use gpui::accesskit::Role;
use gpui::theme::Theme;
use gpui::{FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, div};

/// The words of a group, and how many stand in it.
pub(crate) fn heading(words: &SharedString, count: usize, theme: &Theme) -> impl IntoElement + use<> {
    let says = SharedString::from(format!("{words} ({count})"));
    div()
        .id(SharedString::from(format!("list-group-{words}")))
        .debug_selector(|| says.to_string())
        .role(Role::Heading)
        .aria_level(3)
        .aria_label(says.clone())
        .flex_none()
        .pt(theme.space.s3)
        .font_weight(FontWeight::SEMIBOLD)
        .child(says.clone())
}
