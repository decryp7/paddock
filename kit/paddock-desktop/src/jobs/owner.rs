//! Who runs the jobs, and what the program says about them.

use crate::windows::Opening;
use gpui::{App, SharedString, Task};
use paddock_jobs::{JobId, JobRegistry, JobSnapshot};
use std::rc::Rc;
use std::sync::Arc;

/// What becomes of something that the person set off: the reason when it didn't work.
pub type Answer = Task<Result<(), SharedString>>;

/// What an owner knows of a job when the program hears of it for the first time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct About {
    /// The window whose work it is: only that one lists it and gets the message of its end. None: each window does.
    ///
    /// The owner keeps the [`Opening`] from when the job began. A name leads to another window later.
    pub window: Option<Opening>,
    /// The last end of the program cut it off. Its state is the one that it had then. At the first start after it the owner says `unseen` too,
    /// until it hears by [`Owner::saw`] that the person saw it.
    pub cut_off: bool,
    /// It ended, and the person has not seen that yet.
    pub unseen: bool,
}

/// Where a job waits that the person can move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    /// From 0, the one that begins next.
    pub at: usize,
    /// How many wait there.
    pub of: usize,
}

/// Who runs the jobs: this program, or another one that it talks to. Most of this is asked while the [`super::Jobs`] are at work, so nothing here
/// may read or change them. What a button of a [`Kind`] does may.
pub trait Owner: 'static {
    /// Every job that it knows. The error says why it didn't answer.
    fn jobs(&self, cx: &mut App) -> Task<Result<Vec<JobSnapshot>, SharedString>>;

    /// Tells a job to stop. The error says why it couldn't be told.
    fn cancel(&self, id: JobId, cx: &mut App) -> Answer;

    /// What it knows of this job beside how it stands.
    fn about(&self, _job: &JobSnapshot, _cx: &App) -> About {
        About::default()
    }

    /// Where this job waits, when the person can move it.
    fn place(&self, _job: &JobSnapshot, _cx: &App) -> Option<Place> {
        None
    }

    /// Lets a job that waits begin before its neighbour (`sooner`) or after it.
    fn move_by_one(&self, _id: JobId, _sooner: bool, _cx: &mut App) -> Answer {
        Task::ready(Ok(()))
    }

    /// The person has seen how these ended. An owner that keeps its jobs for the next start notes it.
    fn saw(&self, _jobs: &[JobId], _cx: &mut App) {}

    /// The person took these out of the list. An owner that keeps its jobs for the next start forgets them.
    fn forget(&self, _jobs: &[JobId], _cx: &mut App) -> Answer {
        Task::ready(Ok(()))
    }

    /// Whether a page of this program waits for what the job brings, and so says itself how it ended. No message is needed then.
    fn is_awaited(&self, _job: &JobSnapshot, _cx: &App) -> bool {
        false
    }

    /// Whether this owner posts the messages of its jobs itself, such as with more to do in them. Then the kit posts none, also while the person
    /// works with another program.
    fn posts_messages(&self) -> bool {
        false
    }

    /// Whether the person asked for this job. What the program does by itself needs no message when it went well, only when it didn't.
    fn is_asked_for(&self, _job: &JobSnapshot, _cx: &App) -> bool {
        true
    }
}

impl Owner for Arc<JobRegistry> {
    fn jobs(&self, _: &mut App) -> Task<Result<Vec<JobSnapshot>, SharedString>> {
        Task::ready(Ok(self.snapshots()))
    }

    fn cancel(&self, id: JobId, _: &mut App) -> Answer {
        // False: it ended meanwhile, and says so itself.
        JobRegistry::cancel(self, id);
        Task::ready(Ok(()))
    }
}

type Run = Rc<dyn Fn(Option<Opening>, &mut App) -> Answer>;

/// What a button of a job does. It gets the window in which the person pressed it.
#[derive(Clone)]
pub struct Act(Run);

impl Act {
    /// Something that can fail. The reason then stands with the job.
    pub fn new(run: impl Fn(Option<Opening>, &mut App) -> Answer + 'static) -> Self {
        Self(Rc::new(run))
    }

    /// Something that says itself what becomes of it, such as a job that begins.
    pub fn simple(run: impl Fn(Option<Opening>, &mut App) + 'static) -> Self {
        Self::new(move |window, cx| {
            run(window, cx);
            Task::ready(Ok(()))
        })
    }

    pub(super) fn run(&self, window: Option<Opening>, cx: &mut App) -> Answer {
        (self.0)(window, cx)
    }
}

type Of<T> = Option<Box<dyn Fn(&JobSnapshot) -> Option<T>>>;

/// What the program says about one kind of its jobs. The buttons stand only at jobs of the owner's run of now: after it began anew, the number
/// of an earlier one belongs to another job.
pub struct Kind {
    pub(super) kind: &'static str,
    pub(super) words: SharedString,
    pub(super) left: Option<SharedString>,
    pub(super) again: Of<Act>,
    pub(super) result: Of<Act>,
    pub(super) source: Of<(SharedString, Act)>,
}

impl Kind {
    /// The jobs with this [`paddock_jobs::JobKind`]. The person reads `words`, such as "Export".
    pub fn new(kind: &'static str, words: impl Into<SharedString>) -> Self {
        Self {
            kind,
            words: words.into(),
            left: None,
            again: None,
            result: None,
            source: None,
        }
    }

    /// What stays when somebody stops such a job: "The files that were copied stay."
    pub fn left(mut self, text: impl Into<SharedString>) -> Self {
        self.left = Some(text.into());
        self
    }

    /// What begins this job again after it failed, was stopped or was cut off. None when nothing can.
    pub fn again(mut self, of: impl Fn(&JobSnapshot) -> Option<Act> + 'static) -> Self {
        self.again = Some(Box::new(of));
        self
    }

    /// What shows the result of this job once it is done. None when there is nothing to show.
    pub fn result(mut self, of: impl Fn(&JobSnapshot) -> Option<Act> + 'static) -> Self {
        self.result = Some(Box::new(of));
        self
    }

    /// Where the person began this job, in words ("event 42"), and what leads there.
    pub fn source(mut self, of: impl Fn(&JobSnapshot) -> Option<(SharedString, Act)> + 'static) -> Self {
        self.source = Some(Box::new(of));
        self
    }
}
