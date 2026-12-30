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
    missing_in(&GraphicalEnvironment::detect())
}

fn missing_in(here: &GraphicalEnvironment) -> Option<String> {
    let reached = match here.guess_compositor() {
        // The desktop handed over a connection of its own that can be used only once: GPUI takes it.
        "Wayland" if std::env::var_os("WAYLAND_SOCKET").is_some() => return None,
        "Wayland" => wayland(here),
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

#[cfg(all(test, feature = "test-support"))]
#[expect(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixListener;

    /// A Wayland desktop that offers one thing. A program asks for the list (12 bytes, with the number it gives the list) and whether the list
    /// is complete (12 bytes, with the number of the answer).
    fn offers(desktop: &UnixListener, thing: &str) {
        let (mut program, _) = desktop.accept().unwrap();
        let mut asked = [0; 24];
        program.read_exact(&mut asked).unwrap();
        let word = |at: usize| u32::from_ne_bytes(asked[at..at + 4].try_into().unwrap());
        // Its name is text that ends with a zero, filled up to whole words.
        let mut name = [thing.as_bytes(), &[0]].concat();
        let length = name.len() as u32;
        name.resize(name.len().next_multiple_of(4), 0);
        let long = 20 + name.len() as u32;
        let mut answer: Vec<u8> = [word(8), long << 16, 1, length].into_iter().flat_map(u32::to_ne_bytes).collect();
        answer.extend(name);
        // Version 1 of it. Then the list is complete.
        answer.extend([1, word(20), 12 << 16, 0].into_iter().flat_map(u32::to_ne_bytes));
        program.write_all(&answer).unwrap();
    }

    #[test]
    fn a_desktop_with_a_keyboard_and_a_mouse_is_no_obstacle() {
        let folder = paddock_testkit::tempdir();
        for (thing, missing) in [("wl_seat", None), ("wl_output", Some(t("seat-empty").to_string()))] {
            let desktop = UnixListener::bind(folder.path().join(thing)).unwrap();
            let answers = std::thread::spawn(move || offers(&desktop, thing));
            let here = GraphicalEnvironment {
                wayland_display: Some(thing.into()),
                xdg_runtime_dir: Some(folder.path().into()),
                ..Default::default()
            };
            assert_eq!(missing_in(&here), missing, "{thing}");
            answers.join().unwrap();
        }
    }
}
