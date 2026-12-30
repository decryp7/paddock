//! Between the places of Paddock's crates (one desktop) and GPUI's (a display and a place on it).
//!
//! GPUI gives a window's place relative to its display and doesn't say where a display lies on the desktop or what its scale is. So each
//! place here belongs to one display, in logical pixels, with the scale 1.

use gpui::{App, Bounds, DisplayId, Pixels, PlatformDisplay, Window, WindowBounds, point, px, size};
use paddock_dialogs::placement::{Monitor, Rect};
use std::rc::Rc;

/// A display and the part of it that windows may use.
#[derive(Debug, Clone, Copy)]
pub struct Screen {
    /// GPUI's name for it, for `WindowOptions::display_id`.
    pub id: DisplayId,
    /// Its usable part, for the placement functions of `paddock-dialogs` and `paddock-window`.
    pub monitor: Monitor,
}

impl Screen {
    fn new(display: &Rc<dyn PlatformDisplay>) -> Self {
        Self {
            id: display.id(),
            monitor: Monitor {
                work: rect(display.visible_bounds()),
                scale: 1.0,
            },
        }
    }
}

/// GPUI's place as Paddock's.
pub fn rect(bounds: Bounds<Pixels>) -> Rect {
    Rect {
        x: bounds.origin.x.into(),
        y: bounds.origin.y.into(),
        width: bounds.size.width.into(),
        height: bounds.size.height.into(),
    }
}

/// Paddock's place as GPUI's, for `WindowOptions::window_bounds`.
pub fn window_bounds(at: Rect) -> WindowBounds {
    let p = |v: f64| px(v as f32);
    WindowBounds::Windowed(Bounds::new(point(p(at.x), p(at.y)), size(p(at.width), p(at.height))))
}

/// The display a window is on; `None` when the system doesn't say.
pub fn of_window(window: &Window, cx: &App) -> Option<Screen> {
    window.display(cx).as_ref().map(Screen::new)
}

/// What to save to find a window's display again; `None` when the system doesn't say.
pub fn uuid(window: &Window, cx: &App) -> Option<String> {
    Some(window.display(cx)?.uuid().ok()?.to_string())
}

/// The display that was saved, or the main one when that is gone. `None` when the system names no display.
pub fn saved(uuid: Option<&str>, cx: &App) -> Option<Screen> {
    let known = uuid.and_then(|u| cx.displays().into_iter().find(|d| d.uuid().is_ok_and(|d| d.to_string() == u)));
    known.or_else(|| cx.primary_display()).as_ref().map(Screen::new)
}
