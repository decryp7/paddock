//! Where the timeline's lanes and counts come from.

use super::counts::{Answer, Refused, Row};
use super::lanes::{LaneKey, List, Wanted};
use super::step::Step;
use super::view::Span;
use futures::channel::mpsc::UnboundedSender;
use gpui::{App, Task};

/// Which lanes a question is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BarsOf {
    /// These, each by itself: at most [`super::counts::LANES_AT_ONCE`].
    Each(Vec<LaneKey>),
    /// All lanes as one row, for the minimap.
    Together,
}

/// The question for bars.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BarsRequest {
    /// Which lanes.
    pub of: BarsOf,
    /// The rule that made their names. When the store has another one, it answers [`Refused::RuleChanged`].
    pub rule: u64,
    /// The length of a bar.
    pub step: Step,
    /// The time: whole steps, at most [`super::counts::BARS_AT_ONCE`] of them.
    pub span: Span,
}

/// Gives lanes and counts. The store's side is the worker's client; tests and measurements have `Prepared`.
///
/// Both work away from the window's thread. Whoever lets go of the task stops the work. Each question must come to an end, so a source over
/// another process needs that process's hang detector: as long as nothing is said, the window shows "loading". A source that lets go of `reply`
/// without a last answer has failed.
pub trait Source: 'static {
    /// A page of the list of lanes.
    fn lanes(&self, wanted: Wanted, reply: Reply<List>, cx: &App) -> Task<()>;

    /// The bars of some lanes: with one answer, or with several while one of them is still being counted.
    fn bars(&self, request: BarsRequest, reply: Reply<Vec<Row>>, cx: &App) -> Task<()>;
}

/// What the window hears, in the order in which it was said. None: the question ended.
pub(super) enum Heard {
    List(u64, Option<Result<List, Refused>>),
    Bars(u64, Option<Answer>),
}

/// The way back to the window for one question. Its end is told by the same way, so it can't overtake an answer.
pub struct Reply<T> {
    number: u64,
    says: fn(u64, Option<Result<T, Refused>>) -> Heard,
    to: UnboundedSender<Heard>,
}

impl<T> Reply<T> {
    pub(super) fn new(number: u64, says: fn(u64, Option<Result<T, Refused>>) -> Heard, to: UnboundedSender<Heard>) -> Self {
        Self { number, says, to }
    }

    /// Gives an answer.
    pub fn say(&self, answer: Result<T, Refused>) {
        self.tell(Some(answer));
    }

    fn tell(&self, answer: Option<Result<T, Refused>>) {
        // The window may be gone by now.
        gpui::if_there(self.to.unbounded_send((self.says)(self.number, answer)));
    }
}

impl<T> Drop for Reply<T> {
    fn drop(&mut self) {
        self.tell(None);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;
    use futures::channel::mpsc::unbounded;

    #[test]
    fn the_end_of_a_question_is_heard_after_its_last_answer() {
        let (to, mut heard) = unbounded();
        let reply = Reply::new(7, Heard::Bars, to);
        reply.say(Ok(vec![]));
        drop(reply);
        assert!(matches!(heard.try_recv().unwrap(), Heard::Bars(7, Some(Ok(_)))));
        assert!(matches!(heard.try_recv().unwrap(), Heard::Bars(7, None)));
    }
}
