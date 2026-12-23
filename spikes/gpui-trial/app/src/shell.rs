//! The app around the workbench: the main window, the tray with its popover, commands, and the saved state. Closing the main
//! window destroys it and keeps the app in the tray; the tray builds it again from what was saved.

use crate::commands::{self, Checks, Command};
use crate::dialogs::{self, Answer, Question};
use crate::theme::{ACTIVITY_BAR, MONO, STATUS_BAR, Scheme, TITLE_BAR, apply, load_fonts, pd};
use crate::tray::{Tray, TrayEvent};
use crate::workbench::{Changed, Saved, Workbench, bounds_of};
use crate::{pages, panel, screen};
use futures::StreamExt;
use futures::channel::mpsc::UnboundedReceiver;
use gpui::{
    ActivationPolicy, AnyWindowHandle, App, AppContext, Context, Entity, Global, IntoElement, ParentElement, Render, SharedString, Styled,
    Subscription, Task, TaskExt, Window, WindowKind, WindowOptions, div, prelude::FluentBuilder, px, size,
};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::AppMenuBar;
use gpui_kit::component::{GlobalState, Icon, Selectable, TitleBar, h_flex, v_flex};
use paddock_menu::model::QUIT_COMMAND;
use paddock_window::bounds::{SavedBounds, restore};
use paddock_window::close::{CloseDecision, OnClose, creates_main_at_start, decide_close};
use paddock_window::popover::{Rect, click_closes, place};
use paddock_window::tray::{NEW_WINDOW_ID, QUIT_ID, SHOW_ID, TrayAction, TrayView, action_of, disabled, item};
use paddock_workbench::layout::{FILE_NAME, LayoutStore};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// The key of the main window's state in Paddock's layout store.
const KEY: &str = "main";
/// Changes are written this long after the last one.
pub const SAVE_AFTER: Duration = Duration::from_millis(300);
const POPOVER: (f64, f64) = (300.0, 180.0);
const DEFAULT_SIZE: (f64, f64) = (1200.0, 780.0);

/// What the app is started with.
pub struct Config {
    /// Says something when there is no window to say it in.
    pub tell: Rc<dyn Fn(&str)>,
    /// The only folder the app writes to.
    pub data: PathBuf,
    pub tray: Rc<dyn Tray>,
    pub events: UnboundedReceiver<TrayEvent>,
    /// Whether windows may take the focus and the Dock icon may show (a self-test must not).
    pub foreground: bool,
    /// Start in the tray, without a window.
    pub hidden: bool,
}

/// Everything saved.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct SavedMain {
    scheme: Scheme,
    in_window_menu: bool,
    close: Option<String>,
    bounds: Option<SavedBounds>,
    display: Option<String>,
    workbench: Option<Saved>,
}

pub struct Shell {
    /// Says something when there is no window to say it in.
    tell: Rc<dyn Fn(&str)>,
    folder: PathBuf,
    store: LayoutStore,
    saved: SavedMain,
    tray: Rc<dyn Tray>,
    tray_busy: bool,
    foreground: bool,
    main: Option<(AnyWindowHandle, Entity<Workbench>)>,
    opening: bool,
    /// The menu bar in the window, one for the life of the app: the Kit's bar and its menus hold each other, so each new one
    /// would stay in memory.
    menu: Option<Entity<AppMenuBar>>,
    /// What that menu bar shows as checked.
    menus_of: Option<Checks>,
    popover: Option<AnyWindowHandle>,
    popover_closed: Option<Instant>,
    save_later: Option<Task<()>>,
    _events: Task<()>,
}

impl Global for Shell {}

impl Shell {
    pub fn main(&self) -> Option<&(AnyWindowHandle, Entity<Workbench>)> {
        self.main.as_ref()
    }

    pub fn popover(&self) -> Option<AnyWindowHandle> {
        self.popover
    }

    fn checks(&self) -> Checks {
        Checks {
            dark: self.saved.scheme == Scheme::Dark,
            in_window_menu: self.saved.in_window_menu,
            tray_busy: self.tray_busy,
        }
    }

