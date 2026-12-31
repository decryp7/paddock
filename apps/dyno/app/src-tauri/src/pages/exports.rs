//! A file that a page writes where the person says, and what became of it.

use super::lines::name_of;
use super::parts::{column, note, Tone};
use super::trouble;
use crate::commands::Export;
use crate::data;
use crate::dto::CommandError;
use dyno_core::protocol::Reply;
use gpui::number::{Region, Thousand};
use gpui::select::selectable;
use gpui::theme::Theme;
use gpui::{AnyElement, App, Context, IntoElement, ParentElement};
use std::marker::PhantomData;

/// What was saved and where, or why not.
type Said = Result<(String, String), String>;

/// The exports of the page `P`, one at a time. They go on when the person leaves the page.
pub(crate) struct Exports<P> {
    saving: bool,
    said: Option<Said>,
    page: PhantomData<P>,
}

impl<P> Default for Exports<P> {
    fn default() -> Self {
        Self {
            saving: false,
            said: None,
            page: PhantomData,
        }
    }
}

impl<P: 'static> Exports<P> {
    /// One is on its way, and another one waits for a click after it.
    pub fn is_saving(&self) -> bool {
        self.saving
    }

    /// Asks the person where, and has the agent write it there. While one is on its way this does nothing.
    pub fn saves(&mut self, what: Export, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let saves = data::command(cx, move |commands| commands.export(what));
        (self.saving, self.said) = (true, None);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let answer = saves.await;
            // conformance: dropped-error — the program ends, and nobody reads the line
            let _ = this.update(cx, |this, cx| {
                // at once: where the file was saved, which does not change.
                (this.saving, this.said) = (false, saved(answer.into_result(), Region::get(cx)));
                cx.notify();
            });
        })
        .detach();
    }

    /// The line about the last one.
    pub fn became(&self, cx: &App) -> Option<AnyElement> {
        Some(match self.said.clone()? {
            Ok((words, path)) => column(Theme::get(cx).space.s1)
                .child(note("file-saved", Tone::Good, words, cx))
                .child(selectable("saved-path", path))
                .into_any_element(),
            Err(why) => note("file-refused", Tone::Danger, why, cx).into_any_element(),
        })
    }
}

/// What is said about the file. `None`: the person did not choose a place.
fn saved(answer: Result<Option<Reply>, CommandError>, region: &Region) -> Option<Said> {
    let (path, bytes) = match answer {
        Ok(Some(Reply::InventorySaved(saved))) => (saved.path, saved.bytes),
        Ok(Some(Reply::ReportSaved(saved))) => (saved.path, saved.bytes),
        Ok(Some(_)) => {
            let why = "It is not known whether the file was saved: the agent gave an answer of another kind.";
            return Some(Err(why.into()));
        }
        Ok(None) => return None,
        Err(e) => return Some(Err(trouble::said(&e))),
    };
    let size = region.size(bytes, Thousand::Storage);
    Some(Ok((format!("Saved {} ({size}) to:", name_of(&path)), path)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_core::protocol::SavedInventory;
    use dyno_core::report::SavedReport;

    #[test]
    fn it_is_said_what_became_of_the_file() {
        let path = "/made/up/dyno.md";
        let british = Region::new("en-GB").unwrap();
        let saved = |answer| super::saved(answer, &british);
        let inventory = Reply::InventorySaved(SavedInventory {
            path: path.into(),
            bytes: 9,
        });
        let report = Reply::ReportSaved(SavedReport {
            path: path.into(),
            bytes: 9,
        });
        for reply in [inventory, report] {
            let (words, place) = saved(Ok(Some(reply))).unwrap().unwrap();
            assert_eq!((&*words, &*place), ("Saved dyno.md (9\u{a0}B) to:", path));
        }
        assert_eq!(saved(Ok(None)), None);
        assert_eq!(saved(Err(CommandError::bad("No room."))), Some(Err("No room.".into())));
        assert!(saved(Ok(Some(Reply::Ok))).unwrap().unwrap_err().contains("not known"));
    }
}
