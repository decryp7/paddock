//! What the tray (Windows notification area, macOS menu bar, Linux status notifier) shows and does: an icon that says whether there is
//! something unseen, a tooltip with the counts and, on a right click, a menu with the unseen releases and quick actions. A left click
//! opens a small window next to the icon that closes when it loses focus.
//!
//! Closing the main window keeps Spotter in the tray; only Quit ends it. Without a tray (some Linux desktops) closing the window quits.

use spotter_engine::view::WatchSummary;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const OPEN: &str = "open";
const QUIT: &str = "quit";
const CHECK_ALL: &str = "check-all";
const PAUSE: &str = "pause";
const RESUME: &str = "resume";
const WATCH_PREFIX: &str = "watch:";

/// The popup's size in logical pixels (the height is replaced by the content's height once the page reports it).
pub const POPUP_SIZE: (f64, f64) = (360.0, 440.0);
/// The shortest and tallest the popup gets when it is fitted to its content, in logical pixels.
pub const POPUP_HEIGHT_RANGE: (f64, f64) = (120.0, 520.0);
/// How many unseen releases the right-click menu lists.
const MENU_WATCHES: usize = 8;
/// A click on the icon within this time after the popup lost focus is the click that closed it, not a new one.
const REOPEN_GUARD: Duration = Duration::from_millis(350);

/// What the tray icon shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayState {
    /// Nothing unseen.
    Normal,
    /// At least one unseen release.
    New,
}

/// The icon state for the current watches.
pub fn tray_state(watches: &[WatchSummary]) -> TrayState {
    if watches.iter().any(|w| w.unseen && !w.paused) {
        TrayState::New
    } else {
        TrayState::Normal
    }
}

/// The tooltip: a summary line.
pub fn tooltip(watches: &[WatchSummary]) -> String {
    let unseen = watches.iter().filter(|w| w.unseen).count();
    let problems = watches
        .iter()
        .filter(|w| !w.paused && matches!(w.status, spotter_core::state::WatchStatus::NeedsYou(_)))
        .count();
    let mut s = match (watches.len(), unseen) {
        (0, _) => "Spotter - no watches yet".to_string(),
        (n, 0) => format!("Spotter - {n} watch{}, nothing new", if n == 1 { "" } else { "es" }),
        (_, u) => format!("Spotter - {u} new release{}", if u == 1 { "" } else { "s" }),
    };
    if problems > 0 {
        s.push_str(&format!(", {problems} need{} you", if problems == 1 { "s" } else { "" }));
    }
    s
}

/// The icon for a state (PNG bytes built into the app): template images on macOS (the system tints them), a light
/// and a dark variant on Windows and Linux chosen from the taskbar's theme.
pub fn icon_bytes(state: TrayState, dark_taskbar: bool) -> &'static [u8] {
    macro_rules! icons {
        ($($s:ident => $k:literal),*) => {
            match (state, dark_taskbar, cfg!(target_os = "macos")) {
                $(
                    (TrayState::$s, _, true) => include_bytes!(concat!("../icons/tray/spotter-tray-", $k, "-18ptTemplate@2x.png")),
                    (TrayState::$s, true, false) => include_bytes!(concat!("../icons/tray/spotter-tray-", $k, "-dark-32.png")),
                    (TrayState::$s, false, false) => include_bytes!(concat!("../icons/tray/spotter-tray-", $k, "-light-32.png")),
                )*
            }
        };
    }
    icons!(Normal => "normal", New => "new")
}

/// Whether the Windows taskbar is dark (read-only registry lookup; dark when unknown, the Windows 11 default).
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

/// One entry of the right-click menu, before it becomes a native menu (so the content is testable).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuEntry {
    /// A disabled line of text.
    Header(String),
    /// A separator.
    Separator,
    /// A clickable item: id, label.
    Item(String, String),
}

