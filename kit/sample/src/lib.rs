//! Paddock Sample: the program that shows every part of the kit. All its data is invented.

// GPUI's macros write `::gpui::...`; this program names neither GPUI nor GPUI Kit in its Cargo.toml.
extern crate paddock_kit as gpui;

mod card;
mod commands;
mod page;
pub mod settings;
mod shell;
mod tables;
pub mod tray;

pub use page::Page;
pub use shell::Main;
pub use tables::{EVENTS, Tables};

use gpui::{App, AppContext, Result};
use paddock_desktop::frame::window_options;
use paddock_desktop::tray::{Events, Icon};
use paddock_desktop::windows::{self, Showing};
use std::rc::Rc;

/// The name in the title of the window.
pub const NAME: &str = "Paddock Sample";

/// Shows the icon that `icon` gives, and the main window.
pub fn start(cx: &mut App, icon: impl FnOnce(Events) -> Rc<dyn Icon>) -> Result<Showing> {
    gpui::init(gpui::theme::Look::new(gpui::theme::Accent::GRAPHITE), cx)?;
    settings::start(cx)?;
    commands::start(cx)?;
    tray::start(cx, icon);
    Ok(show(cx))
}

/// Shows the main window, also when it was closed.
fn show(cx: &mut App) -> Showing {
    windows::show("main", window_options(), cx, |window, cx| {
        window.set_window_title(NAME);
        cx.new(|cx| Main::new(window, cx))
    })
}
