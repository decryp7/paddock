//! Signs that somebody works: a change in a checkout, and the helpers of a session.

use crate::fact::Fact;

/// How old the newest change in a checkout may be, in seconds. An older one says nothing: whoever reads or thinks changes no file.
const SIGN: i64 = 15 * 60;
/// How long what a session said about its helpers holds. After that they may have hung.
const HELPERS: i64 = 30 * 60;
/// How far a time may lie after now: the look itself takes a moment.
const LOOK: i64 = 60;

/// Whether the newest change in a checkout shows that somebody works there now; `None`: it has none.
pub(crate) fn fresh(changed: Fact<Option<i64>>, now: i64) -> Fact<bool> {
    match changed {
        Fact::Is(Some(at)) if at > now + LOOK => {
            Fact::NotKnown("the newest change in its checkout has a time after now")
        }
        Fact::Is(at) => Fact::Is(at.is_some_and(|at| now - at <= SIGN)),
        Fact::NotKnown(why) => Fact::NotKnown(why),
        Fact::HasNone => Fact::HasNone,
    }
}

/// What a session of agents says about itself. Each harness has an adapter of its own, outside this crate.
pub trait Session {
    /// The end of its last turn.
    fn turn_end(&self) -> Fact<TurnEnd>;
    /// Whether a turn runs now. It is asked only when the last turn ended without helpers.
    fn turn_runs(&self) -> Fact<bool>;
}

/// The end of a turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnEnd {
    /// When, in seconds since the Unix epoch.
    pub at: i64,
    /// How many helpers worked then.
    pub helpers: Fact<usize>,
}

/// How many helpers work in `session` now, for [`crate::Eyes::helpers`].
///
/// A helper that ends begins a new turn, so the number of the last turn's end holds until then. Helpers that nobody has heard of for too
/// long are not known; they are neither at work nor gone. None at the turn's end means none only while no turn runs, because a turn can
/// begin one.
pub fn helpers(session: &dyn Session, now: i64) -> Fact<usize> {
    let end = match session.turn_end() {
        Fact::Is(end) => end,
        Fact::NotKnown(why) => return Fact::NotKnown(why),
        Fact::HasNone => return Fact::HasNone,
    };
    if end.at > now + LOOK {
        return Fact::NotKnown("the session's last turn ended after now");
    }
    match end.helpers {
        Fact::Is(0) => match session.turn_runs() {
            Fact::Is(false) => Fact::Is(0),
            Fact::Is(true) => {
                Fact::NotKnown("a turn runs in the session and may have begun a helper")
            }
            Fact::NotKnown(why) => Fact::NotKnown(why),
            Fact::HasNone => Fact::NotKnown("the session can't say whether a turn runs"),
        },
        Fact::Is(_) if now - end.at > HELPERS => {
            Fact::NotKnown("nobody has heard of the session's helpers for over 30 min")
        }
        said => said,
    }
}
