//! The menu of the tray icons, as data: what stands in it, and what a chosen entry does. Every icon has the same menu. Whoever draws the
//! icons hands the id of a chosen entry to [`chosen`].

use crate::quit::{quit_label, QUIT_STOP_ID, QUIT_STOP_LABEL};
use crate::shell::Shell;
use crate::{power_menu, wol_menu};
use paddock_desktop::tray::{disabled, item, submenu, TrayEntry, QUIT_ID, SHOW_ID};

/// What the menu is made from. Each `set_` says whether that changed the menu.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Menus {
    power: Option<power_menu::Menu>,
    wol: Option<wol_menu::Menu>,
    /// `None`: not known yet.
    keeps_measuring: Option<bool>,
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
        self.set(|m| m.keeps_measuring = Some(keeps))
    }

    /// The menu, from top to bottom.
    pub fn entries(&self) -> Vec<TrayEntry> {
        let mut menu = vec![item(SHOW_ID, "Open Dyno")];
        if let Some(power) = &self.power {
            menu.push(TrayEntry::Separator);
            menu.extend(power_entries(power));
        }
        if let Some(wol) = &self.wol {
            let computers = wol
                .entries
                .iter()
                .map(|e| if e.enabled { item(&e.id, &e.text) } else { disabled(&e.text) });
            menu.push(submenu("Wake device", computers.collect()));
        }
        menu.push(TrayEntry::Separator);
        menu.push(item(QUIT_ID, quit_label(self.keeps_measuring)));
        menu.push(item(QUIT_STOP_ID, QUIT_STOP_LABEL));
        menu
    }
}

fn power_entries(power: &power_menu::Menu) -> Vec<TrayEntry> {
    fn plain(e: &power_menu::Entry) -> TrayEntry {
        if e.enabled {
            item(&e.id, &e.text)
        } else {
            disabled(&e.text)
        }
    }
    let tick = |e: &power_menu::Entry| TrayEntry::Check {
        id: e.id.clone(),
        text: e.text.clone(),
        enabled: e.enabled,
        checked: e.checked,
    };
    let mut out = Vec::new();
    if let Some(header) = &power.countdown_header {
        out.push(disabled(header));
        out.extend(power.countdown.iter().map(plain));
    }
    out.extend(power.header.as_deref().map(disabled));
    if !power.entries.is_empty() {
        let mut keep: Vec<_> = power.entries.iter().map(tick).collect();
        keep.push(TrayEntry::Separator);
        keep.push(tick(&power.display));
        for (title, list) in [("While busy", &power.busy), ("Until a program quits", &power.programs)] {
            keep.push(if list.is_empty() {
                disabled(title)
            } else {
                submenu(title, list.iter().map(plain).collect())
            });
        }
        out.push(submenu("Keep awake", keep));
    }
    out
}

/// What the program does for a chosen entry that is not the shell's. "Open Dyno" and "Quit" are the tray's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// Show the main window: the shell has sent it to a page.
    Open,
    /// Quit and stop the agent (`crate::app::quit_and_stop`).
    QuitAndStop,
}

/// The entry `id` was chosen. What the shell can do itself (Keep awake, wake a computer) is asked of the agent here; for the rest the
/// answer says what the program does.
pub fn chosen(id: &str, shell: &Shell) -> Option<Act> {
    if id == QUIT_STOP_ID {
        return Some(Act::QuitAndStop);
    }
    // Each takes only the ids of its own menu.
    shell.power_menu_chosen(id);
    shell.wol_menu_chosen(id);
    (id == wol_menu::MANAGE).then_some(Act::Open)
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
    fn lines(entries: &[TrayEntry], depth: usize) -> Vec<String> {
        let pad = "  ".repeat(depth);
        entries
            .iter()
            .flat_map(|e| match e {
                TrayEntry::Item { text, enabled, .. } => vec![format!("{pad}{text}{}", if *enabled { "" } else { " (grey)" })],
                TrayEntry::Check { text, checked, .. } => vec![format!("{pad}[{}] {text}", if *checked { "x" } else { " " })],
                TrayEntry::Separator => vec![format!("{pad}--")],
                TrayEntry::Submenu { text, items } => std::iter::once(format!("{pad}{text} >")).chain(lines(items, depth + 1)).collect(),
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
                "  Until a program quits (grey)",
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
        assert!(!menus.set_power(None) && !menus.set_wol(None));
        assert!(menus.set_keeps_measuring(false) && !menus.set_keeps_measuring(false));
        assert!(menus.set_keeps_measuring(true) && !menus.set_keeps_measuring(true));
        assert!(menus.set_power(Some(keep_awake())) && !menus.set_power(Some(keep_awake())));
    }
}
