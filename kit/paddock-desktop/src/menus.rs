//! The program's commands: each has its text, its keys and its work in one place, and the menu bar and the keyboard take them from there.
//!
//! macOS shows the menu bar at the top of the screen, with the system's own items. Windows and Linux show it in the title bar of a window
//! ([`crate::frame::Frame::with_menu`]). `paddock-menu` checks the menus and says where the system's items stand.

use crate::dialogs;
use gpui::component::GlobalState;
use gpui::component::input;
use gpui::component::menu::AppMenuBar;
use gpui::{
    Action, AnyWindowHandle, App, Global, IntoElement, KeyBinding, MenuItem, NoAction, OsAction, SharedString, SystemMenuType, Window,
};
use paddock_menu::{
    AppMenu, Entry as Checked, Item, MenuError, NativeMenuEntry, NativeMenuModel, NativeNode, NativeTopMenu, Predefined, QUIT_COMMAND,
    accelerator, native_spec, parse,
};
use std::collections::HashMap;
use std::rc::Rc;

type Work = Rc<dyn Fn(&mut App)>;

/// Something the person can do, from a menu or with keys.
#[derive(Clone)]
pub struct Command {
    id: String,
    label: String,
    keys: Option<String>,
    checked: Option<bool>,
    off: bool,
    work: Work,
}

impl Command {
    /// A command. Its `id` is its name for good, such as "file.open"; its label is what the menu says. The work runs after the present step,
    /// so it can use the active window.
    pub fn new(id: impl Into<String>, label: impl Into<String>, work: impl Fn(&mut App) + 'static) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            keys: None,
            checked: None,
            off: false,
            work: Rc::new(work),
        }
    }

    /// The command that ends the program. macOS has it at the end of the program's own menu.
    pub fn quit(label: impl Into<String>, work: impl Fn(&mut App) + 'static) -> Self {
        Self::new(QUIT_COMMAND, label, work).keys("Mod+Q")
    }

    /// Its keys, such as "Mod+Shift+S". `Mod` is Command on macOS and Ctrl elsewhere.
    pub fn keys(mut self, keys: impl Into<String>) -> Self {
        self.keys = Some(keys.into());
        self
    }

    /// It switches something, and this is how that stands now.
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }

    /// It can't be done now. Its keys do nothing either.
    pub fn off(mut self, off: bool) -> Self {
        self.off = off;
        self
    }
}

/// One line of a menu.
pub enum Entry {
    /// A command.
    Command(Command),
    /// A line between groups.
    Separator,
    /// A menu in the menu.
    Submenu(String, Vec<Entry>),
}

impl From<Command> for Entry {
    fn from(command: Command) -> Self {
        Self::Command(command)
    }
}

/// A menu of the menu bar. The ids `app`, `edit`, `window` and `help` are the ones that macOS knows; it adds its own items to them.
pub struct Menu {
    id: String,
    label: String,
    entries: Vec<Entry>,
}

impl Menu {
    /// A menu with these lines.
    pub fn new(id: impl Into<String>, label: impl Into<String>, entries: impl IntoIterator<Item = Entry>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            entries: entries.into_iter().collect(),
        }
    }
}

/// Why the menus were not taken. The ones before stay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// `paddock-menu` refused them: an id twice, a label that is empty, too many.
    Menus(MenuError),
    /// These keys of this command are none.
    Keys(String, String),
    /// Two commands have the same keys.
    SameKeys(String, String),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Menus(e) => e.fmt(f),
            Self::Keys(id, keys) => write!(f, "the command {id:?} has the keys {keys:?}, and those are none"),
            Self::SameKeys(one, other) => write!(f, "the commands {one:?} and {other:?} have the same keys"),
        }
    }
}

impl std::error::Error for Refused {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Menus(e) => Some(e),
            Self::Keys(..) | Self::SameKeys(..) => None,
        }
    }
}

/// What the menus and the keys start: the command with this id.
#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = paddock, no_json)]
struct Run {
    id: String,
}

/// What macOS has in every menu bar and GPUI leaves to the program.
#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = paddock, no_json)]
enum Standard {
    Hide,
    HideOthers,
    ShowAll,
    Minimize,
    Zoom,
}

