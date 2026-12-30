//! The tray (Windows notification area, macOS menu bar): an icon that shows the worst state of all runners, a
//! tooltip with counts, and a menu with each runner's status and quick actions. Closing the window keeps Pitcrew
//! here; quitting never stops the runners.
//!
//! Icons are the suite's (`icons/tray/`): macOS template images (the system tints them), and on Windows a light
//! and a dark variant chosen from the taskbar's theme. Each state has its own shape, not only its own colour.

use pitcrew_core::health::RunnerStatus;
use pitcrew_core::protocol::RunnerSnapshot;
use tauri::image::Image;
use tauri::menu::{Menu, MenuBuilder, MenuItem, SubmenuBuilder};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Runtime};

/// The tray's id.
pub const TRAY_ID: &str = "pitcrew";
const OPEN: &str = "open";
const QUIT: &str = "quit";

/// What the tray icon shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TrayState {
    /// Every runner is fine (or stopped on purpose).
    Ok,
    /// A runner works (job, update, start, drain).
    Busy,
    /// A runner needs a look (stalled, cannot reach its server).
    Warning,
    /// A runner needs the user (crash loop, not registered), or the service is unavailable.
    Error,
}

/// The state one status contributes. Every status is mapped (the match is exhaustive).
pub fn state_of(status: RunnerStatus) -> TrayState {
    match status {
        RunnerStatus::Idle | RunnerStatus::Stopped | RunnerStatus::Paused => TrayState::Ok,
        RunnerStatus::Busy | RunnerStatus::Updating | RunnerStatus::Starting | RunnerStatus::Draining => TrayState::Busy,
        RunnerStatus::Stalled | RunnerStatus::Degraded | RunnerStatus::WaitingForLogon => TrayState::Warning,
        RunnerStatus::CrashLoop | RunnerStatus::NotRegistered => TrayState::Error,
    }
}

/// What the icon shows: the runners' state, and an error while the service does not answer.
pub fn icon_state(runners: &[RunnerSnapshot], connected: bool) -> TrayState {
    if connected {
        tray_state(runners)
    } else {
        TrayState::Error
    }
}

/// The tray state of all runners: the worst one; a low disk is a warning.
pub fn tray_state(runners: &[RunnerSnapshot]) -> TrayState {
    runners
        .iter()
        .map(|r| {
            let s = state_of(r.status);
            if r.disk.is_some_and(|d| d.low) {
                s.max(TrayState::Warning)
            } else {
                s
            }
        })
        .max()
        .unwrap_or(TrayState::Ok)
}

/// Words for a status in the tray menu.
pub fn status_words(s: RunnerStatus) -> &'static str {
    match s {
        RunnerStatus::Idle => "Idle",
        RunnerStatus::Busy => "Running a job",
        RunnerStatus::Starting => "Starting",
        RunnerStatus::Updating => "Updating",
        RunnerStatus::Stopped => "Stopped",
        RunnerStatus::Paused => "Paused (maintenance)",
        RunnerStatus::Draining => "Finishing its job",
        RunnerStatus::WaitingForLogon => "Waiting for log-on",
        RunnerStatus::Degraded => "Cannot reach the server",
        RunnerStatus::Stalled => "Stalled — restarting",
        RunnerStatus::NotRegistered => "Not registered",
        RunnerStatus::CrashLoop => "Keeps crashing",
    }
}

/// The tooltip: a summary line.
pub fn tooltip(runners: &[RunnerSnapshot], connected: bool) -> String {
    if !connected {
        return "Pitcrew — the service is not running".into();
    }
    if runners.is_empty() {
        return "Pitcrew — no runners yet".into();
    }
    let busy = runners.iter().filter(|r| r.status == RunnerStatus::Busy).count();
    let attention = runners.iter().filter(|r| r.status.needs_attention()).count();
    let mut s = format!("Pitcrew — {} runner{}", runners.len(), if runners.len() == 1 { "" } else { "s" });
    if busy > 0 {
        s.push_str(&format!(", {busy} busy"));
    }
    if attention > 0 {
        s.push_str(&format!(", {attention} need{} attention", if attention == 1 { "s" } else { "" }));
    }
    if let Some(load) = load_text(runners.iter().filter_map(|r| r.usage.as_ref())) {
        s.push_str(&format!(" — {load}"));
    }
    s
}

