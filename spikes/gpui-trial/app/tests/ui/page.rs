//! Tests read like page objects: `app.main().click("show-live")`. An element is found by its name: the id of a Kit control, its
//! accessible label (menu items), or the `debug_selector` of our own elements. Every step draws the window first, as a user sees
//! it, and a missing element says what the window has instead.

use gpui::{AnyWindowHandle, AppContext, Bounds, Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualTestContext};
use gpui::{point, px};
use gpui_kit::test::{ElementSnapshot, TestQueryExt, TestWindowExt};
use gpui_trial::commands::Command;
use gpui_trial::shell::{Config, SAVE_AFTER, Shell, start};
use gpui_trial::tray::{FakeTray, TrayEvent};
use gpui_trial::workbench::Workbench;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

/// A folder of one test, removed at its end.
pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!("gpui-trial-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The whole app in memory, with a tray that only remembers.
pub struct TestApp {
    pub cx: TestAppContext,
    pub tray: Rc<FakeTray>,
    events: futures::channel::mpsc::UnboundedSender<TrayEvent>,
    /// What the app said without a window.
    pub told: Rc<std::cell::RefCell<Vec<String>>>,
}

impl TestApp {
    pub fn start(cx: &TestAppContext, data: &Path) -> Self {
        Self::start_with(cx, data, FakeTray::default(), false)
    }

    pub fn start_with(cx: &TestAppContext, data: &Path, tray: FakeTray, hidden: bool) -> Self {
        let (events, received) = futures::channel::mpsc::unbounded();
        let tray = Rc::new(tray);
        let told = Rc::<std::cell::RefCell<Vec<String>>>::default();
        let config = Config {
            data: data.into(),
            tray: tray.clone(),
            tell: {
                let told = told.clone();
                Rc::new(move |t| told.borrow_mut().push(t.to_string()))
            },
            events: received,
            foreground: true,
            hidden,
        };
        // An app of its own: a second start in the test is a new process as far as the app can tell.
        let cx = cx.new_app();
        cx.update(|cx| start(config, cx)).unwrap();
        let app = Self { cx, tray, events, told };
        app.settle();
        app
    }

    pub fn settle(&self) {
        self.cx.run_until_parked();
    }

    /// Lets time pass on the test's clock.
    pub fn wait(&self, time: Duration) {
        self.cx.executor().advance_clock(time);
        self.settle();
    }

    pub fn windows(&self) -> usize {
        self.cx.windows().len()
    }

    pub fn has_main(&self) -> bool {
        self.cx.read(|cx| cx.global::<Shell>().main().is_some())
    }

    pub fn main(&self) -> Page {
        let window = self.cx.read(|cx| cx.global::<Shell>().main().map(|(w, _)| *w));
        Page {
            name: "main window",
            window: window.expect("the main window is not open"),
            cx: self.cx.clone(),
        }
    }

    /// The dialog that blocks `page`.
    pub fn dialog_of(&self, page: &Page) -> Option<Page> {
        let window = self.cx.read(|cx| gpui_trial::dialogs::blocking(page.window.window_id(), cx))?;
        Some(Page {
            name: "dialog",
            window,
            cx: self.cx.clone(),
        })
    }

    pub fn dialog(&self) -> Page {
        self.dialog_of(&self.main()).expect("no dialog is open on the main window")
    }

    pub fn popover(&self) -> Option<Page> {
        let window = self.cx.read(|cx| cx.global::<Shell>().popover())?;
        Some(Page {
            name: "tray popover",
            window,
            cx: self.cx.clone(),
        })
    }

    /// The window of one of the trial's pages, and what is in it.
    pub fn page(&self, id: &'static str) -> (Page, gpui::AnyView) {
        let (window, view) = self
            .cx
            .read(|cx| gpui_trial::pages::window(id, cx))
            .unwrap_or_else(|| panic!("the page {id} is not open"));
        (
            Page {
                name: id,
                window,
                cx: self.cx.clone(),
            },
            view,
        )
    }

    /// The window of a popped-out view.
    pub fn popped(&self, view: &str) -> Page {
        let window = self.bench(|b, cx| b.window_of(view, cx));
        Page {
            name: "pop-out",
            window: window.unwrap_or_else(|| panic!("{view} is not popped out")),
            cx: self.cx.clone(),
        }
    }

    pub fn bench<R>(&self, read: impl FnOnce(&Workbench, &gpui::App) -> R) -> R {
        self.cx.read(|cx| {
            let (_, bench) = cx.global::<Shell>().main().expect("the main window is not open");
            read(bench.read(cx), cx)
        })
    }

    pub fn where_is(&self, view: &str) -> &'static str {
        self.bench(|b, cx| b.where_is(view, cx))
    }

    /// The layout and the state of all views, as it would be saved now.
    pub fn layout(&self) -> Value {
        self.bench(|b, cx| serde_json::to_value(b.save(cx)).unwrap())
    }

    pub fn command(&self, id: &str) {
        self.cx.update(|cx| gpui_trial::shell::run(&Command::new(id), cx));
        self.settle();
    }

    pub fn click_tray_icon(&self) {
        self.events.unbounded_send(TrayEvent::Click).unwrap();
        self.settle();
    }

    /// Chooses the tray menu item with this text.
    pub fn click_tray_menu(&self, text: &str) {
        let id = self
            .tray
            .id_of(text)
            .unwrap_or_else(|| panic!("the tray menu has no {text:?}: {:?}", self.tray.shown.borrow()));
        self.events.unbounded_send(TrayEvent::Menu(id)).unwrap();
        self.settle();
    }

    /// Saves and closes everything, as a quit does; the next start reads what is on the disk.
    pub fn stop(self) {
        self.wait(SAVE_AFTER);
        self.cx.update(gpui_trial::shell::save_now);
        for w in self.cx.windows() {
            let _ = self.cx.clone().update_window(w, |_, w, _| w.remove_window());
        }
        self.settle();
    }
}

