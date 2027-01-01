//! What a program remembers of its windows: where they were, and how their panels stood. One file keeps it, and each part of it has a name.
//!
//! It is read when a window opens. [`crate::keeping`] says when it is written, and sees to a write that failed.

use crate::app::Program;
use crate::keeping::{self, Kept, Write};
use crate::windows::{self, Showing};
use crate::{frame, screens};
use gpui::text::t;
use gpui::{App, Entity, Global, Render, SharedString, Window, WindowBounds, WindowOptions, px, size};
use paddock_dialogs::placement::{Rect, TITLE_BAR};
use paddock_window::bounds::{Restored, SavedBounds};
use paddock_window::places::place_for;
use paddock_workbench::layout::{FILE_NAME, LayoutStore, valid_key};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};

pub use paddock_window::places::Sizes;

/// The name under which a window or its panels are remembered. One that stands in the program is written as it is: `"main"`. One that is made
/// while the program runs goes through [`Name::new`], as for the second window of a kind: `Name::new(format!("main-{n}"))`.
///
/// Number such windows, and use a number again when its window has closed. A name made from a file or a date is a new one each time, nothing
/// forgets an old one, and the file takes 128 parts.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Name(SharedString);

/// Its longest. With what we put before and behind it, it is still a name that the file takes.
const LONGEST_NAME: usize = 40;

impl Name {
    /// Refuses a name that the file can't hold. It is never changed to fit: then two windows could get one name.
    pub fn new(name: impl Into<String>) -> Result<Self, BadName> {
        let name = name.into();
        // The colon stands between the parts of our own names.
        match valid_key(&name) && name.len() <= LONGEST_NAME && !name.contains(':') {
            true => Ok(Self(name.into())),
            false => Err(BadName(name)),
        }
    }

    /// As [`windows::get`] and the others take it.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A name in the program's own text. A wrong one is a mistake in the program, and stops it at the first start.
impl From<&'static str> for Name {
    fn from(name: &'static str) -> Self {
        Self::new(name).unwrap_or_else(|e| panic!("{e}"))
    }
}

/// A name that isn't one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BadName(String);

impl fmt::Display for BadName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = &self.0;
        write!(
            f,
            "{name:?} can't be the name of a window: use 1 to {LONGEST_NAME} characters of a-z, 0-9, '.', '_' and '-'"
        )
    }
}

impl std::error::Error for BadName {}

/// Reads a part as it is now. `None`: what it read is gone.
type Source = Rc<dyn Fn(&App) -> Option<Value>>;

#[derive(Default)]
struct Layout {
    /// Without a file the parts are remembered until the program ends.
    file: Option<Arc<LayoutStore>>,
    known: BTreeMap<String, Value>,
    sources: BTreeMap<String, Source>,
    /// What isn't in the file yet.
    unsaved: Arc<Mutex<BTreeMap<String, Value>>>,
    kept: Option<Kept>,
}

impl Global for Layout {}

/// Takes the file from the program's folders. A program in safe mode leaves the file alone: what is in it may be the reason for the trouble.
pub fn start(cx: &mut App) {
    let file = Program::config_folder(cx).map(|folder| folder.join(FILE_NAME));
    start_with(file, cx);
}

/// As [`start`], with this file, or with none.
pub fn start_with(file: Option<PathBuf>, cx: &mut App) {
    let file = file.map(|path| Arc::new(LayoutStore::open(path)));
    if let Some(problem) = file.as_ref().and_then(|f| f.problem()) {
        log::warn!("the windows don't open as they were: {problem}");
    }
    let before = cx.try_global::<Layout>().and_then(|layout| layout.kept.clone());
    cx.set_global(Layout {
        file,
        ..Default::default()
    });
    if let Some(before) = before {
        before.stop(cx).detach();
    }
    kept(cx);
}

