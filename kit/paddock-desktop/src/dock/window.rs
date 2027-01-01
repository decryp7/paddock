//! A panel in a window of its own.

use super::panel::DockPanel;
use super::{Away, Dock, Place, away_button};
use crate::frame::{Frame, window_options};
use crate::{screens, windows};
use gpui::component::IconName;
use gpui::{
    AnyWindowHandle, App, AppContext, Context, Entity, IntoElement, ParentElement, Render, SharedString, Subscription, Task, WeakEntity,
    Window,
};
use gpui::{WindowBounds, WindowOptions, px, size};
use paddock_dialogs::placement::{Monitor, Rect, TITLE_BAR};
use paddock_panels::place::{MIN_SIZE, place};
use paddock_window::bounds::SavedBounds;

/// The place of a window that isn't maximised, to open it there again.
fn bounds_of(window: &Window) -> Option<SavedBounds> {
    let at = screens::rect(window.window_bounds().get_bounds());
    SavedBounds {
        x: at.x,
        y: at.y,
        width: at.width,
        height: at.height,
        scale: 1.0,
        maximized: false,
        fullscreen: false,
    }
    .sanitized()
}

/// Where the window opens: where it was, or beside the main one. Paddock's `place` adds the system's title bar to a height; ours is inside.
fn place_out(bounds: Option<SavedBounds>, host: Rect, monitors: &[Monitor]) -> WindowBounds {
    let remembered = bounds.map(|b| SavedBounds {
        height: b.height - TITLE_BAR,
        ..b
    });
    let at = place(None, remembered, Some(host), monitors).placement;
    screens::window_bounds(Rect {
        x: at.x,
        y: at.y,
        width: at.width,
        height: at.height + TITLE_BAR,
    })
}

/// Opens the window of a panel that is away at `bounds`. The dock hears when it is there, and docks the panel when it closes.
pub(super) fn open(panel: &Entity<DockPanel>, bounds: Option<SavedBounds>, display: Option<&str>, window: &Window, cx: &mut Context<Dock>) {
    // A place on a display that is gone means nothing.
    let same = display.and_then(|d| match screens::saved(d, cx) {
        Some(screens::Saved::Same(screen)) => Some(screen),
        _ => None,
    });
    let bounds = bounds.filter(|_| same.is_some());
    let screen = same.or_else(|| screens::of_window(window, cx));
    let monitors: Vec<_> = screen.iter().map(|s| s.monitor).collect();
    let options = WindowOptions {
        window_bounds: Some(place_out(bounds, screens::rect(window.bounds()), &monitors)),
        display_id: screen.map(|s| s.id),
        window_min_size: Some(size(px(MIN_SIZE.0 as f32), px((MIN_SIZE.1 + TITLE_BAR) as f32))),
        ..window_options()
    };
    let (dock, panel) = (cx.entity().downgrade(), panel.clone());
    let (home, id, host) = (dock.clone(), panel.read(cx).id.clone(), window.window_handle());
    // Later: the dock is being changed, and the new window asks it.
    cx.defer(move |cx| {
        let opening = windows::open(options, cx, move |window, cx| {
            let handle = window.window_handle();
            window.set_window_title(&panel.read(cx).name(cx));
            // conformance: dropped-error — without its dock nobody wants the window, and it closes
            let wanted = dock.update(cx, |dock, _| dock.has_window(&panel, handle)).unwrap_or(false);
            if !wanted {
                windows::close_window(handle, cx);
            }
            window.focus(&gpui::Focusable::focus_handle(panel.read(cx), cx), cx);
            cx.new(|cx| PopOut::new(dock, panel, window, cx))
        });
        cx.spawn(async move |cx| {
            if let Err(e) = opening.await {
                log::error!("a panel got no window of its own and goes back into the dock: {e}");
                // Without the window of the dock there is nothing to go back to.
                gpui::if_there(host.update(cx, |_, window, cx| super::go(&home, &id, Place::Docked, window, cx)));
            }
        })
        .detach();
    });
}

struct PopOut {
    dock: WeakEntity<Dock>,
    panel: Entity<DockPanel>,
    /// The one that the system shows.
    title: SharedString,
    _moved: Subscription,
    _changed: Subscription,
}

impl PopOut {
    fn new(dock: WeakEntity<Dock>, panel: Entity<DockPanel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        note(&dock, &panel, window, cx);
        let handle = window.window_handle();
        // Its button closes the panel too, and that closes the window. The dock speaks for all its panels when the program ends.
        let (home, id) = (dock.clone(), panel.read(cx).id.clone());
        windows::ask_before_close(window, windows::Whose::PopOut, cx, move |_, window, cx| {
            if gpui::red(10) {
                return None;
            }
            home.upgrade()?;
            super::go(&home, &id, Place::Closed, window, cx);
            Some(Task::ready(false))
        });
        // The system can take the window without a question. The panel goes back into the dock then.
        cx.on_release(move |this, cx| closed(&this.dock, &this.panel, handle, cx)).detach();
        Self {
            _moved: cx.observe_window_bounds(window, |this, window, cx| note(&this.dock, &this.panel, window, cx)),
            _changed: cx.observe_in(&panel, window, |this, panel, window, cx| {
                let title = panel.read(cx).name(cx);
                if this.title != title {
                    window.set_window_title(&title);
                    this.title = title;
                }
            }),
            title: panel.read(cx).name(cx),
            dock,
            panel,
        }
    }
}

/// Notes where the window is.
fn note(dock: &WeakEntity<Dock>, panel: &Entity<DockPanel>, window: &Window, cx: &mut App) {
    let place = Away::PoppedOut {
        bounds: bounds_of(window),
        display: screens::uuid(window, cx),
    };
    // Without a dock nothing remembers it.
    gpui::if_there(dock.update(cx, |dock, cx| dock.moved(panel, place, cx)));
}

/// Docks the panel, unless it left the window before that closed, or the dock is gone.
fn closed(dock: &WeakEntity<Dock>, panel: &Entity<DockPanel>, window: AnyWindowHandle, cx: &mut App) {
    let (dock, panel) = (dock.clone(), panel.clone());
    cx.defer(move |cx| {
        let Some(open) = dock.upgrade() else { return };
        let Some(host) = open.update(cx, |dock, _| dock.lost_window(&panel, window)) else {
            return;
        };
        let id = panel.read(cx).id.clone();
        // A dock without its window goes too.
        gpui::if_there(host.update(cx, |_, window, cx| super::go(&dock, &id, Place::Docked, window, cx)));
    });
}

impl Render for PopOut {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = self.panel.read(cx);
        Frame::new(panel.name(cx))
            .title_end(away_button(&self.dock, &panel.id, Place::Docked, IconName::PanelLeft, false))
            .child(self.panel.clone())
    }
}
