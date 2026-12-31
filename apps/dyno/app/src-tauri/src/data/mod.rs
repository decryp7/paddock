//! What the windows know of the agent, and the only way to it.
//!
//! A page says how a value is asked for ([`Live::asked`], or an [`Asker`] for a model of its own), hears news of one kind ([`news`]), and
//! does something ([`act`]). It keeps what comes in a [`Live`]. That another agent came or that news was lost is heard only in here: then
//! everything is asked for again. Nothing here waits on the window's thread.

mod bridge;
pub mod job;
mod live;
mod pulse;

pub(crate) use bridge::Bridge;
use bridge::Missed;
pub use bridge::Toast;
#[cfg(test)]
pub(crate) use live::made;
pub use live::{draw, Answer, Live, Of, Outcome, Shows, Standing};

use crate::agent_start::Started;
use crate::background;
use crate::commands::Commands;
use crate::dto::{AgentState, AgentStatus, CommandError};
use crate::front::{Desk, Front, Push};
use crate::link::{AgentLink, AgentRun, Connection};
use bridge::Waiting;
use dyno_core::activity::ActivityEntry;
use dyno_core::alarms::AlarmChange;
use dyno_core::alerts::Alert;
use dyno_core::disk::scan::DiskScanStatus;
use dyno_core::disk::volume::{freshness_of, Freshness, Volume};
use dyno_core::power::schedule::WakesView;
use dyno_core::power::PowerView;
use dyno_core::protocol::{LiveDetail, LiveUpdate, Overhead, Reply, Request};
use dyno_core::tray_host::TrayAvailability;
use dyno_core::widgets::popover_values::{Navigate, PopoverSurfaceValues};
use dyno_core::widgets::DynoSurface;
use dyno_core::wol::WolView;
use futures::channel::mpsc::UnboundedReceiver;
use futures::channel::oneshot;
use futures::StreamExt;
use gpui::{App, AppContext, Context, Entity, EventEmitter, Global, SharedString, Subscription, Task};
use paddock_desktop::notices;
use paddock_desktop::state::Trouble;
use pulse::Pulse;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

/// How often it is looked whether news still comes, while somebody watches.
const LOOKS: Duration = Duration::from_secs(1);

/// Readings that the pages wait for don't come, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Away(SharedString);

/// The person asked for a new connection. What a page shows stays until something comes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TriesAgain;

/// Everything has to be asked for again: there is a new connection, or news was lost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Anew {
    /// The connection leads to another agent, which knows nothing of what the one before began.
    another: bool,
}

/// The agent, as the windows see it. A page that shows how it stands is drawn again when that changes.
pub struct Link {
    bridge: Arc<Bridge>,
    started: Rc<Started>,
    commands: Arc<Commands>,
    pulse: Pulse,
    /// The connection that was there when everything was asked for the last time.
    known: Option<Connection>,
    /// What the agent sends by itself. Nobody outside of this module can get it.
    news: Entity<News>,
    /// Who waits for which job.
    waits: job::Waits,
    /// Somebody looks each second.
    looks: bool,
    watchers: u64,
}

/// Tells what the agent sends by itself, to [`news`] and to this module.
pub struct News(());

macro_rules! tells {
    ($who:ty: $($kind:ty),* $(,)?) => { $(impl EventEmitter<$kind> for $who {})* };
}

tells!(
    News: Anew,
    Answer<ActivityEntry>,
    Answer<AlarmChange>,
    Answer<Alert>,
    Answer<DiskScanStatus>,
    Answer<PopoverSurfaceValues>,
    Answer<PowerView>,
    Answer<Vec<Volume>>,
    Answer<WakesView>,
    Answer<WolView>,
    Answer<paddock_jobs::JobSnapshot>,
    Away,
    LiveUpdate,
    TriesAgain,
);

// These come from Dyno itself. `DynoSurface`: its arrangement was edited, so whoever shows it reads it again.
tells!(Link: DynoSurface, Navigate, TrayAvailability);