/// What the runners use together, for the tooltip: `CPU 12% · 4.2 GB` (`None` when none of them runs).
pub fn load_text<'a>(usages: impl Iterator<Item = &'a pitcrew_core::usage::Usage>) -> Option<String> {
    let usage = pitcrew_core::usage::Usage::sum(usages);
    if usage.processes == 0 {
        return None;
    }
    let pct = f64::from(usage.cpu_permille) / 10.0;
    let gb = usage.mem_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
    Some(format!("CPU {pct:.0}% · {gb:.1} GB"))
}

/// The icon for a state (PNG bytes built into the app).
pub fn icon_bytes(state: TrayState, dark_taskbar: bool) -> &'static [u8] {
    macro_rules! icons {
        ($($s:ident => $k:literal),*) => {
            match (state, dark_taskbar, cfg!(target_os = "macos")) {
                $(
                    (TrayState::$s, _, true) => include_bytes!(concat!("../icons/tray/macos/pitcrew-tray-", $k, "-18ptTemplate@2x.png")),
                    (TrayState::$s, true, false) => include_bytes!(concat!("../icons/tray/windows/pitcrew-tray-", $k, "-dark-32.png")),
                    (TrayState::$s, false, false) => include_bytes!(concat!("../icons/tray/windows/pitcrew-tray-", $k, "-light-32.png")),
                )*
            }
        };
    }
    icons!(Ok => "ok", Busy => "busy", Warning => "warning", Error => "error")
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

/// Shows and focuses the main window, creating it again from the configuration when it was closed (closing the
/// window destroys it: the app keeps running in the tray without a webview).
pub fn show_main<R: Runtime>(app: &AppHandle<R>) {
    use tauri::Manager;
    if let Some(w) = app.get_webview_window(MAIN) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    let Some(cfg) = app.config().app.windows.iter().find(|w| w.label == MAIN).cloned() else {
        return;
    };
    match tauri::WebviewWindowBuilder::from_config(app, &cfg).and_then(|b| b.build()) {
        Ok(w) => {
            crate::native_feel::apply(&w);
            let _ = w.set_focus();
        }
        Err(e) => eprintln!("Pitcrew could not open its window: {e}"),
    }
}

/// The main window's label (`tauri.conf.json`).
pub const MAIN: &str = "main";

/// Marks an app whose tray icon could not be created (Linux without an appindicator): there is no way back to a
/// closed window, so closing it must exit.
pub struct NoTray;

/// Whether the app has a tray icon.
pub fn has_tray<R: Runtime>(app: &AppHandle<R>) -> bool {
    use tauri::Manager;
    app.try_state::<NoTray>().is_none()
}

/// Whether an exit request leaves the app running: closing the last window does when there is a tray to reopen it
/// from; Quit (an explicit exit code) never does.
pub fn keeps_running(exit_code: Option<i32>, tray: bool) -> bool {
    exit_code.is_none() && tray
}

/// A menu item id for a runner action: `runner:<action>:<name>`.
pub fn action_id(action: &str, runner: &str) -> String {
    format!("runner:{action}:{runner}")
}

/// Parses an id of [`action_id`].
pub fn parse_action_id(id: &str) -> Option<(&str, &str)> {
    let rest = id.strip_prefix("runner:")?;
    rest.split_once(':')
}

/// One entry of the tray's menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuEntry {
    /// A line of text that can't be clicked.
    Text(String),
    /// A separator.
    Separator,
    /// An entry to click; [`menu_action`] says what its id does.
    Item {
        /// Its id.
        id: String,
        /// Its text.
        label: String,
        /// Whether it can be clicked now.
        enabled: bool,
    },
    /// A runner with its entries.
    Runner {
        /// Name and status.
        title: String,
        /// Its entries.
        entries: Vec<MenuEntry>,
    },
}

fn item(id: impl Into<String>, label: &str, enabled: bool) -> MenuEntry {
    MenuEntry::Item {
        id: id.into(),
        label: label.into(),
        enabled,
    }
}

