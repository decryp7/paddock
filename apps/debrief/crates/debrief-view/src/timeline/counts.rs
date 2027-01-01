//! What the timeline asks the store about events, and what it gets back: the bars of `debrief-core-forms`.
//!
//! What the store's forms have and the window doesn't need yet, and whose work it is:
//! - `query` and the choice "always show starts and ends" come with the page (B2); the source holds them.
//! - `since` and `version`: here only the tiles that changed are asked for again, so a part of a tile is never sent.
//! - a number for each of six levels: the source makes one [`Tone`] of them. The line under the pointer needs the numbers, and brings them.
//! - a mark's event and message, and the sources of a lane: with the line under the pointer too.

use super::step::Step;
use super::view::Span;
use std::ops::Range;

/// So many lanes a question may name.
pub const LANES_AT_ONCE: usize = 200;
/// So many bars a question may ask for a lane.
pub const BARS_AT_ONCE: i64 = 4_000;

/// A lane, by the number that the window gave its name when it first saw it. It isn't its place in the list: that changes with the order and
/// a search. Another rule gives new numbers ([`super::lanes::Lanes`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Lane(pub u32);

/// All lanes together, for the minimap.
pub const ALL: Lane = Lane(u32::MAX);

/// How serious the worst event of a bar is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum Tone {
    /// Nothing that needs a look.
    #[default]
    Plain,
    /// A warning.
    Warning,
    /// An error.
    Error,
}

/// The events of one step that has any.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bar {
    /// Where its step begins.
    pub from: i64,
    /// How many there are.
    pub n: u32,
    /// The worst of them.
    pub tone: Tone,
}

/// Events that are marked by themselves, such as a start or a crash: those of one kind within one step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mark {
    /// The time of the first one.
    pub at: i64,
    /// Which kind; the lowest number is the most important one.
    pub kind: u8,
    /// How many there are.
    pub n: u32,
}

/// A question: the counts of these lanes, in bars of this length, for these tiles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    /// Its number. A newer question has a higher one.
    pub number: u64,
    /// The length of a bar.
    pub step: Step,
    /// The tiles of that step.
    pub tiles: Range<i64>,
    /// The lanes.
    pub lanes: Vec<Lane>,
}

impl Question {
    /// The time that it asks for.
    pub fn span(&self) -> Span {
        let (first, last) = (self.tiles.start, self.tiles.end.saturating_sub(1).max(self.tiles.start));
        Span::new(self.step.tile(first).from(), self.step.tile(last).to())
    }
}

/// How far the counts of a lane can be trusted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// They are right, in the step that was asked for.
    Exact,
    /// They are right, in this longer step. There is no finer one.
    Coarser(Step),
    /// So many of so many events were looked at; another answer follows.
    Counting {
        /// Looked at.
        done: u64,
        /// In all.
        of: u64,
    },
    /// The store has no lane of this name any more.
    NoSuchLane,
    /// They are not known, and why.
    NotKnown(String),
}

/// The counts of one lane. One without events has none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// How far they can be trusted.
    pub state: State,
    /// The bars.
    pub bars: Vec<Bar>,
    /// The marks.
    pub marks: Vec<Mark>,
    /// The store had more marks than it could send.
    pub more_marks: bool,
}

/// Why a whole question has no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// Lanes are made by another rule now. The list has to be asked for again.
    RuleChanged,
    /// Another reason, in words for a person.
    NotKnown(String),
}

/// An answer: a row for each lane that was asked for, in that order.
pub type Answer = Result<Vec<Row>, Refused>;