/// One window of the app.
pub struct Page {
    name: &'static str,
    pub window: AnyWindowHandle,
    cx: TestAppContext,
}

impl Page {
    fn visual(&self) -> VisualTestContext {
        VisualTestContext::from_window(self.window, &self.cx)
    }

    fn drawn(&self) -> VisualTestContext {
        self.cx.run_until_parked();
        let mut cx = self.visual();
        cx.update(|w, cx| w.render_frame(cx));
        cx
    }

    /// Where the element with this name is, or `None` when the window does not show it.
    pub fn bounds(&self, name: &str) -> Option<Bounds<Pixels>> {
        let mut cx = self.drawn();
        let by_id = |e: &ElementSnapshot| e.path().last().is_some_and(|id| id.to_string() == name);
        let kit = cx.update(|w, _| {
            let all = w.elements();
            let found = all
                .iter()
                .find(|e| by_id(e))
                .or_else(|| all.iter().find(|e| e.label() == Some(name)));
            found.filter(|e| e.visible()).map(|e| e.bounds())
        });
        // GPUI wants a name that lives as long as the program; a test has a few dozen.
        kit.or_else(|| cx.debug_bounds(String::from(name).leak()))
    }

    /// Where one of our own elements was drawn last, without a new frame.
    pub fn bounds_drawn(&self, name: &str) -> Option<Bounds<Pixels>> {
        self.visual().debug_bounds(String::from(name).leak())
    }

    pub fn shows(&self, name: &str) -> bool {
        self.bounds(name).is_some()
    }

    fn at(&self, name: &str) -> Point<Pixels> {
        self.bounds(name).unwrap_or_else(|| self.missing(name)).center()
    }

    fn missing(&self, name: &str) -> ! {
        let known = self.drawn().update(|w, _| {
            let mut names: Vec<_> = w
                .elements()
                .iter()
                .filter(|e| e.visible())
                .map(|e| {
                    format!(
                        "{} {:?}",
                        e.path().last().map(ToString::to_string).unwrap_or_default(),
                        e.label().unwrap_or("")
                    )
                })
                .collect();
            names.dedup();
            names.join("\n  ")
        });
        panic!("the {} has no {name:?}. It shows:\n  {known}", self.name)
    }

