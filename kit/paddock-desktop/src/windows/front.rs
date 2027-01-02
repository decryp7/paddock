//! How a window comes to the front when a person asked for it.
//!
//! Since macOS 14 a program can only ask to become the active one ("calling this method doesn't guarantee app activation",
//! <https://developer.apple.com/documentation/appkit/nsapplication/activate()>). A window of a program that isn't active stays behind the window
//! in which the person works, also one that has just opened. So the window is put in front of the others by itself as well
//! (`orderFrontRegardless`), also when the system refuses; the keyboard may stay where it was. Whether it is seen then on another desktop, or
//! beside a program in full screen, is not known.
//!
//! Only a person's wish does that. Every other window that opens leaves the person alone.

use gpui::{AnyWindowHandle, App, Global, Window};
use std::time::Duration;

/// How a person asked for a window, or why it has to be seen at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By {
    /// The menu of the tray icon.
    Menu,
    /// A click on the tray icon.
    Icon,
    /// A button in the small window at the tray icon.
    Popover,
    /// The program's icon in the Dock.
    Dock,
    /// A notification of the system.
    Notification,
    /// The program was started once more, perhaps with files.
    SecondStart,
    /// The system gave the running program a link or a file to open.
    Link,
    /// Nobody clicked, but the person has to see it now: a warning that the computer is about to shut down.
    Warning,
}

/// One step towards the front, for a test: a system in memory has no front.
#[cfg(any(test, feature = "test-support"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// The system was asked to make the program the active one.
    Asked(By),
    /// A window was put in front of those of other programs.
    Ahead(By),
}

#[derive(Default)]
struct Front {
    /// Who asked for what is done in this step.
    by: Option<By>,
    #[cfg(any(test, feature = "test-support"))]
    steps: Vec<Step>,
}

impl Global for Front {}

/// Does `step` because a person asked for it. The windows that it shows come to the front, whichever program is the active one.
///
/// This holds only until `step` comes back. What it leaves for later, such as a task, has to say it again, with what [`asked`] said before. The
/// end of the program does that by itself: its questions come to the front when a person asked for the end.
///
/// `by` may be `None`: nobody asked.
pub fn for_a_person<R>(by: impl Into<Option<By>>, cx: &mut App, step: impl FnOnce(&mut App) -> R) -> R {
    let before = std::mem::replace(&mut cx.default_global::<Front>().by, by.into());
    let done = step(cx);
    cx.default_global::<Front>().by = before;
    done
}

/// Who asked for what is done in this step. `None`: the program does it by itself, or for somebody who works in it.
pub fn asked(cx: &App) -> Option<By> {
    cx.try_global::<Front>()?.by
}

/// The steps since the last call.
#[cfg(any(test, feature = "test-support"))]
pub fn steps(cx: &mut App) -> Vec<Step> {
    std::mem::take(&mut cx.default_global::<Front>().steps)
}

/// Asks the system to make this program the active one.
#[expect(clippy::disallowed_methods, reason = "this is the one place that asks for it")]
pub(super) fn activate(by: Option<By>, cx: &mut App) {
    log::info!(
        "a window is asked to the front by {}; the program is active: {}",
        way(by),
        known(is_active(cx))
    );
    #[cfg(any(test, feature = "test-support"))]
    if let Some(by) = by {
        cx.default_global::<Front>().steps.push(Step::Asked(by));
    }
    cx.activate(true);
}

/// Puts an open window in front of those of other programs when a person asked for it, and writes a moment later what came of it.
pub(super) fn ahead(by: Option<By>, window: AnyWindowHandle, cx: &mut App) {
    cx.defer(move |cx| {
        cx.spawn(async move |cx| {
            // In a later step, as GPUI gives the window the keyboard in one of its own: that call puts it behind a program that stayed active.
            if let Some(by) = by {
                // The only failure is that the window closed since.
                gpui::if_there(window.update(cx, |_, window, cx| order(by, window, cx)));
            }
            // clock: matter — the system answers the question later and doesn't say when; only the log reads this
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let now = window.update(cx, |_, window, cx| {
                let (active, seen, keys) = (known(is_active(cx)), window.is_visible(), window.is_window_active());
                format!("the program is active: {active}, the system draws the window: {seen}, it has the keyboard: {keys}")
            });
            // It fails only when the window or the program has gone since.
            let now = now.unwrap_or_else(|_| "the window is closed".into());
            log::info!("1 second after {} asked for a window: {now}", way(by));
        })
        .detach();
    });
}

fn way(by: Option<By>) -> String {
    by.map_or_else(|| "the program itself".into(), |by| format!("{by:?}"))
}

fn known(active: Option<bool>) -> String {
    active.map_or_else(|| "not known".into(), |active| active.to_string())
}

/// Whether the person works in this program now. `None`: not known.
#[cfg(target_os = "macos")]
fn is_active(_: &App) -> Option<bool> {
    // The small window at the icon has the keyboard without that, so GPUI's `active_window` doesn't say it.
    objc2::MainThreadMarker::new().map(|main| objc2_app_kit::NSApplication::sharedApplication(main).isActive())
}

/// Whether the person works in this program now.
#[cfg(not(target_os = "macos"))]
fn is_active(cx: &App) -> Option<bool> {
    Some(cx.active_window().is_some())
}

/// Puts the window in front of those of other programs.
fn order(by: By, window: &Window, cx: &mut App) {
    note(by, cx);
    order_natively(window);
}

#[cfg(any(test, feature = "test-support"))]
fn note(by: By, cx: &mut App) {
    cx.default_global::<Front>().steps.push(Step::Ahead(by));
}

#[cfg(not(any(test, feature = "test-support")))]
fn note(_: By, _: &mut App) {}

/// Windows and the desktops on Linux decide that when GPUI shows or activates the window.
#[cfg(not(target_os = "macos"))]
fn order_natively(_: &Window) {}

#[cfg(target_os = "macos")]
fn order_natively(window: &Window) {
    let (Some(window), Some(main)) = (super::ns_window(window), objc2::MainThreadMarker::new()) else {
        return;
    };
    let app = objc2_app_kit::NSApplication::sharedApplication(main);
    if app.isHidden() {
        app.unhideWithoutActivation();
    }
    if window.isMiniaturized() {
        window.deminiaturize(None);
    }
    window.orderFrontRegardless();
}