/// The tray's menu: a summary, each runner with its status and actions, Open and Quit.
pub fn menu_model(runners: &[RunnerSnapshot], connected: bool) -> Vec<MenuEntry> {
    let mut menu = vec![MenuEntry::Text(tooltip(runners, connected)), MenuEntry::Separator];
    menu.extend(runners.iter().map(|r| MenuEntry::Runner {
        title: format!("{} — {}", r.name, status_words(r.status)),
        entries: runner_entries(r),
    }));
    if !runners.is_empty() {
        menu.push(MenuEntry::Separator);
    }
    menu.push(item(OPEN, "Open Pitcrew", true));
    menu.push(MenuEntry::Separator);
    menu.push(item(QUIT, "Quit Pitcrew (runners keep running)", true));
    menu
}

fn runner_entries(r: &RunnerSnapshot) -> Vec<MenuEntry> {
    let mut entries = vec![];
    if let Some(job) = &r.current_job {
        let what = job.info.repository.clone().unwrap_or_else(|| "a job".into());
        let job_name = job.info.job.clone().map(|j| format!(" · {j}")).unwrap_or_default();
        entries.push(MenuEntry::Text(format!("{what}{job_name}")));
        entries.push(MenuEntry::Separator);
    }
    let paused = matches!(r.status, RunnerStatus::Paused | RunnerStatus::Draining);
    let running = r.running_since.is_some();
    let actions = [
        ("restart", "Restart after the current job", running),
        (
            if paused { "resume" } else { "drain" },
            if paused { "Resume" } else { "Drain for maintenance" },
            true,
        ),
        ("start", "Start", !running && !paused),
        ("stop", "Stop after the current job", running),
        ("applyUpdate", "Update now", r.update_target.is_some()),
        ("clean", "Clean up now", true),
        ("processes", "Processes…", true),
        ("config", "Configuration…", true),
        ("logs", "Open logs", true),
    ];
    entries.extend(
        actions
            .into_iter()
            .map(|(action, label, enabled)| item(action_id(action, r.name.as_str()), label, enabled)),
    );
    entries
}

/// What a click on a menu entry does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuAction {
    /// Show the window.
    Open,
    /// End the app. The runners go on: the service keeps them.
    Quit,
    /// Work for a runner ([`crate::events::tray_work`]).
    Runner {
        /// The action.
        action: String,
        /// The runner.
        runner: String,
    },
}

/// The action behind a menu entry's id.
pub fn menu_action(id: &str) -> Option<MenuAction> {
    match id {
        OPEN => Some(MenuAction::Open),
        QUIT => Some(MenuAction::Quit),
        _ => parse_action_id(id).map(|(action, runner)| MenuAction::Runner {
            action: action.into(),
            runner: runner.into(),
        }),
    }
}

/// Whether a left click on the icon opens the window; on macOS it opens the menu, as every menu bar icon does.
pub const LEFT_CLICK_OPENS_THE_WINDOW: bool = !cfg!(target_os = "macos");

/// Adds the entries of a model to a menu (Tauri's menu and submenu builders have the same methods and no common trait).
macro_rules! add_entries {
    ($app:expr, $menu:expr, $entries:expr) => {{
        let mut menu = $menu;
        for entry in $entries {
            menu = match entry {
                MenuEntry::Text(text) => menu.item(&MenuItem::new($app, text, false, None::<&str>)?),
                MenuEntry::Separator => menu.separator(),
                MenuEntry::Item { id, label, enabled } => menu.item(&MenuItem::with_id($app, id, label, enabled, None::<&str>)?),
                MenuEntry::Runner { title, entries } => menu.item(&build_submenu($app, title, entries)?),
            };
        }
        menu.build()
    }};
}

fn build_submenu<R: Runtime>(app: &AppHandle<R>, title: String, entries: Vec<MenuEntry>) -> tauri::Result<tauri::menu::Submenu<R>> {
    add_entries!(app, SubmenuBuilder::new(app, title), entries)
}

fn build_menu<R: Runtime>(app: &AppHandle<R>, runners: &[RunnerSnapshot], connected: bool) -> tauri::Result<Menu<R>> {
    add_entries!(app, MenuBuilder::new(app), menu_model(runners, connected))
}

