//! The system tray icon: show a window or the window list, new window, recent
//! projects ([`crate::recent`]), background work with
//! Stop actions, capture a diagnostic screenshot, quit. The tooltip shows how
//! many background tasks run.
//!
//! The menu is a pure model ([`menu_model`]); whoever shows it rebuilds it only
//! when that model changes. Without a tray (e.g. Linux without an
//! app indicator) Debrief degrades: closing the last window quits.
//!
//! Recent projects come from [`crate::recent`]. Event: `debrief://capture` (to the target window).

use crate::app::App;
use crate::background::{BackgroundTasks, TaskInfo};
use crate::window_manager::{list, open_new, quit, reveal, target, WindowInfo};
use crate::windows::emit_to_window;
use crate::CmdResult;

/// Event asking a window to capture a diagnostic screenshot.
pub const CAPTURE_EVENT: &str = "debrief://capture";
const MAX_TEXT: usize = 80;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuEntry {
    Item { id: String, text: String, enabled: bool },
    Separator,
    Submenu { text: String, items: Vec<MenuEntry> },
}

fn item(id: impl Into<String>, text: impl Into<String>) -> MenuEntry {
    MenuEntry::Item {
        id: id.into(),
        text: short(&text.into()),
        enabled: true,
    }
}

fn disabled(text: &str) -> MenuEntry {
    MenuEntry::Item {
        id: "none".into(),
        text: text.into(),
        enabled: false,
    }
}

fn short(text: &str) -> String {
    let t: String = text.chars().filter(|c| !c.is_control()).collect();
    if t.chars().count() > MAX_TEXT {
        format!("{}\u{2026}", t.chars().take(MAX_TEXT - 1).collect::<String>())
    } else {
        t
    }
}

