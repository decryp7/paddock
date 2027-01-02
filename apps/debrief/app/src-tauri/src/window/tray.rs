//! Debrief's icon in the menu bar or the taskbar. What it shows and does stands in [`crate::tray`]; the kit draws it.

use super::{desk, system};
use crate::tray::{self as model, MenuEntry};
use gpui::App;
use paddock_desktop::tray::{self, Events, Icon, Pictures, TrayEntry, TrayView};
use paddock_desktop::windows;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Makes the icon of this system, or in a test one in memory.
pub type Make = Box<dyn FnOnce(Events, &App) -> Rc<dyn Icon>>;

/// The pictures. macOS colours the shape itself.
pub const PICTURES: Pictures = Pictures {
    id: "debrief",
    picture: |_| {
        if cfg!(target_os = "macos") {
            include_bytes!("../../icons/tray-template.png")
        } else {
            include_bytes!("../../icons/32x32.png")
        }
    },
};

/// Shows the icon. `seen` says from now on whether the person can see it.
pub(super) fn start(make: Make, seen: Arc<AtomicBool>, cx: &mut App) {
    let program = tray::Program {
        show: Box::new(system::show),
        quit: Box::new(windows::quit),
        act: Box::new(act),
        popover: None,
        seen: Box::new(move |shown, _| seen.store(shown, Ordering::SeqCst)),
    };
    tray::start(&view(cx), Vec::new(), program, cx, make);
}

/// Shows what is true now. Without an icon it does nothing.
pub(super) fn refresh(cx: &mut App) {
    if !tray::is_shown(cx) {
        return;
    }
    if let Err(e) = tray::set(&view(cx), cx) {
        log::warn!("the icon's menu stays as it was: {e:#}");
    }
}

/// Before each name in the menu: the kit would take "window:..." for one of its own windows.
const OURS: &str = "debrief/";

fn act(id: &str, cx: &mut App) {
    match id.strip_prefix(OURS).and_then(model::parse_action) {
        Some(model::TrayAction::Quit) => windows::quit(cx),
        Some(action) => model::handle(desk::app(cx), action),
        None => log::warn!("the icon's menu has no {id:?}"),
    }
}

fn view(cx: &App) -> TrayView {
    let (menu, tooltip) = model::shows(desk::app(cx));
    TrayView::new(&tooltip, menu.into_iter().map(entry).collect(), "")
}

fn entry(entry: MenuEntry) -> TrayEntry {
    match entry {
        MenuEntry::Item { id, text, enabled } => TrayEntry::Item {
            // A line that only says something has no name: the kit refuses a menu in which one name stands twice.
            id: if enabled { format!("{OURS}{id}") } else { String::new() },
            text,
            enabled,
        },
        MenuEntry::Separator => TrayEntry::Separator,
        MenuEntry::Submenu { text, items } => TrayEntry::Submenu {
            text,
            items: items.into_iter().map(self::entry).collect(),
        },
    }
}