#[derive(Default)]
struct Menus {
    commands: HashMap<String, Command>,
    /// The keys that GPUI knows, each with its command.
    keys: HashMap<String, String>,
    model: AppMenu,
    /// Counts the changes, so that a window knows when its bar is old.
    changes: usize,
}

impl Global for Menus {}

/// Takes the commands of the program, in its menus. Call it again when one of them changes.
pub fn set(app_name: &str, menus: Vec<Menu>, cx: &mut App) -> Result<(), Refused> {
    let mut commands = HashMap::new();
    let menus = menus.into_iter().map(|m| NativeTopMenu {
        id: m.id,
        label: m.label,
        items: wire(m.entries, &mut commands),
    });
    let model = NativeMenuModel { menus: menus.collect() };
    let model = parse(model).map_err(Refused::Menus)?;
    let keys = keys(commands.values())?;

    if !cx.has_global::<Menus>() {
        cx.on_action(|run: &Run, cx| start(&run.id, cx));
        cx.on_action(standard);
    }
    if cx.default_global::<Menus>().keys != keys {
        // What GPUI knows about keys only grows. So the old ones are taken back, and only when something changed.
        let gone = cx.global::<Menus>().keys.iter().filter(|(k, _)| !keys.contains_key(*k));
        let gone = gone.map(|(k, id)| binding(k, id, Box::new(NoAction), cx));
        let new = keys.iter().map(|(k, id)| binding(k, id, Box::new(Run { id: id.clone() }), cx));
        let bindings: Vec<_> = gone.chain(new).collect::<Result<_, _>>()?;
        cx.bind_keys(bindings);
    }
    let before = std::mem::take(cx.global_mut::<Menus>());
    let changed = before.model != model;
    if changed {
        let bar = native_spec(&model, app_name);
        cx.set_menus(bar.iter().map(native).filter_map(|item| match item {
            MenuItem::Submenu(menu) => Some(menu),
            _ => None,
        }));
        let in_window = model.menus.iter().map(|m| menu(&m.label, m.items.iter().map(entry)).owned());
        GlobalState::global_mut(cx).set_app_menus(in_window.collect());
    }
    cx.set_global(Menus {
        commands,
        keys,
        model,
        changes: before.changes + usize::from(changed),
    });
    Ok(())
}

/// The lines as `paddock-menu` takes them, and the commands among them by their id.
fn wire(entries: Vec<Entry>, commands: &mut HashMap<String, Command>) -> Vec<NativeMenuEntry> {
    let one = |entry| match entry {
        Entry::Separator => NativeMenuEntry::Separator,
        Entry::Submenu(label, entries) => NativeMenuEntry::Submenu {
            label,
            items: wire(entries, commands),
        },
        Entry::Command(c) => {
            let item = NativeMenuEntry::Item {
                id: c.id.clone(),
                label: c.label.clone(),
                keybinding: c.keys.clone(),
                checked: c.checked,
                enabled: !c.off,
            };
            // An id twice is refused by `parse`.
            commands.insert(c.id.clone(), c);
            item
        }
    };
    entries.into_iter().map(one).collect()
}

/// The keys of the commands, each with its command and each only once.
fn keys<'a>(commands: impl Iterator<Item = &'a Command>) -> Result<HashMap<String, String>, Refused> {
    let mut found = HashMap::new();
    let mut taken = HashMap::new();
    for command in commands {
        let (id, Some(keys)) = (&command.id, &command.keys) else { continue };
        let written = accelerator(keys).ok_or_else(|| Refused::Keys(id.clone(), keys.clone()))?;
        if let Some(other) = taken.insert(written, id.clone()) {
            // In the same order each time.
            let (one, other) = if other < *id { (other, id.clone()) } else { (id.clone(), other) };
            return Err(Refused::SameKeys(one, other));
        }
        found.insert(keys.clone(), id.clone());
    }
    Ok(found)
}

/// These keys of the command `id` in GPUI's way of writing.
fn binding(keys: &str, id: &str, action: Box<dyn Action>, cx: &App) -> Result<KeyBinding, Refused> {
    let written = keys
        .to_lowercase()
        .replace("mod+", "secondary-")
        .replace("plus", "=")
        .replace('+', "-");
    // GPUI's error says no more than the keys.
    KeyBinding::load(&written, action, None, false, None, cx).map_err(|_| Refused::Keys(id.into(), keys.into()))
}