/// The menu for the current watches; `paused` is whether notifications are paused.
pub fn menu_model(watches: &[WatchSummary], paused: bool) -> Vec<MenuEntry> {
    let mut m = vec![MenuEntry::Header(tooltip(watches)), MenuEntry::Separator];
    let unseen: Vec<&WatchSummary> = watches.iter().filter(|w| w.unseen).collect();
    for w in unseen.iter().take(MENU_WATCHES) {
        let version = w.latest.as_ref().map_or("", |l| l.version.as_str());
        m.push(MenuEntry::Item(format!("{WATCH_PREFIX}{}", w.id), format!("{} {version}", w.name)));
    }
    if unseen.len() > MENU_WATCHES {
        m.push(MenuEntry::Header(format!("and {} more", unseen.len() - MENU_WATCHES)));
    }
    if !unseen.is_empty() {
        m.push(MenuEntry::Separator);
    }
    m.push(MenuEntry::Item(CHECK_ALL.into(), "Check all now".into()));
    if paused {
        m.push(MenuEntry::Item(RESUME.into(), "Resume notifications".into()));
    } else {
        m.push(MenuEntry::Item(PAUSE.into(), "Pause notifications for 1 hour".into()));
    }
    m.push(MenuEntry::Separator);
    m.push(MenuEntry::Item(OPEN.into(), "Open Spotter".into()));
    m.push(MenuEntry::Item(QUIT.into(), "Quit Spotter".into()));
    m
}

/// The watch id of a menu item id from [`menu_model`].
pub fn watch_of_item(id: &str) -> Option<&str> {
    id.strip_prefix(WATCH_PREFIX)
}

/// How long "Pause notifications for 1 hour" pauses.
const PAUSE_MINUTES: u32 = 60;

/// What a click on an item of [`menu_model`] asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuAction {
    /// Show the main window.
    Open,
    /// End Spotter.
    Quit,
    /// Check every watch in the background.
    CheckAll,
    /// Pause notifications for so many minutes, or resume them.
    PauseNotifications {
        /// `None` resumes.
        minutes: Option<u32>,
    },
    /// Show the main window at this route (checked with [`valid_route`]).
    Show(String),
}

/// What the menu item `id` asks for; `None` for a line of text and for an id that is no page of Spotter.
pub fn menu_action(id: &str) -> Option<MenuAction> {
    match id {
        OPEN => Some(MenuAction::Open),
        QUIT => Some(MenuAction::Quit),
        CHECK_ALL => Some(MenuAction::CheckAll),
        PAUSE => Some(MenuAction::PauseNotifications {
            minutes: Some(PAUSE_MINUTES),
        }),
        RESUME => Some(MenuAction::PauseNotifications { minutes: None }),
        other => {
            let route = format!("/watches/{}", watch_of_item(other)?);
            valid_route(&route).then_some(MenuAction::Show(route))
        }
    }
}

/// A route the webview or the tray may ask the main window to show: `/` and then letters, digits, `-`, `_`, `/`.
pub fn valid_route(route: &str) -> bool {
    route.len() <= 200
        && route.starts_with('/')
        && !route.contains("//")
        && route.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_'))
}

/// A rectangle in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    /// Left.
    pub x: i32,
    /// Top.
    pub y: i32,
    /// Width.
    pub w: i32,
    /// Height.
    pub h: i32,
}

/// Where the popup goes: centred on the tray icon, below it when the icon is in the upper half of the screen (macOS
/// menu bar) and above it otherwise (Windows taskbar), kept inside the work area with a small margin.
pub fn popup_position(icon: Rect, work: Rect, popup: (i32, i32)) -> (i32, i32) {
    const GAP: i32 = 6;
    let (w, h) = popup;
    let x = (icon.x + icon.w / 2 - w / 2).clamp(work.x + GAP, (work.x + work.w - w - GAP).max(work.x + GAP));
    let below = icon.y + icon.h / 2 < work.y + work.h / 2;
    let y = if below { icon.y + icon.h + GAP } else { icon.y - h - GAP };
    (x, y.clamp(work.y + GAP, (work.y + work.h - h - GAP).max(work.y + GAP)))
}

