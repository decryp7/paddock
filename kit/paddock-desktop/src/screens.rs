//! Between the places of Paddock's crates (one desktop) and GPUI's (a display and a place on it).
//!
//! GPUI gives a window's place relative to its display and doesn't say where a display lies on the desktop or what its scale is. So each
//! place here belongs to one display, in logical pixels, with the scale 1.

use gpui::{App, Bounds, DisplayId, Pixels, PlatformDisplay, Window, WindowBounds, point, px, size};
use paddock_dialogs::placement::{Monitor, Rect};
use std::fmt::Display;
use std::rc::Rc;
use std::sync::Once;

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

/// The display with this name; `None` when it is gone.
pub fn of_display(id: DisplayId, cx: &App) -> Option<Screen> {
    cx.displays().iter().find(|d| d.id() == id).map(Screen::new)
}

/// What to save to find a window's display again; `None` when the system doesn't say.
pub fn uuid(window: &Window, cx: &App) -> Option<String> {
    // It is asked at every move of a window, and said once.
    static SAID: Once = Once::new();
    let says = |why: &str| log::warn!("the system names no display, so the window's place is not kept: {why}");
    named(window.display(cx)?.uuid(), &SAID, says)
}

/// The name, or `None` with the reason to `says`, only the first time.
fn named(name: Result<impl Display, impl Display>, said: &Once, says: impl FnOnce(&str)) -> Option<String> {
    let name = name.inspect_err(|e| said.call_once(|| says(&e.to_string())));
    // conformance: dropped-error — `says` heard it; the place on this display is not kept, the one before stays
    name.ok().map(|name| name.to_string())
}

/// Where a window goes that remembers its display.
#[derive(Debug, Clone, Copy)]
pub enum Saved {
    /// The saved display is there, and so a place saved on it holds.
    Same(Screen),
    /// It is gone. This is the main one; a saved place means nothing here.
    Main(Screen),
}

/// Looks for the display that [`uuid`] named. `None` when the system names no display at all.
pub fn saved(uuid: &str, cx: &App) -> Option<Saved> {
    let is_it = |display: &std::rc::Rc<dyn gpui::PlatformDisplay>| match display.uuid() {
        Ok(id) => id.to_string() == uuid,
        Err(why) => {
            log::warn!("a display doesn't say which one it is, so the saved place can't be looked up on it: {why:#}");
            false
        }
    };
    let same = cx.displays().into_iter().find(is_it);
    match same {
        Some(display) => Some(Saved::Same(Screen::new(&display))),
        None => cx.primary_display().map(|d| Saved::Main(Screen::new(&d))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// It is asked at every move of a window. A display in memory always has a name, so the answer is made up.
    #[test]
    fn a_display_without_a_name_is_said_once() {
        let (said, heard) = (Once::new(), RefCell::new(Vec::new()));
        let asks = |name: Result<&str, &str>| named(name, &said, |why| heard.borrow_mut().push(why.to_owned()));
        assert_eq!(asks(Ok("A")), Some("A".into()));
        assert!(heard.borrow().is_empty());
        assert_eq!(asks(Err("no answer")), None);
        assert_eq!(asks(Err("no answer")), None);
        assert_eq!(*heard.borrow(), ["no answer"]);
        assert_eq!(asks(Ok("B")), Some("B".into()));
    }
}
