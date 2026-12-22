//! Every command once: its id, menu text, key and place. The macOS menu bar, the in-window menu bar, the key bindings and the
//! panel menus all come from here, through Paddock's own menu model (`paddock_menu`).

use gpui::{Action, App, KeyBinding, Menu, MenuItem, OsAction, SystemMenuType};
use gpui_kit::component::input;
use paddock_menu::model::{Entry, Item, MenuRole, NativeMenuEntry, NativeMenuModel, NativeTopMenu, QUIT_COMMAND, parse};
use paddock_menu::native::{NativeNode, Predefined, native_spec};

pub const APP_NAME: &str = "Paddock trial";

/// The one action of the app: run the command with this id. A command on a view carries it after a colon.
#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = trial, no_json)]
pub struct Command {
    pub id: String,
}

impl Command {
    pub fn new(id: impl Into<String>) -> Self {
        Self { id: id.into() }
    }

    /// The command and the view it is for.
    pub fn parts(&self) -> (&str, Option<&str>) {
        self.id.split_once(':').map_or((&self.id, None), |(c, v)| (c, Some(v)))
    }
}

pub const ABOUT: &str = "app.about";
pub const CLOSE: &str = "window.close";
pub const RENAME: &str = "view.rename";
pub const RESET: &str = "layout.reset";
pub const DARK: &str = "view.dark";
pub const IN_WINDOW_MENU: &str = "view.in-window-menu";
pub const TRAY_BUSY: &str = "view.tray-busy";
pub const SHOW_VIEW: &str = "view.show";
pub const POP_OUT: &str = "view.pop-out";
pub const FLOAT: &str = "view.float";
pub const AUTO_HIDE: &str = "view.auto-hide";
pub const DOCK: &str = "view.dock";
/// Opens a page in its own window.
pub const PAGE: &str = "page.open";
/// Shows every tile of Dyno's dashboard as ready, waiting, empty or failed.
pub const DYNO_STATE: &str = "dyno.state";
pub const SPLIT: &str = "view.split";

/// What the menus show as checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Checks {
    pub dark: bool,
    pub in_window_menu: bool,
    pub tray_busy: bool,
}

const KEYS: &[(&str, &str)] = &[
    (QUIT_COMMAND, "Mod+Q"),
    (CLOSE, "Mod+W"),
    (RENAME, "Mod+R"),
    (DARK, "Mod+D"),
    ("view.pop-out:live", "Mod+Shift+L"),
    ("view.dock:live", "Mod+Shift+K"),
];

fn item(id: &str, label: &str, checked: Option<bool>) -> NativeMenuEntry {
    let keybinding = KEYS.iter().find(|(k, _)| *k == id).map(|(_, b)| (*b).to_string());
    NativeMenuEntry::Item {
        id: id.into(),
        label: label.into(),
        keybinding,
        checked,
        enabled: true,
    }
}

fn menu(id: &str, label: &str, items: Vec<NativeMenuEntry>) -> NativeTopMenu {
    NativeTopMenu {
        id: id.into(),
        label: label.into(),
        items,
    }
}

/// The menus as Paddock's UI would send them.
pub fn model(checks: Checks) -> NativeMenuModel {
    use NativeMenuEntry::{Separator, Submenu};
    let pages = crate::pages::PAGES.iter().map(|p| item(&format!("{PAGE}:{}", p.id), p.title, None));
    let states = ["ready", "loading", "empty", "error"].map(|s| item(&format!("{DYNO_STATE}:{s}"), &format!("Tiles: {s}"), None));
    let pages = pages
        .chain([
            Separator,
            Submenu {
                label: "Dyno states".into(),
                items: states.into(),
            },
        ])
        .collect();
    let show = crate::panel::VIEWS
        .iter()
        .map(|v| item(&format!("{SHOW_VIEW}:{}", v.id), v.title, None))
        .collect();
    NativeMenuModel {
        menus: vec![
            menu(
                "app",
                APP_NAME,
                vec![
                    item(ABOUT, "About Paddock trial", None),
                    item(QUIT_COMMAND, "Quit Paddock trial", None),
                ],
            ),
            menu(
                "file",
                "File",
                vec![
                    item(RENAME, "Rename live view...", None),
                    Separator,
                    item(CLOSE, "Close window", None),
                ],
            ),
            menu(
                "view",
                "View",
                vec![
                    Submenu {
                        label: "Show view".into(),
                        items: show,
                    },
                    Separator,
                    item("view.pop-out:live", "Pop out live view", None),
                    item("view.dock:live", "Dock live view", None),
                    item(RESET, "Reset layout...", None),
                    Separator,
                    item(DARK, "Dark theme", Some(checks.dark)),
                    item(IN_WINDOW_MENU, "Menu bar in the window", Some(checks.in_window_menu)),
                    item(TRAY_BUSY, "Busy tray icon", Some(checks.tray_busy)),
                ],
            ),
            menu("pages", "Pages", pages),
        ],
    }
}

