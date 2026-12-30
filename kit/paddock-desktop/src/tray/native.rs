//! The system's own icon.
//!
//! A test never makes one: it would stand on the desktop of whoever runs it.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(any(target_os = "macos", windows))]
mod tray_icon;

#[cfg(target_os = "linux")]
pub use linux::Native;
#[cfg(any(target_os = "macos", windows))]
pub use tray_icon::Native;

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
    fn read(&self, name: &str) -> Result<RgbaImage> {
        Ok(image::load_from_memory((self.picture)(name))?.into_rgba8())
    }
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
