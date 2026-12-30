//! The menu of the tray icons, as data: what stands in it, and what a chosen entry does. Every icon has the same menu. Whoever draws the
//! icons turns the [`Entry`] list into the system's menu and hands the id of the chosen entry to [`chosen`].

use crate::quit::{quit_label, QUIT_STOP_ID, QUIT_STOP_LABEL};
use crate::shell::Shell;
use crate::{power_menu, wol_menu};
use paddock_window::tray::{QUIT_ID, SHOW_ID};

/// One line of the menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    /// Something to choose, or a line of text when it is not `enabled`.
    Item {
        /// The id that [`chosen`] gets.
        id: String,
        /// The words.
        text: String,
        /// Whether it can be chosen.
        enabled: bool,
    },
    /// The same with a tick.
    Tick {
        /// The id that [`chosen`] gets.
        id: String,
        /// The words.
        text: String,
        /// Whether it can be chosen.
        enabled: bool,
        /// Whether the tick is set.
        checked: bool,
    },
    /// A line between two groups.
    Separator,
    /// A menu of its own.
    Submenu {
        /// Its id. It opens, so it is never chosen.
        id: String,
        /// The words.
        text: String,
        /// Whether it can be opened.
        enabled: bool,
        /// What is in it.
        entries: Vec<Entry>,
    },
}

impl Entry {
    fn item(id: &str, text: &str, enabled: bool) -> Entry {
        Entry::Item {
            id: id.into(),
            text: text.into(),
            enabled,
        }
    }

    fn tick(e: &power_menu::Entry) -> Entry {
        Entry::Tick {
            id: e.id.clone(),
            text: e.text.clone(),
            enabled: e.enabled,
            checked: e.checked,
        }
    }

    fn submenu(id: &str, text: &str, enabled: bool, entries: Vec<Entry>) -> Entry {
        Entry::Submenu {
            id: id.into(),
            text: text.into(),
            enabled,
            entries,
        }
    }
}

/// What the menu is made from. Each `set_` says whether that changed the menu.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Menus {
    power: Option<power_menu::Menu>,
    wol: Option<wol_menu::Menu>,
    keeps_measuring: bool,
}

impl Menus {
    fn set(&mut self, change: impl FnOnce(&mut Menus)) -> bool {
        let before = self.clone();
        change(self);
        *self != before
    }

    /// The Keep awake entries (`None`: there are none).
    pub fn set_power(&mut self, menu: Option<power_menu::Menu>) -> bool {
        self.set(|m| m.power = menu)
    }

    /// The computers to wake (`None`: there are none).
    pub fn set_wol(&mut self, menu: Option<wol_menu::Menu>) -> bool {
        self.set(|m| m.wol = menu)
    }

    /// Whether the agent goes on measuring after a plain Quit.
    pub fn set_keeps_measuring(&mut self, keeps: bool) -> bool {
        self.set(|m| m.keeps_measuring = keeps)
    }

    /// The menu, from top to bottom.
    pub fn entries(&self) -> Vec<Entry> {
        let mut menu = vec![Entry::item(SHOW_ID, "Open Dyno", true)];
        if let Some(power) = &self.power {
            menu.push(Entry::Separator);
            menu.extend(power_entries(power));
        }
        if let Some(wol) = &self.wol {
            let computers = wol.entries.iter().map(|e| Entry::item(&e.id, &e.text, e.enabled)).collect();
            menu.push(Entry::submenu("dy.wol", "Wake device", true, computers));
        }
        menu.push(Entry::Separator);
        menu.push(Entry::item(QUIT_ID, quit_label(self.keeps_measuring), true));
        menu.push(Entry::item(QUIT_STOP_ID, QUIT_STOP_LABEL, true));
        menu
    }
}

fn power_entries(power: &power_menu::Menu) -> Vec<Entry> {
    let items = |list: &[power_menu::Entry]| list.iter().map(|e| Entry::item(&e.id, &e.text, e.enabled)).collect::<Vec<_>>();
    let mut out = Vec::new();
    if let Some(header) = &power.countdown_header {
        out.push(Entry::item("dy.awake.idle-header", header, false));
        out.extend(items(&power.countdown));
    }
    if let Some(header) = &power.header {
        out.push(Entry::item("dy.awake.header", header, false));
    }
    if !power.entries.is_empty() {
        let mut keep: Vec<Entry> = power.entries.iter().map(Entry::tick).collect();
        keep.push(Entry::Separator);
        keep.push(Entry::tick(&power.display));
        for (id, title, list) in [
            ("dy.awake.busy", "While busy", &power.busy),
            ("dy.awake.prog", "Until a program quits", &power.programs),
        ] {
            keep.push(Entry::submenu(id, title, !list.is_empty(), items(list)));
        }
        out.push(Entry::submenu("dy.awake", "Keep awake", true, keep));
    }
    out
}

