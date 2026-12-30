//! Paddock Sample: the program that shows every part of the kit. All its data is invented.

// GPUI's macros write `::gpui::...`; this program names neither GPUI nor GPUI Kit in its Cargo.toml.
extern crate paddock_kit as gpui;

mod card;
mod page;

pub use page::Page;

use gpui::{App, AppContext, Result, WindowOptions};
use paddock_desktop::windows::{self, Showing};

/// The name in the title of the window.
pub const NAME: &str = "Paddock Sample";

/// Shows the main window. The program ends with its last window.
pub fn start(cx: &mut App) -> Result<Showing> {
    gpui::init(gpui::theme::Look::new(gpui::theme::Accent::GRAPHITE), cx)?;
    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();
    Ok(windows::show("main", WindowOptions::default(), cx, |window, cx| {
        window.set_window_title(NAME);
        cx.new(|cx| Page::new(window, cx))
    }))
}