/// `Mod+Shift+L` in GPUI's words (`secondary` is Cmd on macOS and Ctrl elsewhere).
fn gpui_keys(binding: &str) -> String {
    binding.replace("Mod", "secondary").replace('+', "-").to_lowercase()
}

pub fn bind_keys(cx: &mut App) {
    let mut bindings = Vec::new();
    for (id, keys) in KEYS {
        match KeyBinding::load(&gpui_keys(keys), Box::new(Command::new(*id)), None, false, None, cx) {
            Ok(b) => bindings.push(b),
            Err(e) => log::error!("the key of {id} does not work: {e}"),
        }
    }
    cx.bind_keys(bindings);
}

fn action(i: &Item) -> MenuItem {
    MenuItem::Action {
        name: i.label.clone().into(),
        action: Box::new(Command::new(&i.id)),
        os_action: None,
        checked: i.checked == Some(true),
        disabled: !i.enabled,
    }
}

fn standard(p: Predefined) -> MenuItem {
    match p {
        Predefined::Services => MenuItem::os_submenu("Services", SystemMenuType::Services),
        Predefined::Hide => MenuItem::action("Hide Paddock trial", Command::new("app.hide")),
        Predefined::HideOthers => MenuItem::action("Hide others", Command::new("app.hide-others")),
        Predefined::ShowAll => MenuItem::action("Show all", Command::new("app.show-all")),
        Predefined::Undo => MenuItem::os_action("Undo", input::Undo, OsAction::Undo),
        Predefined::Redo => MenuItem::os_action("Redo", input::Redo, OsAction::Redo),
        Predefined::Cut => MenuItem::os_action("Cut", input::Cut, OsAction::Cut),
        Predefined::Copy => MenuItem::os_action("Copy", input::Copy, OsAction::Copy),
        Predefined::Paste => MenuItem::os_action("Paste", input::Paste, OsAction::Paste),
        Predefined::SelectAll => MenuItem::os_action("Select all", input::SelectAll, OsAction::SelectAll),
        Predefined::Minimize => MenuItem::action("Minimize", Command::new("window.minimize")),
        Predefined::Zoom => MenuItem::action("Zoom", Command::new("window.zoom")),
    }
}

fn node(n: &NativeNode) -> MenuItem {
    match n {
        NativeNode::Item(i) => action(i),
        NativeNode::Header(h) => action(&Item {
            id: "none".into(),
            label: h.clone(),
            accelerator: None,
            checked: None,
            enabled: false,
        }),
        NativeNode::Separator => MenuItem::Separator,
        NativeNode::Predefined(p) => standard(*p),
        NativeNode::Submenu { label, items, .. } => MenuItem::Submenu(Menu::new(label.clone()).items(items.iter().map(node))),
    }
}

/// The macOS menu bar.
pub fn menu_bar(checks: Checks) -> Vec<Menu> {
    let model = parse(model(checks)).unwrap_or_default();
    native_spec(&model, APP_NAME)
        .iter()
        .filter_map(|n| match node(n) {
            MenuItem::Submenu(m) => Some(m),
            _ => None,
        })
        .collect()
}

/// The menu bar inside the window (Windows and Linux; on macOS on request, to see it).
pub fn in_window_menus(checks: Checks) -> Vec<Menu> {
    fn entry(e: &Entry) -> MenuItem {
        match e {
            Entry::Item(i) => action(i),
            Entry::Separator => MenuItem::Separator,
            Entry::Header(h) => node(&NativeNode::Header(h.clone())),
            Entry::Submenu(label, items) => MenuItem::Submenu(Menu::new(label.clone()).items(items.iter().map(entry))),
        }
    }
    let model = parse(model(checks)).unwrap_or_default();
    let name = |role: MenuRole, label: &str| {
        if role == MenuRole::App {
            "App".to_string()
        } else {
            label.to_string()
        }
    };
    model
        .menus
        .iter()
        .map(|m| Menu::new(name(m.role, &m.label)).items(m.items.iter().map(entry)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_model_passes_paddocks_checks_and_quit_is_last_in_the_app_menu() {
        assert!(parse(model(Checks::default())).is_ok());
        let bar = menu_bar(Checks::default());
        assert_eq!(
            bar.iter().map(|m| m.name.to_string()).collect::<Vec<_>>(),
            [APP_NAME, "File", "Edit", "View", "Pages", "Window"]
        );
        let Some(MenuItem::Action { name, .. }) = bar[0].items.last() else {
            panic!("the last item is not an action")
        };
        assert_eq!(name.as_ref(), "Quit Paddock trial");
    }

    #[test]
    fn keys_are_written_the_gpui_way() {
        assert_eq!(gpui_keys("Mod+Shift+L"), "secondary-shift-l");
    }
}