/// The popup height for a content height the page reported (logical pixels): within [`POPUP_HEIGHT_RANGE`], and the
/// default for a value that is not a number (the webview is untrusted).
pub fn fitted_height(content: f64) -> f64 {
    if content.is_finite() {
        content.ceil().clamp(POPUP_HEIGHT_RANGE.0, POPUP_HEIGHT_RANGE.1)
    } else {
        POPUP_SIZE.1
    }
}

/// The top edge after a resize from `old_h` to `new_h`: a popup above a taskbar icon keeps its bottom edge (it grows
/// and shrinks upwards, staying next to the icon), one below a menu-bar icon keeps its top edge.
pub fn fitted_top(top: i32, old_h: i32, new_h: i32, anchored_bottom: bool) -> i32 {
    if anchored_bottom {
        top + old_h - new_h
    } else {
        top
    }
}

/// Whether a popup at `top` with height `h` sits on a taskbar (its middle is in the lower half of the work area) and not below a
/// menu bar.
pub fn sits_on_a_taskbar(top: i32, h: i32, work: Rect) -> bool {
    top + h / 2 > work.y + work.h / 2
}

/// Whether an exit request leaves the app running: closing the last window does when there is a tray to reopen it
/// from; Quit (an explicit exit code) never does.
pub fn keeps_running(exit_code: Option<i32>, tray: bool) -> bool {
    exit_code.is_none() && tray
}

/// When the popup last closed because it lost focus.
#[derive(Default)]
pub struct PopupGuard(Mutex<Option<Instant>>);

impl PopupGuard {
    /// Remembers that the popup just closed.
    pub fn closed(&self) {
        *self.0.lock().unwrap_or_else(|p| p.into_inner()) = Some(Instant::now());
    }

    /// Whether a click now is the one that closed the popup.
    pub fn just_closed(&self) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_some_and(|t| t.elapsed() < REOPEN_GUARD)
    }
}

/// What a click on the tray icon does to the popup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconClick {
    /// Close the open popup.
    Close,
    /// Nothing: this click closed the popup by taking its focus.
    Ignore,
    /// Open the popup.
    Open,
}