/// What the window layer does for a chosen entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// Show the main window.
    Open,
    /// Quit; the agent goes on when a service runs it.
    Quit,
    /// Quit and stop the agent ([`crate::quit::quit_and_stop`]).
    QuitAndStop,
}

/// The entry `id` was chosen. What the shell can do itself (Keep awake, wake a computer) is asked of the agent here; for the rest the
/// answer says what the window layer does.
pub fn chosen(id: &str, shell: &Shell) -> Option<Act> {
    match id {
        SHOW_ID => Some(Act::Open),
        QUIT_ID => Some(Act::Quit),
        QUIT_STOP_ID => Some(Act::QuitAndStop),
        _ => {
            // Each takes only the ids of its own menu.
            shell.power_menu_chosen(id);
            shell.wol_menu_chosen(id);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn power(id: &str) -> power_menu::Entry {
        power_menu::Entry {
            id: id.into(),
            text: format!("text of {id}"),
            enabled: true,
            checked: id == "ticked",
        }
    }

    fn keep_awake() -> power_menu::Menu {
        power_menu::Menu {
            header: Some("Keeping awake".into()),
            entries: vec![power("ticked"), power("other")],
            display: power("display"),
            busy: vec![power("busy")],
            programs: vec![],
            countdown: vec![power("cancel")],
            countdown_header: Some("Will sleep in 0:48".into()),
        }
    }

    /// The menu as lines: the depth, the words, and what is special about the line.
    fn lines(entries: &[Entry], depth: usize) -> Vec<String> {
        let pad = "  ".repeat(depth);
        entries
            .iter()
            .flat_map(|e| match e {
                Entry::Item { text, enabled, .. } => vec![format!("{pad}{text}{}", if *enabled { "" } else { " (grey)" })],
                Entry::Tick { text, checked, .. } => vec![format!("{pad}[{}] {text}", if *checked { "x" } else { " " })],
                Entry::Separator => vec![format!("{pad}--")],
                Entry::Submenu {
                    text, enabled, entries, ..
                } => std::iter::once(format!("{pad}{text} >{}", if *enabled { "" } else { " (grey)" }))
                    .chain(lines(entries, depth + 1))
                    .collect(),
            })
            .collect()
    }

    #[test]
    fn the_plain_menu_opens_and_quits() {
        let plain = Menus::default().entries();
        assert_eq!(lines(&plain, 0), ["Open Dyno", "--", "Quit Dyno", "Quit and stop measuring"]);
    }

    #[test]
    fn the_whole_menu_stands_in_its_order() {
        let mut menus = Menus::default();
        assert!(menus.set_power(Some(keep_awake())));
        assert!(menus.set_wol(Some(wol_menu::Menu {
            entries: vec![wol_menu::Entry {
                id: "dy.wol.1".into(),
                text: "NAS".into(),
                enabled: false,
            }],
        })));
        assert!(menus.set_keeps_measuring(true));
        assert_eq!(
            lines(&menus.entries(), 0),
            [
                "Open Dyno",
                "--",
                "Will sleep in 0:48 (grey)",
                "text of cancel",
                "Keeping awake (grey)",
                "Keep awake >",
                "  [x] text of ticked",
                "  [ ] text of other",
                "  --",
                "  [ ] text of display",
                "  While busy >",
                "    text of busy",
                "  Until a program quits > (grey)",
                "Wake device >",
                "  NAS (grey)",
                "--",
                "Quit Dyno (keeps measuring)",
                "Quit and stop measuring",
            ]
        );
    }

    /// With the submenu switched off a countdown still shows its line and the way to stop it.
    #[test]
    fn a_countdown_shows_without_the_keep_awake_submenu() {
        let mut menus = Menus::default();
        menus.set_power(Some(power_menu::Menu {
            header: None,
            entries: vec![],
            ..keep_awake()
        }));
        let shown = lines(&menus.entries(), 0);
        assert_eq!(shown[..4], ["Open Dyno", "--", "Will sleep in 0:48 (grey)", "text of cancel"]);
        assert!(!shown.iter().any(|l| l.contains("Keep awake")), "{shown:?}");
    }

    #[test]
    fn only_a_real_change_draws_the_menu_again() {
        let mut menus = Menus::default();
        assert!(!menus.set_keeps_measuring(false) && !menus.set_power(None) && !menus.set_wol(None));
        assert!(menus.set_keeps_measuring(true) && !menus.set_keeps_measuring(true));
        assert!(menus.set_power(Some(keep_awake())) && !menus.set_power(Some(keep_awake())));
    }
}
