//! What the system does with a window of tools: it stands above the main window, goes with it when that is minimised, and has no button in the
//! task bar. A window with a document is like every other.
//!
//! - **Windows:** the main window owns it ([owned windows](https://learn.microsoft.com/windows/win32/winmsg/window-features#owned-windows)). GPUI
//!   asks for a button for every window; that style has to go before the window is shown.
//! - **macOS:** it is ordered above the main window when that becomes the active one, and hidden while that is in the Dock. A child window would
//!   also move along with its parent.
//! - **Linux:** GPUI tells the desktop to which window it belongs, and the desktop decides.

use gpui::{AnyWindowHandle, App, Window, WindowKind, WindowOptions};

/// How a window of tools opens.
pub(super) fn options(options: WindowOptions) -> WindowOptions {
    WindowOptions {
        kind: if cfg!(target_os = "linux") {
            WindowKind::Floating
        } else {
            options.kind
        },
        show: !cfg!(windows),
        ..options
    }
}

/// The window has just opened with these [`options`].
#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "the window is alive, because GPUI has it borrowed, and belongs to this thread"
)]
pub(super) fn opened(main: AnyWindowHandle, window: &Window, cx: &mut App) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GWL_EXSTYLE, GetWindowLongPtrW, SetWindowLongPtrW, WS_EX_APPWINDOW};
    let Some(own) = crate::windows::hwnd(window) else { return };
    crate::dialogs::keep_above(main, window, cx);
    unsafe { SetWindowLongPtrW(own, GWL_EXSTYLE, GetWindowLongPtrW(own, GWL_EXSTYLE) & !(WS_EX_APPWINDOW as isize)) };
    // This shows it.
    window.activate_window();
}

#[cfg(not(windows))]
pub(super) fn opened(_: AnyWindowHandle, _: &Window, _: &mut App) {}

/// The main window became the active one, or is shown or hidden now. Its windows of tools follow.
#[cfg(target_os = "macos")]
pub(super) fn follow(main: &Window, tools: &[AnyWindowHandle], cx: &mut App) {
    use objc2_app_kit::{NSWindowOrderingMode, NSWindowStyleMask};
    let Some(main) = crate::windows::ns_window(main) else { return };
    let tools = tools.iter().filter_map(|tool| {
        // conformance: dropped-error — one that closed just now follows nobody
        tool.update(cx, |_, window, _| crate::windows::ns_window(window)).ok().flatten()
    });
    let mut tools: Vec<_> = tools
        .filter(|tool| !tool.isMiniaturized() && !tool.styleMask().contains(NSWindowStyleMask::FullScreen))
        .collect();
    if main.isMiniaturized() {
        return tools.iter().for_each(|tool| tool.orderOut(None));
    }
    // From the front to the back: each goes directly above the main window, below the one before it.
    tools.sort_by_key(|tool| tool.orderedIndex());
    // One on another desktop stays there.
    for tool in tools.iter().filter(|tool| tool.isOnActiveSpace()) {
        tool.orderWindow_relativeTo(NSWindowOrderingMode::Above, main.windowNumber());
    }
}

/// The system does it.
#[cfg(not(target_os = "macos"))]
pub(super) fn follow(_: &Window, _: &[AnyWindowHandle], _: &mut App) {}
