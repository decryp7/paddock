//! What a program remembers of its windows: where they were, and how their panels stood. One file keeps it, and each part of it has a name.
//!
//! It is read when a window opens, and written soon after a change and when the program ends. A write that failed is tried again, and the
//! person hears of it when that doesn't help.

use crate::app::Program;
use crate::dialogs::{self, Choice, NotAsked, Question};
use crate::ending::{self, Stores};
use crate::windows::{self, Showing};
use crate::{frame, screens, settings};
use futures::FutureExt;
use futures::future::Shared;
use gpui::text::t;
use gpui::{App, AppContext, AsyncApp, Entity, Global, Render, SharedString, Task, Window, WindowBounds, WindowOptions, px, size};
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
use std::time::{Duration, Instant};

pub use paddock_window::places::Sizes;

/// Changes come in rows: a window that is dragged, a border that is moved.
const SOON: Duration = Duration::from_millis(300);
/// While they don't pause, this is the longest that one waits.
const LONGEST: Duration = Duration::from_secs(3);
/// After this time a write that failed is tried again.
const AGAIN: Duration = Duration::from_secs(30);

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

type Asked = Task<Result<Option<&'static str>, NotAsked>>;

#[derive(Default)]
struct Layout {
    /// Without a file the parts are remembered until the program ends.
    file: Option<Arc<LayoutStore>>,
    known: BTreeMap<String, Value>,
    sources: BTreeMap<String, Source>,
    unsaved: Arc<Mutex<Unsaved>>,
    /// Since when a change waits, and what stores it.
    soon: Option<(Instant, Task<()>)>,
    last: Option<Shared<Task<()>>>,
    trouble: Option<Trouble>,
    /// Looks how the last write ended.
    after: Option<Task<()>>,
}

/// What isn't in the file yet.
#[derive(Default)]
struct Unsaved {
    parts: BTreeMap<String, Value>,
    /// Why the last try failed.
    why: Option<String>,
}