    fn on_close(&self) -> OnClose {
        match self.saved.close.as_deref() {
            Some("quit") => OnClose::Quit,
            Some("ask") => OnClose::Ask,
            _ => OnClose::Tray,
        }
    }
}

/// The folder of the app's own files.
pub fn folder(cx: &App) -> PathBuf {
    cx.global::<Shell>().folder.clone()
}

/// The saved state of a page.
pub fn stored(key: &str, cx: &App) -> Option<serde_json::Map<String, Value>> {
    cx.global::<Shell>()
        .store
        .get(key)
        .map_err(|e| log::warn!("the state of {key} is not readable: {e}"))
        .ok()
        .flatten()
}

/// Saves the state of a page, at once: it changes only when the user changes something.
pub fn store(key: &str, state: serde_json::Map<String, Value>, cx: &mut App) {
    if let Err(e) = cx.global_mut::<Shell>().store.set(key, Some(Value::Object(state))) {
        log::error!("the state of {key} was not saved: {e}");
    }
}

/// Starts the app inside GPUI.
pub fn start(config: Config, cx: &mut App) -> anyhow::Result<()> {
    gpui_kit::init(cx);
    load_fonts(cx)?;
    panel::register(cx);
    dialogs::init(config.foreground, cx);
    commands::bind_keys(cx);

    // A crash of the last run: say so, and start with the default layout (the saved one may be what broke it).
    if let Some(why) = crate::crash::take_previous(&config.data) {
        log::warn!("the last run ended with a crash: {why}");
        let layout = config.data.join(FILE_NAME);
        if layout.exists() {
            let aside = config.data.join(format!("{FILE_NAME}.before-crash"));
            if let Err(e) = std::fs::rename(&layout, &aside) {
                log::warn!("the saved layout could not be put aside: {e}");
            }
        }
        (config.tell)(&format!(
            "Paddock trial ended unexpectedly the last time: {why}.\n\nIt starts with the default layout. The report is in the data folder."
        ));
    }
    let store = LayoutStore::open(config.data.join(FILE_NAME));
    if let Some(problem) = store.problem() {
        log::warn!("the saved state was not used as it was: {problem:?}");
    }
    let saved: SavedMain = store
        .get(KEY)
        .ok()
        .flatten()
        .and_then(|v| {
            serde_json::from_value(Value::Object(v))
                .map_err(|e| log::warn!("the saved state is not readable: {e}"))
                .ok()
        })
        .unwrap_or_default();
    apply(saved.scheme, cx).map_err(anyhow::Error::msg)?;

    let mut events = config.events;
    let listen = cx.spawn(async move |cx| {
        while let Some(e) = events.next().await {
            cx.update(|cx| on_tray(e, cx));
        }
    });
    cx.set_global(Shell {
        folder: config.data,
        store,
        saved,
        tray: config.tray,
        tray_busy: false,
        foreground: config.foreground,
        main: None,
        opening: false,
        menu: None,
        menus_of: None,
        popover: None,
        popover_closed: None,
        save_later: None,
        tell: config.tell,
        _events: listen,
    });
    cx.on_action(|c: &Command, cx| run(c, cx));
    show_tray(cx);
    set_menus(cx);
    let tray = cx.global::<Shell>().tray.available();
    if creates_main_at_start(config.hidden, tray) {
        show_main(cx);
    } else {
        set_policy(cx);
    }
    Ok(())
}

fn show_tray(cx: &App) {
    let s = cx.global::<Shell>();
    let state = if s.tray_busy { "Working" } else { "Idle" };
    let menu = vec![
        item(SHOW_ID, "Show Paddock trial"),
        paddock_window::tray::TrayEntry::Separator,
        disabled(state),
        item("busy", if s.tray_busy { "Set idle" } else { "Set busy" }),
        paddock_window::tray::TrayEntry::Separator,
        item(QUIT_ID, "Quit"),
    ];
    let view = TrayView::new("Paddock trial", menu, if s.tray_busy { "busy" } else { "idle" });
    if let Err(e) = s.tray.show(&view) {
        log::warn!("no tray icon: {e:#}");
    }
}