/// Runs a command, unless the person has a question to answer first.
fn start(id: &str, cx: &mut App) {
    let Some(command) = cx.global::<Menus>().commands.get(id).filter(|c| !c.off) else {
        return log::warn!("the command {id:?} is off or gone");
    };
    let work = command.work.clone();
    if cx.active_window().is_some_and(|w| dialogs::asks(w, cx)) {
        return;
    }
    cx.defer(move |cx| work(cx));
}

fn standard(what: &Standard, cx: &mut App) {
    let window = |cx: &mut App, f: fn(&mut Window)| {
        let Some(window) = cx.active_window() else { return };
        cx.defer(move |cx| on(window, f, cx));
    };
    match what {
        Standard::Hide => cx.hide(),
        Standard::HideOthers => cx.hide_other_apps(),
        Standard::ShowAll => cx.unhide_other_apps(),
        Standard::Minimize => window(cx, |w| w.minimize_window()),
        Standard::Zoom => window(cx, |w| w.zoom_window()),
    }
}

fn on(window: AnyWindowHandle, f: fn(&mut Window), cx: &mut App) {
    // A window that closed just now needs nothing.
    let _ = window.update(cx, |_, w, _| f(w));
}

fn menu(label: &str, items: impl IntoIterator<Item = MenuItem>) -> gpui::Menu {
    gpui::Menu::new(SharedString::from(label.to_owned())).items(items)
}

fn action(item: &Item) -> MenuItem {
    let run = Run { id: item.id.clone() };
    MenuItem::action(item.label.clone(), run)
        .checked(item.checked == Some(true))
        .disabled(!item.enabled)
}

/// A line that only says something.
fn caption(text: &str) -> MenuItem {
    MenuItem::action(text.to_owned(), NoAction).disabled(true)
}

fn entry(entry: &Checked) -> MenuItem {
    match entry {
        Checked::Item(item) => action(item),
        Checked::Separator => MenuItem::Separator,
        Checked::Header(text) => caption(text),
        Checked::Submenu(label, items) => MenuItem::Submenu(menu(label, items.iter().map(self::entry))),
    }
}

fn native(node: &NativeNode) -> MenuItem {
    use Predefined as P;
    let of = |p: P| match p {
        P::Services => MenuItem::os_submenu("Services", SystemMenuType::Services),
        P::Hide => MenuItem::action("Hide", Standard::Hide),
        P::HideOthers => MenuItem::action("Hide Others", Standard::HideOthers),
        P::ShowAll => MenuItem::action("Show All", Standard::ShowAll),
        P::Undo => MenuItem::os_action("Undo", input::Undo, OsAction::Undo),
        P::Redo => MenuItem::os_action("Redo", input::Redo, OsAction::Redo),
        P::Cut => MenuItem::os_action("Cut", input::Cut, OsAction::Cut),
        P::Copy => MenuItem::os_action("Copy", input::Copy, OsAction::Copy),
        P::Paste => MenuItem::os_action("Paste", input::Paste, OsAction::Paste),
        P::SelectAll => MenuItem::os_action("Select All", input::SelectAll, OsAction::SelectAll),
        P::Minimize => MenuItem::action("Minimize", Standard::Minimize),
        P::Zoom => MenuItem::action("Zoom", Standard::Zoom),
    };
    match node {
        NativeNode::Item(item) => action(item),
        NativeNode::Separator => MenuItem::Separator,
        NativeNode::Header(text) => caption(text),
        NativeNode::Predefined(p) => of(*p),
        NativeNode::Submenu { label, items, .. } => MenuItem::Submenu(menu(label, items.iter().map(native))),
    }
}

/// The menu bar in a window. `None` before the program has set its menus.
pub fn bar(window: &mut Window, cx: &mut App) -> Option<impl IntoElement + use<>> {
    let changes = cx.try_global::<Menus>()?.changes;
    // GPUI Kit's bar reads the menus once. A new one is made when they change.
    let bar = window.use_keyed_state(("menu-bar", changes), cx, |_, cx| AppMenuBar::new(cx));
    Some(bar.read(cx).clone())
}
