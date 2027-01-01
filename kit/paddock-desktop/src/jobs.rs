//! Long work and its progress: in a page, in a list, and in the status bar.
//!
//! `paddock-jobs` runs the jobs and says how they stand. Here that is drawn: the phase, how far it is, "Cancel" in every phase, and after the
//! end what became of it. [`Jobs`] holds what the program knows, [`List`] shows all of them, [`One`] shows one in the page that began it, and
//! [`Status`] stands in the status bar.

mod known;
mod view;
mod words;

pub use paddock_jobs::{EventSink, JobId, JobRegistry, JobSnapshot};
pub use view::{Ended, List, One, Status};

use crate::notices::{self, NewNotice, NoticeScope, NoticeSeverity};
use futures::StreamExt;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use gpui::text::t;
use gpui::{App, Context, EntityId, SharedString, Task, WindowId};
use jiff::Timestamp;
use known::{Cancel, Key, Known, Lost};
use paddock_jobs::{CancelReason, JobState};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// How many jobs that ended are kept, the newest.
const ENDED: usize = 50;
/// What a message about a job that failed is about. See [`notices::List::by_source`].
pub const SOURCE: &str = "jobs";
/// How often the time of a running job is drawn again.
const TICK: Duration = Duration::from_secs(1);

/// Who runs the jobs: this program, or another one that it talks to.
pub trait Owner: 'static {
    /// Every job that it knows. The error says why it didn't answer.
    fn jobs(&self, cx: &mut App) -> Task<Result<Vec<JobSnapshot>, SharedString>>;

    /// Tells a job to stop. The error says why it couldn't be told.
    fn cancel(&self, id: JobId, cx: &mut App) -> Task<Result<(), SharedString>>;

    /// Whether a page of this program waits for what the job brings, and so says itself how it ended. No message is needed then.
    fn is_awaited(&self, _job: &JobSnapshot, _cx: &App) -> bool {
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
        gpui::if_there(self.0.unbounded_send(job.clone()));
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
    known: BTreeMap<Key, Known>,
    /// The run of the owner that its news belong to.
    run: i64,
    /// The largest number heard of in this run. `None` until the owner gave its list.
    newest: Option<JobId>,
    answer: Answer,
    /// What shows a job, or all of them (`None`), and in which window.
    shown: HashMap<EntityId, (WindowId, Option<Key>)>,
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
            run: Timestamp::now().as_microsecond(),
            newest: None,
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
        // What is heard of a job from now on may be newer than the answer.
        let at_work = self.known.iter().filter(|(key, k)| key.run == self.run && k.is_active());
        let at_work: Vec<_> = at_work.map(|(key, k)| (*key, k.job.seq)).collect();
        let answer = self.owner.clone().jobs(cx);
        self.asking = Some(cx.spawn(async move |jobs, cx| {
            let answer = answer.await;
            // The program ends, or somebody dropped the jobs.
            gpui::if_there(jobs.update(cx, |jobs, cx| {
                jobs.answer = match answer {
                    Ok(all) => {
                        let there: HashSet<JobId> = all.iter().map(|job| job.id).collect();
                        jobs.take(all, false, cx);
                        // Those that began before the program asked for the first time are no news.
                        jobs.newest = jobs.newest.or(Some(JobId(0)));
                        for (key, seq) in at_work.into_iter().filter(|(key, _)| !there.contains(&key.id)) {
                            if jobs.known.get(&key).is_some_and(|k| k.is_active() && k.job.seq == seq) {
                                jobs.lose(key, Lost::Forgotten, cx);
                            }
                        }
                        jobs.tick(cx);
                        Answer::There
                    }
                    Err(why) => Answer::Missing(why),
                };
                cx.notify();
            }));
        }));
        cx.notify();
    }

    /// The owner began anew, such as an agent that was started again: its numbers begin at the start. What it was at work on
    /// stopped with it, and nobody can say how far it came.
    pub fn begin_anew(&mut self, cx: &mut Context<Self>) {
        let at_work: Vec<Key> = self.known.iter().filter(|(_, k)| k.is_active()).map(|(key, _)| *key).collect();
        for key in at_work {
            self.lose(key, Lost::BeganAnew, cx);
        }
        self.run = Timestamp::now().as_microsecond().max(self.run + 1);
        // Everything that it did in this run is news, once it was known before.
        self.newest = self.newest.map(|_| JobId(0));
        self.tick(cx);
        self.answer = Answer::Waits;
        self.ask(cx);
    }

    /// Takes in news of jobs, in any order.
    pub fn hear(&mut self, news: impl IntoIterator<Item = JobSnapshot>, cx: &mut Context<Self>) {
        self.take(news, true, cx);
        // Somebody is there again.
        if matches!(self.answer, Answer::Missing(_)) {
            self.ask(cx);
        }
    }

    fn take(&mut self, news: impl IntoIterator<Item = JobSnapshot>, live: bool, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let before = self.newest;
        for job in news {
            let key = Key { run: self.run, id: job.id };
            // A list also holds what ended before the program asked for the first time, and what it has forgotten itself.
            let is_news = live || self.known.contains_key(&key) || before.is_some_and(|before| job.id > before);
            // News of a job say nothing of those before it, a list does. Until there is one, whatever comes after the first news is new.
            if !live || self.newest.is_none() {
                self.newest = self.newest.max(Some(job.id));
            }
            let is_new = match self.known.get_mut(&key) {
                Some(known) => known.hear(job, now),
                None => self.known.insert(key, Known::new(job, now)).is_none(),
            };
            if is_news && is_new {
                self.tell_end(key, cx);
            }
        }
        let ended: Vec<Key> = self.known.iter().filter(|(_, k)| !k.is_active()).map(|(key, _)| *key).collect();
        for key in ended.iter().rev().skip(ENDED) {
            // It was told, also when the owner lists it once more.
            if key.run == self.run {
                self.newest = self.newest.max(Some(key.id));
            }
            self.known.remove(key);
        }
        self.tick(cx);
        cx.notify();
    }

    /// Whether the person has this job before their eyes.
    fn is_seen(&self, key: Key, cx: &App) -> bool {
        let Some(active) = cx.active_window() else { return false };
        let mut shown = self.shown.values();
        let is_awaited = || self.known.get(&key).is_some_and(|known| self.owner.is_awaited(&known.job, cx));
        shown.any(|(window, of)| *window == active.window_id() && of.is_none_or(|of| of == key)) || is_awaited()
    }

    /// Nobody will say any more how this job ended.
    fn lose(&mut self, key: Key, lost: Lost, cx: &mut Context<Self>) {
        if let Some(known) = self.known.get_mut(&key) {
            known.lost = Some(lost);
            self.tell_end(key, cx);
        }
    }

    /// A message about a job that ended, unless the person has it before their eyes.
    fn tell_end(&self, key: Key, cx: &mut App) {
        let Some(known) = self.known.get(&key).filter(|_| !self.is_seen(key, cx)) else {
            return;
        };
        let title = &known.job.title;
        let (severity, text, more) = match &known.job.state {
            _ if known.lost.is_some() => {
                let why = known.lost.map(|lost| words::why(lost).into());
                (NoticeSeverity::Warning, t("job-told-lost"), why)
            }
            JobState::Done if !self.owner.is_asked_for(&known.job, cx) => return,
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
        let new = NewNotice::new(format!("job:{}:{}", key.run, key.id.0), SOURCE, severity, title, NoticeScope::App);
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
        let key = Key { run: self.run, id };
        let Some(known) = self.known.get_mut(&key).filter(|k| k.is_active() && k.cancel != Cancel::Asked) else {
            return;
        };
        known.cancel = Cancel::Asked;
        cx.notify();
        let told = self.owner.clone().cancel(id, cx);
        cx.spawn(async move |jobs, cx| {
            if let Err(why) = told.await {
                // The program ends, or somebody dropped the jobs.
                gpui::if_there(jobs.update(cx, |jobs, cx| {
                    if let Some(known) = jobs.known.get_mut(&key) {
                        known.cancel = Cancel::Refused(why);
                        cx.notify();
                    }
                }));
            }
        })
        .detach();
    }

    fn kind(&self, job: &JobSnapshot) -> Option<&Kind> {
        self.kinds.iter().find(|k| k.kind == job.kind.0)
    }

    /// The jobs that run, the oldest first, then those that ended, the newest first.
    fn in_order(&self) -> Vec<(&Key, &Known)> {
        let (mut all, ended): (Vec<_>, Vec<_>) = self.known.iter().partition(|(_, k)| k.is_active());
        all.extend(ended.into_iter().rev());
        all
    }
}