/// The menus of the system and of the window, from the one model.
fn set_menus(cx: &mut App) {
    let checks = cx.global::<Shell>().checks();
    cx.set_menus(commands::menu_bar(checks));
    let owned = commands::in_window_menus(checks).into_iter().map(|m| m.owned()).collect();
    GlobalState::global_mut(cx).set_app_menus(owned);
}

/// The app is in the Dock while it has a window, and only in the menu bar otherwise.
fn set_policy(cx: &mut App) {
    let s = cx.global::<Shell>();
    let policy = if s.foreground && s.main.is_some() {
        ActivationPolicy::Regular
    } else {
        ActivationPolicy::Accessory
    };
    cx.set_activation_policy(policy);
}

fn on_tray(event: TrayEvent, cx: &mut App) {
    match event {
        TrayEvent::Click => toggle_popover(cx),
        TrayEvent::Menu(id) => match action_of(&id) {
            TrayAction::Show | TrayAction::ShowWindow(_) => show_main(cx),
            TrayAction::NewWindow => debug_assert_eq!(id, NEW_WINDOW_ID),
            TrayAction::Quit => quit(cx),
            TrayAction::App(_) => run(&Command::new(commands::TRAY_BUSY), cx),
        },
    }
}

/// Shows the main window; builds it when it was closed.
pub fn show_main(cx: &mut App) {
    close_popover(cx);
    let s = cx.global_mut::<Shell>();
    let foreground = s.foreground;
    if let Some((main, _)) = &s.main {
        let main = *main;
        // A window can go without our close path (the system or a compositor ends it): a handle that no longer answers is no window.
        if main.update(cx, |_, _, _| {}).is_ok() {
            if foreground {
                cx.activate(true);
                let _ = main.update(cx, |_, w, _| w.activate_window());
            }
            return;
        }
        log::warn!("the main window was gone without the app's close path; opening a new one");
        cx.global_mut::<Shell>().main = None;
    }
    let s = cx.global_mut::<Shell>();
    if std::mem::replace(&mut s.opening, true) {
        return;
    }
    let (bounds, display, workbench) = (s.saved.bounds, s.saved.display.clone(), s.saved.workbench.clone());
    let screen = screen::saved(display.as_deref(), cx);
    let monitors: Vec<_> = screen.iter().map(|s| s.monitor).collect();
    let bar = paddock_window_title_bar();
    let at = match (bounds, screen) {
        // Paddock's `restore` adds a native title bar to the height; ours is inside.
        (Some(b), _) => {
            let r = restore(
                &SavedBounds {
                    height: b.height - bar,
                    ..b
                },
                &monitors,
                (640.0, 400.0),
            );
            (r.x, r.y, r.width, r.height + bar)
        }
        (None, Some(s)) => {
            let (w, h) = (DEFAULT_SIZE.0.min(s.monitor.work.width), DEFAULT_SIZE.1.min(s.monitor.work.height));
            let work = s.monitor.work;
            (work.x + (work.width - w) / 2.0, work.y + (work.height - h) / 2.0, w, h)
        }
        (None, None) => (100.0, 100.0, DEFAULT_SIZE.0, DEFAULT_SIZE.1),
    };
    let options = WindowOptions {
        window_bounds: Some(screen::window_bounds(at.0, at.1, at.2, at.3)),
        display_id: screen.map(|s| s.id),
        focus: foreground,
        window_min_size: Some(size(px(640.0), px(400.0))),
        ..TitleBar::window_options()
    };
    let opened = crate::screen::open_window(options, cx, move |window, cx| {
        window.set_window_title(commands::APP_NAME);
        crate::about::log(&crate::system::adapter(window));
        let handle = window.window_handle();
        let bench = cx.new(|cx| Workbench::new(workbench, foreground, window, cx));
        cx.global_mut::<Shell>().main = Some((handle, bench.clone()));
        window.on_window_should_close(cx, close_requested);
        let adapter = crate::system::adapter(window);
        crate::crash::set_adapter(&format!("{} ({})", adapter.name, adapter.driver));
        cx.new(|cx| MainView::new(bench, window, cx))
    });
    cx.spawn(async move |cx| {
        let result = opened.await;
        cx.update(|cx| {
            cx.global_mut::<Shell>().opening = false;
            if let Err(e) = result {
                return failed(&format!("The main window did not open: {e:#}."), cx);
            }
            set_policy(cx);
            if foreground {
                cx.activate(true);
            }
        });
    })
    .detach();
}

