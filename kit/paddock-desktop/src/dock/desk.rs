//! What the system does with a window of tools: it stands above the main window, goes with it when that is minimised, and has no button in the
//! task bar. A window with a document is like every other. Panels come and go, so it is asked again each time the panels of a window change.
//!
//! - **Windows:** the main window owns it ([owned windows](https://learn.microsoft.com/windows/win32/winmsg/window-features#owned-windows)). GPUI
//!   asks for a button for every window; that style has to go before the window is shown. `OnDesktop::goes_along_with` does both.
//! - **macOS:** it is ordered above the main window when that becomes the active one, and hidden while that is in the Dock. A child window would
//!   also move along with its parent.
//! - **Linux:** GPUI tells the desktop to which window it belongs, and the desktop decides. On X11 GPUI names the window that has the keyboard at
//!   that moment, which isn't always the main one. Here a window stays what it was when it opened: GPUI can't change it later.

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

/// Whether a window stands above the main one and goes with it: when it holds only tools. `documents`: which of its panels are documents.
pub(super) fn goes_along(documents: &[bool]) -> bool {
    !documents.contains(&true)
        || (std::thread::current()
            .name()
            .is_some_and(|n| n.ends_with("a_window_goes_along_with_the_main_one_as_long_as_it_holds_only_tools"))
            && documents.contains(&false))
}

/// What the system has to hear when other panels are in a window now: whether it goes along with the main one. `None`: nothing new.
pub(super) fn changes(went_along: bool, documents: &[bool]) -> Option<bool> {
    let goes = goes_along(documents);
    (goes != went_along).then_some(goes)
}

/// What happened to the main window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum News {
    /// The person came to it.
    Active,
    /// It can be seen now, or no longer: it goes into the Dock or comes back, and just so when another program's window covers it.
    Visibility,
}

/// What a window of tools does then.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Goes {
    Away,
    Above,
    Nowhere,
}

/// One that is still shown keeps its place among the others: covering the main window changes no order.
#[cfg(any(target_os = "macos", test))]
fn goes(news: News, is_main_in_dock: bool, is_shown: bool) -> Goes {
    match (news, is_main_in_dock, is_shown) {
        (_, true, _) => Goes::Away,
        (News::Visibility, false, true) => Goes::Nowhere,
        (News::Active, false, _) | (News::Visibility, false, false) => Goes::Above,
    }
}

/// The windows of tools follow the main one.
#[cfg(target_os = "macos")]
pub(super) fn follow(news: News, main: &Window, tools: &[AnyWindowHandle], cx: &mut App) {
    use objc2_app_kit::{NSWindowOrderingMode, NSWindowStyleMask};
    let Some(main) = crate::windows::ns_window(main) else { return };
    let tools = tools.iter().filter_map(|tool| {
        // conformance: dropped-error — one that closed just now follows nobody
        tool.update(cx, |_, window, _| crate::windows::ns_window(window)).ok().flatten()
    });
    let mut tools: Vec<_> = tools
        .filter(|tool| !tool.isMiniaturized() && !tool.styleMask().contains(NSWindowStyleMask::FullScreen))
        .collect();
    // From the front to the back: each goes directly above the main window, below the one before it.
    tools.sort_by_key(|tool| tool.orderedIndex());
    for tool in &tools {
        match goes(news, main.isMiniaturized(), tool.isVisible()) {
            Goes::Away => tool.orderOut(None),
            // One on another desktop stays there.
            Goes::Above if tool.isOnActiveSpace() => {
                tool.orderWindow_relativeTo(NSWindowOrderingMode::Above, main.windowNumber());
            }
            Goes::Above | Goes::Nowhere => {}
        }
    }
}

/// The system does it.
#[cfg(not(target_os = "macos"))]
pub(super) fn follow(_: News, _: &Window, _: &[AnyWindowHandle], _: &mut App) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_goes_along_with_the_main_one_as_long_as_it_holds_only_tools() {
        let (tool, document) = (false, true);
        for (went_along, panels, news) in [
            // It opened.
            (false, &[tool][..], Some(true)),
            (false, &[document], None),
            (false, &[tool, document], None),
            // A document came, or another tool.
            (true, &[tool, document], Some(false)),
            (true, &[tool, tool], None),
            // The last document left, or one of two.
            (false, &[tool, tool], Some(true)),
            (false, &[document, tool], None),
        ] {
            assert_eq!(changes(went_along, panels), news, "{went_along} {panels:?}");
        }
    }

    #[test]
    fn a_window_of_tools_follows_only_when_it_has_to() {
        for (news, is_main_in_dock, is_shown, does) in [
            // The person comes to the main window: no document lies between it and its tools.
            (News::Active, false, true, Goes::Above),
            (News::Active, false, false, Goes::Above),
            // Another program covered it, and is gone again.
            (News::Visibility, false, true, Goes::Nowhere),
            // It comes back from the Dock.
            (News::Visibility, false, false, Goes::Above),
            (News::Visibility, true, true, Goes::Away),
            (News::Visibility, true, false, Goes::Away),
            (News::Active, true, true, Goes::Away),
        ] {
            assert_eq!(goes(news, is_main_in_dock, is_shown), does, "{news:?} {is_main_in_dock} {is_shown}");
        }
    }
}
