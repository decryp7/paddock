//! The pointer and the windows on the whole desktop. GPUI 0.3.0 knows both only from inside a window, and it can't move one.
//!
//! Places count as the system counts them: in points on macOS and in pixels on Windows, from the corner of the first display. On Linux nobody
//! answers: Wayland tells no program where its windows are, and for X11 we wait for GPUI's own `set_bounds`.
//!
//! The system tells GPUI at once of a window that moves, comes or goes. So [`OnDesktop::move_to`], [`cover`](OnDesktop::cover),
//! [`show`](OnDesktop::show) and [`goes_along_with`](OnDesktop::goes_along_with) are called only while nobody has the [`App`].

use gpui::{App, Global, Point, Window};
use paddock_dialogs::placement::Rect;
use std::rc::Rc;

/// What is asked about the whole desktop.
pub trait Desktop {
    /// Where the pointer is. `None`: not known.
    fn pointer(&self) -> Option<Point<f64>>;
    /// Whether the left button is down.
    fn is_held(&self) -> bool;
    /// The system's window behind this one. `None`: it can't be moved from here.
    fn window(&self, window: &Window) -> Option<Rc<dyn OnDesktop>>;
    /// Whether some of this place is on a display that is there.
    fn shows(&self, place: Rect) -> bool;
}

/// A window of ours as the system sees it.
pub trait OnDesktop {
    /// Another window never has the same, also none of another program.
    fn number(&self) -> isize;
    /// Where its content is, without what the system draws around it. `None`: the window is gone.
    fn content(&self) -> Option<Rect>;
    /// So much is one of GPUI's pixels here. It can change when the window comes to another display.
    fn scale(&self) -> f64;
    /// Puts the corner of its content there.
    fn move_to(&self, corner: Point<f64>);
    /// Puts its content there.
    fn cover(&self, place: Rect);
    /// Shows it in front of the others of its kind, without the keyboard.
    fn show(&self);
    /// From now on it stands above the window with this number, is minimised with it and has no button in the task bar. `None`: it is like every
    /// other window again. After an error it is as before, and can be asked for again.
    fn goes_along_with(&self, main: Option<isize>) -> std::io::Result<()>;
    /// Whatever is below gets the pointer.
    fn lets_pointer_through(&self);
    /// The number of the window at this place, below this one in the order of all windows. 0: there is none. `None`: not known.
    fn below(&self, at: Point<f64>) -> Option<isize>;
}

struct On(Rc<dyn Desktop>);

impl Global for On {}

/// The one that a test pretends, else the system's.
pub(super) fn desktop(cx: &App) -> Rc<dyn Desktop> {
    cx.try_global::<On>()
        .map_or_else(|| Rc::new(system::System) as _, |on| on.0.clone())
}

/// From now on this is the desktop.
#[cfg(feature = "test-support")]
pub fn pretend_desktop(desktop: Rc<dyn Desktop>, cx: &mut App) {
    cx.set_global(On(desktop));
}

/// Whether the pointer is in it.
pub(super) fn holds(place: Rect, at: Point<f64>) -> bool {
    (place.x..place.x + place.width).contains(&at.x) && (place.y..place.y + place.height).contains(&at.y)
}

/// The place of the content when the corner of it goes there.
#[cfg(any(target_os = "macos", windows))]
fn moved(frame: Rect, content: Rect, corner: Point<f64>) -> Point<f64> {
    gpui::point(corner.x + frame.x - content.x, corner.y + frame.y - content.y)
}

#[cfg(target_os = "macos")]
mod system {
    use super::{Desktop, OnDesktop, Point, Rc, Rect, Window, moved};
    use gpui::point;
    use objc2::MainThreadMarker;
    use objc2::rc::Retained;
    use objc2_app_kit::{NSEvent, NSScreen, NSWindow};
    use objc2_foundation::{NSPoint, NSRect, NSSize};

    pub(super) struct System;

    struct Native(Retained<NSWindow>, MainThreadMarker);

    /// The height of the display from which all places count. AppKit counts them from its lower corner, upwards.
    fn first_height(main: MainThreadMarker) -> Option<f64> {
        Some(NSScreen::screens(main).firstObject()?.frame().size.height)
    }

