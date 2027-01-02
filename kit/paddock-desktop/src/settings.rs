//! The program's settings, their window, and the look that follows them.
//!
//! What a setting is, what it takes and its file are `paddock-settings`' matter. The window is made from that. A change is stored off the
//! windows' thread, one after the other in the order they were made.

mod elsewhere;
mod values;
mod window;

use crate::app::Program;
use crate::ending::Stores;
use crate::system;
use crate::windows::{self, Showing};
use futures::channel::mpsc::{UnboundedSender, unbounded};
use futures::future::Shared;
use futures::{FutureExt, StreamExt};
use gpui::text::t;
use gpui::theme::{Contrast, Density, Look, Scheme, Theme, apply};
use gpui::{
    AnyView, AnyWindowHandle, App, AppContext, Context, Entity, Global, Render, SharedString, Size, Task, WeakEntity, Window, WindowBounds,
    px, size,
};
use paddock_settings::shell::APPEARANCE;
use paddock_settings::{
    ChangeSink, FieldKind, SetResult, SettingField, Settings, SettingsChanged, SettingsError, SettingsOverview, SettingsSection,
};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

pub use elsewhere::{Elsewhere, Refused, add_elsewhere, tell};
pub use paddock_settings as store;
pub use values::words;

const SIZE: Size<gpui::Pixels> = size(px(860.0), px(640.0));
const LEAST: Size<gpui::Pixels> = size(px(560.0), px(400.0));

struct Started {
    settings: Arc<Settings>,
    /// The values that this run of the program started with.
    at_start: SettingsOverview,
    /// The last change that is on its way.
    last: RefCell<Shared<Task<()>>>,
    restart: Rc<dyn Fn(&mut App)>,
    /// The section that the window shall turn to.
    turn_to: RefCell<Option<&'static str>>,
}

impl Global for Started {}

/// Hears a change on whichever thread made it.
struct Heard(UnboundedSender<SettingsChanged>);

impl ChangeSink for Heard {
    fn changed(&self, change: &SettingsChanged) {
        // A program that ends hears nothing more.
        gpui::if_there(self.0.unbounded_send(change.clone()));
    }
}

/// The section "Appearance" of a program: light or dark, the contrast, and how close things stand. The kit moves nothing, so it leaves the
/// shell's choice about that out.
pub fn appearance() -> SettingsSection {
    let mut section = store::shell::appearance();
    section
        .fields
        .retain(|f| ["theme", "contrast", "density"].contains(&f.key.as_str()));
    section
}

/// The file with a program's settings, in its folder for them.
pub(crate) const FILE: &str = "settings.json";

/// The settings in the program's folder. Those of a program in safe mode, and in a test, live in memory: what is in the file may be the reason
/// for the trouble. In safe mode [`start`] takes one thing over from there: what the person switched off.
pub fn open(cx: &App) -> Settings {
    match Program::config_folder(cx) {
        Some(folder) => Settings::open(folder.join(FILE)),
        None => Settings::in_memory(),
    }
}

/// Shows and follows these settings, whose sections are all registered. `restart` starts the program again, when the person asks for it
/// because a setting needs it.
pub fn start(settings: Arc<Settings>, restart: impl Fn(&mut App) + 'static, cx: &mut App) {
    if let Some(program) = Program::get(cx).filter(|_| Program::is_safe(cx)) {
        keep_off(&settings, &program.dirs.config().join(FILE));
    }
    let (tell, mut changes) = unbounded();
    settings.set_sink(Arc::new(Heard(tell)));
    cx.set_global(Started {
        at_start: settings.overview(),
        settings,
        last: RefCell::new(Task::ready(()).shared()),
        restart: Rc::new(restart),
        turn_to: RefCell::default(),
    });
    follow_appearance(cx);
    cx.spawn(async move |cx| {
        while changes.next().await.is_some() {
            cx.update(|cx| {
                follow_appearance(cx);
                // Whoever watches the settings looks again.
                cx.global_mut::<Started>();
            });
        }
    })
    .detach();
    crate::ending::watch(cx);
}

