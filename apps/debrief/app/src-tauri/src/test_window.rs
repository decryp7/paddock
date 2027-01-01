//! What stands in the place of windows in tests: it hears every message and says how the windows look.

use crate::app::{App, Page, To};
use crate::desk::{Desk, Look, Opening};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub struct Event(String);

impl Event {
    pub fn payload(&self) -> &str {
        &self.0
    }
}

type Listener = Arc<dyn Fn(Event) + Send + Sync>;

#[derive(Default)]
struct Inner {
    /// Window (`None`: any), message, listener.
    listeners: Vec<(Option<String>, String, Listener)>,
    windows: BTreeMap<String, Look>,
    tray: bool,
    given_up: usize,
    taken_back: usize,
    ended: bool,
}

/// The screen of a test app.
#[derive(Clone, Default)]
pub struct Screen(Arc<Mutex<Inner>>);

impl Screen {
    pub fn listen(&self, window: Option<&str>, message: &str, f: impl Fn(Event) + Send + Sync + 'static) {
        let listener = (window.map(String::from), message.to_string(), Arc::new(f) as Listener);
        crate::sync::lock(&self.0).listeners.push(listener);
    }

    pub fn put(&self, window: &str, look: Look) {
        crate::sync::lock(&self.0).windows.insert(window.to_string(), look);
    }

    pub fn set_tray(&self, there: bool) {
        crate::sync::lock(&self.0).tray = there;
    }

    /// How often the place of the running instance was given up.
    pub fn gave_up_place(&self) -> usize {
        crate::sync::lock(&self.0).given_up
    }

    /// How often the place of the running instance was taken back.
    pub fn took_place_back(&self) -> usize {
        crate::sync::lock(&self.0).taken_back
    }

    fn change(&self, window: &str, f: impl FnOnce(&mut Look)) -> Result<(), String> {
        let mut screen = crate::sync::lock(&self.0);
        let look = screen.windows.get_mut(window).ok_or("this window was closed")?;
        f(look);
        Ok(())
    }

    pub fn ended(&self) -> bool {
        crate::sync::lock(&self.0).ended
    }
}

impl Page for Screen {
    fn hears(&self, to: To<'_>, message: &str, payload: Value) {
        // Out of the lock: a listener may send again.
        let hearing: Vec<Listener> = crate::sync::lock(&self.0)
            .listeners
            .iter()
            .filter(|(w, m, _)| m == message && w.as_deref().is_none_or(|w| to.reaches(w)))
            .map(|(_, _, f)| f.clone())
            .collect();
        for f in hearing {
            f(Event(payload.to_string()));
        }
    }
}

impl Desk for Screen {
    fn open(&self, window: &str, opening: Opening) -> Result<(), String> {
        let look = match opening {
            Opening::Shown => Look::shown(),
            Opening::Hidden => Look::default(),
        };
        self.put(window, look);
        Ok(())
    }

    fn reveal(&self, window: &str) -> Result<(), String> {
        self.change(window, |look| *look = Look::shown())
    }

    fn hide(&self, window: &str) -> Result<(), String> {
        self.change(window, |look| look.visible = false)
    }

    fn close(&self, window: &str) -> Result<(), String> {
        self.change(window, |_| ())
    }

    fn set_title(&self, window: &str, _: &str) -> Result<(), String> {
        self.change(window, |_| ())
    }

    fn make_tray(&self) {
        self.set_tray(true);
    }

    fn has_tray(&self) -> bool {
        crate::sync::lock(&self.0).tray
    }

    fn look(&self, window: &str) -> Option<Look> {
        crate::sync::lock(&self.0).windows.get(window).copied()
    }

    fn place(&self, _: &str) -> Option<(crate::dialog_placement::Rect, Vec<crate::dialog_placement::Monitor>)> {
        None
    }

    fn windows(&self) -> Vec<String> {
        crate::sync::lock(&self.0).windows.keys().cloned().collect()
    }

    fn notify(&self, _: &str, _: &str) -> Result<(), String> {
        Ok(())
    }

    fn ask_to_notify(&self) {}

    fn give_up_place(&self) {
        crate::sync::lock(&self.0).given_up += 1;
    }

    fn take_place_back(&self) -> Result<(), String> {
        crate::sync::lock(&self.0).taken_back += 1;
        Ok(())
    }

    fn end(&self) {
        crate::sync::lock(&self.0).ended = true;
    }
}

/// One window of a test app.
#[derive(Clone)]
pub struct TestWindow {
    pub app: App,
    pub label: String,
}

impl std::ops::Deref for TestWindow {
    type Target = App;

    fn deref(&self) -> &App {
        &self.app
    }
}

impl TestWindow {
    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn listen(&self, message: &str, f: impl Fn(Event) + Send + Sync + 'static) {
        self.app.screen().listen(Some(&self.label), message, f);
    }
}