    fn turned(rect: NSRect, first: f64) -> Rect {
        Rect {
            x: rect.origin.x,
            y: first - rect.origin.y - rect.size.height,
            width: rect.size.width,
            height: rect.size.height,
        }
    }

    impl Desktop for System {
        fn pointer(&self) -> Option<Point<f64>> {
            let at = NSEvent::mouseLocation();
            Some(point(at.x, first_height(MainThreadMarker::new()?)? - at.y))
        }

        fn is_held(&self) -> bool {
            NSEvent::pressedMouseButtons() & 1 != 0
        }

        fn window(&self, window: &Window) -> Option<Rc<dyn OnDesktop>> {
            Some(Rc::new(Native(crate::windows::ns_window(window)?, MainThreadMarker::new()?)))
        }

        fn shows(&self, place: Rect) -> bool {
            let Some(main) = MainThreadMarker::new() else { return false };
            let Some(first) = first_height(main) else { return false };
            NSScreen::screens(main).iter().any(|screen| {
                let display = turned(screen.frame(), first);
                place.x < display.x + display.width
                    && display.x < place.x + place.width
                    && place.y < display.y + display.height
                    && display.y < place.y + place.height
            })
        }
    }

    impl Native {
        fn frame(&self) -> Option<Rect> {
            Some(turned(self.0.frame(), first_height(self.1)?))
        }
    }

    impl OnDesktop for Native {
        fn number(&self) -> isize {
            self.0.windowNumber()
        }

        fn content(&self) -> Option<Rect> {
            Some(turned(self.0.contentRectForFrameRect(self.0.frame()), first_height(self.1)?))
        }

        fn scale(&self) -> f64 {
            1.0
        }

        fn move_to(&self, corner: Point<f64>) {
            let (Some(frame), Some(content), Some(first)) = (self.frame(), self.content(), first_height(self.1)) else {
                return log::warn!("a window isn't moved, because the displays aren't known");
            };
            let at = moved(frame, content, corner);
            self.0.setFrameOrigin(NSPoint::new(at.x, first - at.y - frame.height));
        }

        fn cover(&self, place: Rect) {
            let Some(first) = first_height(self.1) else {
                return log::warn!("a window isn't moved, because the displays aren't known");
            };
            let content = NSRect::new(
                NSPoint::new(place.x, first - place.y - place.height),
                NSSize::new(place.width, place.height),
            );
            self.0.setFrame_display(self.0.frameRectForContentRect(content), false);
        }

        fn show(&self) {
            self.0.orderFrontRegardless();
        }

        /// Nothing to do: `desk::follow` asks which windows hold only tools each time the main one comes to the front.
        fn goes_along_with(&self, _: Option<isize>) -> std::io::Result<()> {
            Ok(())
        }

        fn lets_pointer_through(&self) {
            self.0.setIgnoresMouseEvents(true);
        }

        fn below(&self, at: Point<f64>) -> Option<isize> {
            let at = NSPoint::new(at.x, first_height(self.1)? - at.y);
            Some(NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(at, self.number(), self.1))
        }
    }
}

