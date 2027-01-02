//! What Dyno's shell asks of its windows: is one open, show this, tell the person that. The window layer implements [`Front`];
//! the tests use a fake one. Nothing here knows how a window is made.

use crate::dto::AgentStatus;
use dyno_core::activity::ActivityEntry;
use dyno_core::alarms::AlarmChange;
use dyno_core::alerts::Alert;
use dyno_core::disk::scan::DiskScanStatus;
use dyno_core::disk::volume::Volume;
use dyno_core::power::schedule::WakesView;
use dyno_core::power::PowerView;
use dyno_core::protocol::LiveUpdate;
use dyno_core::settings::Settings;
use dyno_core::tray_host::TrayAvailability;
use dyno_core::widgets::popover_values::{Page, PopoverSurfaceValues, SettingsSection};
use dyno_core::widgets::DynoSurface;
use dyno_core::wol::WolView;
use paddock_health::notify::centre::NewNotice;

/// Something the windows show has changed.
#[derive(Debug, Clone)]
pub enum Push {
    /// New readings. Only sent while a window is open.
    Live(Box<LiveUpdate>),
    /// An alert was written.
    Alert(Box<Alert>),
    /// A row of the activity log. A row that is known already (by its id) is the same row again.
    Activity(Box<ActivityEntry>),
    /// Whether the agent runs. Repeated while a window is open, for a window that opened after the change.
    Agent(AgentStatus),
    /// An alarm was raised, acknowledged or cleared.
    Alarm(Box<AlarmChange>),
    /// How a disk scan goes.
    DiskScan(Box<DiskScanStatus>),
    /// The volumes that are mounted now.
    DiskVolumes(dyno_core::process::ListOrReason<Volume>),
    /// How a job of the agent goes (the app's own jobs come from its [`paddock_jobs::JobRegistry`]).
    Job(Box<paddock_jobs::JobSnapshot>),
    /// The values of the tray popup. Only sent while it is open.
    PopoverValues(Box<PopoverSurfaceValues>),
    /// A widget layout was edited: whoever shows it reads it again.
    WidgetLayout(DynoSurface),
    /// The main window, and no other, opens a page. A main window that is still being made misses this and
    /// asks [`crate::shell::Shell::take_navigation`] when it starts.
    Navigate(Page),
    /// The keep-awake state.
    Power(Box<PowerView>),
    /// The computers that Wake-on-LAN knows.
    Wol(Box<WolView>),
    /// The scheduled wakes.
    Wakes(Box<WakesView>),
    /// Somebody saved Dyno's settings in this window or from the tray, and these hold now.
    Settings(Box<Settings>),
    /// Whether the desktop shows the tray icons.
    Tray(TrayAvailability),
}

/// The windows, as the shell sees them. Every function may be called from any thread and returns at once.
pub trait Front: Send + Sync {
    /// Whether any window is open. With none, nobody is told about readings.
    fn window_open(&self) -> bool;
    /// Shows a change. The window layer logs it when that doesn't work.
    fn tell(&self, push: Push);
    /// Puts a message into the app's own list of notices.
    fn post(&self, notice: NewNotice);
    /// What the message with this cause was about is over: the message goes.
    fn over(&self, cause: String);
}

/// What the system's save dialog says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveAs {
    /// The dialog's title.
    pub title: String,
    /// The suggested file name.
    pub name: String,
    /// The words for the kind of file.
    pub kind: String,
    /// The extension of that kind, without a dot.
    pub extension: String,
}

