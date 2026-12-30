//! The real "shown" test of a macOS 26 menu-bar item: ControlCenter draws every app's status items, and an item is on screen
//! when an on-screen window owned by the Control Center process carries the item's autosave name and has a size. A status item
//! that exists in the app but is not drawn on screen has no such window. The owner is matched by process id (the
//! owner's name is localized). Reading a window's name needs the system's window-name access; when the names are not readable
//! ([`Verdict::NamesUnreadable`]) the test cannot say and the caller falls back to the status item's own window (visible, not
//! occluded, sized). Pure: the windows are read elsewhere (`tray_platform`), so the judgement is testable on any OS.

use crate::tray::Shown;

/// One on-screen window as the window server lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    /// The owning process's id.
    pub owner_pid: i32,
    /// The window's name (the autosave name for a status item); `None` when the window server does not tell it.
    pub name: Option<String>,
    /// The window layer (`kCGWindowLayer`; the menu bar is 24, status items 25). Always readable, unlike the name.
    pub layer: i32,
    /// Width in points.
    pub width: f64,
    /// Height in points.
    pub height: f64,
}

/// What the list says about one autosave name.
#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    /// An on-screen Control Center window carries the name.
    Shown,
    /// Control Center's windows are named and none carries it.
    NotShown {
        /// How many on-screen Control Center windows there are.
        control_center_windows: usize,
    },
    /// No Control Center window has a readable name, so the list cannot say (window names need a permission this app may lack).
    NamesUnreadable,
}

/// Judges the item `autosave_name` against the on-screen `windows`.
pub fn judge(windows: &[Window], control_center_pid: i32, autosave_name: &str) -> Verdict {
    let cc: Vec<&Window> = windows.iter().filter(|w| w.owner_pid == control_center_pid).collect();
    if cc
        .iter()
        .any(|w| w.name.as_deref() == Some(autosave_name) && w.width > 0.0 && w.height > 0.0)
    {
        return Verdict::Shown;
    }
    if cc.iter().all(|w| w.name.is_none()) && !cc.is_empty() {
        return Verdict::NamesUnreadable;
    }
    Verdict::NotShown {
        control_center_windows: cc.len(),
    }
}

/// Whether the item `autosave_name` is on screen: the window list decides, and where it can't say, `own` does (the look at the status
/// item's own window).
pub fn item_shown(
    control_center_pid: Option<i32>,
    windows: Result<Vec<Window>, String>,
    autosave_name: &str,
    own: impl FnOnce() -> Shown,
) -> Shown {
    let Some(cc) = control_center_pid else {
        return Shown::No("ControlCenter is not running".to_string());
    };
    let windows = match windows {
        Ok(windows) => windows,
        Err(e) => return Shown::No(format!("the window list could not be read: {e}")),
    };
    match judge(&windows, cc, autosave_name) {
        Verdict::Shown => Shown::Yes,
        Verdict::NotShown { control_center_windows } => Shown::No(format!(
            "no on-screen Control Center window is named {autosave_name} ({control_center_windows} Control Center window(s); {} on screen)",
            owners_summary(&windows)
        )),
        Verdict::NamesUnreadable => own(),
    }
}

/// Facts about the item `autosave_name` for the log: what the window list says, and what the item's `own` window says.
pub fn item_detail(control_center_pid: Option<i32>, windows: Result<Vec<Window>, String>, autosave_name: &str, own: &Shown) -> String {
    let window = match own {
        Shown::Yes => "its own window is visible".to_string(),
        Shown::No(why) => format!("its own window: {why}"),
    };
    let named = windows.map_or_else(
        |e| format!("window list unreadable ({e})"),
        |w| match judge(&w, control_center_pid.unwrap_or(-1), autosave_name) {
            Verdict::Shown => "on-screen Control Center window named after it: yes".to_string(),
            Verdict::NotShown { control_center_windows } => {
                format!("on-screen Control Center window named after it: no ({control_center_windows} Control Center windows)")
            }
            Verdict::NamesUnreadable => "Control Center's window names are not readable".to_string(),
        },
    );
    format!("{named}; {window}")
}

/// Whether the window server lists a menu bar at all: a session can be without one (a guest at the login screen, a display asleep),
/// and then no app's status item shows, Dyno's or any other's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuBar {
    /// This many menu-bar-layer windows of other processes are listed.
    Present(usize),
    /// Windows are listed and none is at the menu-bar layer.
    Absent,
    /// No window is listed at all, so nothing can be said.
    Unreadable,
}

/// The window layer of the menu bar (`kCGMainMenuWindowLevel`). Layers, unlike names, are listed without Screen Recording access.
pub const MENUBAR_LAYER: i32 = 24;

/// Judges the menu bar from the on-screen windows: windows at the menu-bar layer that Dyno does not own (`own_pid`).
pub fn menubar(windows: &[Window], own_pid: i32) -> MenuBar {
    let bars = windows
        .iter()
        .filter(|w| w.layer == MENUBAR_LAYER && w.owner_pid != own_pid)
        .count();
    if bars > 0 {
        MenuBar::Present(bars)
    } else if windows.is_empty() {
        MenuBar::Unreadable
    } else {
        MenuBar::Absent
    }
}

