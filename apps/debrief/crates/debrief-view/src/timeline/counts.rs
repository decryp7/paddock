//! What the timeline asks the store, and what it gets back (the form of roadmap 2072, `debrief-timeline-data`, points 6 and 7).

use super::step::Step;
use super::view::Span;
use std::ops::Range;

/// A lane, by its number in the list of lanes. A new list has new numbers.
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

/// How far an answer can be trusted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// The counts are right, in the step that was asked for.
    Exact,
    /// The counts are right, in the longer step that the answer names. There is no finer one.
    Coarser,
    /// So many of so many events were looked at; another answer follows.
    Counting {
        /// Looked at.
        done: u64,
        /// In all.
        of: u64,
    },
    /// There is no answer, and why.
    NotKnown(String),
}

/// The counts of one lane, in the order of time. A lane without events has none.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Counts {
    /// The bars.
    pub bars: Vec<Bar>,
    /// The marks.
    pub marks: Vec<Mark>,
}

/// An answer. A lane that was asked for and isn't in it has no events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    /// The number of its question.
    pub question: u64,
    /// The version of the data that was counted.
    pub version: u64,
    /// How far it can be trusted.
    pub state: State,
    /// The length of its bars.
    pub step: Step,
    /// The counts.
    pub lanes: Vec<(Lane, Counts)>,
}