/// The system's own dialogs and what else a button needs of the desktop. The dialogs wait for the person, so nobody calls them on the
/// window's thread.
pub trait Desk: Send + Sync {
    /// Asks for a folder. `None`: the person cancelled. `title` says what for, where the system's dialog has a title; those of the new
    /// windows have none.
    fn pick_folder(&self, title: &str) -> Option<std::path::PathBuf>;
    /// Asks where to save a file. `None`: the person cancelled.
    fn save_as(&self, dialog: &SaveAs) -> Option<std::path::PathBuf>;
    /// Opens a web address in the browser. When that doesn't work, a dialog says why and offers the address, and this waits until it is
    /// closed.
    ///
    /// # Errors
    /// Dyno ends meanwhile, so nothing more is known.
    fn open_url(&self, url: &str) -> Result<(), String>;
    /// Opens a page of the Windows settings.
    ///
    /// # Errors
    /// Windows did not open it, and why.
    fn open_settings(&self, page: &str) -> Result<(), String>;
    /// Shows the main window, or makes it: a person chose something in the popup.
    fn show_main(&self);
    /// Shows the main window, and the settings at this section in front of it.
    fn show_settings(&self, section: SettingsSection);
    /// Shows an error in a dialog of the system and waits until it is closed: for a moment when no window of Dyno can say it.
    fn tell_error(&self, title: &str, text: &str);
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;

    /// Windows that only remember what they were told.
    #[derive(Default)]
    pub(crate) struct FakeFront {
        pub window: AtomicBool,
        pub told: Mutex<Vec<Push>>,
        pub posted: Mutex<Vec<NewNotice>>,
        pub over: Mutex<Vec<String>>,
    }

    impl FakeFront {
        /// What was told since the last call.
        pub(crate) fn take(&self) -> Vec<Push> {
            std::mem::take(&mut *self.told.lock().unwrap())
        }
        /// Opens or closes the one window.
        pub(crate) fn show_window(&self, open: bool) {
            self.window.store(open, Ordering::SeqCst);
        }
    }

    impl Front for FakeFront {
        fn window_open(&self) -> bool {
            self.window.load(Ordering::SeqCst)
        }
        fn tell(&self, push: Push) {
            self.told.lock().unwrap().push(push);
        }
        fn post(&self, notice: NewNotice) {
            self.posted.lock().unwrap().push(notice);
        }
        fn over(&self, cause: String) {
            self.over.lock().unwrap().push(cause);
        }
    }

    /// A desktop whose person has decided already.
    #[derive(Default)]
    pub(crate) struct FakeDesk {
        /// What the person picks in every dialog.
        pub picks: Option<std::path::PathBuf>,
        /// Why the settings of Windows don't open, if so.
        pub refuses: Option<String>,
        pub did: Mutex<Vec<String>>,
    }

    impl FakeDesk {
        pub(crate) fn picking(path: impl Into<std::path::PathBuf>) -> FakeDesk {
            FakeDesk {
                picks: Some(path.into()),
                ..Default::default()
            }
        }
        fn note(&self, what: String) {
            self.did.lock().unwrap().push(what);
        }
        /// What was asked of the desktop since the last call.
        pub(crate) fn take(&self) -> Vec<String> {
            std::mem::take(&mut *self.did.lock().unwrap())
        }
    }

    impl Desk for FakeDesk {
        fn pick_folder(&self, title: &str) -> Option<std::path::PathBuf> {
            self.note(format!("folder: {title}"));
            self.picks.clone()
        }
        fn save_as(&self, d: &SaveAs) -> Option<std::path::PathBuf> {
            self.note(format!("save: {}: {} ({}, {})", d.title, d.name, d.kind, d.extension));
            self.picks.clone()
        }
        fn open_url(&self, url: &str) -> Result<(), String> {
            // One that doesn't open is no error: the real desk tells the person.
            self.note(format!("open: {url}"));
            Ok(())
        }
        fn open_settings(&self, page: &str) -> Result<(), String> {
            self.note(format!("settings: {page}"));
            self.refuses.clone().map_or(Ok(()), Err)
        }
        fn show_main(&self) {
            self.note("show main".into());
        }
        fn show_settings(&self, section: SettingsSection) {
            self.note(format!("show settings: {section:?}"));
        }
        fn tell_error(&self, title: &str, text: &str) {
            self.note(format!("error: {title}: {text}"));
        }
    }
}