/// Something couldn't be stored.
struct Trouble {
    since: Instant,
    /// The person knows.
    told: bool,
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
    cx.set_global(Layout {
        file,
        ..Default::default()
    });
    crate::ending::watch(cx);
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
    let now = cx.background_executor().now();
    let since = cx.default_global::<Layout>().soon.as_ref().map_or(now, |(since, _)| *since);
    let wait = SOON.min(LONGEST.saturating_sub(now - since));
    let soon = cx.spawn(async move |cx| {
        cx.background_executor().timer(wait).await;
        cx.update(|cx| drop(settled(cx)));
    });
    cx.default_global::<Layout>().soon = Some((since, soon));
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

/// Stores every part as it is now. The task ends when all is written.
pub(crate) fn settled(cx: &mut App) -> Stores {
    let layout = cx.default_global::<Layout>();
    layout.soon = None;
    let sources = layout.sources.clone();
    let now = sources.into_iter().filter_map(|(name, read)| Some((name, read(cx)?)));
    let now = now.collect();
    let ends = write(now, cx);
    Stores::new("layout", ends, cx)
}

/// Why something isn't stored, once [`settled`] has ended.
fn unsaved(cx: &App) -> Option<String> {
    let unsaved = cx.try_global::<Layout>()?.unsaved.lock();
    unsaved.unwrap_or_else(PoisonError::into_inner).why.clone()
}

/// Stores every part and what changed in the settings before the program ends. When that fails or doesn't end, the person decides; false:
/// the program stays. Somebody who wants to end without isn't asked again.
pub(crate) async fn may_end(cx: &mut AsyncApp) -> bool {
    loop {
        let all = cx.update(|cx| vec![settings::settled(cx), settled(cx)]);
        let message = if ending::store(all, cx).await {
            cx.update(|cx| unsaved(cx)).map(|why| because(t("layout-lost"), &why))
        } else {
            Some(t("layout-late"))
        };
        let Some(message) = message.filter(|_| cx.update(ending::may_ask)) else {
            return true;
        };
        let choices = vec![again(), Choice::new("quit", t("layout-quit")).destroys()];
        let answer = match cx.update(|cx| ask(t("layout-quit-title"), message, choices, cx)) {
            Some(asked) => asked.await,
            // Without a window there is nobody to ask, and an end that nobody sees refused would look like a fault. The time is used up, so the
            // steps after this one don't wait again.
            None => return true,
        };
        match answer {
            Ok(Some("again")) => cx.update(ending::again),
            Ok(Some(_)) => {
                cx.update(ending::give_up);
                return true;
            }
            Ok(None) => return false,
            // The window went just now, and another one may be there.
            Err(NotAsked::NoParent) => {}
            Err(NotAsked::Busy) => {
                log::warn!("the program doesn't end: something isn't stored, and a dialog that opens just now is in the way of asking");
                return false;
            }
            Err(e @ NotAsked::Window(_)) => {
                log::error!("the program ends without storing the layout, and nobody could be asked: {e}");
                return true;
            }
        }
    }
}

fn again() -> Choice {
    Choice::new("again", t("layout-again"))
}

/// This text, with the reason in it.
fn because(text: SharedString, why: &str) -> SharedString {
    text.replace("{why}", why).into()
}

fn ask(title: SharedString, message: SharedString, choices: Vec<Choice>, cx: &mut App) -> Option<Asked> {
    let question = Question { title, message, choices };
    dialogs::ask_on_top(None, question, cx)
}

/// Notes whether the person knows that something isn't stored.
fn tell(told: bool, cx: &mut App) {
    if let Some(trouble) = &mut cx.default_global::<Layout>().trouble {
        trouble.told = told;
    }
}

/// Looks how the last write ended. One that failed is tried again, and when that fails too the person learns of it, once.
fn look(cx: &mut App) -> Option<Duration> {
    let (why, now) = (unsaved(cx), cx.background_executor().now());
    let layout = cx.default_global::<Layout>();
    let Some(why) = why else {
        layout.trouble = None;
        return None;
    };
    let trouble = layout.trouble.get_or_insert(Trouble { since: now, told: false });
    if trouble.told || now - trouble.since < AGAIN {
        return Some(AGAIN);
    }
    // Without a window it is said at a later try.
    if let Some(asked) = ask(t("layout-unsaved-title"), because(t("layout-unsaved"), &why), vec![again()], cx) {
        tell(true, cx);
        cx.spawn(async move |cx| match asked.await {
            Ok(Some(_)) => cx.update(|cx| drop(settled(cx))),
            Ok(None) => {}
            // conformance: dropped-error — the window waits for another dialog, or has closed; it is asked again
            Err(_) => cx.update(|cx| tell(false, cx)),
        })
        .detach();
    }
    Some(AGAIN)
}

/// One after the other: when the last one ends, all is written.
fn write(parts: BTreeMap<String, Value>, cx: &mut App) -> Shared<Task<()>> {
    let layout = cx.default_global::<Layout>();
    let new = |(name, value): &(String, Value)| layout.known.get(name) != Some(value);
    let parts: Vec<_> = parts.into_iter().filter(new).collect();
    layout.known.extend(parts.iter().cloned());
    let (file, before, unsaved) = (layout.file.clone(), layout.last.clone(), layout.unsaved.clone());
    if file.is_some() {
        unsaved.lock().unwrap_or_else(PoisonError::into_inner).parts.extend(parts);
    }
    let last = cx.background_spawn(async move {
        if let Some(before) = before {
            before.await;
        }
        let Some(file) = file else { return };
        let mut now = unsaved.lock().unwrap_or_else(PoisonError::into_inner);
        let (parts, known) = (std::mem::take(&mut now.parts), now.why.clone());
        drop(now);
        let mut failed = Unsaved::default();
        // per-item: the store takes one part at a time, and few of them change together
        for (name, value) in parts {
            if let Err(e) = file.set(&name, Some(value.clone())) {
                let why = e.to_string();
                if known.as_ref() != Some(&why) {
                    log::error!("{name}: {why}");
                }
                failed.parts.insert(name, value);
                failed.why = Some(why);
            }
        }
        let mut now = unsaved.lock().unwrap_or_else(PoisonError::into_inner);
        // What changed since is newer.
        failed.parts.append(&mut now.parts);
        *now = failed;
    });
    let last = last.shared();
    let ended = last.clone();
    let after = cx.spawn(async move |cx| {
        ended.await;
        if let Some(wait) = cx.update(look) {
            cx.background_executor().timer(wait).await;
            cx.update(|cx| drop(settled(cx)));
        }
    });
    let layout = cx.default_global::<Layout>();
    layout.last = Some(last.clone());
    layout.after = Some(after);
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