/// Without its main window the app has nothing to show: it says why and ends, never silently.
pub fn failed(why: &str, cx: &mut App) {
    log::error!("{why}");
    (cx.global::<Shell>().tell)(&format!(
        "{why}\n\nPaddock trial needs a graphics adapter with Direct3D 11 or Metal. The details are in trial.log."
    ));
    quit(cx);
}

/// The height Paddock's placement reserves for a native title bar.
fn paddock_window_title_bar() -> f64 {
    paddock_dialogs::placement::TITLE_BAR
}

/// The close button of the main window. Paddock's rule decides; the answer is whether GPUI closes the window.
fn close_requested(window: &mut Window, cx: &mut App) -> bool {
    let handle = window.window_handle();
    if dialogs::focus_blocking(handle.window_id(), cx) {
        return false;
    }
    let s = cx.global::<Shell>();
    match decide_close(s.on_close(), 0, s.tray.available(), false) {
        CloseDecision::Close | CloseDecision::Background => {
            go_to_tray(cx);
            true
        }
        CloseDecision::Quit => {
            cx.defer(quit);
            false
        }
        CloseDecision::Ask => {
            let question = Question {
                title: "Close Paddock trial".into(),
                message: "Keep the app running in the menu bar, or quit it?".into(),
                input: None,
                buttons: vec![("keep", "Keep running"), ("quit", "Quit")],
                cancel: Some("Cancel"),
            };
            cx.defer(move |cx| {
                dialogs::ask(handle, question, cx, move |answer, cx| match answer.map(|a| a.button) {
                    Some("keep") => {
                        go_to_tray(cx);
                        let _ = handle.update(cx, |_, w, _| w.remove_window());
                    }
                    Some(_) => quit(cx),
                    None => {}
                });
            });
            false
        }
    }
}

/// Saves, closes the popped-out views and forgets the main window; the app stays in the tray.
fn go_to_tray(cx: &mut App) {
    save_now(cx);
    let Some((_, bench)) = cx.global_mut::<Shell>().main.take() else {
        return;
    };
    let windows = bench.read(cx).windows();
    cx.defer(move |cx| {
        pages::close_all(cx);
        for w in windows {
            // One that is closed already needs nothing.
            let _ = w.update(cx, |_, w, _| w.remove_window());
        }
        set_policy(cx);
    });
}

pub fn quit(cx: &mut App) {
    save_now(cx);
    cx.global::<Shell>().tray.remove();
    cx.quit();
}

/// Writes the state now.
pub fn save_now(cx: &mut App) {
    let s = cx.global::<Shell>();
    let mut next = s.saved.clone();
    if let Some((_, bench)) = &s.main {
        next.workbench = Some(bench.read(cx).save(cx));
    }
    let s = cx.global_mut::<Shell>();
    s.saved = next;
    s.save_later = None;
    let result = serde_json::to_value(&s.saved)
        .map_err(|e| e.to_string())
        .and_then(|v| s.store.set(KEY, Some(v)).map_err(|e| e.to_string()));
    if let Err(e) = result {
        log::error!("the state was not saved: {e}");
    }
}

fn save_soon(cx: &mut App) {
    let task = cx.spawn(async move |cx| {
        cx.background_executor().timer(SAVE_AFTER).await;
        cx.update(save_now);
    });
    cx.global_mut::<Shell>().save_later = Some(task);
}

fn close_popover(cx: &mut App) {
    let s = cx.global_mut::<Shell>();
    if let Some(p) = s.popover.take() {
        s.popover_closed = Some(Instant::now());
        cx.defer(move |cx| {
            let _ = p.update(cx, |_, w, _| w.remove_window());
        });
    }
}

