//! Long work and its progress: in a page, in a list, and in the status bar.
//!
//! `paddock-jobs` runs the jobs and says how they stand. Here that is drawn: the phase, how far it is, "Cancel" in every phase, and after the
//! end what became of it. [`Jobs`] holds what the program knows, [`List`] shows all of them, [`One`] shows one in the page that began it, and
//! [`Status`] stands in the status bar.

mod known;
mod view;
mod words;

pub use paddock_jobs::{EventSink, JobId, JobRegistry, JobSnapshot};
pub use view::{List, One, Status};

use crate::notices::{self, NewNotice, NoticeScope, NoticeSeverity};
use futures::StreamExt;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use gpui::text::t;
use gpui::{App, Context, EntityId, SharedString, Task, WindowId};
use known::{Cancel, Known};
use paddock_jobs::{CancelReason, JobState};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// How many jobs that ended are kept, the newest.
const ENDED: usize = 50;
/// How often the time of a running job is drawn again.
const TICK: Duration = Duration::from_secs(1);

/// Who runs the jobs: this program, or another one that it talks to.
pub trait Owner: 'static {
    /// Every job that it knows. The error says why it didn't answer.
    fn jobs(&self, cx: &mut App) -> Task<Result<Vec<JobSnapshot>, SharedString>>;

    /// Tells a job to stop. The error says why it couldn't be told.
    fn cancel(&self, id: JobId, cx: &mut App) -> Task<Result<(), SharedString>>;
}

impl Owner for Arc<JobRegistry> {
    fn jobs(&self, _: &mut App) -> Task<Result<Vec<JobSnapshot>, SharedString>> {
        Task::ready(Ok(self.snapshots()))
    }

    fn cancel(&self, id: JobId, _: &mut App) -> Task<Result<(), SharedString>> {
        // False: it ended meanwhile, and says so itself.
        JobRegistry::cancel(self, id);
        Task::ready(Ok(()))
    }
}

/// Where a [`JobRegistry`] tells its news. The other end goes to [`Jobs::hears`].
pub struct Teller(UnboundedSender<JobSnapshot>);

impl EventSink for Teller {
    fn emit(&self, job: &JobSnapshot) {
        // Nobody listens only when the program ends.
        let _ = self.0.unbounded_send(job.clone());
    }
}

/// The news of the jobs on their way to the window. A registry sends at most ten a second for each job.
pub struct News(UnboundedReceiver<JobSnapshot>);

/// The two ends for a registry in this program.
pub fn news() -> (Arc<Teller>, News) {
    let (tell, news) = unbounded();
    (Arc::new(Teller(tell)), News(news))
}

type Again = Rc<dyn Fn(&JobSnapshot, &mut App)>;

/// What the program says about one kind of its jobs.
pub struct Kind {
    kind: &'static str,
    left: Option<SharedString>,
    again: Option<Again>,
}

impl Kind {
    /// The jobs with this [`paddock_jobs::JobKind`].
    pub fn new(kind: &'static str) -> Self {
        Self {
            kind,
            left: None,
            again: None,
        }
    }

    /// What stays when somebody stops such a job: "The files that were copied stay."
    pub fn left(mut self, text: impl Into<SharedString>) -> Self {
        self.left = Some(text.into());
        self
    }

    /// Begins such a job again after it failed.
    pub fn again(mut self, run: impl Fn(&JobSnapshot, &mut App) + 'static) -> Self {
        self.again = Some(Rc::new(run));
        self
    }
}

/// Whether the list of jobs is known.
enum Answer {
    Waits,
    There,
    Missing(SharedString),
}

/// What the program knows of its jobs. Make one for all windows and keep it as long as the program runs.
pub struct Jobs {
    owner: Rc<dyn Owner>,
    kinds: Vec<Kind>,
    known: BTreeMap<JobId, Known>,
    answer: Answer,
    /// What shows a job, or all of them (`None`), and in which window.
    shown: HashMap<EntityId, (WindowId, Option<JobId>)>,
    asking: Option<Task<()>>,
    ticking: Option<Task<()>>,
    hearing: Option<Task<()>>,
}

impl Jobs {
    /// Asks `owner` for its jobs.
    pub fn new(owner: impl Owner, kinds: impl IntoIterator<Item = Kind>, cx: &mut Context<Self>) -> Self {
        let mut jobs = Self {
            owner: Rc::new(owner),
            kinds: kinds.into_iter().collect(),
            known: BTreeMap::new(),
            answer: Answer::Waits,
            shown: HashMap::new(),
            asking: None,
            ticking: None,
            hearing: None,
        };
        jobs.ask(cx);
        jobs
    }

    /// Takes in the news of a registry as they come.
    pub fn hears(mut self, news: News, cx: &Context<Self>) -> Self {
        self.hearing = Some(cx.spawn(async move |jobs, cx| {
            let mut news = news.0.ready_chunks(64);
            while let Some(some) = news.next().await {
                if jobs.update(cx, |jobs, cx| jobs.hear(some, cx)).is_err() {
                    break;
                }
            }
        }));
        self
    }

