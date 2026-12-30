//! The start of a program.

use crate::tray;
use gpui::{App, AssetSource};

/// Runs the program until it ends. `start` shows its first window.
#[expect(clippy::disallowed_methods, reason = "this is the one place that starts a program")]
pub fn run(assets: impl AssetSource, start: impl FnOnce(&mut App) + 'static) {
    let app = gpui::application().with_assets(assets);
    app.on_reopen(tray::reopen);
    app.run(start);
}
