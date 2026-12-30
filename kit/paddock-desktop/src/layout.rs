//! What a program remembers of its windows: where they were, and how their panels stood. One file keeps it, and each part of it has a name.
//!
//! It is read when a window opens, and written soon after a change and when the program ends.

use crate::app::Program;
use crate::windows::{self, Showing};
use crate::{frame, screens};
use futures::FutureExt;
use futures::future::Shared;
use gpui::{App, AppContext, Entity, Global, Render, Task, Window, WindowBounds, WindowOptions, px, size};
use paddock_dialogs::placement::{Rect, TITLE_BAR};
use paddock_startup::Mode;
use paddock_window::bounds::{Restored, SavedBounds};
use paddock_window::places::place_for;
use paddock_workbench::layout::{FILE_NAME, LayoutStore};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

pub use paddock_window::places::Sizes;

/// Changes come in rows: a window that is dragged, a border that is moved.
const SOON: Duration = Duration::from_millis(300);

/// Reads a part as it is now. `None`: what it read is gone.
type Source = Rc<dyn Fn(&App) -> Option<Value>>;

#[derive(Default)]
struct Layout {
    /// Without a file the parts are remembered until the program ends.
    file: Option<Arc<LayoutStore>>,
    known: BTreeMap<String, Value>,
    sources: BTreeMap<String, Source>,
    soon: Option<Task<()>>,
    last: Option<Shared<Task<()>>>,
}

impl Global for Layout {}

/// Takes the file from the program's folders. A program in safe mode leaves the file alone: what is in it may be the reason for the trouble.
pub fn start(cx: &mut App) {
    let file = Program::get(cx)
        .filter(|p| p.life.mode() != Mode::Safe)
        .map(|p| p.dirs.config().join(FILE_NAME));
    start_with(file, cx);
}

/// As [`start`], with this file, or with none.
pub fn start_with(file: Option<PathBuf>, cx: &mut App) {
    let file = file.map(|path| Arc::new(LayoutStore::open(path)));
    if let Some(problem) = file.as_ref().and_then(|f| f.problem()) {
        log::warn!("the windows don't open as they were: {problem}");
    }
    cx.set_global(Layout {
        file,
        ..Default::default()
    });
    cx.on_app_quit(settled).detach();
}

/// The part with this name.
pub(crate) fn get(name: &str, cx: &App) -> Option<Value> {
    let layout = cx.try_global::<Layout>()?;
    // What changed just now isn't stored yet.
    let now = layout.sources.get(name).and_then(|read| read(cx));
    if let Some(value) = now.or_else(|| layout.known.get(name).cloned()) {
        return Some(value);
    }
    match layout.file.as_ref()?.get(name) {
        Ok(value) => value.map(Value::Object),
        Err(e) => {
            log::error!("{name}: {e}");
            None
        }
    }
}

/// Reads this part with `source` from now on.
pub(crate) fn keep(name: &str, source: Source, cx: &mut App) {
    cx.default_global::<Layout>().sources.insert(name.to_owned(), source);
}

/// A part has changed. All of them are stored soon.
pub(crate) fn changed(cx: &mut App) {
    let soon = cx.spawn(async move |cx| {
        cx.background_executor().timer(SOON).await;
        cx.update(|cx| drop(settled(cx)));
    });
    cx.default_global::<Layout>().soon = Some(soon);
}

/// Stores this value: what it came from is going.
pub(crate) fn store(name: &str, value: Value, cx: &mut App) {
    let source = cx.default_global::<Layout>().sources.get(name).cloned();
    // A new one of this name may be there already.
    if source.is_some_and(|read| read(cx).is_none()) {
        cx.default_global::<Layout>().sources.remove(name);
    }
    drop(write(BTreeMap::from([(name.to_owned(), value)]), cx));
}

/// Stores every part as it is now. The task ends when all is written.
pub(crate) fn settled(cx: &mut App) -> Shared<Task<()>> {
    let sources = cx.default_global::<Layout>().sources.clone();
    let now = sources.into_iter().filter_map(|(name, read)| Some((name, read(cx)?)));
    let now = now.collect();
    write(now, cx)
}