/// What a click on the tray icon does.
pub fn icon_click(popup_open: bool, guard: &PopupGuard) -> IconClick {
    if popup_open {
        IconClick::Close
    } else if guard.just_closed() {
        IconClick::Ignore
    } else {
        IconClick::Open
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_taskbar_theme_has_a_default() {
        // Read-only lookup; on platforms without a taskbar setting it is dark.
        let _ = dark_taskbar();
        #[cfg(not(windows))]
        assert!(dark_taskbar());
    }

    use super::*;
    use spotter_core::state::WatchStatus;
    use spotter_engine::view::ReleaseView;

    fn watch(id: &str, unseen: bool, paused: bool, status: WatchStatus) -> WatchSummary {
        WatchSummary {
            id: id.into(),
            name: format!("Tool {id}"),
            source_kind: "github".into(),
            source_label: "GitHub".into(),
            source_description: "example.org/tool".into(),
            status,
            paused,
            checking: false,
            latest: Some(ReleaseView {
                version: "1.2.0".into(),
                prerelease: false,
                name: "Tool".into(),
                location: "https://example.org/".into(),
                published_at_ms: None,
                first_seen_ms: 0,
                size: None,
                sha256: None,
                product: None,
                channel: String::new(),
                fields: Vec::new(),
                artifacts: Vec::new(),
                updated_in_place: false,
                upgrade_command: None,
            }),
            acknowledged: None,
            installed: None,
            unseen,
            newer_than_installed: None,
            last_check_ms: None,
            next_check_ms: None,
            failures: 0,
            schedule_text: "Every hour".into(),
            product_count: 0,
        }
    }

    #[test]
    fn the_icon_follows_unseen_releases_and_every_state_has_both_variants() {
        assert_eq!(tray_state(&[]), TrayState::Normal);
        assert_eq!(tray_state(&[watch("a", false, false, WatchStatus::Ok)]), TrayState::Normal);
        assert_eq!(tray_state(&[watch("a", true, false, WatchStatus::Ok)]), TrayState::New);
        assert_eq!(
            tray_state(&[watch("a", true, true, WatchStatus::Ok)]),
            TrayState::Normal,
            "paused watches do not shout"
        );
        for state in [TrayState::Normal, TrayState::New] {
            for dark in [false, true] {
                assert_eq!(&icon_bytes(state, dark)[1..4], b"PNG");
            }
        }
    }

    #[test]
    fn the_tooltip_counts() {
        assert_eq!(tooltip(&[]), "Spotter - no watches yet");
        assert_eq!(
            tooltip(&[watch("a", false, false, WatchStatus::Ok)]),
            "Spotter - 1 watch, nothing new"
        );
        let two = [
            watch("a", true, false, WatchStatus::Ok),
            watch("b", true, false, WatchStatus::NeedsYou("login".into())),
        ];
        assert_eq!(tooltip(&two), "Spotter - 2 new releases, 1 needs you");
    }

    #[test]
    fn the_menu_lists_unseen_releases_and_offers_pause_or_resume() {
        let ws = [watch("a", true, false, WatchStatus::Ok), watch("b", false, false, WatchStatus::Ok)];
        let m = menu_model(&ws, false);
        assert!(m.contains(&MenuEntry::Item("watch:a".into(), "Tool a 1.2.0".into())));
        assert!(!m.iter().any(|e| matches!(e, MenuEntry::Item(id, _) if id == "watch:b")));
        assert!(m.iter().any(|e| matches!(e, MenuEntry::Item(id, _) if id == PAUSE)));
        assert!(menu_model(&ws, true)
            .iter()
            .any(|e| matches!(e, MenuEntry::Item(id, _) if id == RESUME)));
        assert_eq!(watch_of_item("watch:a"), Some("a"));
        assert_eq!(watch_of_item("open"), None);
        let many: Vec<WatchSummary> = (0..12).map(|i| watch(&format!("w{i}"), true, false, WatchStatus::Ok)).collect();
        let m = menu_model(&many, false);
        assert_eq!(
            m.iter()
                .filter(|e| matches!(e, MenuEntry::Item(id, _) if id.starts_with("watch:")))
                .count(),
            MENU_WATCHES
        );
        assert!(m.contains(&MenuEntry::Header("and 4 more".into())));
    }

    #[test]
    fn every_item_of_the_menu_has_an_action_and_nothing_else_has() {
        let ws = [watch("a", true, false, WatchStatus::Ok)];
        for paused in [false, true] {
            for entry in menu_model(&ws, paused) {
                if let MenuEntry::Item(id, label) = entry {
                    assert!(menu_action(&id).is_some(), "{label} does nothing");
                }
            }
        }
        assert_eq!(menu_action("open"), Some(MenuAction::Open));
        assert_eq!(menu_action("quit"), Some(MenuAction::Quit));
        assert_eq!(menu_action("check-all"), Some(MenuAction::CheckAll));
        assert_eq!(menu_action("pause"), Some(MenuAction::PauseNotifications { minutes: Some(60) }));
        assert_eq!(menu_action("resume"), Some(MenuAction::PauseNotifications { minutes: None }));
        assert_eq!(menu_action("watch:a"), Some(MenuAction::Show("/watches/a".into())));
        assert_eq!(menu_action("watch:../a"), None, "an id that is no route is never shown");
        assert_eq!(menu_action("header-0"), None);
    }

    #[test]
    fn a_click_on_the_icon_closes_opens_or_is_the_click_that_closed_it() {
        let guard = PopupGuard::default();
        assert_eq!(icon_click(false, &guard), IconClick::Open);
        assert_eq!(icon_click(true, &guard), IconClick::Close);
        guard.closed();
        assert_eq!(icon_click(false, &guard), IconClick::Ignore);
        assert_eq!(icon_click(true, &guard), IconClick::Close);
    }

    #[test]
    fn a_popup_in_the_lower_half_sits_on_a_taskbar() {
        let work = Rect {
            x: 0,
            y: 24,
            w: 1440,
            h: 876,
        };
        assert!(!sits_on_a_taskbar(30, 440, work));
        assert!(sits_on_a_taskbar(450, 440, work));
        assert!(
            !sits_on_a_taskbar(242, 440, work),
            "exactly in the middle counts as below a menu bar"
        );
    }

    #[test]
    fn routes_are_checked_before_the_window_navigates() {
        assert!(valid_route("/watches/ab12-x_y"));
        assert!(valid_route("/"));
        assert!(!valid_route("watches"));
        assert!(!valid_route("//evil.example"));
        assert!(!valid_route("/a?b=c"));
        assert!(!valid_route("/a#b"));
        assert!(!valid_route("/a b"));
        assert!(!valid_route(&format!("/{}", "a".repeat(250))));
    }

    #[test]
    fn the_popup_sits_below_a_menu_bar_icon_and_above_a_taskbar_icon_inside_the_work_area() {
        let work = Rect {
            x: 0,
            y: 24,
            w: 1440,
            h: 876,
        };
        let top_icon = Rect {
            x: 1300,
            y: 0,
            w: 24,
            h: 24,
        };
        let (x, y) = popup_position(top_icon, work, (360, 440));
        assert_eq!(y, 24 + 6, "below the menu bar");
        assert!(x + 360 <= 1440 - 6, "kept on screen: {x}");
        let bottom = Rect {
            x: 0,
            y: 0,
            w: 1920,
            h: 1040,
        };
        let task_icon = Rect {
            x: 1500,
            y: 1040,
            w: 32,
            h: 40,
        };
        let (x, y) = popup_position(task_icon, bottom, (360, 440));
        assert_eq!(x, 1500 + 16 - 180);
        assert_eq!(y, 1040 - 440 - 6, "above the taskbar");
        let left = popup_position(Rect { x: 2, y: 0, w: 20, h: 20 }, work, (360, 440));
        assert_eq!(left.0, 6, "kept inside on the left");
    }

    #[test]
    fn the_popup_height_follows_the_content_within_limits() {
        assert_eq!(fitted_height(200.2), 201.0);
        assert_eq!(
            fitted_height(10.0),
            POPUP_HEIGHT_RANGE.0,
            "an empty page still leaves a usable popup"
        );
        assert_eq!(fitted_height(9000.0), POPUP_HEIGHT_RANGE.1);
        assert_eq!(fitted_height(f64::NAN), POPUP_SIZE.1, "the webview is untrusted");
        assert_eq!(fitted_height(f64::INFINITY), POPUP_SIZE.1);
        assert_eq!(fitted_height(-5.0), POPUP_HEIGHT_RANGE.0);
    }

    #[test]
    fn a_popup_above_the_taskbar_keeps_its_bottom_edge_and_one_below_the_menu_bar_its_top() {
        assert_eq!(fitted_top(500, 440, 300, true), 640, "bottom stays at 940");
        assert_eq!(fitted_top(500, 300, 440, true), 360);
        assert_eq!(fitted_top(30, 440, 300, false), 30);
    }

    #[test]
    fn closing_the_last_window_keeps_running_and_quit_exits() {
        assert!(keeps_running(None, true));
        assert!(!keeps_running(Some(0), true));
        assert!(
            !keeps_running(None, false),
            "no tray: the window is the only way in, so closing it exits"
        );
    }

    #[test]
    fn a_click_right_after_the_popup_closed_is_not_a_new_click() {
        let g = PopupGuard::default();
        assert!(!g.just_closed());
        g.closed();
        assert!(g.just_closed());
    }
}
