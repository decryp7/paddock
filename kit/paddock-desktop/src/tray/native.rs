//! The system's own icon.
//!
//! A test never makes one: it would stand on the desktop of whoever runs it.

#[cfg(windows)]
mod by_number;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(any(target_os = "macos", windows))]
mod tray_icon;

#[cfg(target_os = "linux")]
pub use linux::Native;
#[cfg(any(target_os = "macos", windows))]
pub use tray_icon::Native;

#[cfg(target_os = "linux")]
pub(super) use linux::heights;
#[cfg(any(target_os = "macos", windows))]
pub(super) use tray_icon::heights;

use super::{Item, TrayView};
use gpui::Result;
use image::RgbaImage;

/// What the program gives for the icon.
#[derive(Debug, Clone, Copy)]
pub struct Pictures {
    /// The program's id. Linux tells icons apart by it.
    pub id: &'static str,
    /// The PNG of each `TrayView::icon`. macOS takes only its shape and colours it for the menu bar.
    pub picture: fn(&str) -> &'static [u8],
}

impl Pictures {
    /// What the system calls an icon: the program's own, or an item.
    fn name(&self, item: Option<&str>) -> String {
        item.map_or_else(|| self.id.into(), |item| format!("{}/{item}", self.id))
    }

    fn read(&self, name: &str) -> Result<RgbaImage> {
        Ok(image::load_from_memory((self.picture)(name))?.into_rgba8())
    }
}

/// One icon as it should look.
#[derive(Clone, PartialEq)]
struct Face {
    /// `None` for the program's own.
    item: Option<String>,
    tooltip: String,
    look: Look,
}

#[derive(Clone, PartialEq)]
enum Look {
    /// One of the program's pictures.
    Named(String),
    Drawn(Item),
}

/// The longest text under the pointer that Windows shows, in its own units: 128 with the zero that ends it.
const MAX_HINT: usize = 127;

/// The text under the pointer, cut where Windows would lose its end.
fn hint(text: &str) -> String {
    if text.encode_utf16().count() <= MAX_HINT {
        return text.into();
    }
    // One unit is for the sign that says that something is missing.
    let mut used = 1;
    let fits = |c: &char| {
        used += c.len_utf16();
        used <= MAX_HINT
    };
    let mut cut: String = text.chars().take_while(fits).collect();
    cut.push('\u{2026}');
    cut
}

/// The icons to show.
fn faces(view: &TrayView, items: &[Item]) -> Vec<Face> {
    let own = Face {
        item: None,
        tooltip: hint(&view.tooltip),
        look: Look::Named(view.icon.clone()),
    };
    let drawn = items.iter().map(|i| Face {
        item: Some(i.id.clone()),
        tooltip: hint(&i.tooltip),
        look: Look::Drawn(i.clone()),
    });
    if items.is_empty() { vec![own] } else { drawn.collect() }
}

/// The class of the window that has the focus of the system. Only Windows says it, and only there it is needed.
#[cfg(not(windows))]
pub(super) fn foreground() -> Option<String> {
    None
}

/// The class of the window that has the focus of the system.
#[cfg(windows)]
#[expect(unsafe_code, reason = "two plain calls, and the buffer's length goes with it")]
pub(super) fn foreground() -> Option<String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetForegroundWindow};
    let mut name = [0u16; 256];
    let length = unsafe {
        let window = GetForegroundWindow();
        if window.is_null() {
            return None;
        }
        GetClassNameW(window, name.as_mut_ptr(), name.len() as i32)
    };
    let length = usize::try_from(length).ok().filter(|n| *n > 0)?;
    Some(String::from_utf16_lossy(name.get(..length)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_text_under_the_pointer_is_cut_where_windows_loses_its_end() {
        let long = |text: &str| hint(&text.repeat(300));
        assert_eq!(hint("CPU 40 %"), "CPU 40 %");
        assert_eq!(hint(&"x".repeat(127)), "x".repeat(127));
        assert_eq!(long("x"), "x".repeat(126) + "\u{2026}");
        // A sign that takes two units stays whole.
        assert_eq!(long("\u{1f3ce}"), "\u{1f3ce}".repeat(63) + "\u{2026}");
        assert_eq!(long("x\u{1f3ce}"), "x\u{1f3ce}".repeat(42) + "\u{2026}");
    }

    #[test]
    fn every_icon_has_a_text_that_windows_takes() {
        let long = "\u{1f3ce}".repeat(110);
        let item = Item {
            id: "cpu".into(),
            tooltip: long.clone(),
            pictures: vec![],
            shape_only: true,
        };
        let view = TrayView::new(&long, vec![], "");
        for faces in [faces(&view, &[]), faces(&view, &[item])] {
            assert_eq!(faces.len(), 1);
            assert_eq!(faces[0].tooltip.encode_utf16().count(), MAX_HINT);
        }
    }
}