#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "calls to the system: each gets a handle, for which a window that is gone is a plain failure, and places of this function"
)]
mod system {
    use super::{Desktop, OnDesktop, Point, Rc, Rect, Window, holds, moved};
    use gpui::point;
    use std::io::Error;
    use windows_sys::Win32::Foundation::{HWND, POINT, RECT, SetLastError};
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    use windows_sys::Win32::Graphics::Gdi::{ClientToScreen, MONITOR_DEFAULTTONULL, MonitorFromRect};
    use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GW_HWNDNEXT, GWL_EXSTYLE, GWLP_HWNDPARENT, GetClientRect, GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetWindow,
        GetWindowLongW, GetWindowRect, HWND_TOP, IsIconic, IsWindowVisible, SM_SWAPBUTTON, SW_HIDE, SW_SHOW, SW_SHOWNA, SW_SHOWNOACTIVATE,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowLongW, SetWindowPos, ShowWindow, WS_EX_APPWINDOW,
        WS_EX_TRANSPARENT,
    };

    /// A desktop has far fewer windows. Their order can change while we walk along it.
    const MOST_WINDOWS: usize = 5_000;

    pub(super) struct System;

    struct Native(HWND);

    fn rect(at: RECT) -> Rect {
        let (x, y) = (f64::from(at.left), f64::from(at.top));
        Rect {
            x,
            y,
            width: f64::from(at.right) - x,
            height: f64::from(at.bottom) - y,
        }
    }

    fn frame(window: HWND) -> Option<Rect> {
        let mut at = RECT::default();
        (unsafe { GetWindowRect(window, &raw mut at) } != 0).then(|| rect(at))
    }

    /// What one of the calls for a window's data answers. They say 0 for "nothing was there" and for a failure, and only the last error, cleared
    /// before, tells the two apart (<https://learn.microsoft.com/windows/win32/api/winuser/nf-winuser-setwindowlongptrw#return-value>).
    fn answered(call: impl FnOnce() -> isize) -> Result<isize, Error> {
        unsafe { SetLastError(0) };
        let answer = call();
        let error = Error::last_os_error();
        if answer == 0 && error.raw_os_error() != Some(0) {
            Err(error)
        } else {
            Ok(answer)
        }
    }

    /// Whether a person can point at the window. Suspended apps have windows that are "visible" and not shown (cloaked), and what other programs
    /// lay over everything lets the pointer through.
    fn can_be_hit(window: HWND) -> bool {
        let mut cloaked = 0_u32;
        unsafe {
            // A window without this attribute isn't cloaked.
            let _ = DwmGetWindowAttribute(window, DWMWA_CLOAKED as u32, (&raw mut cloaked).cast(), size_of::<u32>() as u32);
            let lets_through = GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT != 0;
            IsWindowVisible(window) != 0 && IsIconic(window) == 0 && cloaked == 0 && !lets_through
        }
    }

    impl Desktop for System {
        fn pointer(&self) -> Option<Point<f64>> {
            let mut at = POINT::default();
            (unsafe { GetCursorPos(&raw mut at) } != 0).then(|| point(f64::from(at.x), f64::from(at.y)))
        }

        fn is_held(&self) -> bool {
            // The system names the button itself, also when the person swapped the two.
            unsafe {
                let is_swapped = GetSystemMetrics(SM_SWAPBUTTON) != 0;
                GetAsyncKeyState(i32::from(if is_swapped { VK_RBUTTON } else { VK_LBUTTON })) < 0
            }
        }

        fn window(&self, window: &Window) -> Option<Rc<dyn OnDesktop>> {
            Some(Rc::new(Native(crate::windows::hwnd(window)?)))
        }

        fn shows(&self, place: Rect) -> bool {
            let place = RECT {
                left: place.x as i32,
                top: place.y as i32,
                right: (place.x + place.width) as i32,
                bottom: (place.y + place.height) as i32,
            };
            !unsafe { MonitorFromRect(&raw const place, MONITOR_DEFAULTTONULL) }.is_null()
        }
    }

    impl Native {
        /// Puts the whole window there. Without `size` it keeps its own.
        fn place(&self, at: Point<f64>, size: Option<(f64, f64)>) {
            let keeps = if size.is_none() { SWP_NOSIZE } else { 0 };
            let (width, height) = size.unwrap_or_default();
            let (x, y, width, height) = (
                at.x.round() as i32,
                at.y.round() as i32,
                width.round() as i32,
                height.round() as i32,
            );
            let flags = keeps | SWP_NOZORDER | SWP_NOACTIVATE;
            if unsafe { SetWindowPos(self.0, HWND_TOP, x, y, width, height, flags) } == 0 {
                log::warn!("a window could not be moved: {}", Error::last_os_error());
            }
        }
    }

    impl OnDesktop for Native {
        fn number(&self) -> isize {
            self.0 as isize
        }

        fn content(&self) -> Option<Rect> {
            let (mut size, mut corner) = (RECT::default(), POINT::default());
            let is_known = unsafe { GetClientRect(self.0, &raw mut size) != 0 && ClientToScreen(self.0, &raw mut corner) != 0 };
            is_known.then(|| Rect {
                x: f64::from(corner.x),
                y: f64::from(corner.y),
                width: f64::from(size.right),
                height: f64::from(size.bottom),
            })
        }

        fn scale(&self) -> f64 {
            match unsafe { GetDpiForWindow(self.0) } {
                // The window is gone.
                0 => 1.0,
                dpi => f64::from(dpi) / 96.0,
            }
        }

        fn move_to(&self, corner: Point<f64>) {
            if let (Some(frame), Some(content)) = (frame(self.0), self.content()) {
                self.place(moved(frame, content, corner), None);
            }
        }

        fn cover(&self, place: Rect) {
            if let (Some(frame), Some(content)) = (frame(self.0), self.content()) {
                let size = (
                    place.width + frame.width - content.width,
                    place.height + frame.height - content.height,
                );
                self.place(moved(frame, content, point(place.x, place.y)), Some(size));
            }
        }

        fn show(&self) {
            unsafe {
                // It says whether the window was shown before.
                ShowWindow(self.0, SW_SHOWNOACTIVATE);
                if SetWindowPos(self.0, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) == 0 {
                    log::warn!("a window could not be brought to the front: {}", Error::last_os_error());
                }
            }
        }

        /// The main window [owns](https://learn.microsoft.com/windows/win32/winmsg/window-features#owned-windows) it. The task bar looks at the
        /// style only when a window is shown, so one that is seen is hidden for it
        /// ([managing taskbar buttons](https://learn.microsoft.com/windows/win32/shell/taskbar#managing-taskbar-buttons)). One that leaves its
        /// owner can be hidden because that is minimised; nobody else would show it again.
        fn goes_along_with(&self, main: Option<isize>) -> std::io::Result<()> {
            unsafe {
                let style = answered(|| GetWindowLongW(self.0, GWL_EXSTYLE) as isize)? as u32;
                let style = if main.is_some() {
                    style & !WS_EX_APPWINDOW
                } else {
                    style | WS_EX_APPWINDOW
                };
                let before = answered(|| SetWindowLongPtrW(self.0, GWLP_HWNDPARENT, main.unwrap_or_default()))?;
                let (is_seen, is_in_front) = (IsWindowVisible(self.0) != 0, GetForegroundWindow() == self.0);
                // `ShowWindow` says what was there before.
                if is_seen {
                    ShowWindow(self.0, SW_HIDE);
                }
                let is_done = answered(|| SetWindowLongW(self.0, GWL_EXSTYLE, style as i32) as isize);
                if is_done.is_err() {
                    // The caller hears of the first error. A second one here has the same cause.
                    SetWindowLongPtrW(self.0, GWLP_HWNDPARENT, before);
                }
                if is_seen || main.is_none() {
                    ShowWindow(self.0, if is_in_front { SW_SHOW } else { SW_SHOWNA });
                }
                is_done.map(drop)
            }
        }

        /// Nothing to do: while the button is down the pressed window has the pointer, and `below` starts under the one that is dragged. The
        /// styles for it (`WS_EX_LAYERED`, `WS_EX_TRANSPARENT`) could keep GPUI's picture from showing.
        fn lets_pointer_through(&self) {}

        fn below(&self, at: Point<f64>) -> Option<isize> {
            let mut next = self.0;
            for _ in 0..MOST_WINDOWS {
                next = unsafe { GetWindow(next, GW_HWNDNEXT) };
                if next.is_null() {
                    return Some(0);
                }
                if can_be_hit(next) && frame(next).is_some_and(|place| holds(place, at)) {
                    return Some(next as isize);
                }
            }
            None
        }
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod system {
    use super::{Desktop, OnDesktop, Point, Rc, Rect, Window};

    pub(super) struct System;

    impl Desktop for System {
        fn pointer(&self) -> Option<Point<f64>> {
            None
        }

        fn is_held(&self) -> bool {
            false
        }

        fn window(&self, _: &Window) -> Option<Rc<dyn OnDesktop>> {
            None
        }

        fn shows(&self, _: Rect) -> bool {
            false
        }
    }
}
