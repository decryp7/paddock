//! The path of a file, in a row that may be too narrow for it.

use crate::font::MONO;
use gpui::{ElementId, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, div, px};
use gpui_kit::component::tooltip::Tooltip;

/// A path; a test finds it by the whole of it. When there is no room it is cut in the middle, so that the file's name stays readable. The whole path stands in the tooltip.
pub fn path(id: impl Into<ElementId>, path: impl Into<SharedString>) -> impl IntoElement {
    let path = path.into();
    let (whole, name) = (path.clone(), path.clone());
    div()
        .id(id)
        .debug_selector(move || name.to_string())
        .min_w(px(0.0))
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis_middle()
        .font_family(MONO)
        .child(path)
        .tooltip(move |window, cx| {
            let whole = whole.clone();
            Tooltip::element(move |_, _| div().debug_selector(|| "whole-path".into()).child(whole.clone())).build(window, cx)
        })
}