struct ThisLink(Entity<Link>);

impl Global for ThisLink {}

/// What only the program itself works with. Pages don't get it: they would get values without their state.
pub(crate) struct Behind {
    pub started: Rc<Started>,
    pub commands: Arc<Commands>,
}

/// Shows what comes over `bridge` from now on.
pub(crate) fn start(bridge: Arc<Bridge>, mut called: UnboundedReceiver<()>, started: Started, desk: Arc<dyn Desk>, cx: &mut App) -> Behind {
    let commands = Arc::new(Commands::new(started.link.clone(), started.shell.clone(), desk));
    let started = Rc::new(started);
    bridge.comes_from(started.link.clone());
    let behind = Behind {
        started: started.clone(),
        commands: commands.clone(),
    };
    let link = cx.new(|cx| Link {
        pulse: Pulse::new(cx.background_executor().now(), started.shell.sampling_interval()),
        bridge,
        started,
        commands,
        known: None,
        news: cx.new(|_| News(())),
        waits: job::Waits::default(),
        looks: false,
        watchers: 0,
    });
    cx.set_global(ThisLink(link.clone()));
    let link = link.downgrade();
    cx.spawn(async move |cx| {
        while called.next().await.is_some() {
            let heard = link.update(cx, |link, cx| {
                let waiting = link.bridge.take();
                link.hears(waiting, cx);
            });
            if heard.is_err() {
                return;
            }
        }
    })
    .detach();
    behind
}

/// The one link of this program.
pub fn link(cx: &App) -> &Entity<Link> {
    &cx.global::<ThisLink>().0
}

impl Link {
    /// Where the main window was told to go before it was there.
    pub fn take_navigation(&self) -> Option<Navigate> {
        self.started.shell.take_navigation()
    }

    /// What this program started.
    #[cfg(test)]
    pub(crate) fn started(&self) -> &Started {
        &self.started
    }

    /// What the windows may ask.
    #[cfg(test)]
    pub(crate) fn commands(&self) -> &Arc<Commands> {
        &self.commands
    }

    /// Some news was lost.
    #[cfg(test)]
    pub(crate) fn misses(&mut self, cx: &mut Context<Self>) {
        self.lost(Missed::default(), cx);
    }

    /// The windows, as the shell sees them.
    #[cfg(test)]
    pub(crate) fn front(&self) -> Arc<dyn Front> {
        self.bridge.clone()
    }

    fn hears(&mut self, waiting: Waiting, cx: &mut Context<Self>) {
        for (push, from) in waiting.newest.into_iter().chain(waiting.in_order) {
            self.hear(push, from, cx);
        }
        if waiting.missed != Missed::default() {
            self.lost(waiting.missed, cx);
        }
        for notice in waiting.notices {
            notices::post(notice, cx);
        }
    }

    fn lost(&mut self, missed: Missed, cx: &mut Context<Self>) {
        log::warn!("the window was too busy for all news, so everything is asked for again: {missed:?}");
        self.news.update(cx, |_, cx| cx.emit(Anew { another: false }));
    }

    fn hear(&mut self, push: Push, from: Option<AgentRun>, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        macro_rules! tell {
            ($news:expr) => {{
                let news = Answer::new(Ok($news), from);
                self.news.update(cx, |_, cx| cx.emit(news));
            }};
        }
        match push {
            Push::Live(update) => {
                let each = Duration::from_millis(update.overhead.sampling_interval_ms.into());
                // An agent that doesn't say it leaves the one of the settings.
                let each = if each.is_zero() {
                    self.started.shell.sampling_interval()
                } else {
                    each
                };
                if self.pulse.came(update.system.at, now, each) {
                    self.news.update(cx, |_, cx| cx.emit(*update));
                }
            }
            Push::Agent(status) => self.stands(status, cx),
            Push::Alert(x) => tell!(*x),
            Push::Activity(x) => tell!(*x),
            Push::Alarm(x) => tell!(*x),
            Push::DiskScan(x) => tell!(*x),
            Push::DiskVolumes(x) => tell!(x),
            Push::Job(x) => tell!(*x),
            Push::PopoverValues(x) => tell!(*x),
            Push::Power(x) => tell!(*x),
            Push::Wol(x) => tell!(*x),
            Push::Wakes(x) => tell!(*x),
            Push::WidgetLayout(x) => cx.emit(x),
            Push::Navigate(x) => cx.emit(x),
            Push::Tray(x) => cx.emit(x),
        }
    }