/// One after the other, so that an old value never comes after a new one.
fn write(parts: BTreeMap<String, Value>, cx: &mut App) -> Shared<Task<()>> {
    let layout = cx.default_global::<Layout>();
    let new = |(name, value): &(String, Value)| layout.known.get(name) != Some(value);
    let parts: Vec<_> = parts.into_iter().filter(new).collect();
    layout.known.extend(parts.iter().cloned());
    let (file, before) = (layout.file.clone(), layout.last.clone());
    let last = cx.background_spawn(async move {
        if let Some(before) = before {
            before.await;
        }
        let Some(file) = file else { return };
        // per-item: the store takes one part at a time, and few of them change together
        for (name, value) in parts {
            if let Err(e) = file.set(&name, Some(value)) {
                log::error!("{name}: {e}");
            }
        }
    });
    let last = last.shared();
    cx.default_global::<Layout>().last = Some(last.clone());
    last
}

/// A window's place, on the display that has this name.
#[derive(Serialize, Deserialize)]
struct Placed {
    bounds: SavedBounds,
    display: String,
}

impl Placed {
    fn of(window: &Window, cx: &App) -> Option<Self> {
        let now = window.window_bounds();
        // The place of a window that isn't maximised, also while it is.
        let at = screens::rect(now.get_bounds());
        let bounds = SavedBounds {
            x: at.x,
            y: at.y,
            width: at.width,
            height: at.height,
            scale: 1.0,
            maximized: matches!(now, WindowBounds::Maximized(_)),
            fullscreen: matches!(now, WindowBounds::Fullscreen(_)),
        };
        Some(Self {
            bounds: bounds.sanitized()?,
            display: screens::uuid(window, cx)?,
        })
    }

    /// Where the window opens again. `None` when its display is gone: its place means nothing on another one.
    fn again(self, name: &str, sizes: Sizes, cx: &App) -> Option<(Restored, screens::Screen)> {
        let Some(screens::Saved::Same(screen)) = screens::saved(&self.display, cx) else {
            return None;
        };
        // Paddock's rules add the system's title bar to the height. Ours is inside.
        let saved = SavedBounds {
            height: self.bounds.height - TITLE_BAR,
            ..self.bounds
        };
        let at = place_for(name, Some(saved), None, &[screen.monitor], sizes)?;
        Some((at, screen))
    }
}

/// Shows a window as [`windows::show`] does, with the title bar of [`frame::Frame`], and opens it where it was the last time.
pub fn show_window<V: Render>(
    name: &'static str,
    sizes: Sizes,
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
) -> Showing {
    let key = format!("window:{name}");
    let placed = get(&key, cx).and_then(|value| match Placed::deserialize(value) {
        Ok(placed) => placed.again(name, sizes, cx),
        Err(e) => {
            log::warn!("the place of the window {name} can't be read: {e}");
            None
        }
    });
    let least = Some(size(px(sizes.min.0 as f32), px(sizes.min.1 as f32)));
    let mut options = WindowOptions {
        window_min_size: least,
        ..frame::window_options()
    };
    match placed {
        Some((at, screen)) => {
            let WindowBounds::Windowed(bounds) = screens::window_bounds(Rect {
                x: at.x,
                y: at.y,
                width: at.width,
                height: at.height + TITLE_BAR,
            }) else {
                unreachable!("`screens::window_bounds` gives a window that isn't maximised")
            };
            options.display_id = Some(screen.id);
            options.window_bounds = Some(match (at.fullscreen, at.maximized) {
                (true, _) => WindowBounds::Fullscreen(bounds),
                (_, true) => WindowBounds::Maximized(bounds),
                _ => WindowBounds::Windowed(bounds),
            });
        }
        None => {
            let first = size(px(sizes.default.0 as f32), px(sizes.default.1 as f32));
            options.window_bounds = Some(WindowBounds::centered(None, first, cx));
        }
    }
    windows::show(name, options, cx, move |window, cx| {
        let now = Rc::new(RefCell::new(None));
        let read = now.clone();
        keep(&key, Rc::new(move |_| read.borrow().clone()), cx);
        let view = build(window, cx);
        view.update(cx, |_, cx| {
            cx.observe_window_bounds(window, move |_, window, cx| {
                // When the system doesn't say where it is, the last place stays.
                if let Some(placed) = Placed::of(window, cx) {
                    *now.borrow_mut() = Some(json!(placed));
                    changed(cx);
                }
            })
            .detach();
        });
        view
    })
}
