//! The menus and the command palette: which lines there are says `debrief_view`, and what a line does stands here.

use super::desk;
use super::Main;
use crate::pages::{self, PAGES};
use crate::window_manager;
use crate::windows::MAIN;
use debrief_view::commands;
use debrief_view::menus::{self as logic, Known, Line, Page, SourceColours, State};
use gpui::{App, Context, Window};
use paddock_desktop::menus::{self, Command, Entry, Menu};
use paddock_desktop::notices::{self, NewNotice, NoticeScope, NoticeSeverity};
use paddock_desktop::windows;
use std::collections::BTreeSet;

const NAME: &str = "Debrief";
/// What a message about a command is about, and where it comes from.
const COMMANDS: &str = "commands";

/// Gives the kit the menus as they are for the window in front. Call it when that window, its pages, its title or the recent files changed.
pub fn refresh(cx: &mut App) {
    let (menus, _) = all(cfg!(target_os = "macos"), cx);
    if let Err(e) = menus::set(NAME, menus, cx) {
        log::error!("the menus stay as they were: {e}");
    }
}

/// All menus, and the names of what is in them. `mac`: the menu bar is the one of macOS.
pub(super) fn all(mac: bool, cx: &App) -> (Vec<Menu>, BTreeSet<String>) {
    let app = desk::app(cx);
    let (front, listed) = (desk::front(cx), window_manager::list(app));
    let open = desk::main(front, cx).map(|main| main.read(cx).open_pages(cx)).unwrap_or_default();
    let pages: Vec<Page<'_>> = PAGES
        .iter()
        .map(|page| Page {
            id: page.id,
            title: page.title,
            place: page.menu,
            plugin: page.plugin(),
            open: open.contains(page.id),
        })
        .collect();
    let windows: Vec<_> = listed
        .iter()
        .map(|w| (w.label.as_str(), w.title.as_str(), w.label == front))
        .collect();
    let recent = crate::recent::recents(app).list();
    let projects: Vec<_> = recent.projects.iter().map(|p| (p.path.as_str(), p.name.as_str())).collect();
    let files: Vec<_> = recent.files.iter().map(|f| f.path.as_str()).collect();
    let state = State {
        command: &known,
        pages: &pages,
        explorer: false,
        look: None,
        dark: None,
        colours: SourceColours::default(),
        perspective: None,
        utc: false,
        marked_only: false,
        undo: None,
        redo: None,
        windows: &windows,
        popouts: &[],
        projects: &projects,
        files: &files,
        mac,
    };
    let mut names = BTreeSet::new();
    let mut all: Vec<Menu> = logic::menus(&state)
        .into_iter()
        .map(|menu| Menu::new(menu.id, menu.label, entries(menu.lines, &mut names)))
        .collect();
    all.push(others(&mut names));
    (all, names)
}

/// A command that the kit has itself isn't there twice.
fn known(id: &str) -> Option<Known> {
    commands::known(id).filter(|_| id != KIT_PALETTE)
}

/// The kit's own line for this stands in "View".
const KIT_PALETTE: &str = "palette.open";

/// The commands that no menu has, for the palette, each group with its name.
fn others(names: &mut BTreeSet<String>) -> Menu {
    let mut groups: Vec<(&str, Vec<Entry>)> = Vec::new();
    for command in commands::all().filter(|c| c.id != KIT_PALETTE) {
        if !names.insert(command.id.to_string()) {
            continue;
        }
        let entry = Entry::from(one(command.id.into(), command.title.into(), command.keys.map(Into::into), None));
        match groups.iter_mut().find(|(group, _)| *group == command.group) {
            Some((_, entries)) => entries.push(entry),
            None => groups.push((command.group, vec![entry])),
        }
    }
    // One menu for all: the kit takes 16, and the palette names the submenu that a command stands in.
    let groups = groups
        .into_iter()
        .map(|(group, entries)| Entry::Submenu(group.to_string(), entries));
    Menu::new("palette", "Commands", groups).in_palette()
}