/// The popover's place for an icon on a display, logical px.
pub fn popover_at(icon: Rect, work: paddock_dialogs::placement::Rect) -> (f64, f64) {
    // The whole height of the display, so that the upper half counts as "menu bar at the top".
    let monitor = Rect {
        x: work.x,
        y: 0.0,
        w: work.width,
        h: work.y + work.height,
    };
    let (x, y, _) = place(icon, POPOVER, Some(monitor), std::env::consts::OS);
    (x, y)
}

fn toggle_popover(cx: &mut App) {
    let s = cx.global::<Shell>();
    if s.popover.is_some() {
        return close_popover(cx);
    }
    // The click that took the focus from the popover closed it already.
    if click_closes(s.popover_closed.map(|t| t.elapsed())) {
        return;
    }
    let (Some(icon), Some(screen)) = (s.tray.rect(), screen::saved(None, cx)) else {
        log::info!("the tray icon has no place on the screen: the window opens instead of the popover");
        return show_main(cx);
    };
    let foreground = s.foreground;
    let (x, y) = popover_at(icon, screen.monitor.work);
    let options = WindowOptions {
        window_bounds: Some(screen::window_bounds(x, y, POPOVER.0, POPOVER.1)),
        display_id: Some(screen.id),
        titlebar: None,
        kind: WindowKind::PopUp,
        focus: foreground,
        is_movable: false,
        is_resizable: false,
        ..Default::default()
    };
    crate::screen::open_window(options, cx, move |window, cx| {
        cx.global_mut::<Shell>().popover = Some(window.window_handle());
        cx.new(|cx| PopoverView::new(window, cx))
    })
    .detach_and_log_err(cx);
}

/// Runs a command, from a key, a menu, a button or a test.
pub fn run(command: &Command, cx: &mut App) {
    let main = cx.global::<Shell>().main.clone();
    if command.id == QUIT_COMMAND {
        return quit(cx);
    }
    let Some((window, bench)) = main else {
        // The menu bar of an app without a window: a command brings the window back.
        return if command.id == commands::TRAY_BUSY {
            toggle_busy(cx)
        } else {
            show_main(cx)
        };
    };
    // A dialog of the main window comes first.
    if dialogs::focus_blocking(window.window_id(), cx) {
        return;
    }
    let (name, view) = command.parts();
    match (name, view) {
        (commands::PAGE, Some(page)) => {
            let page = page.to_string();
            cx.defer(move |cx| pages::open(&page, cx));
        }
        (commands::DYNO_STATE, Some(state)) => {
            let state = state.to_string();
            cx.defer(move |cx| pages::dyno_state(&state, cx));
        }
        (_, Some(view)) => {
            let (name, view) = (name.to_string(), view.to_string());
            on_window(window, cx, move |w, cx| {
                let known = bench.update(cx, |b, cx| b.run(&name, &view, w, cx));
                if !known {
                    log::warn!("no command {name}");
                }
            });
        }
        (commands::ABOUT, _) => about(window, cx),
        (commands::RENAME, _) => rename(window, &bench, cx),
        (commands::RESET, _) => reset(window, bench, cx),
        (commands::DARK, _) => {
            let s = cx.global_mut::<Shell>();
            s.saved.scheme = if s.saved.scheme == Scheme::Dark {
                Scheme::Light
            } else {
                Scheme::Dark
            };
            let scheme = s.saved.scheme;
            if let Err(e) = apply(scheme, cx) {
                log::error!("the theme was not applied: {e}");
            }
            changed(cx);
        }
        (commands::IN_WINDOW_MENU, _) => {
            let s = cx.global_mut::<Shell>();
            s.saved.in_window_menu = !s.saved.in_window_menu;
            changed(cx);
        }
        (commands::TRAY_BUSY, _) => toggle_busy(cx),
        (commands::CLOSE, _) => on_window(window, cx, |w, cx| {
            if close_requested(w, cx) {
                w.remove_window();
            }
        }),
        ("window.minimize", _) => on_window(window, cx, |w, _| w.minimize_window()),
        ("window.zoom", _) => on_window(window, cx, |w, _| w.zoom_window()),
        ("app.hide", _) => cx.hide(),
        ("app.hide-others", _) => cx.hide_other_apps(),
        ("app.show-all", _) => cx.unhide_other_apps(),
        (other, _) => log::warn!("no command {other}"),
    }
}

