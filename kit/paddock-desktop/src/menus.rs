//! The program's commands: each has its text, its keys and its work in one place, and the menu bar and the keyboard take them from there.
//!
//! macOS shows the menu bar at the top of the screen, with the system's own items. Windows and Linux show it in the title bar of a window
//! ([`crate::frame::Frame::with_menu`]). `paddock-menu` checks the menus and says where the system's items stand.

use crate::dialogs;
use gpui::component::input;
use gpui::component::kbd::Kbd;
use gpui::menu::{self, At};
use gpui::prelude::FluentBuilder;
use gpui::theme::Theme;
use gpui::{
    Action, AnyWindowHandle, App, Bounds, Context, DispatchPhase, FontWeight, Global, InteractiveElement, IntoElement, KeyBinding,
    Keystroke, MenuItem, MouseButton, MouseMoveEvent, NoAction, OperatingSystem, OsAction, ParentElement, Pixels, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, SystemMenuType, Window, accesskit, canvas, div,
};
use paddock_menu::{
    AppMenu, Entry as Checked, Item, MenuError, NativeMenuEntry, NativeMenuModel, NativeNode, NativeTopMenu, Predefined, QUIT_COMMAND,
    accelerator, native_spec, parse,
};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

type Work = Rc<dyn Fn(&mut App)>;
type IsOff = Rc<dyn Fn(&App) -> bool>;

/// Something the person can do, from a menu or with keys.
#[derive(Clone)]
pub struct Command {
    id: String,
    label: String,
    keys: Option<String>,
    checked: Option<bool>,
    off: bool,
    off_while: Option<IsOff>,
    work: Work,
}

/// Its id.
impl std::fmt::Debug for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.id)
    }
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
            off_while: None,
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

    /// The same, asked when the command palette opens and when the command is to run. The menu bar doesn't show it.
    pub fn off_while(mut self, off: impl Fn(&App) -> bool + 'static) -> Self {
        self.off_while = Some(Rc::new(off));
        self
    }

    fn is_off(&self, cx: &App) -> bool {
        self.off || self.off_while.as_ref().is_some_and(|off| off(cx))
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
    in_palette: bool,
}

impl Menu {
    /// A menu with these lines.
    pub fn new(id: impl Into<String>, label: impl Into<String>, entries: impl IntoIterator<Item = Entry>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            entries: entries.into_iter().collect(),
            in_palette: false,
        }
    }

    /// It stands only in the command palette, not in the menu bar: for commands whose own place is a page.
    pub fn in_palette(mut self) -> Self {
        self.in_palette = true;
        self
    }
}

/// Why the menus were not taken. The ones before stay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// `paddock-menu` refused them: an id twice, a label that is empty, too many.
    Menus(MenuError),
    /// These keys of this command are none, or none that act on every keyboard.
    Keys(String, String),
    /// Two commands have the same keys, here or on another system: Mod is Command on macOS and Ctrl elsewhere.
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
pub(crate) struct Run {
    pub(crate) id: String,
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
    /// The menus that stand only in the command palette.
    palette: AppMenu,
}

impl Global for Menus {}