    pub fn click(&self, name: &str) -> &Self {
        self.click_at(self.at(name))
    }

    pub fn click_with(&self, name: &str, modifiers: Modifiers) -> &Self {
        self.visual().simulate_click(self.at(name), modifiers);
        self
    }

    pub fn click_at(&self, at: Point<Pixels>) -> &Self {
        self.visual().simulate_click(at, Modifiers::default());
        self
    }

    pub fn press(&self, keys: &str) -> &Self {
        self.drawn().simulate_keystrokes(keys);
        self
    }

    pub fn type_text(&self, text: &str) -> &Self {
        self.drawn().simulate_input(text);
        self
    }

    /// Drags from the middle of an element by (`dx`, `dy`), in steps, as a hand does.
    pub fn drag(&self, name: &str, dx: f32, dy: f32) -> &Self {
        let to = self.hold(name, dx, dy);
        self.visual().simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        self
    }

    /// The first part of a drag: the button stays down. Returns where the pointer is.
    pub fn hold(&self, name: &str, dx: f32, dy: f32) -> Point<Pixels> {
        let from = self.at(name);
        let mut cx = self.visual();
        cx.simulate_mouse_move(from, None, Modifiers::default());
        cx.update(|w, cx| w.render_frame(cx));
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        for step in 1..=4 {
            // The page draws between two moves, as on a screen.
            cx.update(|w, cx| w.render_frame(cx));
            let part = step as f32 / 4.0;
            cx.simulate_mouse_move(
                from + point(px(dx * part), px(dy * part)),
                Some(MouseButton::Left),
                Modifiers::default(),
            );
        }
        cx.update(|w, cx| w.render_frame(cx));
        from + point(px(dx), px(dy))
    }

    /// Lets the button go where the pointer is.
    pub fn release(&self) -> &Self {
        let mut cx = self.drawn();
        let at = cx.update(|w, _| w.mouse_position());
        cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
        self
    }

    /// Turns the wheel over the middle of an element; a positive `dy` is up.
    pub fn scroll(&self, name: &str, dx: f32, dy: f32) -> &Self {
        self.point_at(name, 0.0, 0.0).scroll_here(dx, dy, Modifiers::default())
    }

    /// Moves the pointer to (`dx`, `dy`) from the middle of an element.
    pub fn point_at(&self, name: &str, dx: f32, dy: f32) -> &Self {
        self.point_at_place(self.at(name) + point(px(dx), px(dy)))
    }

    pub fn point_at_place(&self, at: Point<Pixels>) -> &Self {
        let mut cx = self.drawn();
        cx.simulate_mouse_move(at, None, Modifiers::default());
        cx.update(|w, cx| w.render_frame(cx));
        self
    }

    /// Turns the wheel where the pointer is.
    pub fn scroll_here(&self, dx: f32, dy: f32, modifiers: Modifiers) -> &Self {
        let mut cx = self.drawn();
        let position = cx.update(|w, _| w.mouse_position());
        cx.simulate_event(gpui::ScrollEvent {
            position,
            delta: gpui::ScrollDelta::Pixels(point(px(dx), px(dy))),
            modifiers,
            ..Default::default()
        });
        cx.update(|w, cx| w.render_frame(cx));
        self
    }

    pub fn resize(&self, width: f32, height: f32) -> &Self {
        self.cx.simulate_window_resize(self.window, gpui::size(px(width), px(height)));
        self.cx.run_until_parked();
        self
    }

    /// The user's click on the window's close button; whether the window closed.
    pub fn click_close(&self) -> bool {
        let mut cx = self.visual();
        let closes = cx.simulate_close();
        if closes {
            // The system closes the window then; the test's window has no system.
            cx.update(|w, _| w.remove_window());
        }
        self.cx.run_until_parked();
        closes
    }

    /// The window goes without the app's own close path (a compositor or the system ending it): nothing asks the app first.
    pub fn vanish(&self) {
        let mut cx = self.visual();
        cx.update(|w, _| w.remove_window());
        self.cx.run_until_parked();
    }

    pub fn frame(&self) -> Bounds<Pixels> {
        self.drawn().update(|w, _| w.bounds())
    }
}
