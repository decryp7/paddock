//! What the tray (Windows notification area, Linux status notifier, macOS menu bar) shows and does: this module turns Pitwall's
//! [`TrayView`] into the shared one of `paddock_window` and says what each of Pitwall's own items means ([`act_of`]; Open is the shared
//! `pd.show`). What the tray shows is decided in `tray_model.rs`. Icons are the suite's pattern (`icons/tray/`): macOS template images
//! the system tints, and on Windows a light and a dark variant chosen from the taskbar's theme. Each state has its own shape, not only
//! its own colour.

use crate::quit::QuitChoice;
use crate::tray_model::{Entry, TrayAction, TrayState, TrayView};
use paddock_window::tray::{self as shell_tray, SHOW_ID};

/// The name of a state's icon in the shell's view (and back).
pub const fn icon_name(state: TrayState) -> &'static str {
    match state {
        TrayState::Idle => "idle",
        TrayState::Busy => "busy",
        TrayState::Paused => "paused",
        TrayState::Unavailable => "unavailable",
    }
}

/// The state an icon name stands for.
pub fn state_of(name: &str) -> Option<TrayState> {
    [TrayState::Idle, TrayState::Busy, TrayState::Paused, TrayState::Unavailable]
        .into_iter()
        .find(|s| icon_name(*s) == name)
}

/// The PNG bytes for a state: the macOS template image, or the light/dark variant for the taskbar.
pub fn icon_bytes(state: TrayState, dark_taskbar: bool) -> &'static [u8] {
    macro_rules! icons {
        ($($s:ident => $k:literal),*) => {
            match (state, dark_taskbar, cfg!(target_os = "macos")) {
                $(
                    (TrayState::$s, _, true) => include_bytes!(concat!("../icons/tray/macos/pitwall-tray-", $k, "-18ptTemplate@2x.png")),
                    (TrayState::$s, true, false) => include_bytes!(concat!("../icons/tray/windows/pitwall-tray-", $k, "-dark-32.png")),
                    (TrayState::$s, false, false) => include_bytes!(concat!("../icons/tray/windows/pitwall-tray-", $k, "-light-32.png")),
                )*
            }
        };
    }
    icons!(Idle => "normal", Busy => "busy", Paused => "paused", Unavailable => "error")
}

/// Whether the taskbar is dark (Windows reads the system setting; elsewhere dark, the common case for menu bars).
pub fn dark_taskbar() -> bool {
    #[cfg(windows)]
    {
        use winreg::enums::HKEY_CURRENT_USER;
        winreg::RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
            .and_then(|k| k.get_value::<u32, _>("SystemUsesLightTheme"))
            .map(|v| v == 0)
            .unwrap_or(true)
    }
    #[cfg(not(windows))]
    {
        true
    }
}

/// The shell's view of Pitwall's tray: the icon by name, the tooltip, and the menu with Open as the shell's own item.
pub fn shell_view(view: &TrayView) -> shell_tray::TrayView {
    let menu = view
        .entries
        .iter()
        .map(|e| match e {
            Entry::Status(text) => shell_tray::disabled(text),
            Entry::Separator => shell_tray::TrayEntry::Separator,
            Entry::Item { action, label, enabled } => {
                let id = if *action == TrayAction::Open { SHOW_ID } else { action.id() };
                shell_tray::TrayEntry::Item {
                    id: id.to_string(),
                    text: shell_tray::short(label),
                    enabled: *enabled,
                }
            }
        })
        .collect();
    shell_tray::TrayView::new(&view.tooltip, menu, icon_name(view.state))
}

/// What a chosen item means.
#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    /// Show the main window.
    Show,
    /// Quit: by the setting, or with this choice.
    Quit(Option<QuitChoice>),
    /// Ask the server this. A failure is only logged: the menu has no place for it.
    Server(&'static str, serde_json::Value),
}

/// What `action` means while serving is `paused` or not (the same item pauses and resumes).
pub fn act_of(action: TrayAction, paused: bool) -> Act {
    match action {
        TrayAction::Open => Act::Show,
        TrayAction::Quit => Act::Quit(None),
        TrayAction::QuitAndStop => Act::Quit(Some(QuitChoice::StopServing)),
        TrayAction::ToggleServing => Act::Server("set_serving", serde_json::json!({ "paused": !paused })),
        TrayAction::ReleaseMemory => Act::Server("release_memory", serde_json::Value::Null),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tray_model::TrayModel;

    const STATES: [TrayState; 4] = [TrayState::Idle, TrayState::Busy, TrayState::Paused, TrayState::Unavailable];

    #[test]
    fn every_state_has_an_icon_for_both_taskbars() {
        for state in STATES {
            for dark in [false, true] {
                let png = icon_bytes(state, dark);
                assert_eq!(&png[1..4], b"PNG", "{state:?}");
                assert!(image::load_from_memory(png).is_ok(), "{state:?} decodes");
            }
        }
    }

    #[test]
    fn the_states_have_different_pictures() {
        let all = STATES.map(|s| icon_bytes(s, true));
        for i in 0..all.len() {
            for j in i + 1..all.len() {
                assert_ne!(all[i], all[j], "{i} vs {j}");
            }
        }
    }

    #[test]
    fn each_item_means_one_thing_and_the_pause_item_turns_round() {
        let serving = |paused: bool| Act::Server("set_serving", serde_json::json!({ "paused": paused }));
        for paused in [false, true] {
            assert_eq!(act_of(TrayAction::ToggleServing, paused), serving(!paused));
            assert_eq!(act_of(TrayAction::Open, paused), Act::Show);
            assert_eq!(act_of(TrayAction::Quit, paused), Act::Quit(None), "the setting decides");
            assert_eq!(act_of(TrayAction::QuitAndStop, paused), Act::Quit(Some(QuitChoice::StopServing)));
            assert_eq!(
                act_of(TrayAction::ReleaseMemory, paused),
                Act::Server("release_memory", serde_json::Value::Null)
            );
        }
    }

    #[test]
    fn every_state_round_trips_through_its_icon_name() {
        for s in STATES {
            assert_eq!(state_of(icon_name(s)), Some(s));
        }
        assert_eq!(state_of("nonsense"), None);
    }

    /// The shell's menu rules hold for the view Pitwall draws (ids, depth, count), Open is the shell's own item and every
    /// other item comes back to one of Pitwall's actions.
    #[test]
    fn the_shell_view_is_valid_and_routes_the_items() {
        let view = shell_view(&TrayModel::new().view());
        assert_eq!(paddock_window::tray::validate(&view.menu), Ok(()));
        assert_eq!(view.icon, "unavailable");
        let ids: Vec<&str> = view
            .menu
            .iter()
            .filter_map(|e| match e {
                shell_tray::TrayEntry::Item { id, enabled: true, .. } => Some(id.as_str()),
                _ => None,
            })
            .collect();
        assert!(ids.contains(&SHOW_ID), "{ids:?}");
        for id in ids.iter().filter(|id| **id != SHOW_ID) {
            assert!(TrayAction::parse(id).is_some(), "{id} is one of Pitwall's actions");
            assert!(!id.starts_with("pd."), "{id} would be taken by the shell");
        }
    }
}