    fn stands(&mut self, status: AgentStatus, cx: &mut Context<Self>) {
        let runs = status.state == AgentState::Running;
        let away = self.pulse.stands(status, cx.background_executor().now()).map(away);
        // Whoever shows how it stands is drawn again.
        cx.notify();
        if let Some(away) = away {
            self.news.update(cx, |_, cx| cx.emit(away));
        }
        // Of a short break only the end may be heard here, so the connection says whether there was one.
        let now = self.started.link.connection();
        if !runs || now == self.known {
            return;
        }
        let another = matches!((&self.known, &now), (Some(before), Some(now)) if before.agent != now.agent);
        self.known = now;
        self.news.update(cx, |_, cx| cx.emit(Anew { another }));
    }

    fn watch(&mut self, detail: LiveDetail, cx: &mut Context<Self>) -> Watched {
        if self.bridge.watching.fetch_add(1, Ordering::Relaxed) == 0 {
            let now = cx.background_executor().now();
            self.pulse.begins(now, self.started.shell.sampling_interval());
        }
        self.watchers += 1;
        let label = format!("page-{}", self.watchers);
        self.started.link.wish(&label, Some(detail));
        self.look(cx);
        Watched {
            label,
            bridge: self.bridge.clone(),
            link: self.started.link.clone(),
        }
    }

    /// Looks each second, until nobody watches any more.
    fn look(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.looks, true) {
            return;
        }
        cx.spawn(async move |link, cx| loop {
            cx.background_executor().timer(LOOKS).await;
            let goes_on = link.update(cx, |link, cx| {
                link.looks = link.bridge.window_open();
                let now = cx.background_executor().now();
                if link.looks {
                    if let Some(away) = link.pulse.looks(now).map(away) {
                        link.news.update(cx, |_, cx| cx.emit(away));
                    }
                }
                link.looks
            });
            // The program ends when the link is gone.
            if !goes_on.unwrap_or(false) {
                return;
            }
        })
        .detach();
    }
}

/// How the agent stands now.
pub fn standing(cx: &App) -> Standing {
    let link = link(cx).read(cx);
    Standing {
        // Between two connections it is still the one before.
        agent: link.started.link.connection().or_else(|| link.known.clone()).map(|c| c.agent),
        away: link.pulse.away().map(Into::into),
    }
}

/// Hears one kind of news of the agent, such as the state of a disk scan. When some was lost, or another agent came, the page is not told
/// here: everything is asked for again.
pub fn news<T: Clone + 'static, V: 'static>(
    cx: &mut Context<V>,
    hears: impl Fn(&mut V, Answer<T>, &mut Context<V>) + 'static,
) -> Subscription
where
    News: EventEmitter<Answer<T>>,
{
    let news = link(cx).read(cx).news.clone();
    cx.subscribe(&news, move |page, _, answer: &Answer<T>, cx| hears(page, answer.clone(), cx))
}

fn away(why: &str) -> Away {
    log::warn!("the pages show older readings: {why}");
    Away(why.to_string().into())
}

/// As long as it lives, the agent sends readings in the detail that was asked for.
#[must_use = "the agent stops when it is dropped"]
pub struct Watched {
    label: String,
    bridge: Arc<Bridge>,
    link: Arc<AgentLink>,
}

