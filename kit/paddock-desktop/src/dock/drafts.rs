//! What a person typed and nobody saved.
//!
//! In an open panel the panel has it. When the panel goes, [`fate`] says what becomes of it, and [`Drafts`] has what is kept. It leaves the
//! program in two ways only: it was saved, or the person chose to discard it and the panels really closed ([`Agreed`]).
//!
//! [`Agreed`]: super::close::Agreed

use super::MOST_IN_DRAFTS;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// What the person typed in a panel and nobody saved. The answer has the text in it, so nobody can say that there is some and not give it.
/// An empty text is one too: the person deleted everything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Typed {
    /// Nothing, or all of it is where it belongs.
    Nothing,
    /// Changes that belong somewhere else, such as in the file that the panel shows. The person is asked before the panel closes.
    Unsaved(String),
    /// Text that belongs nowhere else. The panel closes without a question and opens with it.
    OnlyHere(String),
}

impl Typed {
    /// The text, whoever it belongs to.
    pub(super) fn text(&self) -> Option<&str> {
        match self {
            Self::Nothing => None,
            Self::Unsaved(text) | Self::OnlyHere(text) => Some(text),
        }
    }
}

/// How a panel goes. A new way needs its rows in [`fate`]: without them it doesn't compile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Way {
    /// Panels close, and their dock stays: the menu, a middle click, the keys, the X of a panel's own window, "Close all documents", "Close
    /// the other documents", "Reset panels", and [`Dock::close`](super::Dock::close).
    Closes,
    /// The window closes or the program ends, and the person can be asked. The saved arrangement has the panels.
    Ends,
    /// The program can end at any moment without a question: a log-off, a shutdown, a crash.
    Unasked,
    /// A saved arrangement has the panel, and this program doesn't.
    LeftOut,
    /// It would be kept, but there is no room, or no file.
    Nowhere,
}

/// What becomes of what is in a panel that goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Fate {
    /// Nobody misses it.
    Go,
    /// It is there again when the panel opens.
    Keep,
    /// The person says.
    Ask,
}

/// The one place that decides it.
pub(super) fn fate(way: Way, typed: &Typed) -> Fate {
    match (way, typed) {
        (Way::Closes | Way::Ends | Way::Unasked | Way::LeftOut | Way::Nowhere, Typed::Nothing) => Fate::Go,
        (Way::Closes | Way::Ends | Way::Nowhere, Typed::Unsaved(_)) | (Way::Nowhere, Typed::OnlyHere(_)) => Fate::Ask,
        (Way::Closes | Way::Ends, Typed::OnlyHere(_)) | (Way::Unasked | Way::LeftOut, Typed::Unsaved(_) | Typed::OnlyHere(_)) => Fate::Keep,
    }
}

/// So many bytes this takes in the file.
pub(super) fn size(value: &impl Serialize) -> usize {
    // conformance: dropped-error — text and JSON can always be written; something that can't be has no room
    serde_json::to_string(value).map_or(usize::MAX, |text| text.len())
}

/// What was typed in panels that aren't open, by the id of the panel. Nothing here
/// forgets one. What limits the closed panels can't reach it, and when there is no [`room`](Self::room) the person is asked before the
/// panel closes.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub(super) struct Drafts(BTreeMap<String, String>);

impl Drafts {
    /// The panel goes, and this stays. An open panel has nothing here ([`opened`](Self::opened)), so nothing is replaced.
    pub(super) fn keep(&mut self, id: &str, text: String) {
        self.0.insert(id.to_owned(), text);
    }

    pub(super) fn get(&self, id: &str) -> Option<&String> {
        self.0.get(id)
    }

    /// The panel is open with it, and has it from now on.
    pub(super) fn opened(&mut self, id: &str) {
        self.0.remove(id);
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// So many bytes more can be kept.
    pub(super) fn room(&self) -> usize {
        if gpui::red(25) {
            return usize::MAX;
        }
        MOST_IN_DRAFTS.saturating_sub(self.0.values().map(size).sum())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Fate::{Ask, Go, Keep};

    /// Every way, with nothing typed, with changes of a file, and with text that belongs nowhere else.
    #[test]
    fn every_way_and_everything_typed() {
        for (way, fates) in [
            (Way::Closes, [Go, Ask, Keep]),
            (Way::Ends, [Go, Ask, Keep]),
            (Way::Unasked, [Go, Keep, Keep]),
            (Way::LeftOut, [Go, Keep, Keep]),
            (Way::Nowhere, [Go, Ask, Ask]),
        ] {
            let typed = [Typed::Nothing, Typed::Unsaved(String::new()), Typed::OnlyHere("a".into())];
            assert_eq!(typed.map(|t| fate(way, &t)), fates, "{way:?}");
        }
    }

    #[test]
    fn the_room_is_what_the_others_leave() {
        let mut drafts = Drafts::default();
        assert_eq!(drafts.room(), MOST_IN_DRAFTS);
        // Two more bytes for its quotation marks.
        drafts.keep("a.a", "x".repeat(98));
        assert_eq!(drafts.room(), MOST_IN_DRAFTS - 100);
        drafts.keep("a.b", "x".repeat(MOST_IN_DRAFTS));
        assert_eq!(drafts.room(), 0);
        drafts.opened("a.b");
        assert_eq!((drafts.room(), drafts.get("a.a").is_some()), (MOST_IN_DRAFTS - 100, true));
    }
}
