//! What Debrief's functions get in the place of a window toolkit's handle: the app's services and one way out for messages.

use serde::Serialize;
use serde_json::Value;
use std::sync::Arc;

/// Who hears a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum To<'a> {
    Everyone,
    /// The window itself, without its panels.
    Window(&'a str),
    /// A window with its panels and dialogs: they show the same workspace.
    Group(&'a str),
}

impl To<'_> {
    pub fn reaches(self, window: &str) -> bool {
        match self {
            To::Everyone => true,
            To::Window(label) => label == window,
            To::Group(label) => label == window || crate::panel_windows::resolve(window) == label,
        }
    }
}

/// The way out: whoever shows Debrief hears its messages here.
pub trait Page: Send + Sync {
    fn hears(&self, to: To<'_>, message: &str, payload: Value);
}

/// A service that is always there.
pub trait Holds<T> {
    fn held(&self) -> &T;
}

/// The handle: cheap to clone.
#[derive(Clone)]
pub struct App(Arc<Inner>);

/// The app for a service that is made before it. Holds nothing alive.
#[derive(Clone)]
pub struct LateApp(std::sync::Weak<Inner>);

impl LateApp {
    /// `None` while the app is being made and after it ended.
    pub fn app(&self) -> Option<App> {
        self.0.upgrade().map(App)
    }
}

struct Inner {
    services: Services,
    page: Box<dyn Page>,
    desk: crate::desk::Desk,
    system: Box<dyn crate::desk::System>,
    #[cfg(test)]
    probe: std::sync::OnceLock<(crate::test_window::Screen, Arc<crate::jobs::ManualClock>)>,
}

macro_rules! services {
    ($($(#[$m:meta])* $name:ident: $t:ty),* $(,)?) => {
        /// Every service of the app. A new one is a line here; without its value Debrief does not compile.
        pub struct Services { $($(#[$m])* pub $name: $t),* }
        $($(#[$m])* impl Holds<$t> for Services { fn held(&self) -> &$t { &self.$name } })*
    };
}

services! {
    context: crate::app_context::AppContext,
    state: crate::AppState,
    windows: Arc<crate::windows::Windows>,
    lifecycle: Arc<crate::lifecycle::Lifecycle>,
    part_notes: paddock_env::PartNotes,
    timings: crate::startup_timings::StartupTimings,
    after_paint: crate::after_first_paint::AfterFirstPaint,
    background: crate::background::BackgroundTasks,
    prefs: crate::window_prefs::SharedPrefs,
    notifier: crate::notify::Notifier,
    jobs: crate::jobs::Jobs,
    centre: crate::notification_centre::NotificationCentre,
    health: Arc<crate::health::hub::Health>,
    settings: crate::settings::SettingsService,
    symbols: Arc<crate::symbols::Symbols>,
    ai: crate::ai::AiState,
    video: Option<crate::video::VideoState>,
    updates: Arc<crate::updater::Updates>,
    browser: crate::browser::BrowserState,
    renderers: Arc<crate::browser::sessions::Renderers>,
    approvals: Arc<crate::browser::Approvals>,
    grants: crate::paths::PathGrants,
    recents: crate::recent::Recents,
    single_instance: crate::instance::SingleInstance,
    scopes: crate::window_scoped::WindowScopes,
    reports: crate::activity::report::open::OpenedReports,
    collections: crate::tools::CollectionJobs,
    storage: crate::storage::StorageJobs,
}

impl Holds<crate::lifecycle::Lifecycle> for Services {
    fn held(&self) -> &crate::lifecycle::Lifecycle {
        &self.lifecycle
    }
}

impl Holds<crate::windows::Windows> for Services {
    fn held(&self) -> &crate::windows::Windows {
        &self.windows
    }
}

impl App {
    /// `services` gets the handle that some of them need for later: it leads to the app once the app is there.
    pub fn new(
        page: Box<dyn Page>,
        desk: crate::desk::Desk,
        system: Box<dyn crate::desk::System>,
        services: impl FnOnce(LateApp) -> Services,
    ) -> App {
        App(Arc::new_cyclic(|inner| Inner {
            services: services(LateApp(inner.clone())),
            page,
            desk,
            system,
            #[cfg(test)]
            probe: Default::default(),
        }))
    }

    pub fn state<T>(&self) -> &T
    where
        Services: Holds<T>,
    {
        self.0.services.held()
    }

    pub fn desk(&self) -> &crate::desk::Desk {
        &self.0.desk
    }

    pub fn system(&self) -> &dyn crate::desk::System {
        self.0.system.as_ref()
    }

    pub fn emit(&self, message: &str, payload: impl Serialize) -> serde_json::Result<()> {
        self.say(To::Everyone, message, payload)
    }

    pub fn emit_to(&self, window: &str, message: &str, payload: impl Serialize) -> serde_json::Result<()> {
        self.say(To::Window(window), message, payload)
    }

    /// Like [`App::emit_to`], also to the window's panels and dialogs.
    pub fn emit_to_group(&self, window: &str, message: &str, payload: impl Serialize) -> serde_json::Result<()> {
        self.say(To::Group(window), message, payload)
    }

    fn say(&self, to: To<'_>, message: &str, payload: impl Serialize) -> serde_json::Result<()> {
        self.0.page.hears(to, message, serde_json::to_value(payload)?);
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn probe(&self, screen: crate::test_window::Screen, clock: Arc<crate::jobs::ManualClock>) {
        screen.belongs_to(LateApp(Arc::downgrade(&self.0)));
        assert!(self.0.probe.set((screen, clock)).is_ok(), "one screen per app");
    }

    #[cfg(test)]
    pub(crate) fn screen(&self) -> &crate::test_window::Screen {
        &self.0.probe.get().expect("made by test_support").0
    }

    #[cfg(test)]
    pub(crate) fn clock(&self) -> &Arc<crate::jobs::ManualClock> {
        &self.0.probe.get().expect("made by test_support").1
    }

    #[cfg(test)]
    pub(crate) fn listen_any(&self, message: &str, f: impl Fn(crate::test_window::Event) + Send + Sync + 'static) {
        self.screen().listen(None, message, f);
    }

    /// The tests' word for the handle itself.
    #[cfg(test)]
    pub fn handle(&self) -> &App {
        self
    }
}

/// Nobody listens any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gone;

/// One answer that comes in pieces (progress). The listener says whether it still wants more.
pub struct Channel<T>(Arc<dyn Fn(T) -> bool + Send + Sync>);

impl<T> Clone for Channel<T> {
    fn clone(&self) -> Channel<T> {
        Channel(self.0.clone())
    }
}

impl<T> Channel<T> {
    pub fn new(hears: impl Fn(T) -> bool + Send + Sync + 'static) -> Channel<T> {
        Channel(Arc::new(hears))
    }

    pub fn send(&self, piece: T) -> Result<(), Gone> {
        if (self.0)(piece) {
            Ok(())
        } else {
            Err(Gone)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn a_message_reaches_the_windows_it_is_for() {
        let panel = crate::panel_windows::popout_label("w-2", 3);
        for (to, reached) in [
            (To::Everyone, [true, true, true, true]),
            (To::Window("w-2"), [false, true, false, false]),
            (To::Group("w-2"), [false, true, true, true]),
        ] {
            assert_eq!(["main", "w-2", &panel, "d-w-2-1"].map(|w| to.reaches(w)), reached, "{to:?}");
        }
    }

    #[test]
    fn a_channel_says_when_nobody_listens_any_more() {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let into = heard.clone();
        let channel = Channel::new(move |n: u32| {
            crate::sync::lock(&into).push(n);
            n < 2
        });
        assert_eq!([1, 2].map(|n| channel.clone().send(n)), [Ok(()), Err(Gone)]);
        assert_eq!(*crate::sync::lock(&heard), [1, 2]);
    }
}