/// What writes the file.
fn kept(cx: &mut App) -> Kept {
    if let Some(kept) = &cx.default_global::<Layout>().kept {
        return kept.clone();
    }
    let kept = keeping::keep_as("layout", t("layout-what"), |cx| Some(now(cx)), cx);
    cx.default_global::<Layout>().kept = Some(kept.clone());
    kept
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

/// What [`remember`] stored under this name, in this run or an earlier one.
pub fn remembered(name: &str, cx: &App) -> Option<Map<String, Value>> {
    match get(&format!("choice:{name}"), cx)? {
        Value::Object(value) => Some(value),
        _ => None,
    }
}

/// Stores a small choice that a person made on a page, such as which of two views it shows. What the settings page shows belongs into the
/// settings.
pub fn remember(name: &str, value: Map<String, Value>, cx: &mut App) {
    store(&format!("choice:{name}"), Value::Object(value), cx);
}

/// Reads this part with `source` from now on.
pub(crate) fn keep(name: &str, source: Source, cx: &mut App) {
    cx.default_global::<Layout>().sources.insert(name.to_owned(), source);
}

/// A part has changed. All of them are stored when the changes pause, and now and then while they don't.
pub(crate) fn changed(cx: &mut App) {
    kept(cx).changed(cx);
}

/// Stores this value: what it came from is going.
pub(crate) fn store(name: &str, value: Value, cx: &mut App) {
    let source = cx.default_global::<Layout>().sources.get(name).cloned();
    // A new one of this name may be there already.
    if source.is_some_and(|read| read(cx).is_none()) {
        cx.default_global::<Layout>().sources.remove(name);
    }
    let write = write(BTreeMap::from([(name.to_owned(), value)]), cx);
    drop(kept(cx).write(write, cx));
}

/// Keeps a part that this program can't use as it is, beside the ones kept before: what somebody typed may be in it. Nothing ever removes
/// one, and the file takes 128 parts and 8 MiB. Filling that takes years of changing programs, and then the person is told that nothing
/// more is stored.
pub(crate) fn set_aside(name: &str, value: Value, cx: &mut App) {
    for n in 1.. {
        let aside = if n == 1 {
            format!("unread:{name}")
        } else {
            format!("unread:{name}:{n}")
        };
        match get(&aside, cx) {
            Some(there) if there == value => return,
            Some(_) => {}
            None => {
                log::info!("{name} as it was stays in the file of the layout as {aside}");
                return store(&aside, value, cx);
            }
        }
    }
}

/// Whether the parts are still there after the end of the program.
pub(crate) fn has_file(cx: &App) -> bool {
    cx.try_global::<Layout>().is_some_and(|layout| layout.file.is_some())
}

/// Every part as it is now.
fn now(cx: &mut App) -> Write {
    let sources = cx.default_global::<Layout>().sources.clone();
    let now = sources.into_iter().filter_map(|(name, read)| Some((name, read(cx)?)));
    let now = now.collect();
    write(now, cx)
}

/// Writes what is new of these parts, and what couldn't be written before.
fn write(parts: BTreeMap<String, Value>, cx: &mut App) -> Write {
    let layout = cx.default_global::<Layout>();
    let new = |(name, value): &(String, Value)| layout.known.get(name) != Some(value);
    let parts: Vec<_> = parts.into_iter().filter(new).collect();
    layout.known.extend(parts.iter().cloned());
    let (file, unsaved) = (layout.file.clone(), layout.unsaved.clone());
    if file.is_some() {
        unsaved.lock().unwrap_or_else(PoisonError::into_inner).extend(parts);
    }
    Box::new(move || {
        let Some(file) = file else { return Ok(()) };
        let parts = std::mem::take(&mut *unsaved.lock().unwrap_or_else(PoisonError::into_inner));
        let (mut failed, mut ended) = (BTreeMap::new(), Ok(()));
        // per-item: the store takes one part at a time, and few of them change together
        for (name, value) in parts {
            if let Err(e) = file.set(&name, Some(value.clone())) {
                // The person reads the reason, and the log has the part as well.
                ended = Err(anyhow::anyhow!("it is the part {name}").context(e));
                failed.insert(name, value);
            }
        }
        let mut now = unsaved.lock().unwrap_or_else(PoisonError::into_inner);
        // What changed since is newer.
        failed.append(&mut now);
        *now = failed;
        ended
    })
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
        let sizes = Sizes {
            min: (sizes.min.0, sizes.min.1 - TITLE_BAR),
            ..sizes
        };
        let at = place_for(name, Some(saved), None, &[screen.monitor], sizes)?;
        Some((at, screen))
    }
}

/// Shows a window as [`windows::show`] does, with the title bar of [`frame::Frame`], and opens it where it was the last time. Each
/// window with a name of its own has a place of its own.
pub fn show_window<V: Render>(
    name: impl Into<Name>,
    sizes: Sizes,
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
) -> Showing {
    let Name(name) = name.into();
    let key = format!("window:{name}");
    let placed = get(&key, cx).and_then(|value| match Placed::deserialize(value) {
        Ok(placed) => placed.again(&name, sizes, cx),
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