/// Switches off what is switched off in this file and is on in the program's own settings. Safe mode changes how the program looks and works,
/// but nothing runs in it that the person didn't want. A file that can't be read says nothing about that.
fn keep_off(settings: &Settings, file: &Path) {
    let chosen = match Settings::peek(file) {
        Ok(chosen) => chosen,
        Err(why) => return log::warn!("safe mode doesn't know what was switched off, so that is on again: {why}"),
    };
    for section in settings.sections() {
        let id = section.id.clone();
        let is_switch = |f: &&SettingField| f.kind == FieldKind::Bool && f.default == json!(true);
        let switches: Vec<_> = section.fields.iter().filter(is_switch).map(|f| f.key.clone()).collect();
        if let Err(why) = chosen.register(Arc::new(section)) {
            log::warn!("safe mode doesn't know what was switched off in {id}: {why}");
            continue;
        }
        let values = chosen.values(&id).unwrap_or_default();
        let off = switches.into_iter().filter(|key| values.bool(key) == Some(false));
        let off: serde_json::Map<_, _> = off.map(|key| (key, json!(false))).collect();
        if off.is_empty() {
            continue;
        }
        log::info!("safe mode: {} switched off in {id}, as the person chose", off.len());
        if let Err(why) = settings.set(&id, &Value::Object(off)) {
            log::warn!("safe mode could not switch it off: {why}");
        }
    }
}

/// The program's settings, once they are started.
pub fn get(cx: &App) -> Option<&Arc<Settings>> {
    cx.try_global::<Started>().map(|s| &s.settings)
}

/// Calls `f` after every change.
pub fn observe(cx: &mut App, f: impl FnMut(&mut App) + 'static) -> gpui::Subscription {
    cx.observe_global::<Started>(f)
}

/// Changes values of a section: `values` is an object, and `null` gives a setting its default. It also happens when the task is dropped.
/// Before [`start`] there is no such section.
pub fn change(section: &str, values: Value, cx: &mut App) -> Task<Result<SetResult, SettingsError>> {
    if let Some(changing) = elsewhere::change(section, &values, cx) {
        return changing;
    }
    let id = section.to_owned();
    let Some(shared) = cx.try_global::<Started>() else {
        let e = SettingsError::UnknownSection(id);
        log::error!("{e}");
        return Task::ready(Err(e));
    };
    let (settings, before) = (shared.settings.clone(), shared.last.borrow().clone());
    let changed = cx
        .background_spawn(async move {
            before.await;
            let result = settings.set(&id, &values);
            if let Err(e) = &result {
                log::error!("{e}");
            }
            result
        })
        .shared();
    let last = changed.clone();
    let last = cx.background_spawn(async move { drop(last.await) }).shared();
    // Not `global_mut`: nothing has changed yet, and whoever observes the settings would be called.
    *cx.global::<Started>().last.borrow_mut() = last;
    cx.spawn(async move |_| changed.await)
}

/// The name of [`settled`] at the end of the program.
pub(crate) const STORES: &str = "settings";

/// The end of the changes that were made until now. What stands in a field and isn't taken over yet is one of them; a wrong value isn't
/// stored, as when the person leaves the field.
pub(crate) fn settled(cx: &mut App) -> Stores {
    if let Some((window, view)) = cx.try_global::<Shown>().map(|s| (s.0, s.1.clone())) {
        // A window that is closed has stored what was typed.
        let told = window.update(cx, |_, window, cx| view.update(cx, |view, cx| view.take_over(window, cx)));
        gpui::if_there(told.flatten());
    }
    let last = cx.try_global::<Started>().map(|s| s.last.borrow().clone());
    let ends = last.unwrap_or_else(|| Task::ready(()).shared());
    Stores::new(STORES, ends, cx)
}

/// Stores in the section "Appearance" what this look has other than the windows now; they follow it. What stays the same isn't stored, so a
/// theme that follows the system still does after a change of the density. The accent is the program's, and no setting. The contrast is changed
/// in the settings window only.
pub fn change_look(look: Look, cx: &mut App) {
    let now = Theme::get(cx).look;
    let mut values = serde_json::Map::new();
    if look.scheme != now.scheme {
        values.insert("theme".into(), json!(look.scheme));
    }
    if look.density != now.density {
        values.insert("density".into(), json!(look.density));
    }
    if !values.is_empty() {
        // A failure is in the log.
        drop(change(APPEARANCE, Value::Object(values), cx));
    }
}

