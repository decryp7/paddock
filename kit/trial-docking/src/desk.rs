//! What GPUI 0.3.0 can't do: ask for the pointer and move a window on the whole desktop. Only here are system calls.
//!
//! Moving a window makes the system tell GPUI at once. So `move_content_to`, `cover` and `show` are called only while nobody holds the `App`.
#![expect(unsafe_code, reason = "calls to the system")]

use crate::place::{P, R, p, r};
use gpui::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

#[cfg(target_os = "macos")]
pub use mac::*;
#[cfg(windows)]
pub use win::*;

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use crate::place::flipped;
    use objc2::MainThreadMarker;
    use objc2::rc::Retained;
    use objc2_app_kit::{NSEvent, NSScreen, NSView, NSWindow};
    use objc2_foundation::{NSPoint, NSRect, NSSize};

    #[derive(Clone)]
    pub struct Raw(Retained<NSWindow>);

    fn main_thread() -> Option<MainThreadMarker> {
        MainThreadMarker::new()
    }

    /// The height of the display that all places count from.
    fn first_height() -> f64 {
        let first = main_thread().and_then(|mtm| NSScreen::screens(mtm).firstObject());
        first.map_or(0.0, |screen| screen.frame().size.height)
    }

    fn desk(rect: NSRect) -> R {
        flipped(r(rect.origin.x, rect.origin.y, rect.size.width, rect.size.height), first_height())
    }

    pub fn pointer() -> Option<P> {
        let at = NSEvent::mouseLocation();
        Some(p(at.x, first_height() - at.y))
    }

    pub fn button_down() -> bool {
        NSEvent::pressedMouseButtons() & 1 != 0
    }

    pub fn displays() -> Vec<String> {
        let Some(mtm) = main_thread() else { return Vec::new() };
        let all = NSScreen::screens(mtm);
        all.iter()
            .map(|s| format!("{:?} scaling {}", desk(s.frame()), s.backingScaleFactor()))
            .collect()
    }

    impl Raw {
        pub fn of(window: &Window) -> Option<Self> {
            let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw() else {
                return None;
            };
            // SAFETY: GPUI's window is alive and gives its own view; we are on the main thread, as GPUI's `Window` is only there.
            let view = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
            view.window().map(Self)
        }

        pub fn frame(&self) -> R {
            desk(self.0.frame())
        }

        pub fn content(&self) -> R {
            desk(self.0.contentRectForFrameRect(self.0.frame()))
        }

        /// Desk units for one unit of GPUI. On a Mac both are points.
        pub fn scale(&self) -> f64 {
            1.0
        }

        /// What the display does with a point; only for the log.
        pub fn pixels(&self) -> f64 {
            self.0.backingScaleFactor()
        }

        pub fn move_content_to(&self, corner: P) {
            let (frame, content) = (self.frame(), self.content());
            let (x, top) = (corner.x + frame.x - content.x, corner.y + frame.y - content.y);
            self.0.setFrameOrigin(NSPoint::new(x, first_height() - top - frame.h));
        }

        pub fn cover(&self, place: R) {
            let at = flipped(place, first_height());
            let content = NSRect::new(NSPoint::new(at.x, at.y), NSSize::new(at.w, at.h));
            self.0.setFrame_display(self.0.frameRectForContentRect(content), false);
        }

        /// In front of the others of its level, without the keyboard.
        pub fn show(&self) {
            self.0.orderFrontRegardless();
        }

        /// The pointer goes through it.
        pub fn let_pointer_through(&self) {
            self.0.setIgnoresMouseEvents(true);
        }

        /// The number of the window below the pointer and below this one, also another program's. 0: none.
        pub fn below(&self, _: P) -> Option<isize> {
            let mtm = main_thread()?;
            let at = NSEvent::mouseLocation();
            Some(NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(
                at,
                self.0.windowNumber(),
                mtm,
            ))
        }

        pub fn number(&self) -> isize {
            self.0.windowNumber()
        }

        /// Whether the keyboard is with this window.
        pub fn has_keyboard(&self) -> bool {
            self.0.isKeyWindow()
        }
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT, TRUE};
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    use windows_sys::Win32::Graphics::Gdi::{ClientToScreen, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
    use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetFocus, VK_LBUTTON, VK_RBUTTON};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GW_HWNDNEXT, GWL_EXSTYLE, GetClientRect, GetCursorPos, GetSystemMetrics, GetWindow, GetWindowLongW, GetWindowRect, HWND_TOP,
        IsIconic, IsWindowVisible, SM_SWAPBUTTON, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
        ShowWindow, WS_EX_TRANSPARENT,
    };
    use windows_sys::core::BOOL;

    #[derive(Clone)]
    pub struct Raw(HWND);

    fn rect(from: RECT) -> R {
        let wide = f64::from;
        r(
            wide(from.left),
            wide(from.top),
            wide(from.right) - wide(from.left),
            wide(from.bottom) - wide(from.top),
        )
    }

    pub fn pointer() -> Option<P> {
        let mut at = POINT::default();
        // SAFETY: `at` lives through the call.
        (unsafe { GetCursorPos(&raw mut at) } != 0).then(|| p(f64::from(at.x), f64::from(at.y)))
    }

    pub fn button_down() -> bool {
        // SAFETY: no pointers. The system names the physical button, so swapped buttons are asked for.
        unsafe {
            let key = if GetSystemMetrics(SM_SWAPBUTTON) == 0 {
                VK_LBUTTON
            } else {
                VK_RBUTTON
            };
            GetAsyncKeyState(i32::from(key)) < 0
        }
    }

    unsafe extern "system" fn tell(monitor: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let (mut x, mut y) = (0, 0);
        // SAFETY: `list` is the vector that `displays` gave, which waits for this call; the others live through their calls.
        unsafe {
            let known =
                GetMonitorInfoW(monitor, &raw mut info) != 0 && GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &raw mut x, &raw mut y) == 0;
            let text = if known {
                format!("{:?} scaling {}", rect(info.rcMonitor), f64::from(x) / 96.0)
            } else {
                "a display that could not be read".to_owned()
            };
            (*(list as *mut Vec<String>)).push(text);
        }
        TRUE
    }

    pub fn displays() -> Vec<String> {
        let mut all: Vec<String> = Vec::new();
        // SAFETY: the system calls `tell` only before this returns, so `all` is alive.
        unsafe { EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(tell), &raw mut all as LPARAM) };
        all
    }

    /// Whether a person can point at the window. Suspended apps have windows that are "visible" but not shown (cloaked), and overlays of other
    /// programs let the pointer through.
    fn can_be_hit(window: HWND) -> bool {
        let mut cloaked = 0_u32;
        // SAFETY: `cloaked` lives through the call and has the size that is given.
        unsafe {
            DwmGetWindowAttribute(window, DWMWA_CLOAKED as u32, (&raw mut cloaked).cast(), size_of::<u32>() as u32);
            let through = GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT != 0;
            IsWindowVisible(window) != 0 && IsIconic(window) == 0 && cloaked == 0 && !through
        }
    }

    impl Raw {
        pub fn of(window: &Window) -> Option<Self> {
            let RawWindowHandle::Win32(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw() else {
                return None;
            };
            Some(Self(handle.hwnd.get() as HWND))
        }

        pub fn frame(&self) -> R {
            let mut at = RECT::default();
            // SAFETY: `at` lives through the call; a window that is gone gives an error, and the place stays empty.
            unsafe { GetWindowRect(self.0, &raw mut at) };
            rect(at)
        }

        pub fn content(&self) -> R {
            let (mut size, mut corner) = (RECT::default(), POINT::default());
            // SAFETY: as in `frame`.
            unsafe {
                GetClientRect(self.0, &raw mut size);
                ClientToScreen(self.0, &raw mut corner);
            }
            r(
                f64::from(corner.x),
                f64::from(corner.y),
                f64::from(size.right),
                f64::from(size.bottom),
            )
        }

        /// Desk units for one unit of GPUI.
        pub fn scale(&self) -> f64 {
            // SAFETY: no pointers.
            match unsafe { GetDpiForWindow(self.0) } {
                0 => 1.0,
                dpi => f64::from(dpi) / 96.0,
            }
        }

        pub fn pixels(&self) -> f64 {
            self.scale()
        }

        pub fn move_content_to(&self, corner: P) {
            let (frame, content) = (self.frame(), self.content());
            let (x, y) = (corner.x + frame.x - content.x, corner.y + frame.y - content.y);
            // SAFETY: no pointers.
            unsafe {
                SetWindowPos(
                    self.0,
                    HWND_TOP,
                    x.round() as i32,
                    y.round() as i32,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }

        pub fn cover(&self, place: R) {
            let (frame, content) = (self.frame(), self.content());
            let (x, y) = (place.x + frame.x - content.x, place.y + frame.y - content.y);
            let (w, h) = (place.w + frame.w - content.w, place.h + frame.h - content.h);
            let flags = SWP_NOZORDER | SWP_NOACTIVATE;
            // SAFETY: no pointers.
            unsafe {
                SetWindowPos(
                    self.0,
                    HWND_TOP,
                    x.round() as i32,
                    y.round() as i32,
                    w.round() as i32,
                    h.round() as i32,
                    flags,
                )
            };
        }

        /// In front of the others of its kind, without the keyboard.
        pub fn show(&self) {
            // SAFETY: no pointers.
            unsafe {
                ShowWindow(self.0, SW_SHOWNOACTIVATE);
                SetWindowPos(self.0, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }

        /// Nothing to do: while the button is down the pressed window has the pointer, and `below` starts under the dragged one. The styles
        /// for it (`WS_EX_LAYERED`, `WS_EX_TRANSPARENT`) could keep GPUI's picture from showing.
        pub fn let_pointer_through(&self) {}

        /// The window below the pointer and below this one, also another program's. 0: none. `None`: not known.
        pub fn below(&self, at: P) -> Option<isize> {
            let mut next = self.0;
            // The order can change while we walk; a desktop has far fewer windows.
            for _ in 0..5_000 {
                // SAFETY: no pointers; a window that is gone ends the walk.
                next = unsafe { GetWindow(next, GW_HWNDNEXT) };
                if next.is_null() {
                    return Some(0);
                }
                if can_be_hit(next) && Self(next).frame().holds(at) {
                    return Some(next as isize);
                }
            }
            None
        }

        pub fn number(&self) -> isize {
            self.0 as isize
        }

        /// Whether the keyboard is with this window.
        pub fn has_keyboard(&self) -> bool {
            // SAFETY: no pointers.
            unsafe { GetFocus() == self.0 }
        }
    }
}
