//! What Debrief asks of whoever shows its windows. What it decides about them itself is in [`crate::window_manager`].

/// How a window stands now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Look {
    pub visible: bool,
    pub minimized: bool,
    pub focused: bool,
}

impl Look {
    /// In front, as a new window is.
    pub fn shown() -> Look {
        Look {
            visible: true,
            minimized: false,
            focused: true,
        }
    }
}

/// Whether a new window is seen at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opening {
    Shown,
    /// It is there with its files and its session, and [`Desk::reveal`] shows it (a start in the tray).
    Hidden,
}

/// The windows on the screen. Every call may come from any thread and answers at once.
pub trait Desk: Send + Sync {
    /// Makes the window of this workspace.
    fn open(&self, window: &str, opening: Opening) -> Result<(), String>;
    /// Shows a window, also a minimised one, and brings it to the front with its panels and dialogs.
    fn reveal(&self, window: &str) -> Result<(), String>;
    /// Hides a window with its panels and dialogs; it keeps running.
    fn hide(&self, window: &str) -> Result<(), String>;
    /// Closes a window as its close button does: [`crate::window_manager::close_requested`] is asked first.
    fn close(&self, window: &str) -> Result<(), String>;
    fn set_title(&self, window: &str, title: &str) -> Result<(), String>;
    /// `None`: there is no such window (any more).
    fn look(&self, window: &str) -> Option<Look>;
    /// Where a window stands, and the screens there are.
    fn place(&self, window: &str) -> Option<(crate::dialog_placement::Rect, Vec<crate::dialog_placement::Monitor>)>;
    /// Every window there is, hidden ones, panels and dialogs too.
    fn windows(&self) -> Vec<String>;
    /// Makes the icon in the tray, where the system has one. It shows [`crate::tray::shows`].
    fn make_tray(&self);
    /// Whether an icon in the tray is there, from which a hidden window can be shown again.
    fn has_tray(&self) -> bool;
    fn notify(&self, title: &str, body: &str) -> Result<(), String>;
    /// Asks the person once whether Debrief may notify them; a refusal only means the notification centre is used.
    fn ask_to_notify(&self);
    /// This process is no longer the one that a second start hands over to.
    fn give_up_place(&self);
    /// This process is again the one that a second start hands over to, after [`Desk::give_up_place`]. An error when another has the
    /// place by now.
    fn take_place_back(&self) -> Result<(), String>;
    /// Ends the program.
    fn end(&self);
}
