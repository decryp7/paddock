//! What the OS shows for a message: its title and body, bounded, and up to three buttons, one per action the message
//! offers. Spotter's `toast.rs` (buttons per OS), Pitcrew's and Dyno's plain toasts and Debrief's text rule meet here:
//! the toast never carries more than the message does, and the OS hands back only the message's id and which button, so
//! what a click does is read from the centre's message again, never from the OS's payload.

use crate::notify::Words;
use crate::notify::centre::{MAX_KEY, Notice, NoticeAction, NoticeId, NoticeScope, one_line};
use std::collections::HashMap;

/// The longest toast title, in characters (the OSes cut long ones; this keeps them readable).
pub const MAX_TOAST_TITLE: usize = 80;
/// The longest toast body, in characters.
pub const MAX_TOAST_BODY: usize = 240;
/// The key of the message id in the toast's payload.
pub const PAYLOAD_KEY: &str = "paddockNotice";

/// Which of the message's three actions a button runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Slot {
    /// `Notice::primary`.
    Primary,
    /// `Notice::secondary`.
    Secondary,
    /// `Notice::tertiary`.
    Tertiary,
}

impl Slot {
    /// The button id the OS reports back.
    pub fn id(self) -> &'static str {
        match self {
            Slot::Primary => "primary",
            Slot::Secondary => "secondary",
            Slot::Tertiary => "tertiary",
        }
    }

    /// The slot of a button id the OS reported.
    pub fn from_id(id: &str) -> Option<Slot> {
        [Slot::Primary, Slot::Secondary, Slot::Tertiary]
            .into_iter()
            .find(|s| s.id() == id)
    }

    /// The action of `notice` in this slot.
    pub fn action(self, notice: &Notice) -> Option<&NoticeAction> {
        match self {
            Slot::Primary => notice.primary.as_ref(),
            Slot::Secondary => notice.secondary.as_ref(),
            Slot::Tertiary => notice.tertiary.as_ref(),
        }
    }
}

/// What the OS knows a message by: its number, and its cause in the window that it is for. Two windows can have one cause, each with a toast and a
/// cool-down of its own. Made only from a message; the OS gives it back as text, and only equal tags are about the same message.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Tag {
    notice: NoticeId,
    cause: ToastCause,
}

/// The cause of a message as the limits and the OS get it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ToastCause(String);

impl ToastCause {
    /// A cause of the whole app.
    pub(super) fn of_app(cause: &str) -> ToastCause {
        ToastCause(cause.to_string())
    }
}

impl Tag {
    /// The one of this message.
    pub fn of(notice: &Notice) -> Tag {
        let window = notice.link.window.as_ref();
        let window = window.filter(|_| notice.scope == NoticeScope::Project);
        let cause = match window {
            Some(window) => ToastCause(format!("{}@{window}", notice.cause)),
            None => ToastCause::of_app(&notice.cause),
        };
        Tag {
            notice: notice.id,
            cause,
        }
    }

    /// From the text that the OS gives back. None when it is no tag.
    pub fn from_text(text: &str) -> Option<Tag> {
        let (id, cause) = text.split_once(':')?;
        Some(Tag {
            // conformance: dropped-error — a text without a number is no tag, and the OS's payload is not trusted
            notice: NoticeId(id.parse().ok()?),
            cause: ToastCause(cause.to_string()),
        })
    }

    /// The message that it names. Whether it still is that message says [`Tag::of`].
    pub fn notice(&self) -> NoticeId {
        self.notice
    }

    /// What the limits count by.
    pub fn cause(&self) -> &ToastCause {
        &self.cause
    }
}

/// As the OS gets it.
impl std::fmt::Display for Tag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}", self.notice.0, self.cause.0)
    }
}

/// One button of a toast.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToastButton {
    /// Which action it runs.
    pub slot: Slot,
    /// Its label.
    pub label: String,
}

/// A toast, ready for the OS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OsToast {
    /// The message it is about (what a click reports back).
    pub tag: Tag,
    /// The title (with a count when the message happened more than once).
    pub title: Words,
    /// The body.
    pub body: Words,
    /// Buttons, in the message's order.
    pub buttons: Vec<ToastButton>,
}

impl OsToast {
    /// The id of the button layout: toasts with the same labels share one registered action type.
    pub fn action_type(&self) -> Option<String> {
        (!self.buttons.is_empty()).then(|| {
            let mut id = String::from("pd");
            for b in &self.buttons {
                id.push('|');
                id.push_str(b.slot.id());
                id.push(':');
                id.push_str(&b.label);
            }
            id
        })
    }
}

/// Labels for the action kinds a toast may offer as buttons. The shell's own are built in; an app adds its own
/// (`viewJob` is "View job"). An action without a label is not offered as a button: the toast itself still opens the message.
#[derive(Debug, Clone)]
pub struct ActionLabels(HashMap<String, String>);

impl Default for ActionLabels {
    fn default() -> ActionLabels {
        ActionLabels::empty()
            .label(NoticeAction::REPAIR_SERVICE, "Repair")
            .label(NoticeAction::OPEN_SETTINGS, "Open settings")
    }
}

impl ActionLabels {
    /// No labels at all.
    pub fn empty() -> ActionLabels {
        ActionLabels(HashMap::new())
    }

    /// Labels `kind` (an action's `type`).
    pub fn label(mut self, kind: impl Into<String>, label: impl Into<String>) -> ActionLabels {
        let label: String = label.into().chars().take(40).collect();
        let kind: String = kind.into().chars().take(MAX_KEY).collect();
        if !label.trim().is_empty() {
            self.0.insert(kind, label);
        }
        self
    }

    fn get(&self, kind: &str) -> Option<&str> {
        self.0.get(kind).map(String::as_str)
    }
}

/// The toast for a message.
pub fn toast_for(notice: &Notice, labels: &ActionLabels) -> OsToast {
    let title = if notice.count > 1 {
        format!(
            "{} ({})",
            one_line(notice.title.shown(), MAX_TOAST_TITLE.saturating_sub(8)),
            notice.count
        )
    } else {
        one_line(notice.title.shown(), MAX_TOAST_TITLE)
    };
    let buttons = [Slot::Primary, Slot::Secondary, Slot::Tertiary]
        .into_iter()
        .filter_map(|slot| {
            let action = slot.action(notice)?;
            Some(ToastButton {
                slot,
                label: labels.get(&action.kind)?.to_string(),
            })
        })
        .collect();
    OsToast {
        tag: Tag::of(notice),
        title: title.into(),
        body: one_line(notice.body.shown(), MAX_TOAST_BODY).into(),
        buttons,
    }
}