impl MenuBar {
    /// For the log.
    pub fn describe(self) -> String {
        match self {
            MenuBar::Present(n) => format!("menu bar present ({n} window(s) at the menu-bar layer)"),
            MenuBar::Absent => "NO menu-bar-layer window is on screen (no app's menu-bar items can show)".to_string(),
            MenuBar::Unreadable => "menu bar unknown (the window list is empty)".to_string(),
        }
    }
}

/// How many windows are listed and how many different owners they have, for the log (no process names).
pub fn owners_summary(windows: &[Window]) -> String {
    let owners: std::collections::BTreeSet<i32> = windows.iter().map(|w| w.owner_pid).collect();
    format!("{} window(s) of {} process(es)", windows.len(), owners.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CC: i32 = 449;
    const NAME: &str = "net.decryptology.paddock.dyno.menubar.cpu-0";

    fn win(pid: i32, name: Option<&str>, w: f64) -> Window {
        Window {
            owner_pid: pid,
            layer: 25,
            name: name.map(str::to_string),
            width: w,
            height: 24.0,
        }
    }

    #[test]
    fn a_control_center_window_named_after_the_item_is_shown_whatever_language_the_owner_name_is() {
        // Only the pid identifies the owner: there is no owner name in the model at all.
        let list = [win(CC, Some(NAME), 40.0), win(7, None, 9.0)];
        assert_eq!(judge(&list, CC, NAME), Verdict::Shown);
    }

    #[test]
    fn an_item_without_such_a_window_is_not_shown_and_the_count_is_told() {
        let list = [win(CC, Some("com.apple.menuextra.clock"), 60.0)];
        assert_eq!(judge(&list, CC, NAME), Verdict::NotShown { control_center_windows: 1 });
    }

    #[test]
    fn a_window_of_another_process_or_without_size_does_not_count() {
        assert_ne!(judge(&[win(7, Some(NAME), 40.0)], CC, NAME), Verdict::Shown);
        assert_ne!(judge(&[win(CC, Some(NAME), 0.0)], CC, NAME), Verdict::Shown);
    }

    #[test]
    fn the_menu_bar_is_judged_from_the_window_layer_not_from_readable_names() {
        let at = |pid: i32, layer: i32, name: Option<&str>| Window {
            layer,
            ..win(pid, name, 1440.0)
        };
        // Names are not readable (no Screen Recording access): the layer still says there is a menu bar.
        let bar = [at(7, 24, None), at(8, 0, None), at(CC, 25, None)];
        assert_eq!(menubar(&bar, 99), MenuBar::Present(1));
        // A window at that layer that Dyno itself owns is not the menu bar.
        assert_eq!(menubar(&[at(99, 24, None), at(8, 0, None)], 99), MenuBar::Absent);
        assert_eq!(menubar(&[at(8, 0, Some("Dock")), at(CC, 25, Some(NAME))], 99), MenuBar::Absent);
        assert_eq!(menubar(&[], 99), MenuBar::Unreadable);
        assert!(MenuBar::Absent.describe().contains("NO menu-bar-layer"));
    }

    #[test]
    fn the_listing_is_counted_without_names() {
        let list = [win(1, None, 1.0), win(CC, None, 1.0), win(1, None, 1.0)];
        assert_eq!(owners_summary(&list), "3 window(s) of 2 process(es)");
        assert_eq!(owners_summary(&[]), "0 window(s) of 0 process(es)");
    }

    #[test]
    fn unnamed_control_center_windows_cannot_say() {
        assert_eq!(judge(&[win(CC, None, 40.0)], CC, "x"), Verdict::NamesUnreadable);
        assert_eq!(judge(&[], CC, "x"), Verdict::NotShown { control_center_windows: 0 });
    }

    #[test]
    fn the_window_list_decides_whether_an_item_is_shown_and_its_own_window_only_when_the_names_cannot_be_read() {
        let window = |name: Option<&str>| Window {
            owner_pid: 7,
            name: name.map(str::to_string),
            layer: 25,
            width: 20.0,
            height: 24.0,
        };
        let shown = |pid, windows, own: Shown| item_shown(pid, windows, "dyno-cpu", || own);
        let never = || Shown::No("not asked".into());
        assert_eq!(shown(Some(7), Ok(vec![window(Some("dyno-cpu"))]), never()), Shown::Yes);
        let reason = |s: Shown| match s {
            Shown::No(why) => why,
            Shown::Yes => panic!("shown"),
        };
        assert!(reason(shown(Some(7), Ok(vec![window(Some("other"))]), Shown::Yes)).contains("is named dyno-cpu"));
        assert!(reason(shown(None, Ok(vec![]), Shown::Yes)).contains("not running"));
        assert!(reason(shown(Some(7), Err("refused".into()), Shown::Yes)).contains("refused"));
        assert_eq!(shown(Some(7), Ok(vec![window(None)]), Shown::Yes), Shown::Yes);
        assert_eq!(reason(shown(Some(7), Ok(vec![window(None)]), never())), "not asked");
    }

    #[test]
    fn the_log_gets_what_the_list_and_the_items_own_window_say() {
        let own = Shown::No("occluded".into());
        let text = |windows| item_detail(Some(7), windows, "dyno-cpu", &own);
        assert_eq!(
            text(Ok(vec![])),
            "on-screen Control Center window named after it: no (0 Control Center windows); its own window: occluded"
        );
        assert!(text(Err("refused".into())).starts_with("window list unreadable (refused)"));
        assert!(item_detail(None, Ok(vec![]), "dyno-cpu", &Shown::Yes).ends_with("its own window is visible"));
    }
}