impl Drop for Watched {
    fn drop(&mut self) {
        self.bridge.watching.fetch_sub(1, Ordering::Relaxed);
        self.link.wish(&self.label, None);
    }
}

/// The agent sends readings, and the one of this page isn't among them.
const MISSING: &str = "The Dyno agent sends readings, but this one is missing from them.";

/// How often a value of this detail is meant to come. The processes are read less often than the rest.
fn comes_each(detail: LiveDetail, overhead: &Overhead) -> Duration {
    let each = match detail {
        LiveDetail::Processes => overhead.sampling_interval_ms.max(overhead.process_interval_ms),
        LiveDetail::Summary | LiveDetail::Tray => overhead.sampling_interval_ms,
    };
    Duration::from_millis(each.into()).max(LOOKS)
}

type Place<V, T> = fn(&mut V) -> &mut Live<T>;

impl<T: 'static> Live<T> {
    /// A value that comes by itself with the readings, for as long as its page is there.
    ///
    /// `place` is where the page keeps it, and `read` takes it out of the readings (`None`: they don't have it this time;
    /// when that goes on, the page says so). `then` is called after each new value, for a page that hands it on.
    pub fn new<V: 'static>(
        detail: LiveDetail,
        cx: &mut Context<V>,
        place: Place<V, T>,
        read: impl Fn(&LiveUpdate) -> Option<T> + 'static,
        then: impl Fn(&mut V, &mut Context<V>) + 'static,
    ) -> Live<T> {
        let link = link(cx).clone();
        let watched = link.update(cx, |link, cx| link.watch(detail, cx));
        let mut live = Live::default();
        match link.read(cx).pulse.trouble() {
            Some(why) => live.troubled(Trouble::Away(why.to_string().into())),
            None => live.asks(),
        }
        let news = link.read(cx).news.clone();
        let came = cx.subscribe(&news, move |page, _, update: &LiveUpdate, cx| {
            let now = cx.background_executor().now();
            let live = place(page);
            let since = *live.since.get_or_insert(now);
            if let Some(value) = read(update) {
                live.since = Some(now);
                // Only the agent of the newest connection sends readings.
                live.came(Answer::new(Ok(value), standing(cx).agent));
                then(page, cx);
                cx.notify();
            } else if freshness_of(now.saturating_duration_since(since), comes_each(detail, &update.overhead)) == Freshness::Stale {
                live.troubled(Trouble::Away(MISSING.into()));
                cx.notify();
            }
        });
        let away = cx.subscribe(&news, move |page, _, Away(why): &Away, cx| {
            let live = place(page);
            live.troubled(Trouble::Away(why.clone()));
            live.since = None;
            cx.notify();
        });
        let again = cx.subscribe(&news, move |page, _, _: &TriesAgain, cx| {
            let live = place(page);
            live.asks();
            live.since = None;
            cx.notify();
        });
        live._watched = Some(watched);
        live._hears = vec![came, away, again, cx.observe(&link, |_, _, cx| cx.notify())];
        live
    }

    /// A value that is asked for: now, when another agent came or news was lost, and whenever the page wants ([`Live::again`]).
    ///
    /// `place` is where the page keeps it, `request` makes the question of what the page shows then, `read` takes the answer apart, and
    /// `then` is called after each answer, for a page that hands it on.
    pub fn asked<V: 'static>(
        cx: &mut Context<V>,
        place: Place<V, T>,
        request: impl Fn(&V) -> Request + 'static,
        read: fn(Reply) -> Option<T>,
        then: impl Fn(&mut V, &mut Context<V>) + 'static,
    ) -> Live<T>
    where
        T: Send,
    {
        let page = cx.weak_entity();
        let (request, then) = (Rc::new(request), Rc::new(then));
        let asks: live::AsksAgain = Rc::new(move |loud, cx| {
            let (page, request, then) = (page.clone(), request.clone(), then.clone());
            // The page may be asking from within itself, or not be there yet.
            cx.defer(move |cx| {
                // conformance: dropped-error — a page that was left has no question
                let _ = page.update(cx, |page, cx| puts(page, place, request(page), loud, read, then, cx));
            });
        });
        asks(true, cx);
        let link = link(cx).clone();
        let news = link.read(cx).news.clone();
        let again = asks.clone();
        let mut live = Live::default();
        live.asks_again = Some(asks);
        live._hears = vec![
            cx.subscribe(&news, move |_, _, _: &Anew, cx| again(false, cx)),
            cx.observe(&link, |_, _, cx| cx.notify()),
        ];
        live
    }
}

