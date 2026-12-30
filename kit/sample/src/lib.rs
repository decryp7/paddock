//! Paddock Sample: the program that shows every part of the kit. All its data is invented.

// GPUI's macros write `::gpui::...`; this program names neither GPUI nor GPUI Kit in its Cargo.toml.
extern crate paddock_kit as gpui;

mod card;
mod commands;
mod page;
mod shell;

pub use page::Page;
pub use shell::Main;

use gpui::{App, AppContext, Result};
use paddock_desktop::frame::window_options;
use paddock_desktop::windows::{self, Showing};

/// The name in the title of the window.
pub const NAME: &str = "Paddock Sample";

/// Shows the main window. The program ends with its last window.
pub fn start(cx: &mut App) -> Result<Showing> {
    gpui::init(gpui::theme::Look::new(gpui::theme::Accent::GRAPHITE), cx)?;
    commands::start(cx)?;
    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();
    Ok(windows::show("main", window_options(), cx, |window, cx| {
        window.set_window_title(NAME);
        cx.new(|cx| Main::new(window, cx))
    }))
}
