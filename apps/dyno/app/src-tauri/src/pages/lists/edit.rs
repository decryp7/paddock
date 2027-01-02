//! The dialogs that change a list. Each stays open until the agent has saved the change, so nothing that was typed is lost.

use super::{edited, status_of, Status, ALLOW};
use crate::commands::Commands;
use crate::data::changing;
use crate::data::{self, Asked, Outcome};
use crate::dialogs::{self, buttons, close, failed, quiet};
use crate::dto::CommandError;
use crate::pages::lines::answered;
use crate::pages::lists::model;
use crate::pages::parts::{column, note, said, Tone};
use crate::pages::trouble;
use dyno_core::intel_lists::{good_name, DedupePreview, EditOutcome, IntelEdit, IntelStatus};
use dyno_core::protocol::Request;
use gpui::button::{Button, Kind};
use gpui::component::input::{InputState, TextareaState};
use gpui::component::scroll::ScrollableElement;
use gpui::field::{self, Field};
use gpui::font::MONO;
use gpui::number::Region;
use gpui::theme::Theme;
use gpui::{px, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Styled, Subscription, Task, Window};
use paddock_desktop::dialogs::{Confirm, OwnButtons};

fn other_kind() -> CommandError {
    CommandError::internal("The agent gave an answer of another kind. Restart Dyno, and if it stays, reinstall it.")
}

/// The lists as they are at this moment.
pub(super) fn status(commands: &Commands) -> Result<IntelStatus, CommandError> {
    status_of(commands.ask(Request::IntelStatus)?).ok_or_else(other_kind)
}

pub(super) fn send(commands: &Commands, edit: IntelEdit) -> Result<EditOutcome, CommandError> {
    edited(commands.ask(Request::IntelEdit { edit })?).ok_or_else(other_kind)
}

/// What a dialog has asked for, and why it didn't work.
#[derive(Default)]
pub(super) struct Sending {
    asks: Option<Task<()>>,
    pub why: Option<String>,
}

impl Sending {
    pub fn is_busy(&self) -> bool {
        self.asks.is_some()
    }
}

/// A dialog that sends a change.
pub(super) trait Sends: Sized + 'static {
    fn sending(&mut self) -> &mut Sending;
}

/// Waits for `work`. When it went well `then` goes on, else the dialog stays and says why.
pub(super) fn waits<V: Sends, T: 'static>(
    view: &mut V,
    work: Task<Outcome<T>>,
    then: impl FnOnce(&mut V, T, &mut Window, &mut Context<V>) + 'static,
    window: &Window,
    cx: &mut Context<V>,
) {
    #[cfg(test)]
    let on_its_way = crate::pages::told::on_its_way(cx);
    let asks = cx.spawn_in(window, async move |view, cx| {
        // at once: the dialog closes, or says why not.
        let done = work.await.into_result();
        // A dialog that was closed needs no answer.
        gpui::if_there(view.update_in(cx, |view, window, cx| {
            view.sending().asks = None;
            match done {
                Ok(done) => then(view, done, window, cx),
                Err(e) => view.sending().why = Some(trouble::said(&e)),
            }
            cx.notify();
        }));
        #[cfg(test)]
        drop(on_its_way);
    });
    *view.sending() = Sending {
        asks: Some(asks),
        why: None,
    };
    cx.notify();
}

/// The names of the lists, without the one with this id.
fn others(read: &Entity<Asked<Status>>, id: &str, cx: &App) -> Vec<String> {
    let lists = answered(read, cx).map(|s| s.lists.as_slice()).unwrap_or_default();
    lists.iter().filter(|l| l.id != id).map(|l| l.name.clone()).collect()
}

/// Gives a list another name.
pub(super) fn rename(id: String, name: String, read: Entity<Asked<Status>>, window: &mut Window, cx: &mut App) {
    dialogs::open("Rename the list".into(), window, cx, move |window, cx| {
        let field = cx.new(|cx| {
            let mut field = InputState::new(window, cx);
            field.set_value(name, window, cx);
            field.focus(window, cx);
            field
        });
        cx.new(|cx| Rename {
            _typed: cx.observe(&field, |_, _, cx| cx.notify()),
            others: others(&read, &id, cx),
            id,
            field,
            read,
            sending: Sending::default(),
        })
    });
}

struct Rename {
    id: String,
    others: Vec<String>,
    field: Entity<InputState>,
    read: Entity<Asked<Status>>,
    sending: Sending,
    _typed: Subscription,
}

impl Sends for Rename {
    fn sending(&mut self) -> &mut Sending {
        &mut self.sending
    }
}

impl Rename {
    fn name(&self, cx: &App) -> Result<String, String> {
        good_name(&self.field.read(cx).value(), self.others.iter().map(String::as_str)).map_err(|e| e.to_string())
    }