/// Runs `f` on a window after the current update: a command often comes from that very window.
fn on_window(window: AnyWindowHandle, cx: &mut App, f: impl FnOnce(&mut Window, &mut App) + 'static) {
    cx.defer(move |cx| {
        if window.update(cx, |_, w, cx| f(w, cx)).is_err() {
            log::debug!("the window closed before its command ran");
        }
    });
}

fn changed(cx: &mut App) {
    set_menus(cx);
    save_soon(cx);
    cx.refresh_windows();
}

fn toggle_busy(cx: &mut App) {
    let s = cx.global_mut::<Shell>();
    s.tray_busy = !s.tray_busy;
    show_tray(cx);
    set_menus(cx);
    cx.refresh_windows();
}

fn ask(window: AnyWindowHandle, question: Question, cx: &mut App, done: impl FnOnce(Answer, &mut App) + 'static) {
    cx.defer(move |cx| {
        dialogs::ask(window, question, cx, |a, cx| {
            if let Some(a) = a {
                done(a, cx)
            }
        })
    });
}

fn about(window: AnyWindowHandle, cx: &mut App) {
    let question = Question {
        title: "About Paddock trial".into(),
        message: "Paddock's shell on GPUI 0.3.0 and GPUI Kit 1.0.0. A trial, not a product.".into(),
        input: None,
        buttons: vec![("ok", "OK")],
        cancel: None,
    };
    ask(window, question, cx, |_, _| {});
}

fn rename(window: AnyWindowHandle, bench: &Entity<Workbench>, cx: &mut App) {
    let Some(live) = bench.read(cx).panel("live", cx) else { return };
    let question = Question {
        title: "Rename view".into(),
        message: "The new name of the live view:".into(),
        input: Some(live.read(cx).title_text().to_string()),
        buttons: vec![("rename", "Rename")],
        cancel: Some("Cancel"),
    };
    ask(window, question, cx, move |answer, cx| {
        live.update(cx, |p, cx| p.rename(&answer.text, cx));
        changed(cx);
    });
}

fn reset(window: AnyWindowHandle, bench: Entity<Workbench>, cx: &mut App) {
    let question = Question {
        title: "Reset layout".into(),
        message: "All views go back to their first places. What is in them stays.".into(),
        input: None,
        buttons: vec![("reset", "Reset layout")],
        cancel: Some("Cancel"),
    };
    ask(window, question, cx, move |_, cx| {
        let _ = window.update(cx, |_, w, cx| bench.update(cx, |b, cx| b.reset(w, cx)));
    });
}

/// The main window's content.
pub struct MainView {
    bench: Entity<Workbench>,
    _subscriptions: [Subscription; 3],
}

impl MainView {
    fn new(bench: Entity<Workbench>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        note_bounds(window, cx);
        Self {
            _subscriptions: [
                cx.subscribe(&bench, |_, _, _: &Changed, cx| {
                    cx.defer(save_soon);
                    cx.notify();
                }),
                cx.observe_window_bounds(window, |_, window, cx| {
                    note_bounds(window, cx);
                    save_soon(cx);
                }),
                cx.observe_window_activation(window, |_, window, cx| {
                    if window.is_window_active() {
                        let id = window.window_handle().window_id();
                        cx.defer(move |cx| {
                            dialogs::focus_blocking(id, cx);
                        });
                    }
                }),
            ],
            bench,
        }
    }
}

fn note_bounds(window: &Window, cx: &mut App) {
    let (bounds, display) = (bounds_of(window), screen::uuid(window, cx));
    let s = cx.global_mut::<Shell>();
    (s.saved.bounds, s.saved.display) = (bounds, display);
}