/// Something of the program's own in the window with the settings: a list with an order, a state with a button.
pub trait Part: Render {
    /// Before the window closes, or the program ends: stores what is typed, or asks the person. `None` when nothing waits; with `false` the
    /// window stays. The rules are those of [`windows::before_close`].
    fn finish(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<Task<bool>> {
        None
    }

    /// Stores what is typed, and asks nobody. It is called whenever the program stores before its end, also after its last work, when
    /// [`Part::finish`] isn't asked any more. What isn't valid, or was given up, isn't stored.
    fn take_over(&mut self, _: &mut Window, _: &mut Context<Self>) {}
}

type Call<T> = Box<dyn Fn(&mut Window, &mut App) -> T>;

/// A [`Part`] that the person has seen.
struct OpenPart {
    view: AnyView,
    finish: Call<Option<Task<bool>>>,
    take_over: Call<()>,
}

type Open = dyn Fn(&mut Window, &mut App) -> OpenPart;

/// A [`Part`] of the program, of any type.
struct AddedPart {
    section: &'static str,
    words: SharedString,
    open: Box<Open>,
}

#[derive(Default)]
struct Parts(Vec<Rc<AddedPart>>);

impl Global for Parts {}

/// Puts a part of the program's own into a section, below its settings. A section without any settings is a page of the program's own. The
/// window makes the part when the person first sees it. The search finds it by the section's title and these `words`.
pub fn add_part<V: Part>(
    section: &'static str,
    words: impl Into<SharedString>,
    cx: &mut App,
    open: impl Fn(&mut Window, &mut App) -> Entity<V> + 'static,
) {
    let part = AddedPart {
        section,
        words: words.into(),
        open: Box::new(move |window, cx| {
            let part = open(window, cx);
            let typed = part.clone();
            OpenPart {
                view: part.clone().into(),
                finish: Box::new(move |window, cx| part.update(cx, |part, cx| part.finish(window, cx))),
                take_over: Box::new(move |window, cx| typed.update(cx, |part, cx| part.take_over(window, cx))),
            }
        }),
    };
    cx.default_global::<Parts>().0.push(Rc::new(part));
}

/// The window with the settings, open or closed since.
struct Shown(AnyWindowHandle, WeakEntity<window::View>);

impl Global for Shown {}

/// Shows the window with the settings.
pub fn show(cx: &mut App) -> Showing {
    let options = gpui::WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, SIZE, cx)),
        window_min_size: Some(LEAST),
        ..crate::frame::window_options()
    };
    windows::show("settings", options, cx, |window, cx| {
        window.set_window_title(&t("settings-title"));
        let view = cx.new(|cx| window::View::new(window, cx));
        cx.set_global(Shown(window.window_handle(), view.downgrade()));
        view
    })
}

/// Shows the window with the settings at this section.
pub fn show_at(section: &'static str, cx: &mut App) -> Showing {
    if cx.has_global::<Started>() {
        // A window that is open looks again.
        *cx.global_mut::<Started>().turn_to.borrow_mut() = Some(section);
    }
    show(cx)
}

/// Every section, the program's own ones first.
fn overview(cx: &App) -> SettingsOverview {
    let mut all = get(cx).map(|s| s.overview()).unwrap_or_else(|| SettingsOverview {
        sections: Vec::new(),
        restart_pending: false,
        problem: None,
    });
    all.sections.extend(elsewhere::all(cx));
    all
}

/// The settings that were changed since the program started and need it to start again, by their names.
fn waiting(now: &SettingsOverview, cx: &App) -> Vec<SharedString> {
    let Some(shared) = cx.try_global::<Started>() else {
        return Vec::new();
    };
    let sections = shared.at_start.sections.iter().zip(&now.sections);
    sections
        .flat_map(|(old, now)| {
            let changed = now.section.fields.iter().filter(|f| f.restart_required);
            let changed = changed.filter(|f| old.values.get(&f.key) != now.values.get(&f.key));
            changed.map(|f| f.label.clone().into())
        })
        .collect()
}

/// Gives the windows the look of the settings. A program without the section "Appearance" keeps its own.
pub(crate) fn follow_appearance(cx: &mut App) {
    let Some(values) = get(cx).and_then(|s| s.values(APPEARANCE)) else {
        return;
    };
    let system = system::seen(cx);
    let now = Theme::get(cx).look;
    let look = Look {
        scheme: match values.text("theme") {
            Some("dark") => Scheme::Dark,
            Some("light") => Scheme::Light,
            _ => system.scheme,
        },
        contrast: match values.text("contrast") {
            Some("more") => Contrast::More,
            Some("standard") => Contrast::Standard,
            _ => system.contrast,
        },
        density: match values.text("density") {
            Some("comfortable") => Density::Comfortable,
            Some("compact") => Density::Compact,
            _ => Density::Standard,
        },
        ..now
    };
    if look != now {
        apply(look, cx);
    }
}

/// For every window: the system may turn light or dark, or ask for more contrast, at any time. Windows tells GPUI only of light and dark. So the
/// system is asked again when the person comes back to the window from its settings.
pub(crate) fn follow_system<V: 'static>(view: &Entity<V>, window: &mut Window, cx: &mut App) {
    window.observe_window_appearance(|_, cx| follow_appearance(cx)).detach();
    view.update(cx, |_, cx| {
        cx.observe_window_activation(window, |_, _, cx| follow_appearance(cx)).detach();
    });
}