/// Puts the question of a [`Live::asked`], and its answer in its place.
fn puts<V: 'static, T: Send + 'static>(
    page: &mut V,
    place: Place<V, T>,
    request: Request,
    loud: bool,
    read: fn(Reply) -> Option<T>,
    then: Rc<impl Fn(&mut V, &mut Context<V>) + 'static>,
    cx: &mut Context<V>,
) {
    let live = place(page);
    if loud {
        live.asks();
        cx.notify();
    }
    live.open = true;
    live.question += 1;
    let question = live.question;
    let answer = answer_to(request, None, read, cx);
    cx.spawn(async move |page, cx| {
        let answer = answer.await;
        // conformance: dropped-error — a page that was left needs no answer
        let _ = page.update(cx, |page, cx| {
            let live = place(page);
            // Else the page shows something else meanwhile, and asked for that.
            if live.question == question {
                live.open = false;
                live.came(answer);
                then(page, cx);
                cx.notify();
            }
        });
    })
    .detach();
}

/// Asks for a model that decides itself what it needs. It is made with what the page asks when everything has to be asked again, so no
/// page can forget that.
pub struct Asker {
    _hears: [Subscription; 2],
}

impl Asker {
    /// `anew` asks for everything that the page shows: another agent came, or news was lost. The first time the page asks by itself.
    pub fn new<V: 'static>(cx: &mut Context<V>, anew: impl Fn(&mut V, &mut Context<V>) + 'static) -> Self {
        let link = link(cx).clone();
        let news = link.read(cx).news.clone();
        Self {
            _hears: [
                cx.subscribe(&news, move |page, _, _: &Anew, cx| anew(page, cx)),
                cx.observe(&link, |_, _, cx| cx.notify()),
            ],
        }
    }

    /// Asks the agent. `read` takes the answer apart; an answer of another kind is an error.
    pub fn ask<T: Send + 'static>(&self, request: Request, read: fn(Reply) -> Option<T>, cx: &App) -> Task<Answer<T>> {
        answer_to(request, None, read, cx)
    }

    /// Asks for a part of something with a number. Another agent than the one that gave the number isn't asked.
    pub fn ask_about<I, T: Send + 'static>(
        &self,
        of: Of<I>,
        request: impl FnOnce(I) -> Request,
        read: fn(Reply) -> Option<T>,
        cx: &App,
    ) -> Task<Answer<T>> {
        let (agent, id) = of.apart();
        answer_to(request(id), Some(agent), read, cx)
    }
}

/// Does something for the person that only the agent can: start, cancel, open, save. For a value that a page shows there are
/// [`Live::asked`] and [`Asker`].
pub fn act<T: Send + 'static>(request: Request, read: fn(Reply) -> Option<T>, cx: &App) -> Task<Outcome<T>> {
    let done = answer_to(request, None, read, cx);
    cx.foreground_executor().spawn(async move { Outcome(done.await) })
}

/// The same with something that has a number. Another agent than the one that gave the number isn't asked.
pub fn act_on<I, T: Send + 'static>(
    of: Of<I>,
    request: impl FnOnce(I) -> Request,
    read: fn(Reply) -> Option<T>,
    cx: &App,
) -> Task<Outcome<T>> {
    let (agent, id) = of.apart();
    let done = answer_to(request(id), Some(agent), read, cx);
    cx.foreground_executor().spawn(async move { Outcome(done.await) })
}