    fn save(&mut self, window: &Window, cx: &mut Context<Self>) {
        let (Ok(name), false) = (self.name(cx), self.sending.is_busy()) else {
            return;
        };
        let id = self.id.clone();
        let edit = IntelEdit::RenameList { id: id.clone(), name };
        let sent = data::act(Request::IntelEdit { edit }, edited, cx);
        let sent = changing::sends(&self.read, vec![id.into()], sent, cx);
        waits(self, sent, |_, _, window, _| window.remove_window(), window, cx);
    }
}

impl OwnButtons for Rename {
    fn inside(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cx = &*cx;
        let t = *Theme::get(cx);
        column(t.space.s3)
            .on_action(cx.listener(|view, _: &Confirm, window, cx| view.save(window, cx)))
            .children(self.sending.why.clone().map(|why| failed(why.into(), cx)))
            .child(
                Field::text("rename-to", "Name", &self.field, cx)
                    .wrong(self.name(cx).err())
                    .on(t.colors.bg),
            )
    }

    fn buttons(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let save = Button::new("rename-save", Kind::Main, "Rename")
            .off(self.name(cx).is_err() || self.sending.is_busy())
            .on_click(cx.listener(|view, _, window, cx| view.save(window, cx)));
        buttons(cx).child(close("rename-cancel", "Cancel")).child(save)
    }
}

/// Whose text it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum What {
    List { id: String, name: String },
    Allow,
}

impl What {
    /// Its text as it is, or why it can't be edited any more.
    fn text(&self, of: &IntelStatus) -> Result<String, CommandError> {
        let id = match self {
            Self::Allow => return Ok(of.allow.clone()),
            Self::List { id, .. } => id,
        };
        let list = of.lists.iter().find(|l| l.id == *id);
        let list = list.ok_or_else(|| CommandError::bad("This list was removed meanwhile. Copy your text, and add it as a new list."))?;
        let long = "This list was changed meanwhile, and is too long to edit here. Copy your text, and add it as a new list.";
        list.text.clone().ok_or_else(|| CommandError::bad(long))
    }

    fn edit(&self, text: String) -> IntelEdit {
        match self {
            Self::Allow => IntelEdit::SetAllow { text },
            Self::List { id, .. } => IntelEdit::SetText { id: id.clone(), text },
        }
    }
}

/// What came of saving a text.
enum Saved {
    Yes,
    /// It is another one than the person began with, so nothing was saved.
    ChangedElsewhere(String),
}

/// Saves the text over the one that the person has seen, and over no other.
fn save_text(commands: &Commands, what: &What, seen: &str, text: String) -> Result<Saved, CommandError> {
    let there = what.text(&status(commands)?)?;
    if there != seen {
        return Ok(Saved::ChangedElsewhere(there));
    }
    send(commands, what.edit(text)).map(|_| Saved::Yes)
}

/// Edits the entries of a list, or the allow list.
pub(super) fn text(what: What, seen: String, read: Entity<Asked<Status>>, window: &mut Window, cx: &mut App) {
    let title = match &what {
        What::Allow => "Allow list".into(),
        What::List { name, .. } => format!("Entries of {name}").into(),
    };
    dialogs::open(title, window, cx, move |window, cx| {
        let field = field::lines(seen.clone(), window, cx);
        field.update(cx, |field, cx| field.focus(window, cx));
        cx.new(|_| Text {
            what,
            seen,
            field,
            read,
            is_elsewhere: false,
            sending: Sending::default(),
        })
    });
}

struct Text {
    what: What,
    /// What the agent had when the person last heard of it.
    seen: String,
    field: Entity<TextareaState>,
    read: Entity<Asked<Status>>,
    /// Somebody else changed it, and the person has been told.
    is_elsewhere: bool,
    sending: Sending,
}

impl Sends for Text {
    fn sending(&mut self) -> &mut Sending {
        &mut self.sending
    }
}

impl Text {
    fn save(&mut self, window: &Window, cx: &mut Context<Self>) {
        let (what, seen, text) = (self.what.clone(), self.seen.clone(), self.field.read(cx).value().to_string());
        let name = match &what {
            What::Allow => ALLOW.into(),
            What::List { id, .. } => id.clone().into(),
        };
        let sent = data::command(cx, move |commands| save_text(commands, &what, &seen, text));
        let sent = changing::sends(&self.read, vec![name], sent, cx);
        let then = |view: &mut Self, saved, window: &mut Window, _: &mut Context<Self>| match saved {
            Saved::Yes => window.remove_window(),
            Saved::ChangedElsewhere(there) => {
                view.seen = there;
                view.is_elsewhere = true;
            }
        };
        waits(self, sent, then, window, cx);
    }
}

impl OwnButtons for Text {
    fn inside(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cx = &*cx;
        let t = *Theme::get(cx);
        let elsewhere = self.is_elsewhere.then(|| {
            let words =
                "The text was changed elsewhere meanwhile, so nothing was saved. Save over it, or cancel and open it again to see the \
                         other text.";
            note("text-elsewhere", Tone::Warning, words, cx)
        });
        column(t.space.s3)
            .children(self.sending.why.clone().map(|why| failed(why.into(), cx)))
            .children(elsewhere)
            .child(entries("text-entries", &self.field, cx))
    }

