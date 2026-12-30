//! Whether a Linux program finds a desktop to work on. GPUI itself runs on without any window when no display is named, and stops with a fault
//! when the named one has no place for a keyboard and a mouse. A program asks here first and says it in words.

use crate::text::t;
use gpui::GraphicalEnvironment;
use std::os::unix::net::UnixStream;
use std::path::Path;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry::{Event, WlRegistry};
use wayland_client::{Connection, Dispatch, QueueHandle};

/// Why no window can open here, and what to do. `None`: one can.
pub fn missing() -> Option<String> {
    let here = GraphicalEnvironment::detect();
    let reached = match here.guess_compositor() {
        // The desktop handed over a connection of its own that can be used only once: GPUI takes it.
        "Wayland" if std::env::var_os("WAYLAND_SOCKET").is_some() => return None,
        "Wayland" => wayland(&here),
        "X11" => x11rb::connect(None).map(|_| true).map_err(Into::into),
        _ => return Some(t("seat-none").into()),
    };
    match reached {
        Ok(true) => None,
        Ok(false) => Some(t("seat-empty").into()),
        Err(e) => Some(t("seat-away").replace("{why}", &format!("{e:#}"))),
    }
}

/// Whether this Wayland desktop has a seat: its name for one person's keyboard and mouse.
fn wayland(here: &GraphicalEnvironment) -> gpui::Result<bool> {
    let folder = here.xdg_runtime_dir.clone().unwrap_or_default();
    // An absolute name replaces the folder.
    let socket = Path::new(&folder).join(here.wayland_display.clone().unwrap_or_default());
    let connection = Connection::from_socket(UnixStream::connect(socket)?)?;
    let (offers, _) = registry_queue_init::<Nothing>(&connection)?;
    Ok(offers.contents().with_list(|all| all.iter().any(|one| one.interface == "wl_seat")))
}

/// Only the first list is read, so there is nothing to keep.
struct Nothing;

impl Dispatch<WlRegistry, GlobalListContents> for Nothing {
    fn event(_: &mut Self, _: &WlRegistry, _: Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}
