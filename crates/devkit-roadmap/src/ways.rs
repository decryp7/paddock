//! Where an entry stands and what brings it on from there: one table, so that no state leaves an entry behind without a word.
//! The page, [`crate::show`], the warnings and the refusals take their commands from here.

use crate::entry::{Entry, State};
use crate::find::is_open_question;
use crate::roadmap::Roadmap;
use crate::settings::Settings;

/// Makes the enum and the list of all its values from one text.
macro_rules! stands {
    ($($(#[$doc:meta])* $name:ident,)*) => {
        /// Where an entry stands, finer than its state: what brings it on depends on the work around it too.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Stand {
            $($(#[$doc])* $name,)*
        }

        impl Stand {
            /// Every place an entry can stand.
            pub const ALL: &[Stand] = &[$(Stand::$name),*];
        }
    };
}

stands! {
    /// Written down, not looked at.
    Inbox,
    /// Wanted.
    Next,
    /// Wanted, and other open entries do its work.
    Heading,
    /// A question nobody has answered.
    Question,
    /// All its work is finished or landed, and a person has to say so.
    Judge,
    /// Someone works on its branch.
    Building,
    /// Someone works on it without a branch.
    NoBranch,
    /// Handed back while review was taken.
    Ready,
    /// Under review.
    Review,
    /// Cleared, its landing is to come.
    Landing,
    /// Put aside.
    Parked,
    /// Finished.
    Done,
    /// Will not be done.
    Dropped,
}

/// One row of the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Way {
    /// What brings the entry on in the ordinary course.
    pub by: &'static str,
    /// The commands that bring it on when nothing else does, the likeliest first; `{id}` is its number.
    pub commands: &'static [&'static str],
    /// The words before the first command on the page; `None`: the page names it in another way (its list, its count or a warning).
    pub page: Option<&'static str>,
}

const TO_NEXT: &str = "edit {id} --state next";
const DONE: &str = "done {id} --evidence <proof>";
const CLEARED: &str = "cleared {id} --head <commit> --review <file>";
const BACK: &str = "back {id}";
const HAND_BACK: &str = "hand-back {id}";

impl Stand {
    /// The row of the table.
    pub fn way(self) -> Way {
        let row = |by, commands, page| Way { by, commands, page };
        match self {
            Stand::Inbox => row(
                "someone looks at it",
                &[TO_NEXT, "edit {id} --state dropped"],
                None,
            ),
            Stand::Next => row(
                "its turn comes",
                &["start {id}", "edit {id} --state parked"],
                None,
            ),
            Stand::Heading => row(
                "the entries that serve it are finished",
                &["start {id}", "edit {id} --state parked"],
                None,
            ),
            Stand::Question => row(
                "someone answers it",
                &["answered {id} --by <decision>", "edit {id} --state dropped"],
                Some("with the answer:"),
            ),
            Stand::Judge => row(
                "whoever keeps the roadmap closes it",
                &[DONE],
                Some("all its work is finished:"),
            ),
            Stand::Building => row(
                "its worktree is dropped after a push",
                &[HAND_BACK, TO_NEXT],
                None,
            ),
            Stand::NoBranch => row(
                "someone says that it is finished",
                &[DONE, HAND_BACK, TO_NEXT],
                None,
            ),
            Stand::Ready => row(
                "the review place gets free",
                &[BACK, TO_NEXT],
                Some("ready for review; to take it back:"),
            ),
            Stand::Review => row(
                "the review is over",
                &[CLEARED, BACK],
                Some("after a good review:"),
            ),
            Stand::Landing => row(
                "its branch lands",
                &[BACK, TO_NEXT],
                Some("to take it back:"),
            ),
            Stand::Parked => row("someone wants it again", &[TO_NEXT], None),
            Stand::Done | Stand::Dropped => row("nothing: it is finished", &[TO_NEXT], None),
        }
    }

    /// The first command for the entry `id`, to copy.
    pub(crate) fn command(self, id: u32) -> String {
        let first = self.way().commands.first().copied().unwrap_or(TO_NEXT);
        command(first, id)
    }
}

/// A command of the table for the entry `id`, marked as one.
fn command(words: &str, id: u32) -> String {
    format!("`roadmap {}`", words.replace("{id}", &id.to_string()))
}

/// The command that puts `id` back among the wanted ones: from everywhere and past every limit.
pub(crate) fn to_next(id: impl std::fmt::Display) -> String {
    format!("`roadmap {}`", TO_NEXT.replace("{id}", &id.to_string()))
}

/// The command that hands `id` back.
pub(crate) fn to_hand_back(id: u32) -> String {
    command(HAND_BACK, id)
}

/// The command that clears a commit of `id`.
pub(crate) fn to_clear(id: u32) -> String {
    command(CLEARED, id)
}

impl Roadmap {
    /// Where `entry` stands.
    pub fn stand(&self, entry: &Entry) -> Stand {
        let mut work = self.serving(entry.id).peekable();
        let served = work.peek().is_some();
        let finished = served && work.all(|w| w.state.finished());
        // An entry with a branch of its own is still being worked on, whatever serves it.
        let idle = !entry.state.active() || entry.branch.is_empty();
        match entry.state {
            State::Parked => Stand::Parked,
            State::Done => Stand::Done,
            State::Dropped => Stand::Dropped,
            // Every branch landed, or there never was one: no landing will close it.
            State::Landing if entry.branch.is_empty() => Stand::Judge,
            _ if is_open_question(entry) => Stand::Question,
            _ if finished && idle => Stand::Judge,
            State::Inbox => Stand::Inbox,
            State::Next if served => Stand::Heading,
            State::Next => Stand::Next,
            State::Building if entry.ready => Stand::Ready,
            State::Building if entry.branch.is_empty() => Stand::NoBranch,
            State::Building => Stand::Building,
            State::Review => Stand::Review,
            State::Landing => Stand::Landing,
        }
    }

    /// Whether the person of the settings can go on with `entry` now: it is theirs, and it waits for no other entry.
    pub(crate) fn is_yours(&self, settings: &Settings, entry: &Entry) -> bool {
        settings.me.is_some() && entry.owner == settings.me && self.waits_for(entry).is_empty()
    }

    /// The entries whose whole work is finished while they are not: they only have to be closed.
    pub fn to_judge(&self) -> Vec<&Entry> {
        self.open()
            .iter()
            .filter(|e| self.stand(e) == Stand::Judge)
            .collect()
    }
}
