//! Where the timeline's counts come from.

use super::counts::{Answer, Lane, Question};
use super::view::Span;
use futures::channel::mpsc::UnboundedSender;
use gpui::{App, SharedString, Task};

/// Gives counts. The store's side is the worker's client; tests and measurements have `Prepared`.
pub trait Source: 'static {
    /// The time of all events.
    fn whole(&self) -> Span;

    /// How many lanes there are. Their numbers go from zero up, in the order in which they show.
    fn lanes(&self) -> u32;

    /// The name of a lane. It is asked for in every frame, so it has to be at hand.
    fn name(&self, lane: Lane) -> SharedString;

    /// Answers a question, away from the window's thread: with one answer, or with several while it still counts. Whoever lets go of the task
    /// stops the work. When the task ends and the last answer said "counting", the question has failed.
    fn ask(&self, question: Question, reply: UnboundedSender<Answer>, cx: &App) -> Task<()>;
}
