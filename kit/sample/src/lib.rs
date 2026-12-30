//! Paddock Sample: the program that shows every part of the kit. All its data is invented.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

// GPUI's macros write `::gpui::...`; this program names neither GPUI nor GPUI Kit in its Cargo.toml.
extern crate paddock_kit as gpui;

pub mod about;
mod board;
mod card;
mod charts;
pub mod commands;
pub mod health;
mod icons;
pub mod notices;
mod opened;
mod page;
pub mod pages;
pub mod settings;
mod shell;
mod tables;
pub mod tray;
pub mod workbench;

pub use board::Overview;
pub use charts::{Charts, READINGS};
pub use page::Page;
pub use shell::Main;
pub use tables::{EVENTS, Tables};
pub use workbench::Workbench;

use gpui::theme::Accent;
use gpui::{App, AppContext, Result};
use paddock_desktop::app::{Open, Program, Spec};
use paddock_desktop::layout::{self, Sizes};
use paddock_desktop::notices::Toaster;
use paddock_desktop::report::{self, AppInfo};
use paddock_desktop::tray::{Events, Icon};
use paddock_desktop::windows::Showing;
use paddock_desktop::{login, removal};
use std::rc::Rc;
use std::sync::Arc;

/// The name in the title of the window.
pub const NAME: &str = "Paddock Sample";

/// What the kit has to know about this program.
pub const SPEC: Spec = Spec {
    id: "paddock-sample",
    name: NAME,
    version: env!("CARGO_PKG_VERSION"),
    accent: Accent::GRAPHITE,
    schemes: &["paddock-sample"],
    // Nobody publishes the sample.
    updates: None,
};

/// Shows the icon that `icon` gives, the notifications of the system with `toaster`, whether it starts at login with
/// `entry`, and the main window unless the program starts without one.
pub fn start(
    cx: &mut App,
    icon: impl FnOnce(Events, &App) -> Rc<dyn Icon>,
    toaster: impl FnOnce(&mut App) -> Arc<dyn Toaster>,
    entry: impl login::Item,
) -> Result<Option<Showing>> {
    gpui::init(gpui::theme::Look::new(SPEC.accent), cx)?;
    settings::start(cx)?;
    login::start(NAME, entry, cx);
    removal::start(NAME, Vec::new(), cx);
    commands::start(cx)?;
    layout::start(cx);
    workbench::start(cx);
    tray::start(cx, icon);
    let toaster = toaster(cx);
    notices::start(toaster, cx);
    about::start(cx)?;
    if let Some(dirs) = Program::get(cx).map(|p| p.dirs.clone()) {
        let app = AppInfo::new(SPEC.id, SPEC.name, SPEC.version, "");
        let jobs = health::Work::get(cx).registry;
        report::start(app, dirs, |setup| setup, jobs, cx);
    }
    if let Some(first) = Program::get(cx).map(|p| p.open.clone()) {
        opened::remember(&first, cx);
    }
    if Program::starts_hidden(cx) {
        return Ok(None);
    }
    let main = show(cx);
    drop(paddock_desktop::about::news_after_update(cx));
    Ok(Some(main))
}

/// Shows what a later start or the system asks for.
pub fn open(asked: &Open, cx: &mut App) {
    opened::remember(asked, cx);
    drop(show(cx));
}

/// Shows the main window, also when it was closed.
fn show(cx: &mut App) -> Showing {
    let sizes = Sizes {
        default: (1200.0, 800.0),
        min: (560.0, 400.0),
    };
    layout::show_window("main", sizes, cx, |window, cx| {
        window.set_window_title(NAME);
        cx.new(|cx| Main::new(window, cx))
    })
}
