//! Toast buttons and click-through: a notification about a watch carries Open and Mark as seen, and a click on the
//! toast itself opens the watch. Which buttons a system shows is up to it (as `tauri-plugin-notification` 2.7 did it):
//!
//! - **Windows:** both buttons; a click is only reported while the toast is on screen, not once it sits in the Action
//!   Center (the toast then still shows, only without a reaction).
//! - **macOS:** two or more buttons are folded into an "Options" menu, and a click on the toast opens the watch.
//! - **Linux:** buttons and clicks as far as the notification server reports them (GNOME and KDE do, minimal servers
//!   may not).
//!
//! Where the system reports nothing the toast is a plain message, as before; the watch is one click away in the tray.

use crate::tray;
use spotter_engine::notifier::NotificationKind;

/// The action type of a toast about one release: Open and Mark as seen.
pub const RELEASE_ACTIONS: &str = "release";
/// The action type of any other toast about a watch: Open.
pub const WATCH_ACTIONS: &str = "watch";
/// The extra payload key that carries the watch id.
pub const WATCH_KEY: &str = "watchId";

const OPEN: &str = "open";
const SEEN: &str = "seen";
/// The id for for a click on the toast itself.
const TAP: &str = "tap";

/// What the user asked for on a toast.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToastAction {
    /// Show the watch in the main window (a validated route).
    Open(String),
    /// Mark the watch's latest release as seen.
    MarkSeen(String),
}

/// The action type for a notification, or `None` for one that is not about a single watch.
pub fn action_type_for(kind: NotificationKind, watch_id: Option<&str>) -> Option<&'static str> {
    watch_id?;
    Some(match kind {
        NotificationKind::NewRelease => RELEASE_ACTIONS,
        NotificationKind::Digest | NotificationKind::NeedsYou => WATCH_ACTIONS,
    })
}

/// What a reported click means. `watch` comes from the toast's payload, which the OS hands back: it is checked like any
/// route before it is used.
pub fn interpret(action_id: &str, watch: Option<&str>) -> Option<ToastAction> {
    let watch = watch.filter(|w| !w.is_empty() && w.len() <= 100)?;
    let route = format!("/watches/{watch}");
    if !tray::valid_route(&route) {
        return None;
    }
    match action_id {
        OPEN | TAP => Some(ToastAction::Open(route)),
        SEEN => Some(ToastAction::MarkSeen(watch.to_string())),
        _ => None,
    }
}

/// The buttons of each action type: (type, [(button id, its text)]). They are registered once, before the first toast.
pub const BUTTONS: [(&str, &[(&str, &str)]); 2] = [
    (RELEASE_ACTIONS, &[(OPEN, "Open"), (SEEN, "Mark as seen")]),
    (WATCH_ACTIONS, &[(OPEN, "Open")]),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_toast_about_one_watch_has_buttons() {
        assert_eq!(action_type_for(NotificationKind::NewRelease, Some("w1")), Some(RELEASE_ACTIONS));
        assert_eq!(action_type_for(NotificationKind::NeedsYou, Some("w1")), Some(WATCH_ACTIONS));
        assert_eq!(action_type_for(NotificationKind::Digest, None), None);
        assert_eq!(action_type_for(NotificationKind::NewRelease, None), None);
    }

    #[test]
    fn a_click_or_the_open_button_opens_the_watch_and_the_other_button_marks_it_seen() {
        assert_eq!(interpret("tap", Some("ab-12")), Some(ToastAction::Open("/watches/ab-12".into())));
        assert_eq!(interpret("open", Some("ab-12")), Some(ToastAction::Open("/watches/ab-12".into())));
        assert_eq!(interpret("seen", Some("ab-12")), Some(ToastAction::MarkSeen("ab-12".into())));
    }

    #[test]
    fn unknown_actions_and_bad_payloads_do_nothing() {
        assert_eq!(interpret("dismiss", Some("ab")), None);
        assert_eq!(interpret("open", None), None);
        assert_eq!(interpret("open", Some("")), None);
        assert_eq!(
            interpret("open", Some("../x")),
            None,
            "the payload comes back from the OS and is checked like a route"
        );
        assert_eq!(interpret("seen", Some("a b")), None);
        assert_eq!(interpret("open", Some(&"a".repeat(101))), None);
    }

    #[test]
    fn every_kind_of_toast_has_buttons_and_every_button_does_something() {
        for kind in [NotificationKind::NewRelease, NotificationKind::Digest, NotificationKind::NeedsYou] {
            let wanted = action_type_for(kind, Some("w1")).unwrap();
            let (_, buttons) = BUTTONS.iter().find(|(id, _)| *id == wanted).unwrap();
            for (id, text) in *buttons {
                assert!(interpret(id, Some("w1")).is_some(), "{text} does nothing");
            }
        }
    }
}
