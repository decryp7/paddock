//! What the program was asked to open. The sample only counts it.

use gpui::{App, Global, SharedString};
use paddock_desktop::app::Open;

/// What the status bar says about it.
pub struct Opened(SharedString);

impl Global for Opened {}

impl Opened {
    /// "Ready" when nothing was opened yet.
    pub fn text(cx: &App) -> SharedString {
        cx.try_global::<Self>().map_or_else(|| "Ready".into(), |o| o.0.clone())
    }
}

/// Keeps it for the status bar. Nothing to open changes nothing.
pub fn remember(asked: &Open, cx: &mut App) {
    if !asked.what.is_empty() {
        let text = format!(
            "Asked to open {} files and {} links",
            asked.what.paths.len(),
            asked.what.links.len()
        );
        cx.set_global(Opened(text.into()));
    }
}
