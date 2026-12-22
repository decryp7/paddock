//! Between Paddock's placement (one desktop) and GPUI's (a display and a place on it, logical px).
//!
//! GPUI answers window bounds relative to the window's display and does not say where a display lies on the desktop or its
//! scale, so each placement here works on one display, in logical px (scale 1).

use gpui::{
    AnyWindowHandle, App, Bounds, DisplayId, Entity, Pixels, PlatformDisplay, Render, Task, Window, WindowBounds, WindowOptions, point, px,
    size,
};
use paddock_dialogs::placement::{Monitor, Rect};
use std::rc::Rc;

/// A display and its usable area.
#[derive(Debug, Clone, Copy)]
pub struct Screen {
    pub id: DisplayId,
    pub monitor: Monitor,
}

pub fn rect(b: Bounds<Pixels>) -> Rect {
    Rect {
        x: b.origin.x.into(),
        y: b.origin.y.into(),
        width: b.size.width.into(),
        height: b.size.height.into(),
    }
}

pub fn window_bounds(x: f64, y: f64, width: f64, height: f64) -> WindowBounds {
    let p = |v: f64| px(v as f32);
    WindowBounds::Windowed(Bounds::new(point(p(x), p(y)), size(p(width), p(height))))
}

fn of(display: &Rc<dyn PlatformDisplay>) -> Screen {
    Screen {
        id: display.id(),
        monitor: Monitor {
            work: rect(display.visible_bounds()),
            scale: 1.0,
        },
    }
}

/// The display a window is on.
pub fn of_window(window: &Window, cx: &App) -> Option<Screen> {
    window.display(cx).as_ref().map(of)
}

/// The display saved under `uuid`, or the primary one when it is gone.
pub fn saved(uuid: Option<&str>, cx: &App) -> Option<Screen> {
    let known = uuid.and_then(|u| cx.displays().into_iter().find(|d| d.uuid().is_ok_and(|d| d.to_string() == u)));
    known.or_else(|| cx.primary_display()).as_ref().map(of)
}

/// What to save to find the window's display again.
pub fn uuid(window: &Window, cx: &App) -> Option<String> {
    Some(window.display(cx)?.uuid().ok()?.to_string())
}

/// Opens each of our windows, without the system's open and close animation.
///
/// AppKit runs that animation on a thread of the pool GPUI's timers use. While the screen is off or locked it does not end, so
/// each window opened and closed keeps one thread; after about 64 no timer runs any more and the app stands still.
pub fn open_window<V: Render>(
    options: WindowOptions,
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
) -> Task<gpui::Result<(AnyWindowHandle, Entity<V>)>> {
    gpui_kit::open_window(options, cx, move |window, cx| {
        #[cfg(target_os = "macos")]
        if std::env::var_os("TRIAL_ANIMATE").is_none()
            && let Some(native) = crate::dialogs::ns_window(window)
        {
            native.setAnimationBehavior(objc2_app_kit::NSWindowAnimationBehavior::None);
        }
        build(window, cx)
    })
}