impl Render for MainView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = pd(cx);
        let checks = cx.global::<Shell>().checks();
        let in_window = checks.in_window_menu || !cfg!(target_os = "macos");
        let menu = in_window.then(|| match cx.global::<Shell>().menu.clone() {
            Some(m) => m,
            None => {
                let m = AppMenuBar::new(cx);
                cx.global_mut::<Shell>().menu = Some(m.clone());
                m
            }
        });
        if let Some(m) = &menu
            && cx.global_mut::<Shell>().menus_of.replace(checks) != Some(checks)
        {
            m.update(cx, |m, cx| m.reload(cx));
        }
        let bench = self.bench.read(cx);
        let places: Vec<_> = panel::VIEWS.iter().map(|v| (v, bench.where_is(v.id, cx))).collect();
        let out = places.iter().filter(|(_, p)| !matches!(*p, "dock" | "closed")).count();
        let activity = v_flex()
            .w(px(ACTIVITY_BAR))
            .h_full()
            .py_2()
            .gap_1()
            .items_center()
            .flex_shrink_0()
            .bg(t.surface_1)
            .border_r_1()
            .border_color(t.hairline)
            .children(places.iter().map(|(v, at)| {
                let command = format!("{}:{}", commands::SHOW_VIEW, v.id);
                Button::new(SharedString::from(format!("show-{}", v.id)))
                    .icon(Icon::new(v.icon.clone()))
                    .ghost()
                    .selected(*at != "closed" && *at != "auto-hidden")
                    .tooltip(v.title)
                    .on_click(move |_, w, cx| w.dispatch_action(Box::new(Command::new(command.clone())), cx))
            }));
        let status = h_flex()
            .h(px(STATUS_BAR))
            .flex_shrink_0()
            .px_3()
            .gap_4()
            .justify_between()
            .bg(t.surface_1)
            .border_t_1()
            .border_color(t.hairline)
            .text_size(px(12.0))
            .text_color(t.text_muted)
            .child(div().child(if checks.tray_busy { "Working" } else { "Ready" }))
            .child(
                h_flex()
                    .gap_4()
                    .child(SharedString::from(format!("{out} outside the dock")))
                    .child(div().font_family(MONO).child("gpui 0.3.0")),
            );
        v_flex()
            .size_full()
            .relative()
            .bg(t.bg)
            .text_color(t.text)
            .child(
                TitleBar::new()
                    .h(px(TITLE_BAR))
                    .when_some(menu, |b, m| b.child(h_flex().h_full().child(m)))
                    .child(div().flex_1().text_center().text_color(t.text_muted).child(commands::APP_NAME))
                    .child(h_flex().pr_2().child(crate::workbench::command_button(
                        "toggle-theme",
                        if checks.dark {
                            gpui_kit::component::IconName::Sun
                        } else {
                            gpui_kit::component::IconName::Moon
                        },
                        commands::DARK.into(),
                        "Light or dark",
                    ))),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .items_start()
                    .child(activity)
                    .child(self.bench.clone()),
            )
            .child(status)
            .children(dialogs::shield(window, cx))
    }
}

/// The popover at the tray icon; closes when it loses the focus.
struct PopoverView {
    _blur: Subscription,
}

impl PopoverView {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut was_active = false;
        let blur = cx.observe_window_activation(window, move |_, window, cx| {
            if window.is_window_active() {
                was_active = true;
            } else if was_active {
                cx.defer(close_popover);
            }
        });
        Self { _blur: blur }
    }
}

impl Render for PopoverView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = pd(cx);
        let busy = cx.global::<Shell>().tray_busy;
        v_flex()
            .size_full()
            .p_4()
            .gap_3()
            .bg(t.surface_3)
            .text_color(t.text)
            .border_1()
            .border_color(t.border_strong)
            .child(div().font_weight(gpui::FontWeight::BOLD).child(commands::APP_NAME))
            .child(
                div()
                    .text_color(t.text_muted)
                    .child(if busy { "Working" } else { "Nothing is running" }),
            )
            .child(div().flex_1())
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("popover-show")
                            .label("Show window")
                            .primary()
                            .on_click(|_, _, cx| cx.defer(show_main)),
                    )
                    .child(Button::new("popover-quit").label("Quit").on_click(|_, _, cx| cx.defer(quit))),
            )
    }
}