fn entries(lines: Vec<Line>, names: &mut BTreeSet<String>) -> Vec<Entry> {
    let mut all = Vec::new();
    for line in lines {
        match line {
            Line::Do { id, label, keys, on } => {
                names.insert(id.clone());
                all.push(one(id, label, keys, on).into());
            }
            Line::Menu(menu) => all.push(Entry::Submenu(menu.label, entries(menu.lines, names))),
            // The kit's menus have no headings, so each group is a menu of its own.
            Line::Group { label, lines } => all.push(Entry::Submenu(label, entries(lines, names))),
            Line::Rule => all.push(Entry::Separator),
        }
    }
    all
}

/// The name of a line can hold a path, and a name for the kit has only plain letters. So the kit gets its place in the list of recent files.
fn one(id: String, label: String, keys: Option<String>, on: Option<bool>) -> Command {
    if id == "app.quit" {
        return Command::quit(label, windows::quit);
    }
    let name = if id.starts_with(RECENT) {
        format!("{RECENT}{:016x}", hash(&id))
    } else {
        id.clone()
    };
    let said = label.clone();
    let mut command = Command::new(name, label, move |cx| run(&id, &said, cx));
    if let Some(keys) = keys {
        command = command.keys(keys);
    }
    match on {
        Some(on) => command.checked(on),
        None => command,
    }
}

const RECENT: &str = "recent:";

fn hash(text: &str) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// Does what this line of a menu says, in the window in front.
pub(super) fn run(id: &str, label: &str, cx: &mut App) {
    let page = id.strip_prefix("view:").or_else(|| pages::shown_by(id));
    if let Some(page) = page.map(str::to_string) {
        return in_front(cx, move |main, window, cx| main.show(&page, window, cx));
    }
    if let Some(window) = id.strip_prefix("win:") {
        let shown = window_manager::reveal(desk::app(cx), window);
        return failed(label, shown.err().map(|e| e.to_string()), cx);
    }
    match id {
        "window.new" => {
            let opened = window_manager::open_new(desk::app(cx), Vec::new());
            failed(label, opened.err().map(|e| format!("{e:#}")), cx);
        }
        "window.close" => {
            if let Some(window) = cx.active_window() {
                windows::ask_to_close(window, cx);
            }
        }
        "window.next" => next_window(cx),
        "window.layout.reset" | "view.resetLayout" => in_front(cx, Main::reset),
        _ => tell(NoticeSeverity::Info, commands::not_yet(label), cx),
    }
}

/// The main window in front, drawn when it is hidden: a menu of macOS works without a window too.
fn in_front(cx: &mut App, act: impl FnOnce(&mut Main, &mut Window, &mut Context<Main>) + 'static) {
    let front = desk::front(cx).to_string();
    let Some(showing) = desk::show(&front, cx) else {
        return log::warn!("a command found no main window");
    };
    cx.spawn(async move |cx| {
        // The kit has told the person when the window didn't open.
        let Ok(window) = showing.await else { return };
        cx.update(|cx| {
            let Some(main) = desk::main(&front, cx) else { return };
            // A window that closes just now needs nothing any more.
            gpui::if_there(window.update(cx, |_, window, cx| main.update(cx, |main, cx| act(main, window, cx))));
        });
    })
    .detach();
}

fn next_window(cx: &mut App) {
    let app = desk::app(cx);
    let all: Vec<String> = window_manager::list(app).into_iter().map(|w| w.label).collect();
    let here = all.iter().position(|label| label == desk::front(cx)).unwrap_or_default();
    let next = all.get((here + 1) % all.len().max(1)).map_or(MAIN, String::as_str);
    let shown = window_manager::reveal(app, next);
    failed("Switch to next window", shown.err().map(|e| e.to_string()), cx);
}

pub(super) fn failed(label: &str, why: Option<String>, cx: &mut App) {
    if let Some(why) = why {
        log::error!("the command {label:?} failed: {why}");
        tell(NoticeSeverity::Error, why, cx);
    }
}

pub(super) fn tell(severity: NoticeSeverity, text: String, cx: &mut App) {
    notices::post(
        NewNotice::new(format!("command:{text}"), COMMANDS, severity, text, NoticeScope::App),
        cx,
    );
}
