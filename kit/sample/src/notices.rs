//! The place with the messages: one button for each kind of message.

use crate::card::{card, column, row, text};
use crate::health::Work;
use crate::shell::ShowPast;
use gpui::button::{Button, Kind};
use gpui::theme::Theme;
use gpui::{App, IntoElement, ParentElement, SharedString, Styled};
use paddock_desktop::health;
use paddock_desktop::notices::{
    self, Action, NewNotice, NoticeAction, NoticeScope, NoticeSeverity, Program, SharedOsSettings, SystemClock, Toaster,
};
use paddock_desktop::updates;
use std::sync::Arc;

const REASON: &str = "The folder \"reports\" is on a disk that is not connected. The program tried it three times within a minute and got no answer. \
    Your changes are still in this window. Connect the disk and save again, or save the file in another folder. Until then nothing is lost, as long \
    as this window stays open.";

/// Begins to show messages; `toaster` shows those of the system.
pub(crate) fn start(toaster: Arc<dyn Toaster>, cx: &mut App) {
    let mut program = program();
    program.file = notices::file(cx);
    program.actions.extend(health::actions(&Work::get(cx).health));
    notices::start(program, toaster, cx);
}

/// What the messages need from this program.
pub fn program() -> Program {
    Program {
        show: Box::new(|cx| drop(crate::show(cx))),
        actions: vec![
            Action::new("save", "Save again", |_, _| Err("The disk is still not connected.".into())),
            Action::new("close", "Discard changes", |_, _| Ok(())),
            updates::action(),
        ],
        settings: SharedOsSettings::default(),
        list: Some(Box::new(show_past)),
        file: None,
        clock: Arc::new(SystemClock),
    }
}

/// The message with this name.
fn message(name: &str) -> NewNotice {
    let (severity, title) = match name {
        "copied" => (NoticeSeverity::Success, "Copied 3 files"),
        "update" => (NoticeSeverity::Info, "Version 1.4 is ready"),
        "space" => (NoticeSeverity::Warning, "Only 2 GB are free"),
        _ => (NoticeSeverity::Error, "summary.json was not saved"),
    };
    let new = NewNotice::new(name, "sample", severity, title, NoticeScope::App);
    match name {
        "update" => new.body("It is installed at the next start."),
        "copied" | "space" => new,
        _ => new
            .body(REASON)
            .primary(NoticeAction::new("save"))
            .secondary(NoticeAction::new("close")),
    }
}

/// Shows the message with this name.
pub fn post(name: &str, cx: &mut App) {
    notices::post(message(name), cx);
}

/// Shows the list of past messages.
pub fn show_past(cx: &mut App) {
    cx.set_global(ShowPast);
    drop(crate::show(cx));
}

/// What the place shows.
pub(crate) fn place(cx: &App) -> impl IntoElement + use<> {
    let t = Theme::get(cx);
    let hint =
        "A message stands in the lower right corner of each window. An error stays until it is closed, the others go after five seconds.";
    let button = |name: &'static str, label: &'static str| -> Button {
        Button::new(SharedString::from(format!("post-{name}")), Kind::Ordinary, label).on_click(move |_, _, cx| post(name, cx))
    };
    let buttons = row(t.space.s2)
        .flex_wrap()
        .child(button("copied", "Copy files"))
        .child(button("update", "Look for updates"))
        .child(button("space", "Fill the disk"))
        .child(button("save", "Fail to save"));
    column(t.density.card_gap)
        .p(t.space.s6)
        .child(card("Messages", cx).child(text(t.text.body).child(hint)).child(buttons))
}