    /// Asks the owner for all its jobs again.
    pub fn ask(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.answer, Answer::There) {
            self.answer = Answer::Waits;
        }
        let answer = self.owner.clone().jobs(cx);
        self.asking = Some(cx.spawn(async move |jobs, cx| {
            let answer = answer.await;
            // The program ends, or somebody dropped the jobs.
            let _ = jobs.update(cx, |jobs, cx| {
                jobs.asking = None;
                jobs.answer = match answer {
                    Ok(all) => {
                        jobs.take(all, false, cx);
                        Answer::There
                    }
                    Err(why) => Answer::Missing(why),
                };
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The owner began anew, such as an agent that was started again: its old jobs are gone, and its numbers begin at the start.
    pub fn begin_anew(&mut self, cx: &mut Context<Self>) {
        self.known.clear();
        self.answer = Answer::Waits;
        self.ask(cx);
    }

    /// Takes in news of jobs, in any order.
    pub fn hear(&mut self, news: impl IntoIterator<Item = JobSnapshot>, cx: &mut Context<Self>) {
        self.take(news, true, cx);
        // Somebody is there again.
        if matches!(self.answer, Answer::Missing(_)) && self.asking.is_none() {
            self.ask(cx);
        }
    }

    fn take(&mut self, news: impl IntoIterator<Item = JobSnapshot>, live: bool, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        for job in news {
            let id = job.id;
            let ran = self.known.get(&id).is_none_or(Known::is_active);
            let is_new = match self.known.get_mut(&id) {
                Some(known) => known.hear(job, now),
                None => self.known.insert(id, Known::new(job, now)).is_none(),
            };
            if live && is_new && ran && !self.is_seen(id, cx) {
                self.tell_end(id, cx);
            }
        }
        let ended: Vec<JobId> = self.known.iter().filter(|(_, k)| !k.is_active()).map(|(id, _)| *id).collect();
        for id in ended.iter().rev().skip(ENDED) {
            self.known.remove(id);
        }
        self.tick(cx);
        cx.notify();
    }

    /// Whether the person has this job before their eyes.
    fn is_seen(&self, id: JobId, cx: &App) -> bool {
        let Some(active) = cx.active_window() else { return false };
        let mut shown = self.shown.values();
        shown.any(|(window, of)| *window == active.window_id() && of.is_none_or(|of| of == id))
    }

    /// A message about a job that ended while nobody looked at it.
    fn tell_end(&self, id: JobId, cx: &mut App) {
        let Some(known) = self.known.get(&id) else { return };
        let title = &known.job.title;
        let (severity, text, more) = match &known.job.state {
            JobState::Done => (NoticeSeverity::Success, t("job-told-done"), known.job.subject.clone()),
            JobState::Failed { message, .. } => (NoticeSeverity::Error, t("job-told-failed"), Some(message.clone())),
            JobState::Cancelled {
                reason: CancelReason::Deadline,
            } => (NoticeSeverity::Warning, t("job-told-deadline"), known.job.subject.clone()),
            // The person did that themselves.
            JobState::Cancelled {
                reason: CancelReason::User,
            }
            | JobState::Queued
            | JobState::Running { .. } => return,
        };
        let title = text.replace("{title}", title);
        let new = NewNotice::new(format!("job:{}", id.0), "jobs", severity, title, NoticeScope::App);
        notices::post(new.body(more.unwrap_or_default()), cx);
    }

    /// Draws the time of the running jobs every second, as long as there are any.
    fn tick(&mut self, cx: &Context<Self>) {
        if !self.known.values().any(Known::is_running) {
            self.ticking = None;
        } else if self.ticking.is_none() {
            self.ticking = Some(cx.spawn(async move |jobs, cx| {
                loop {
                    cx.background_executor().timer(TICK).await;
                    if jobs.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }));
        }
    }

    /// Tells a job to stop. It says itself when it did.
    pub fn cancel(&mut self, id: JobId, cx: &mut Context<Self>) {
        let Some(known) = self.known.get_mut(&id).filter(|k| k.is_active() && k.cancel != Cancel::Asked) else {
            return;
        };
        known.cancel = Cancel::Asked;
        cx.notify();
        let told = self.owner.clone().cancel(id, cx);
        cx.spawn(async move |jobs, cx| {
            if let Err(why) = told.await {
                // The program ends, or somebody dropped the jobs.
                let _ = jobs.update(cx, |jobs, cx| {
                    if let Some(known) = jobs.known.get_mut(&id) {
                        known.cancel = Cancel::Refused(why);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn kind(&self, job: &JobSnapshot) -> Option<&Kind> {
        self.kinds.iter().find(|k| k.kind == job.kind.0)
    }

    /// The jobs that run, the oldest first, then those that ended, the newest first.
    fn in_order(&self) -> Vec<&Known> {
        let (mut all, ended): (Vec<&Known>, Vec<&Known>) = self.known.values().partition(|k| k.is_active());
        all.extend(ended.into_iter().rev());
        all
    }
}