/// The tray menu for the current windows, recent projects and background work.
pub fn menu_model(windows: &[WindowInfo], recents: &[crate::recent::RecentProject], tasks: &[TaskInfo]) -> Vec<MenuEntry> {
    let mut menu = Vec::new();
    match windows {
        [] => menu.push(item("show", "Show Debrief")),
        [only] => menu.push(item(format!("window:{}", only.label), "Show Debrief")),
        many => {
            for w in many {
                menu.push(item(format!("window:{}", w.label), format!("Show \u{201c}{}\u{201d}", w.title)));
            }
        }
    }
    menu.push(MenuEntry::Separator);
    menu.push(item("new-window", "New window"));
    let recent_items = if recents.is_empty() {
        vec![disabled("No recent projects")]
    } else {
        recents
            .iter()
            .enumerate()
            .map(|(i, r)| item(format!("recent:{i}"), r.name.clone()))
            .collect()
    };
    menu.push(MenuEntry::Submenu {
        text: "Recent projects".into(),
        items: recent_items,
    });
    let task_items = if tasks.is_empty() {
        vec![disabled("Nothing running")]
    } else {
        tasks
            .iter()
            .map(|t| {
                if t.stoppable {
                    item(format!("stop:{}", t.id), format!("Stop {}", t.label))
                } else {
                    disabled(&short(&t.label))
                }
            })
            .collect()
    };
    menu.push(MenuEntry::Submenu {
        text: format!("Background work ({})", tasks.len()),
        items: task_items,
    });
    menu.push(MenuEntry::Separator);
    menu.push(item("capture", "Capture diagnostic screenshot"));
    menu.push(MenuEntry::Separator);
    menu.push(item("quit", "Quit Debrief"));
    menu
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayAction {
    ShowWindow(String),
    NewWindow,
    Recent(usize),
    Stop(String),
    Capture,
    Quit,
}

/// The action of a menu item id (see [`menu_model`]).
pub fn parse_action(id: &str) -> Option<TrayAction> {
    match id {
        "show" | "new-window" => Some(TrayAction::NewWindow),
        "capture" => Some(TrayAction::Capture),
        "quit" => Some(TrayAction::Quit),
        _ => {
            let (kind, arg) = id.split_once(':')?;
            match kind {
                "window" if !arg.is_empty() => Some(TrayAction::ShowWindow(arg.into())),
                "recent" => arg.parse().ok().map(TrayAction::Recent),
                "stop" if !arg.is_empty() => Some(TrayAction::Stop(arg.into())),
                _ => None,
            }
        }
    }
}

pub fn tooltip(running: usize) -> String {
    match running {
        0 => "Debrief".into(),
        1 => "Debrief \u{2014} 1 background task running".into(),
        n => format!("Debrief \u{2014} {n} background tasks running"),
    }
}

/// What the tray shows now: its menu and its tooltip. Renew it on [`crate::window_manager::WINDOWS_EVENT`],
/// [`crate::background::TASKS_EVENT`] and [`crate::recent::RECENT_EVENT`].
pub fn shows(app: &App) -> (Vec<MenuEntry>, String) {
    let tasks = app.state::<BackgroundTasks>().list();
    let recents = crate::recent::recents(app).list().projects;
    (menu_model(&list(app), &recents, &tasks), tooltip(tasks.len()))
}

/// Runs a tray action.
pub fn handle(app: &App, action: TrayAction) {
    let result: CmdResult<()> = match action {
        TrayAction::ShowWindow(label) => reveal(app, &label),
        TrayAction::NewWindow => open_new(app, Vec::new())
            .map(|_| ())
            .map_err(|e| crate::CmdError::from(crate::err(e))),
        TrayAction::Recent(i) => {
            let recent = crate::recent::recents(app).list().projects.get(i).cloned();
            match recent {
                Some(r) => {
                    crate::instance::open_files(app, crate::instance::existing(&[r.path.into()]), false);
                    Ok(())
                }
                None => Err("that recent project is no longer listed".into()),
            }
        }
        TrayAction::Stop(id) => {
            let handle = app.clone();
            // Stopping may block briefly (joins a worker, runs logman): off the UI thread.
            crate::runtime::spawn_blocking(move || {
                let tasks = handle.state::<BackgroundTasks>();
                if let Err(e) = tasks.stop(&id) {
                    log::warn!("could not stop background work: {e:#}");
                }
            });
            Ok(())
        }
        TrayAction::Capture => match target(app) {
            Some(label) => {
                let shown = reveal(app, &label);
                emit_to_window(app, &label, CAPTURE_EVENT, ());
                shown
            }
            None => Err("there is no window to capture".into()),
        },
        TrayAction::Quit => {
            quit(app);
            Ok(())
        }
    };
    if let Err(e) = result {
        log::warn!("tray action failed: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::background::TaskKind;
    use crate::recent::RecentProject;
    use crate::test_support::{test_app, window};

    fn win(label: &str, title: &str) -> WindowInfo {
        WindowInfo {
            label: label.into(),
            title: title.into(),
            focused: false,
            visible: true,
        }
    }

    fn task(id: &str, stoppable: bool) -> TaskInfo {
        TaskInfo {
            id: id.into(),
            label: format!("Task {id}"),
            kind: TaskKind::LiveTail,
            window: None,
            progress: None,
            stoppable,
            started_at: 0,
        }
    }

    fn ids(menu: &[MenuEntry]) -> Vec<String> {
        menu.iter()
            .flat_map(|e| match e {
                MenuEntry::Item { id, .. } => vec![id.clone()],
                MenuEntry::Separator => vec!["-".into()],
                MenuEntry::Submenu { items, .. } => ids(items),
            })
            .collect()
    }

    #[test]
    fn menu_model_lists_windows_recents_and_tasks() {
        let empty = menu_model(&[], &[], &[]);
        assert_eq!(
            ids(&empty),
            ["show", "-", "new-window", "none", "none", "-", "capture", "-", "quit"]
        );
        let one = menu_model(&[win("main", "Debrief")], &[], &[]);
        assert_eq!(ids(&one)[0], "window:main");
        let recents = [RecentProject {
            path: "/p/a.debriefproj".into(),
            name: "Incident".into(),
            opened_at: 0,
        }];
        let many = menu_model(
            &[win("main", "A"), win("w-2", &"long".repeat(40))],
            &recents,
            &[task("live:main", true), task("x", false)],
        );
        assert_eq!(
            ids(&many),
            [
                "window:main",
                "window:w-2",
                "-",
                "new-window",
                "recent:0",
                "stop:live:main",
                "none",
                "-",
                "capture",
                "-",
                "quit"
            ]
        );
        // The kit refuses a menu in which two lines have one name, and then there is no icon.
        for menu in [&empty, &one, &many] {
            let names: Vec<String> = ids(menu).into_iter().filter(|id| parse_action(id).is_some()).collect();
            let different: std::collections::BTreeSet<&String> = names.iter().collect();
            assert_eq!(different.len(), names.len(), "{names:?}");
        }
        match &many[1] {
            MenuEntry::Item { text, .. } => assert!(text.chars().count() <= MAX_TEXT && text.ends_with('\u{2026}')),
            other => panic!("{other:?}"),
        }
        assert!(many.contains(&MenuEntry::Submenu {
            text: "Background work (2)".into(),
            items: vec![item("stop:live:main", "Stop Task live:main"), disabled("Task x")],
        }));
    }

    #[test]
    fn actions_and_tooltip() {
        assert_eq!(parse_action("window:w-2"), Some(TrayAction::ShowWindow("w-2".into())));
        assert_eq!(parse_action("new-window"), Some(TrayAction::NewWindow));
        assert_eq!(parse_action("recent:3"), Some(TrayAction::Recent(3)));
        assert_eq!(parse_action("stop:live:main"), Some(TrayAction::Stop("live:main".into())));
        assert_eq!(parse_action("capture"), Some(TrayAction::Capture));
        assert_eq!(parse_action("quit"), Some(TrayAction::Quit));
        for bad in ["none", "recent:x", "window:", "stop:", "other:1", ""] {
            assert_eq!(parse_action(bad), None, "{bad}");
        }
        assert_eq!(tooltip(0), "Debrief");
        assert_eq!(tooltip(1), "Debrief \u{2014} 1 background task running");
        assert_eq!(tooltip(3), "Debrief \u{2014} 3 background tasks running");
    }

    #[test]
    fn recents_are_listed_and_actions_run() {
        let app = test_app(None);
        let h = app.handle().clone();
        // An absolute folder on every platform (`/p` has no drive on Windows).
        let root = if cfg!(windows) { "C:/p" } else { "/p" };
        let main = window(&app, "main");
        for i in (0..3).rev() {
            crate::recent::recents(&h).record_project(&format!("{root}/{i}.debriefproj"), &format!("P{i}"));
        }
        let recents = crate::recent::recents(&h).list().projects;
        assert_eq!(recents.len(), 3);
        assert_eq!(recents[0].name, "P0");

        let captured = std::sync::Arc::new(std::sync::Mutex::new(0));
        let c = captured.clone();
        main.listen(CAPTURE_EVENT, move |_| *c.lock().unwrap() += 1);
        handle(&h, TrayAction::Capture);
        assert_eq!(*captured.lock().unwrap(), 1);
        handle(&h, TrayAction::NewWindow);
        assert_eq!(list(&h).len(), 2);
        handle(&h, TrayAction::ShowWindow("w-2".into()));
        handle(&h, TrayAction::Recent(99));
        // A listed project that does not exist opens nothing.
        handle(&h, TrayAction::Recent(0));
        handle(&h, TrayAction::Stop("nothing".into()));
        // What it shows is made from the app as it is now.
        let (menu, tip) = shows(&h);
        assert_eq!(ids(&menu)[..3], ["window:main", "window:w-2", "-"]);
        assert!(ids(&menu).contains(&"recent:2".to_string()), "{menu:?}");
        assert_eq!(tip, "Debrief");
    }
}