    fn buttons(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let label = if self.is_elsewhere { "Save over it" } else { "Save" };
        let save = Button::new("text-save", Kind::Main, label)
            .off(self.sending.is_busy())
            .on_click(cx.listener(|view, _, window, cx| view.save(window, cx)));
        buttons(cx).child(close("text-cancel", "Cancel")).child(save)
    }
}

/// The field for the entries of a list.
pub(super) fn entries(id: &'static str, field: &Entity<TextareaState>, cx: &App) -> Field {
    let about = "One entry in each line: an address, a range such as 203.0.113.0/24, or a host name. A note stands after #.";
    Field::lines(id, "Entries", field, cx).about(about).on(Theme::get(cx).colors.bg)
}

/// Shows what is in a list twice, and removes it when the person says so.
pub(super) fn duplicates(id: String, name: &str, read: Entity<Asked<Status>>, window: &mut Window, cx: &mut App) {
    let title = format!("Remove duplicates from {name}").into();
    dialogs::open(title, window, cx, move |window, cx| {
        cx.new(|cx| {
            let mut view = Duplicates {
                id,
                read,
                found: None,
                is_other: false,
                sending: Sending::default(),
            };
            view.looks(window, cx);
            view
        })
    });
}

struct Duplicates {
    id: String,
    read: Entity<Asked<Status>>,
    /// What the person sees. Nothing else is removed.
    found: Option<DedupePreview>,
    /// The list was changed after the person first saw what would go.
    is_other: bool,
    sending: Sending,
}

impl Sends for Duplicates {
    fn sending(&mut self) -> &mut Sending {
        &mut self.sending
    }
}

fn preview(commands: &Commands, id: &str) -> Result<DedupePreview, CommandError> {
    match send(commands, IntelEdit::DedupePreview { id: id.to_owned() })? {
        EditOutcome::Preview(found) => Ok(found),
        _ => Err(other_kind()),
    }
}

/// Removes what the person has seen. When something else would go by now, nothing is removed and that is the answer.
fn remove_seen(commands: &Commands, id: String, seen: &DedupePreview) -> Result<Option<DedupePreview>, CommandError> {
    let found = preview(commands, &id)?;
    if found != *seen {
        return Ok(Some(found));
    }
    send(commands, IntelEdit::DedupeApply { id }).map(|_| None)
}

impl Duplicates {
    fn looks(&mut self, window: &Window, cx: &mut Context<Self>) {
        let id = self.id.clone();
        let found = data::command(cx, move |commands| preview(commands, &id));
        waits(self, found, |view, found, _, _| view.found = Some(found), window, cx);
    }

    fn remove(&mut self, seen: DedupePreview, window: &Window, cx: &mut Context<Self>) {
        let id = self.id.clone();
        let name = id.clone().into();
        let done = data::command(cx, move |commands| remove_seen(commands, id, &seen));
        let done = changing::sends(&self.read, vec![name], done, cx);
        let then = |view: &mut Self, other: Option<_>, window: &mut Window, _: &mut Context<Self>| {
            if other.is_none() {
                return window.remove_window();
            }
            view.found = other;
            view.is_other = true;
        };
        waits(self, done, then, window, cx);
    }
}

impl OwnButtons for Duplicates {
    fn inside(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cx = &*cx;
        let t = *Theme::get(cx);
        let region = Region::get(cx);
        let busy = self.sending.is_busy();
        let other = self.is_other.then(|| {
            let words = "The list was changed meanwhile, so nothing was removed. This is what would go instead.";
            note("duplicates-other", Tone::Warning, words, cx)
        });
        let looking = (self.found.is_none() && busy).then(|| quiet("Looking for duplicates...", cx));
        let again = (self.found.is_none() && !busy).then(|| {
            Button::new("duplicates-again", Kind::Ordinary, "Try again").on_click(cx.listener(|view, _, window, cx| view.looks(window, cx)))
        });
        let found = self.found.as_ref().map(|found| {
            let lines = found
                .examples
                .iter()
                .map(|e| said(t.text.body, model::example(e)).font_family(MONO));
            let lines = column(t.space.s1).max_h(px(240.0)).overflow_y_scrollbar().children(lines);
            column(t.space.s2)
                .child(said(t.text.body, model::removes(found, region)))
                .child(lines)
        });
        column(t.space.s3)
            .children(self.sending.why.clone().map(|why| failed(why.into(), cx)))
            .children(other)
            .children(looking)
            .children(again)
            .children(found)
    }

    fn buttons(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let remove = self.found.clone().filter(|f| f.duplicates + f.covered > 0).map(|seen| {
            Button::new("duplicates-remove", Kind::Destroy, "Remove them")
                .off(self.sending.is_busy())
                .on_click(cx.listener(move |view, _, window, cx| view.remove(seen.clone(), window, cx)))
        });
        let leave = if remove.is_some() { "Cancel" } else { "Close" };
        buttons(cx).child(close("duplicates-close", leave)).children(remove)
    }
}
