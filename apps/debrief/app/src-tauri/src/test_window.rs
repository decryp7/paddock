//! What stands in the place of windows in tests: it hears every message and says how the windows look.

use crate::app::{App, LateApp, Page, To};
use crate::desk::{Desk, Ended, Gone, Look, Mirror, Order, System};
use serde_json::Value;
use std::sync::{Arc, Mutex, OnceLock};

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
    tray: bool,
    given_up: usize,
    taken_back: usize,
    ended: bool,
    deaf: bool,
}

/// The screen of a test app. It does an order at once, on the thread that gave it, and says what came of it.
#[derive(Clone, Default)]
pub struct Screen(Arc<Mutex<Inner>>, Arc<OnceLock<Mirror>>, Arc<OnceLock<LateApp>>);

impl Screen {
    pub fn with_desk() -> (Screen, Desk) {
        let screen = Screen::default();
        let does = screen.clone();
        let (desk, mirror) = Desk::new(move |order| {
            if crate::sync::lock(&does.0).deaf {
                return Err(Ended);
            }
            does.does(order);
            Ok(())
        });
        assert!(screen.1.set(mirror).is_ok(), "made just now");
        (screen, desk)
    }

    /// The app that hears how the windows stand.
    pub fn belongs_to(&self, app: LateApp) {
        assert!(self.2.set(app).is_ok(), "one app per screen");
    }

    fn does(&self, order: Order) {
        match order {
            Order::Reveal { window } => self.shows(&window, Look::shown()),
            Order::Hide { window } => self.shows(&window, Look::default()),
            // A new window stands in the mirror already. Nothing here looks at a title, and a test closes a window itself.
            Order::Open { .. } | Order::SetTitle { .. } | Order::Close { .. } => {}
        }
    }

    /// This is how a window stands now.
    pub fn shows(&self, window: &str, look: Look) {
        let mirror = self.1.get().expect("made with its desk");
        match self.2.get().and_then(LateApp::app) {
            Some(app) => crate::window_manager::seen(&app, mirror, window, look),
            None => {
                mirror.shows(window, look);
            }
        }
    }

    pub fn listen(&self, window: Option<&str>, message: &str, f: impl Fn(Event) + Send + Sync + 'static) {
        let listener = (window.map(String::from), message.to_string(), Arc::new(f) as Listener);
        crate::sync::lock(&self.0).listeners.push(listener);
    }

    /// This window is gone.
    pub fn gone(&self, app: &App, window: &str, why: Gone) {
        assert!(app.desk().look(window).is_some(), "{window} isn't on the screen");
        crate::window_manager::gone(app, self.1.get().expect("made with its desk"), window, why);
    }

    /// As when the program is ending.
    pub fn stops_taking_orders(&self) {
        crate::sync::lock(&self.0).deaf = true;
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

impl System for Screen {
    fn make_tray(&self) {
        self.set_tray(true);
    }

    fn has_tray(&self) -> bool {
        crate::sync::lock(&self.0).tray
    }

    fn place(&self, _: &str) -> Option<(crate::browser::placement::Rect, Vec<crate::browser::placement::Display>)> {
        None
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
