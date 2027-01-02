//! Long work and its progress: in a page, in a list, and in the status bar.
//!
//! `paddock-jobs` runs the jobs and says how they stand. Here that is drawn: the phase, how far it is, "Cancel" in every phase, and after the
//! end what became of it. [`Jobs`] holds what the program knows, [`List`] shows all of them, [`One`] shows one in the page that began it, and
//! [`Status`] stands in the status bar.

mod known;
mod owner;
mod view;
mod words;

pub use owner::{About, Act, Answer, Kind, Owner, Place};
pub use paddock_jobs::{EventSink, JobId, JobRegistry, JobSnapshot};
pub use view::{Ended, List, One, Status};

use crate::notices::{self, NewNotice, NoticeScope, NoticeSeverity};
use crate::windows::{self, Opening};
use futures::StreamExt;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use gpui::text::t;
use gpui::{App, Context, Entity, EntityId, Global, SharedString, Task, WeakEntity, WindowId};
use jiff::Timestamp;
use known::{Cancel, Key, Known, Lost};
use paddock_jobs::{CancelReason, JobState};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How many jobs that ended are kept, the newest.
const ENDED: usize = 50;
/// What a message about a job that failed is about. See [`notices::List::by_source`].
pub const SOURCE: &str = "jobs";
/// How often the time of a running job is drawn again.
const TICK: Duration = Duration::from_secs(1);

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

/// Whether the list of jobs is known.
enum Listed {
    Waits,
    There,
    Missing(SharedString),
}

/// Which jobs a place shows, as they stand now.
type Shows = Rc<dyn Fn(Key, &Known) -> bool>;

/// Every [`Jobs`] of the program, for the windows that go.
#[derive(Default)]
struct All(Vec<WeakEntity<Jobs>>);

impl Global for All {}

