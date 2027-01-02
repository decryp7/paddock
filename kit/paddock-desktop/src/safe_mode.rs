//! Leads into safe mode and out of it. There the program uses its original settings and windows, so that a person can see whether their own ones
//! are the reason for a trouble. What they switched off stays off. The other way into it is the question after a fault ([`crate::crash`]).

use crate::app::Program;
use crate::ending::{self, Way};
use crate::menus::Command;
use gpui::App;
use gpui::text::t;
use paddock_startup::SAFE_MODE_FLAG;

/// Ends the program and starts it again in the other mode: in safe mode, or from there as usual. It asks the windows first, as [`windows::end`](crate::windows::end)
/// does.
pub fn change(cx: &mut App) {
    let arguments = if Program::is_safe(cx) {
        vec![]
    } else {
        vec![SAFE_MODE_FLAG.into()]
    };
    ending::end_as(Way::SafeMode, cx, move |cx| {
        cx.set_restart_arguments(arguments);
        cx.restart();
    });
}

/// "Restart in safe mode" for a menu, or in safe mode "Restart as usual".
pub fn command(cx: &App) -> Command {
    let label = if Program::is_safe(cx) {
        t("safe-mode-leave")
    } else {
        t("safe-mode-enter")
    };
    Command::new("safe-mode", label, change)
}
