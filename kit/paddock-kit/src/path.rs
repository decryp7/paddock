//! The path of a file, in a row that may be too narrow for it.

use crate::font::MONO;
use crate::tip::named;
use gpui::{ElementId, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, div, px};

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
        .tooltip(named("whole-path", whole))
}