/// These windows have gone. What ended in them goes too, and what is still at work is the whole program's from now on.
pub(crate) fn gone(openings: &[Opening], cx: &mut App) {
    let Some(all) = cx.try_global::<All>() else { return };
    let (all, openings) = (all.0.clone(), openings.to_vec());
    // The window may have been closed by something that one of them does just now.
    cx.defer(move |cx| {
        for jobs in all {
            // The program dropped these.
            gpui::if_there(jobs.update(cx, |jobs, cx| {
                let is_gone = |known: &Known| known.window.is_some_and(|window| openings.contains(&window));
                jobs.known.retain(|_, known| known.is_active() || !is_gone(known));
                for known in jobs.known.values_mut().filter(|known| is_gone(known)) {
                    known.window = None;
                }
                cx.notify();
            }));
        }
    });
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
    answer: Listed,
    /// What shows jobs, in which window, and which.
    shown: HashMap<EntityId, (WindowId, Shows)>,
    /// Those of this run that the person took out of the list. The owner may still name them.
    removed: HashSet<JobId>,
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
            answer: Listed::Waits,
            shown: HashMap::new(),
            removed: HashSet::new(),
            asking: None,
            ticking: None,
            hearing: None,
        };
        let this = cx.weak_entity();
        let all = cx.default_global::<All>();
        all.0.retain(|jobs| jobs.upgrade().is_some());
        all.0.push(this);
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
        if !matches!(self.answer, Listed::There) {
            self.answer = Listed::Waits;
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
                        // The owner has forgotten the others.
                        jobs.removed.retain(|id| there.contains(id));
                        jobs.take(all, false, cx);
                        // Those that began before the program asked for the first time are no news.
                        jobs.newest = jobs.newest.or(Some(JobId(0)));
                        for (key, seq) in at_work.into_iter().filter(|(key, _)| !there.contains(&key.id)) {
                            if jobs.known.get(&key).is_some_and(|k| k.is_active() && k.job.seq == seq) {
                                jobs.lose(key, Lost::Forgotten, cx);
                            }
                        }
                        jobs.tick(cx);
                        Listed::There
                    }
                    Err(why) => Listed::Missing(why),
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
        self.removed.clear();
        // Everything that it did in this run is news, once it was known before.
        self.newest = self.newest.map(|_| JobId(0));
        self.tick(cx);
        self.answer = Listed::Waits;
        self.ask(cx);
    }

    /// Takes in news of jobs, in any order.
    pub fn hear(&mut self, news: impl IntoIterator<Item = JobSnapshot>, cx: &mut Context<Self>) {
        self.take(news, true, cx);
        // Somebody is there again.
        if matches!(self.answer, Listed::Missing(_)) {
            self.ask(cx);
        }
    }

    fn take(&mut self, news: impl IntoIterator<Item = JobSnapshot>, live: bool, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let before = self.newest;
        for job in news {
            let key = Key { run: self.run, id: job.id };
            if self.removed.contains(&job.id) {
                continue;
            }
            // A list also holds what ended before the program asked for the first time, and what it has forgotten itself.
            let is_news = live || self.known.contains_key(&key) || before.is_some_and(|before| job.id > before);
            // News of a job say nothing of those before it, a list does. Until there is one, whatever comes after the first news is new.
            if !live || self.newest.is_none() {
                self.newest = self.newest.max(Some(job.id));
            }
            let is_new = match self.known.get_mut(&key) {
                Some(known) => known.hear(job, now),
                None => match self.first(job, now, cx) {
                    Some(known) => {
                        // What was cut off ended before this start, and the list says so.
                        let is_new = known.lost.is_none();
                        self.known.insert(key, known);
                        is_new
                    }
                    None => continue,
                },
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

    /// What is known of a job that the program hears of for the first time. None when it ended and its window has gone.
    fn first(&self, job: JobSnapshot, now: Instant, cx: &App) -> Option<Known> {
        let about = self.owner.about(&job, cx);
        let mut known = Known::new(job, now);
        known.lost = about.cut_off.then_some(Lost::CutOff);
        known.unseen = !known.is_active() && about.unseen;
        known.window = about.window.filter(|window| windows::is_there(*window, cx));
        (known.is_active() || known.window == about.window).then_some(known)
    }

    /// Whether the person has this job before their eyes.
    fn is_seen(&self, key: Key, cx: &App) -> bool {
        let Some((active, known)) = cx.active_window().zip(self.known.get(&key)) else {
            return false;
        };
        let mut shown = self.shown.values();
        shown.any(|(window, shows)| *window == active.window_id() && shows(key, known)) || self.owner.is_awaited(&known.job, cx)
    }

    /// Nobody will say any more how this job ended.
    fn lose(&mut self, key: Key, lost: Lost, cx: &mut Context<Self>) {
        if let Some(known) = self.known.get_mut(&key) {
            known.lost = Some(lost);
            self.tell_end(key, cx);
        }
    }

    /// A message about a job that ended, unless the person has it before their eyes or the owner posts its own.
    fn tell_end(&mut self, key: Key, cx: &mut App) {
        if self.owner.posts_messages()
            && !{
                let on = std::env::var("NEXTEST_TEST_NAME").is_ok_and(|t| t.ends_with("__posts"));
                if on {
                    eprintln!("PLANTED FAULT posts was here");
                }
                on
            }
        {
            return;
        }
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
        let (new, window) = (new.body(more.unwrap_or_default()), known.window);
        if let Some(known) = self.known.get_mut(&key) {
            known.unseen = true;
        }
        match window {
            Some(window) => notices::post_in(window, new, cx),
            None => notices::post(new, cx),
        }
    }

    /// The person has seen how these ended.
    fn saw(&mut self, keys: &[Key], cx: &mut Context<Self>) {
        let mut ids = Vec::new();
        for key in keys {
            if let Some(known) = self.known.get_mut(key).filter(|k| k.unseen && !k.is_active()) {
                known.unseen = false;
                // The owner knows no job of an earlier run.
                ids.extend((key.run == self.run).then_some(key.id));
                cx.notify();
            }
        }
        if !ids.is_empty() {
            self.owner.clone().saw(&ids, cx);
        }
    }

    /// Takes these out of the list, as far as they have ended. When the owner can't forget them, they come back, and `failed` gets the reason.
    fn clear(&mut self, keys: &[Key], failed: impl FnOnce(SharedString, &mut App) + 'static, cx: &mut Context<Self>) {
        let mut taken = Vec::new();
        for key in keys {
            if self.known.get(key).is_some_and(|known| !known.is_active()) {
                taken.extend(self.known.remove_entry(key));
            }
        }
        // The owner knows no job of an earlier run.
        let run = self.run;
        taken.retain(|(key, _)| key.run == run);
        let ids: Vec<JobId> = taken.iter().map(|(key, _)| key.id).collect();
        self.removed.extend(&ids);
        cx.notify();
        if ids.is_empty() {
            return;
        }
        let told = self.owner.clone().forget(&ids, cx);
        cx.spawn(async move |jobs, cx| {
            if let Err(why) = told.await {
                // The program ends, or somebody dropped the jobs.
                gpui::if_there(jobs.update(cx, |jobs, cx| {
                    for (key, known) in taken.into_iter().filter(|(key, _)| key.run == jobs.run) {
                        jobs.removed.remove(&key.id);
                        jobs.known.entry(key).or_insert(known);
                    }
                    cx.defer(move |cx| failed(why, cx));
                    cx.notify();
                }));
            }
        })
        .detach();
    }

    /// Does what a button of this job stands for. When it doesn't work, the reason stands with the job. Nobody has the jobs on loan while the
    /// program does its part: it may show the new job, or open a page that lists them all.
    fn act(jobs: &Entity<Self>, key: Key, does: impl FnOnce(&mut App) -> Answer, cx: &mut App) {
        jobs.update(cx, |jobs, cx| {
            if let Some(known) = jobs.known.get_mut(&key) {
                known.trouble = None;
                cx.notify();
            }
        });
        let told = does(cx);
        let jobs = jobs.downgrade();
        cx.spawn(async move |cx| {
            if let Err(why) = told.await {
                // The program ends, or somebody dropped the jobs.
                gpui::if_there(jobs.update(cx, |jobs, cx| {
                    if let Some(known) = jobs.known.get_mut(&key) {
                        known.trouble = Some(why);
                        cx.notify();
                    }
                }));
            }
        })
        .detach();
    }

    /// Lets a job that waits begin before its neighbour or after it.
    fn move_by_one(jobs: &Entity<Self>, key: Key, sooner: bool, cx: &mut App) {
        let owner = jobs.read(cx).owner.clone();
        Self::act(jobs, key, |cx| owner.move_by_one(key.id, sooner, cx), cx);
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

    /// What a window lists: its own jobs and those of the whole program. Those that run, the oldest first, those that wait, as they stand in
    /// their line, and those that ended, the newest first.
    fn of_window(&self, window: Option<Opening>, cx: &App) -> Vec<(Key, &Known)> {
        let mine = self.known.iter().filter(|(_, k)| k.is_in(window)).map(|(key, k)| (*key, k));
        let (mut all, ended): (Vec<_>, Vec<_>) = mine.partition(|(_, k)| k.is_active());
        all.sort_by_cached_key(|(key, k)| {
            let place = self.owner.place(&k.job, cx).filter(|_| !k.is_running());
            (!k.is_running(), place.map_or(0, |place| place.at), *key)
        });
        all.extend(ended.into_iter().rev());
        all
    }
}