/// The answer to [`act`] when there is nothing to say but that it is done.
pub fn done(reply: Reply) -> Option<()> {
    matches!(reply, Reply::Ok).then_some(())
}

/// Does something with the program's commands that waits for the person or for the agent, such as choosing a folder.
pub fn command<T: Send + 'static>(cx: &App, work: impl FnOnce(&Commands) -> Result<T, CommandError> + Send + 'static) -> Task<Outcome<T>> {
    let done = from_the_agent(work, cx);
    cx.foreground_executor().spawn(async move { Outcome(done.await) })
}

fn answer_to<T: Send + 'static>(request: Request, only: Option<AgentRun>, read: fn(Reply) -> Option<T>, cx: &App) -> Task<Answer<T>> {
    let work = move |commands: &Commands| {
        let answer = commands.ask_only(request, only.as_ref())?;
        read(answer)
            .ok_or_else(|| CommandError::internal("The agent gave an answer of another kind. Restart Dyno, and if it stays, reinstall it."))
    };
    from_the_agent(work, cx)
}

/// Does `work` beside, and notes which agent it was that answered.
fn from_the_agent<T: Send + 'static>(
    work: impl FnOnce(&Commands) -> Result<T, CommandError> + Send + 'static,
    cx: &App,
) -> Task<Answer<T>> {
    let this = link(cx).read(cx);
    let (commands, agent) = (this.commands.clone(), this.started.link.clone());
    let done = beside(cx, move || {
        let before = agent.connection();
        let said = work(&commands);
        Ok((said, one_agent(before, agent.connection())))
    });
    cx.foreground_executor().spawn(async move {
        match done.await {
            Ok((said, from)) => Answer::new(said, from),
            Err(e) => Answer::new(Err(e), None),
        }
    })
}

/// The agent that was there the whole time. `None`: it is not known which one answered.
fn one_agent(before: Option<Connection>, after: Option<Connection>) -> Option<AgentRun> {
    let after = after?;
    let same = match before {
        Some(before) => before.agent == after.agent,
        // The question waited for the first connection.
        None => after.number == 1,
    };
    same.then_some(after.agent)
}

/// Makes a new connection to the agent.
pub fn again(cx: &mut App) {
    link(cx).clone().update(cx, |link, cx| {
        link.pulse.tries_again(cx.background_executor().now());
        link.news.update(cx, |_, cx| cx.emit(TriesAgain));
        link.started.link.reconnect();
    });
}

/// "Try again" for the part of the readings that the administrator helper gives. The connection stays.
pub fn ask_helper_again(cx: &App) {
    link(cx).read(cx).started.link.try_again();
}

/// Does `work` on a thread of its own: it may wait for the agent or for the person, and holds nobody else up.
pub fn beside<T: Send + 'static>(
    cx: &App,
    work: impl FnOnce() -> Result<T, CommandError> + Send + 'static,
) -> Task<Result<T, CommandError>> {
    let (tell, told) = oneshot::channel();
    let runs = background::run("dyno-ask", move || {
        // Nobody listens when the page was closed meanwhile.
        let _ = tell.send(work());
    });
    cx.foreground_executor().spawn(async move {
        told.await.unwrap_or_else(|_| {
            Err(CommandError::internal(if runs {
                "Dyno stopped before the answer came."
            } else {
                "The computer has no room for one more task. Close something and try again."
            }))
        })
    })
}

/// An answer of the agent that is there now, in the words of a test.
#[cfg(test)]
pub(crate) fn said<T>(said: Result<T, CommandError>, cx: &App) -> Answer<T> {
    Answer::new(said, standing(cx).agent)
}

#[cfg(test)]
mod tests;