/// Takes the commands of the program, in its menus. Call it again when one of them changes.
pub fn set(app_name: &str, menus: Vec<Menu>, cx: &mut App) -> Result<(), Refused> {
    let mut commands = HashMap::new();
    let (mut bar, mut palette) = (Vec::new(), Vec::new());
    for m in menus {
        let part = if m.in_palette { &mut palette } else { &mut bar };
        part.push(NativeTopMenu {
            id: m.id,
            label: m.label,
            items: wire(m.entries, &mut commands),
        });
    }
    let read = |menus| parse(NativeMenuModel { menus }).map_err(Refused::Menus);
    // An id that stands in both parts is refused too.
    read([bar.clone(), palette.clone()].concat())?;
    let (model, palette) = (read(bar)?, read(palette)?);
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
    if before.model != model {
        let bar = native_spec(&model, app_name);
        cx.set_menus(bar.iter().map(native).filter_map(|item| match item {
            MenuItem::Submenu(menu) => Some(menu),
            _ => None,
        }));
    }
    cx.set_global(Menus {
        commands,
        keys,
        model,
        palette,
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

/// The keys of the commands in GPUI's way of writing, each with its command and each only once.
fn keys<'a>(commands: impl Iterator<Item = &'a Command>) -> Result<HashMap<String, String>, Refused> {
    let mut found = HashMap::new();
    let mut taken = HashMap::new();
    for command in commands {
        let (id, Some(keys)) = (&command.id, &command.keys) else { continue };
        let keys = Keys::read(keys).ok_or_else(|| Refused::Keys(id.clone(), keys.clone()))?;
        for on in ["cmd", "ctrl"] {
            let other = taken.insert((on, keys.written(on)), id.clone()).filter(|other| other != id);
            if let Some(other) = other {
                // In the same order each time.
                let (one, other) = if other < *id { (other, id.clone()) } else { (id.clone(), other) };
                return Err(Refused::SameKeys(one, other));
            }
        }
        found.insert(keys.written("secondary"), id.clone());
    }
    Ok(found)
}

/// The keys of a command, as GPUI names them.
struct Keys {
    /// Command on macOS and Ctrl elsewhere.
    main: bool,
    held: BTreeSet<&'static str>,
    key: String,
}

impl Keys {
    /// Reads what `paddock-menu` takes. `None` for keys that are none, and for Shift with a digit or a sign: which sign that types depends on
    /// the keyboard, and GPUI gives the program the sign.
    fn read(text: &str) -> Option<Self> {
        let written = accelerator(text)?;
        let (held, key) = written.rsplit_once('+').unwrap_or(("", &written));
        let mut main = false;
        let mut names = BTreeSet::new();
        for name in held.split('+').filter(|name| !name.is_empty()) {
            names.insert(match name {
                "CmdOrCtrl" => {
                    main = true;
                    continue;
                }
                "Ctrl" => "ctrl",
                "Alt" => "alt",
                "Shift" => "shift",
                "Super" => "cmd",
                _ => return None,
            });
        }
        let key = gpui_key(key)?;
        let sign = key.len() == 1 && !key.starts_with(|c: char| c.is_ascii_alphabetic());
        (!sign || !names.contains("shift")).then_some(Self { main, held: names, key })
    }

    /// The text for GPUI, with this name for the main key.
    fn written(&self, main: &'static str) -> String {
        let mut held = self.held.clone();
        held.extend(self.main.then_some(main));
        held.into_iter().chain([self.key.as_str()]).collect::<Vec<_>>().join("-")
    }
}

/// GPUI's name for a key of `paddock-menu`. GPUI takes any word for a key, so one that stands here wrongly would never act.
fn gpui_key(name: &str) -> Option<String> {
    let known = match name {
        "Minus" => "-",
        "Equal" => "=",
        "Comma" => ",",
        "Period" => ".",
        "Slash" => "/",
        "Semicolon" => ";",
        "BracketLeft" => "[",
        "BracketRight" => "]",
        "Backslash" => "\\",
        "Quote" => "'",
        "Backquote" => "`",
        "ArrowLeft" => "left",
        "ArrowRight" => "right",
        "ArrowUp" => "up",
        "ArrowDown" => "down",
        // These have the same name in both, but for the capitals.
        "Enter" | "Tab" | "Escape" | "Space" | "Backspace" | "Delete" | "Insert" | "Home" | "End" | "PageUp" | "PageDown" => name,
        _ => {
            let digits = name.strip_prefix('F').is_some_and(|n| n.parse::<u8>().is_ok());
            let one = name.len() == 1 && name.starts_with(|c: char| c.is_ascii_alphanumeric());
            if digits || one { name } else { return None }
        }
    };
    Some(known.to_ascii_lowercase())
}

/// These keys of the command `id`, for GPUI.
fn binding(keys: &str, id: &str, action: Box<dyn Action>, cx: &App) -> Result<KeyBinding, Refused> {
    // GPUI's error says no more than the keys.
    KeyBinding::load(keys, action, None, false, None, cx).map_err(|_| Refused::Keys(id.into(), keys.into()))
}

/// Runs a command, unless the person has a question to answer first.
pub(crate) fn start(id: &str, cx: &mut App) {
    let Some(command) = cx.global::<Menus>().commands.get(id).filter(|c| !c.is_off(cx)) else {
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
    gpui::if_there(window.update(cx, |_, w, _| f(w)));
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

/// A line of a menu in the window.
fn in_window(entry: &Checked, commands: &HashMap<String, Command>) -> menu::Entry {
    match entry {
        Checked::Item(item) => {
            let id = item.id.clone();
            let keys = keys_of(&id, commands);
            let entry = menu::Entry::new(item.label.clone(), move |_, cx| start(&id, cx));
            let entry = entry.id(item.id.clone()).off(!item.enabled).keys(keys);
            match item.checked {
                Some(checked) => entry.checked(checked),
                None => entry,
            }
        }
        Checked::Separator => menu::Entry::line(),
        Checked::Header(text) => menu::Entry::caption(text.clone()),
        Checked::Submenu(label, items) => menu::Entry::submenu(label.clone(), items.iter().map(|e| in_window(e, commands))),
    }
}

/// A command as the palette shows it.
pub(crate) struct Listed {
    pub(crate) id: String,
    /// The menu it stands in. The program's own menu says nothing about it.
    pub(crate) group: Option<String>,
    pub(crate) label: String,
    pub(crate) keys: String,
    pub(crate) checked: bool,
    pub(crate) off: bool,
}

/// All commands of the menus, in their order.
pub(crate) fn listed(cx: &App) -> Vec<Listed> {
    fn all(entries: &[Checked], group: Option<&String>, commands: &HashMap<String, Command>, cx: &App, found: &mut Vec<Listed>) {
        for entry in entries {
            match entry {
                Checked::Item(item) => found.push(Listed {
                    id: item.id.clone(),
                    group: group.cloned(),
                    label: item.label.clone(),
                    keys: keys_of(&item.id, commands),
                    checked: item.checked == Some(true),
                    off: commands.get(&item.id).is_none_or(|c| c.is_off(cx)),
                }),
                Checked::Submenu(label, entries) => all(entries, Some(label), commands, cx, found),
                Checked::Separator | Checked::Header(_) => {}
            }
        }
    }
    let mut found = Vec::new();
    if let Some(menus) = cx.try_global::<Menus>() {
        for menu in menus.model.menus.iter().chain(&menus.palette.menus) {
            all(
                &menu.items,
                (menu.role != paddock_menu::MenuRole::App).then_some(&menu.label),
                &menus.commands,
                cx,
                &mut found,
            );
        }
    }
    found
}

fn keys_of(id: &str, commands: &HashMap<String, Command>) -> String {
    commands.get(id).and_then(|c| shown(c.keys.as_deref()?)).unwrap_or_default()
}

/// Keys as the person of this system reads them.
fn shown(keys: &str) -> Option<String> {
    let written = Keys::read(keys)?.written(if cfg!(target_os = "macos") { "cmd" } else { "ctrl" });
    // conformance: dropped-error — `set` refused what can't be read, and no name in it depends on the system any more
    let key = Keystroke::parse_with_os(&written, OperatingSystem::Unknown).ok()?;
    Some(Kbd::format(&key))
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
    let bar = |_: &mut Window, cx: &mut Context<Bar>| Bar {
        open: 0,
        menu: None,
        titles: Rc::default(),
        _changes: cx.observe_global::<Menus>(|_, cx| cx.notify()),
        beside: None,
    };
    cx.has_global::<Menus>().then(|| window.use_keyed_state("menu-bar", cx, bar))
}

/// The menu bar that Windows and Linux have in the window.
struct Bar {
    /// Which menu is open, while one is.
    open: usize,
    menu: menu::Open,
    /// Where the titles stand.
    titles: Rc<RefCell<Vec<Bounds<Pixels>>>>,
    _changes: Subscription,
    /// Hears the arrow keys that lead out of the open menu.
    beside: Option<Subscription>,
}

impl Bar {
    fn open(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.titles.borrow().get(i).copied() else { return };
        let menus = cx.global::<Menus>();
        let Some(top) = menus.model.menus.get(i) else { return };
        let entries: Vec<_> = top.items.iter().map(|e| in_window(e, &menus.commands)).collect();
        if entries.is_empty() {
            return;
        }
        self.open = i;
        menu::open(entries, At::Under(at), None, |bar: &mut Self| &mut bar.menu, self, window, cx);
        self.beside = self.menu.as_ref().map(|(menu, _)| {
            cx.subscribe_in(menu, window, |bar, _, event, window, cx| {
                let menu::Event::Beside { back } = event else { return };
                let menus = &cx.global::<Menus>().model.menus;
                let (many, step) = (menus.len(), if *back { menus.len() - 1 } else { 1 });
                let mut others = (1..many).map(|n| (bar.open + n * step) % many);
                // One without entries doesn't open.
                if let Some(next) = others.find(|i| !menus[*i].items.is_empty()) {
                    bar.open(next, window, cx);
                }
            })
        });
    }
}

impl Render for Bar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = *Theme::get(cx);
        let c = look.colors;
        let names: Vec<SharedString> = cx.global::<Menus>().model.menus.iter().map(|m| m.label.clone().into()).collect();
        self.titles.borrow_mut().resize(names.len(), Bounds::default());
        let open = self.menu.is_some().then_some(self.open);
        let titles = names.into_iter().enumerate().map(|(i, name)| {
            let (all, on) = (self.titles.clone(), open == Some(i));
            let place = canvas(
                move |bounds, _, _| {
                    if let Some(title) = all.borrow_mut().get_mut(i) {
                        *title = bounds;
                    }
                },
                |_, (), _, _| {},
            );
            let id = name.clone();
            div()
                .id(("menu-title", i))
                .debug_selector(move || id.to_string())
                .role(accesskit::Role::MenuItem)
                .aria_label(name.clone())
                .aria_expanded(on)
                .relative()
                .flex_none()
                .px(look.space.s2)
                .py(look.space.s1)
                .rounded(look.radius.control)
                .text_color(if on { c.text } else { c.text_muted })
                .map(|d| {
                    if on {
                        d.bg(c.pressed)
                    } else {
                        d.hover(|s| s.bg(c.hover).text_color(c.text))
                    }
                })
                .child(place.absolute().inset_0())
                .child(name)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |bar, _, window, cx| {
                        bar.open(i, window, cx);
                        // The title bar around it would take the press for the start of a drag, and the press the keyboard from the menu.
                        cx.stop_propagation();
                        window.prevent_default();
                    }),
                )
        });
        let titles: Vec<_> = titles.collect();
        // While a menu is open, the pointer over another title opens that one. The menu lies over the bar, so the bar listens for itself.
        let bar = cx.weak_entity();
        let follow = open.map(|open| {
            canvas(
                |_, _, _| {},
                move |_, (), window, _| {
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                        let Some(bar) = bar.upgrade().filter(|_| phase == DispatchPhase::Capture) else {
                            return;
                        };
                        let over = bar.read(cx).titles.borrow().iter().position(|t| t.contains(&event.position));
                        if let Some(over) = over.filter(|over| *over != open) {
                            bar.update(cx, |bar, cx| bar.open(over, window, cx));
                        }
                    });
                },
            )
        });
        div()
            .id("menu-bar")
            .role(accesskit::Role::MenuBar)
            .flex()
            .items_center()
            .h_full()
            .text_size(look.text.body.size)
            .line_height(look.text.body.line)
            .font_weight(FontWeight::MEDIUM)
            .children(titles)
            .children(follow.map(|f| f.absolute()))
            .children(menu::shown(&self.menu))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_of_a_menu_has_the_name_that_gpui_knows() {
        let written = |text: &str| Keys::read(text).map(|k| k.written("secondary"));
        // Each name that paddock-menu takes, with GPUI's own name beside it.
        let names = [
            ("- minus", "-"),
            ("plus =", "="),
            (", ", ","),
            (".", "."),
            ("/", "/"),
            (";", ";"),
            ("[", "["),
            ("]", "]"),
            ("\\", "\\"),
            ("'", "'"),
            ("`", "`"),
            ("Enter Return", "enter"),
            ("Tab", "tab"),
            ("Escape Esc", "escape"),
            ("Space", "space"),
            ("Backspace", "backspace"),
            ("Delete", "delete"),
            ("Insert", "insert"),
            ("Home", "home"),
            ("End", "end"),
            ("PageUp", "pageup"),
            ("PageDown", "pagedown"),
            ("Left ArrowLeft", "left"),
            ("Right ArrowRight", "right"),
            ("Up ArrowUp", "up"),
            ("Down ArrowDown", "down"),
            ("F1", "f1"),
            ("F24", "f24"),
            ("k K", "k"),
            ("7", "7"),
        ];
        for (ours, theirs) in names {
            for ours in ours.split_whitespace() {
                assert_eq!(written(&format!("Mod+{ours}")), Some(format!("secondary-{theirs}")), "{ours}");
            }
        }
        for (ours, theirs) in [("Alt Option", "alt"), ("Ctrl Control", "ctrl"), ("Meta Cmd Super", "cmd")] {
            for ours in ours.split_whitespace() {
                assert_eq!(written(&format!("{ours}+K")), Some(format!("{theirs}-k")), "{ours}");
            }
        }
        assert_eq!(written("Shift+Mod+F5").as_deref(), Some("secondary-shift-f5"));
        // Shift with these types another sign, and which one depends on the keyboard.
        for none in ["Mod+Shift+7", "Shift+/", "Mod+Nothing", ""] {
            assert_eq!(written(none), None, "{none}");
        }
    }
}