/// Creates the tray icon.
pub fn create<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    let menu = build_menu(app, &[], false)?;
    let icon = Image::from_bytes(icon_bytes(icon_state(&[], false), dark_taskbar()))?;
    TrayIconBuilder::with_id(TRAY_ID)
        .tooltip(tooltip(&[], false))
        .icon(icon)
        .icon_as_template(cfg!(target_os = "macos"))
        .menu(&menu)
        .show_menu_on_left_click(!LEFT_CLICK_OPENS_THE_WINDOW)
        .on_menu_event(|app, event| match menu_action(event.id().as_ref()) {
            Some(MenuAction::Open) => show_main(app),
            Some(MenuAction::Quit) => app.exit(0),
            Some(MenuAction::Runner { action, runner }) => {
                if crate::events::page_route(&action, &runner).is_some() {
                    show_main(app);
                }
                crate::events::run_tray_action(app, &action, &runner);
            }
            None => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                if LEFT_CLICK_OPENS_THE_WINDOW {
                    show_main(tray.app_handle());
                }
            }
        })
        .build(app)?;
    Ok(())
}

/// Updates icon, tooltip and menu.
pub fn update<R: Runtime>(app: &AppHandle<R>, runners: &[RunnerSnapshot], connected: bool) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else { return };
    let state = icon_state(runners, connected);
    if let Ok(icon) = Image::from_bytes(icon_bytes(state, dark_taskbar())) {
        let _ = tray.set_icon(Some(icon));
        let _ = tray.set_icon_as_template(cfg!(target_os = "macos"));
    }
    let _ = tray.set_tooltip(Some(tooltip(runners, connected)));
    if let Ok(menu) = build_menu(app, runners, connected) {
        let _ = tray.set_menu(Some(menu));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [RunnerStatus; 12] = [
        RunnerStatus::Stopped,
        RunnerStatus::Paused,
        RunnerStatus::WaitingForLogon,
        RunnerStatus::Draining,
        RunnerStatus::NotRegistered,
        RunnerStatus::CrashLoop,
        RunnerStatus::Updating,
        RunnerStatus::Busy,
        RunnerStatus::Stalled,
        RunnerStatus::Starting,
        RunnerStatus::Degraded,
        RunnerStatus::Idle,
    ];

    #[test]
    fn every_status_has_an_icon_and_words() {
        for s in ALL {
            let state = state_of(s);
            for dark in [false, true] {
                let png = icon_bytes(state, dark);
                assert_eq!(&png[1..4], b"PNG", "{s:?}");
            }
            assert!(!status_words(s).is_empty());
            // Statuses that need attention never show as fine.
            if s.needs_attention() {
                assert!(state >= TrayState::Warning, "{s:?}");
            }
        }
        assert_eq!(state_of(RunnerStatus::CrashLoop), TrayState::Error);
        assert_eq!(state_of(RunnerStatus::Busy), TrayState::Busy);
        assert_eq!(state_of(RunnerStatus::Stalled), TrayState::Warning);
        assert_eq!(tray_state(&[]), TrayState::Ok);
    }

    #[test]
    fn closing_the_last_window_keeps_running_and_quit_exits() {
        assert!(keeps_running(None, true));
        assert!(!keeps_running(Some(0), true));
        // No tray (Linux without an appindicator): the window is the only way in, so closing it exits.
        assert!(!keeps_running(None, false));
    }

    #[test]
    fn menu_ids_round_trip_and_tooltips_count() {
        let id = action_id("drain", "build-pc");
        assert_eq!(parse_action_id(&id), Some(("drain", "build-pc")));
        assert_eq!(parse_action_id("open"), None);
        assert_eq!(tooltip(&[], false), "Pitcrew — the service is not running");
        assert_eq!(tooltip(&[], true), "Pitcrew — no runners yet");
    }

    #[test]
    fn the_tooltip_adds_what_the_runners_use() {
        use pitcrew_core::usage::Usage;
        assert_eq!(load_text([].iter()), None, "nothing runs");
        let a = Usage::tick(120, 2 * 1024 * 1024 * 1024, 4);
        let b = Usage::tick(60, 1024 * 1024 * 1024 + 512 * 1024 * 1024, 2);
        assert_eq!(load_text([a, b].iter()).as_deref(), Some("CPU 18% · 3.5 GB"));
    }

    use crate::test_data::{job, runner};

    fn entry<'a>(menu: &'a [MenuEntry], id: &str) -> (&'a str, bool) {
        menu.iter()
            .find_map(|e| match e {
                MenuEntry::Item { id: i, label, enabled } if i == id => Some((label.as_str(), *enabled)),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no entry {id} in {menu:?}"))
    }

    fn entries_of(r: RunnerSnapshot) -> (String, Vec<MenuEntry>) {
        match menu_model(&[r], true).remove(2) {
            MenuEntry::Runner { title, entries } => (title, entries),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_menu_offers_what_a_runner_can_do_now() {
        let (title, idle) = entries_of(runner("a"));
        assert_eq!(title, "a — Idle");
        let enabled = |menu: &[MenuEntry]| {
            ["restart", "start", "stop", "applyUpdate", "clean", "processes", "config", "logs"]
                .into_iter()
                .filter(|a| entry(menu, &action_id(a, "a")).1)
                .collect::<Vec<_>>()
        };
        assert_eq!(enabled(&idle), ["restart", "stop", "clean", "processes", "config", "logs"]);
        assert_eq!(entry(&idle, "runner:drain:a"), ("Drain for maintenance", true));

        let mut stopped = runner("a");
        stopped.status = RunnerStatus::Stopped;
        stopped.running_since = None;
        stopped.update_target = pitcrew_core::version::RunnerVersion::parse("1.0.0").ok();
        assert!(stopped.update_target.is_some());
        let (_, stopped) = entries_of(stopped);
        assert_eq!(enabled(&stopped), ["start", "applyUpdate", "clean", "processes", "config", "logs"]);

        for status in [RunnerStatus::Paused, RunnerStatus::Draining] {
            let mut paused = runner("a");
            paused.status = status;
            paused.running_since = None;
            let (_, paused) = entries_of(paused);
            assert_eq!(entry(&paused, "runner:resume:a"), ("Resume", true));
            assert!(!entry(&paused, "runner:start:a").1, "a paused runner is resumed, not started");
        }

        let mut busy = runner("a");
        busy.current_job = Some(job("owner/app"));
        let (_, busy) = entries_of(busy.clone());
        assert_eq!(busy[..2], [MenuEntry::Text("owner/app · build".into()), MenuEntry::Separator]);
    }

    #[test]
    fn the_menu_begins_with_a_summary_and_ends_with_open_and_quit() {
        let end = [
            item(OPEN, "Open Pitcrew", true),
            MenuEntry::Separator,
            item(QUIT, "Quit Pitcrew (runners keep running)", true),
        ];
        let empty = menu_model(&[], false);
        assert_eq!(
            empty[..2],
            [MenuEntry::Text("Pitcrew — the service is not running".into()), MenuEntry::Separator]
        );
        assert_eq!(empty[2..], end);
        let two = menu_model(&[runner("a"), runner("b")], true);
        assert_eq!((two.len(), &two[4]), (8, &MenuEntry::Separator));
        assert_eq!(two[5..], end);
    }

    #[test]
    fn every_entry_of_the_menu_has_an_action_with_work_behind_it() {
        let mut seen = 0;
        for status in [RunnerStatus::Idle, RunnerStatus::Paused] {
            let mut r = runner("a");
            r.status = status;
            for e in entries_of(r).1 {
                let MenuEntry::Item { id, .. } = e else { continue };
                let Some(MenuAction::Runner { action, runner }) = menu_action(&id) else {
                    panic!("{id} does nothing")
                };
                assert!(crate::events::tray_work(&action, &runner).is_some(), "{id} does nothing");
                seen += 1;
            }
        }
        assert_eq!(seen, 18);
        assert_eq!(menu_action(OPEN), Some(MenuAction::Open));
        assert_eq!(menu_action(QUIT), Some(MenuAction::Quit));
        assert_eq!(menu_action("header"), None);
    }

    #[test]
    fn the_icon_is_an_error_while_the_service_does_not_answer() {
        assert_eq!(icon_state(&[runner("a")], false), TrayState::Error);
        assert_eq!(icon_state(&[runner("a")], true), TrayState::Ok);
        let mut full = runner("a");
        full.disk = Some(pitcrew_core::protocol::DiskUse {
            folder_bytes: 1,
            free_bytes: Some(1),
            low: true,
        });
        assert_eq!(icon_state(&[full], true), TrayState::Warning, "a low disk");
    }

    #[test]
    fn a_left_click_opens_the_menu_on_macos_and_the_window_elsewhere() {
        assert_eq!(LEFT_CLICK_OPENS_THE_WINDOW, !cfg!(target_os = "macos"));
    }
}
