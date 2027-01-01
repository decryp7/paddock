//! What the windows know of the agent, and the only way to it.
//!
//! A page says how a value is asked for (a [`Question`] in an [`Asked`], or an [`Asker`] for a model of its own), hears news of one kind ([`news`]), and
//! does something ([`act`]). It keeps what comes in a [`Live`]. That another agent came or that news was lost is heard only in here: then
//! everything is asked for again. Nothing here waits on the window's thread.

pub(crate) mod asked;
mod bridge;
pub mod job;
mod live;
#[cfg(test)]
pub(crate) mod words_of_now;

pub use asked::{Asked, Came, From, How, Question};
pub(crate) use bridge::Bridge;
use bridge::Missed;
#[cfg(test)]
pub(crate) use live::made;
pub use live::{all, reason, All, Answer, Counts, Earlier, Live, Of, Outcome, Shows, Standing, Taken};

use crate::agent_start::Started;
use crate::background;
use crate::commands::Commands;
use crate::dto::{AgentState, AgentStatus, CommandError};
use crate::front::{Desk, Push};
use crate::link::{AgentLink, AgentRun, Connection};
use bridge::{Message, Waiting};
use dyno_core::activity::ActivityEntry;
use dyno_core::alarms::AlarmChange;
use dyno_core::alerts::Alert;
use dyno_core::disk::scan::DiskScanStatus;
use dyno_core::disk::volume::{freshness_of, Freshness, Volume};
use dyno_core::power::schedule::WakesView;
use dyno_core::power::PowerView;
use dyno_core::process::ListOrReason;
use dyno_core::protocol::{LiveDetail, LiveUpdate, Overhead, Reply, Request};
use dyno_core::read_at::Wants;
use dyno_core::settings::Settings;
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
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

/// How often it is looked whether news still comes: for the icons and the popup always, for the pages while somebody watches.
const LOOKS: Duration = Duration::from_secs(1);
/// How often the windows are drawn again without news: "in 3 hours" and "Open now, until 14:00" change by themselves.
const CLOCK: Duration = Duration::from_secs(30);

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
    /// The trouble that the pages were told last.
    told: Option<String>,
    /// The connection that was there when everything was asked for the last time.
    known: Option<Connection>,
    /// What the agent sends by itself. Nobody outside of this module can get it.
    news: Entity<News>,
    /// Who waits for which job.
    waits: job::Waits,
    watchers: u64,
    /// The jobs that a test keeps from the agent.
    #[cfg(test)]
    caught: Option<Vec<dyno_core::jobs::JobSpec>>,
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
    Answer<Settings>,
    Answer<ListOrReason<Volume>>,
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
        told: None,
        bridge,
        started,
        commands,
        known: None,
        news: cx.new(|_| News(())),
        waits: job::Waits::default(),
        watchers: 0,
        #[cfg(test)]
        caught: None,
    });
    cx.set_global(ThisLink(link.clone()));
    let link = link.downgrade();
    let looks = link.clone();
    cx.spawn(async move |cx| loop {
        cx.background_executor().timer(LOOKS).await;
        let looked = looks.update(cx, |link, cx| {
            link.started.shell.looks();
            link.tells_trouble(cx);
        });
        // The program ends when the link is gone.
        if looked.is_err() {
            return;
        }
    })
    .detach();
    cx.spawn(async move |cx| {
        while called.next().await.is_some() {
            // Taken before the gate: what comes while this stands there isn't let in with it.
            let Ok(waiting) = link.update(cx, |link, _| link.bridge.take()) else {
                return;
            };
            #[cfg(test)]
            if let Some(coming) = cx.update(|cx| gpui::test_support::news::comes(cx)) {
                coming.passes().await;
            }
            let heard = link.update(cx, |link, cx| link.hears(waiting, cx));
            if heard.is_err() {
                return;
            }
        }
    })
    .detach();
    cx.spawn(async move |cx| loop {
        cx.background_executor().timer(CLOCK).await;
        cx.update(|cx| {
            if !cx.windows().is_empty() {
                cx.refresh_windows();
            }
        });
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

    /// From now on this desktop opens addresses and asks for files.
    #[cfg(test)]
    pub(crate) fn has_desk(&mut self, desk: Arc<dyn Desk>) {
        self.commands = Arc::new(Commands::new(self.started.link.clone(), self.started.shell.clone(), desk));
    }

    /// The jobs that were asked for since the last call. From the first one on none goes to the agent, so a test can press what would
    /// change this computer or fetch something.
    #[cfg(test)]
    pub(crate) fn catches_jobs(&mut self) -> Vec<dyno_core::jobs::JobSpec> {
        self.caught.replace(Vec::new()).unwrap_or_default()
    }

    /// Some news was lost.
    #[cfg(test)]
    pub(crate) fn misses(&mut self, cx: &mut Context<Self>) {
        self.lost(Missed::default(), cx);
    }

    /// The windows, as the shell sees them.
    #[cfg(test)]
    pub(crate) fn front(&self) -> Arc<dyn crate::front::Front> {
        self.bridge.clone()
    }

    /// Whether the windows have heard that the agent answers.
    #[cfg(test)]
    pub(crate) fn knows_the_agent(&self) -> bool {
        self.known.is_some()
    }

    fn hears(&mut self, waiting: Waiting, cx: &mut Context<Self>) {
        for (push, from) in waiting.newest.into_iter().chain(waiting.in_order) {
            self.hear(push, from, cx);
        }
        self.tells_trouble(cx);
        if waiting.missed != Missed::default() {
            self.lost(waiting.missed, cx);
        }
        for message in waiting.messages {
            match message {
                Message::Says(notice) => notices::post(*notice, cx),
                Message::Over(cause) => notices::resolve(&cause, cx),
            }
        }
    }

    /// The pages hear why nothing current comes, once.
    fn tells_trouble(&mut self, cx: &mut Context<Self>) {
        let now = self.started.shell.trouble();
        if now == self.told {
            return;
        }
        self.told.clone_from(&now);
        if let Some(why) = now {
            self.news.update(cx, |_, cx| cx.emit(away(&why)));
        }
    }

    fn lost(&mut self, missed: Missed, cx: &mut Context<Self>) {
        log::warn!("the window was too busy for all news, so everything is asked for again: {missed:?}");
        self.news.update(cx, |_, cx| cx.emit(Anew { another: false }));
    }

    fn hear(&mut self, push: Push, from: Option<AgentRun>, cx: &mut Context<Self>) {
        macro_rules! tell {
            ($news:expr) => {{
                let news = Answer::new(Ok($news), from);
                self.news.update(cx, |_, cx| cx.emit(news));
            }};
        }
        match push {
            Push::Live(update) => {
                // It may have waited here until it was too old.
                if self.started.shell.trouble().is_none() {
                    self.told = None;
                    self.news.update(cx, |_, cx| cx.emit(*update));
                }
            }
            Push::Agent(status) => self.stands(&status, cx),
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
            Push::Settings(x) => tell!(*x),
            Push::Tray(x) => cx.emit(x),
        }
    }

    fn stands(&mut self, status: &AgentStatus, cx: &mut Context<Self>) {
        let runs = status.state == AgentState::Running;
        // Whoever shows how it stands is drawn again.
        cx.notify();
        self.tells_trouble(cx);
        // Of a short break only the end may be heard here, so the connection says whether there was one.
        let now = self.started.link.connection();
        if !runs || now == self.known {
            return;
        }
        let another = matches!((&self.known, &now), (Some(before), Some(now)) if before.agent != now.agent);
        self.known = now;
        self.news.update(cx, |_, cx| cx.emit(Anew { another }));
    }

    fn watch(&mut self, detail: LiveDetail) -> Watched {
        self.bridge.watching.fetch_add(1, Ordering::Relaxed);
        self.watchers += 1;
        let label = format!("page-{}", self.watchers);
        self.started.link.wish(&label, Some(detail));
        Watched {
            label,
            bridge: self.bridge.clone(),
            link: self.started.link.clone(),
        }
    }
}

/// How the agent stands now.
pub fn standing(cx: &App) -> Standing {
    let link = link(cx).read(cx);
    Standing {
        // Between two connections it is still the one before.
        agent: link.started.link.connection().or_else(|| link.known.clone()).map(|c| c.agent),
        away: link.started.shell.away_because().map(Into::into),
        now: jiff::Timestamp::now(),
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
    /// `place` is where the page keeps it, and `read` takes it out of the readings: an `Option`, or a measurement that the computer may not
    /// have, as the agent gives it ([`Taken`]). `then` is called after each new value, for a page that hands it on.
    pub fn new<V: 'static, R: Into<Taken<T>>>(
        detail: LiveDetail,
        cx: &mut Context<V>,
        place: Place<V, T>,
        read: impl Fn(&LiveUpdate) -> R + 'static,
        then: impl Fn(&mut V, &mut Context<V>) + 'static,
    ) -> Live<T> {
        let link = link(cx).clone();
        let watched = link.update(cx, |link, _| link.watch(detail));
        // That none comes any more is heard below.
        let mut live = Live::told();
        match link.read(cx).started.shell.trouble() {
            Some(why) => live.troubled(Trouble::Away(why.into())),
            None => live.asks(),
        }
        let news = link.read(cx).news.clone();
        let came = cx.subscribe(&news, move |page, _, update: &LiveUpdate, cx| {
            let now = cx.background_executor().now();
            let live = place(page);
            let since = *live.since.get_or_insert(now);
            match read(update).into() {
                // Only the agent of the newest connection sends readings.
                Taken::Is(value) => live.came(Answer::new(Ok(value), standing(cx).agent)),
                // The next reading comes by itself, so nothing is there to try again.
                Taken::None(why) | Taken::Never(why) => live.is_none(Trouble::Never(why.into())),
                Taken::Missing => {
                    if freshness_of(now.saturating_duration_since(since), comes_each(detail, &update.overhead)) == Freshness::Stale {
                        live.troubled(Trouble::Away(MISSING.into()));
                        cx.notify();
                    }
                    return;
                }
            }
            live.since = Some(now);
            then(page, cx);
            cx.notify();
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
    #[track_caller]
    pub fn ask<T: Send + 'static>(&self, request: Request, read: fn(Reply) -> Option<T>, cx: &App) -> Task<Answer<T>> {
        self.ask_as(request, Wants::WhatIsKept, read, cx)
    }

    /// The same, with what the asker wants.
    #[track_caller]
    fn ask_as<T: Send + 'static>(&self, request: Request, wants: Wants, read: fn(Reply) -> Option<T>, cx: &App) -> Task<Answer<T>> {
        answer_to(request, wants, None, read, cx)
    }

    /// Asks for a part of something with a number. Another agent than the one that gave the number isn't asked.
    #[track_caller]
    pub fn ask_about<I, T: Send + 'static>(
        &self,
        of: Of<I>,
        request: impl FnOnce(I) -> Request,
        read: fn(Reply) -> Option<T>,
        cx: &App,
    ) -> Task<Answer<T>> {
        let (agent, id) = of.apart();
        answer_to(request(id), Wants::WhatIsKept, Some(agent), read, cx)
    }
}

/// Does something for the person that only the agent can: start, cancel, open, save. For a value that a page shows there are
/// [`Asked`] and [`Asker`].
#[track_caller]
pub fn act<T: Send + 'static>(request: Request, read: fn(Reply) -> Option<T>, cx: &App) -> Task<Outcome<T>> {
    let done = answer_to(request, Wants::WhatIsKept, None, read, cx);
    cx.foreground_executor().spawn(async move { Outcome(done.await) })
}

/// The same with something that has a number. Another agent than the one that gave the number isn't asked.
#[track_caller]
pub fn act_on<I, T: Send + 'static>(
    of: Of<I>,
    request: impl FnOnce(I) -> Request,
    read: fn(Reply) -> Option<T>,
    cx: &App,
) -> Task<Outcome<T>> {
    let (agent, id) = of.apart();
    let done = answer_to(request(id), Wants::WhatIsKept, Some(agent), read, cx);
    cx.foreground_executor().spawn(async move { Outcome(done.await) })
}

/// The answer to [`act`] when there is nothing to say but that it is done.
pub fn done(reply: Reply) -> Option<()> {
    matches!(reply, Reply::Ok).then_some(())
}

/// Does something with the program's commands that waits for the person or for the agent, such as choosing a folder.
#[track_caller]
pub fn command<T: Send + 'static>(cx: &App, work: impl FnOnce(&Commands) -> Result<T, CommandError> + Send + 'static) -> Task<Outcome<T>> {
    let done = from_the_agent(work, cx);
    cx.foreground_executor().spawn(async move { Outcome(done.await) })
}

#[track_caller]
fn answer_to<T: Send + 'static>(
    request: Request,
    wants: Wants,
    only: Option<AgentRun>,
    read: fn(Reply) -> Option<T>,
    cx: &App,
) -> Task<Answer<T>> {
    let work = move |commands: &Commands| {
        let answer = commands.ask_as(request, wants, only.as_ref())?;
        read(answer)
            .ok_or_else(|| CommandError::internal("The agent gave an answer of another kind. Restart Dyno, and if it stays, reinstall it."))
    };
    from_the_agent(work, cx)
}

/// Does `work` beside, and notes which agent it was that answered.
#[track_caller]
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
        crate::actions::ActionPorts::reconnect(&*link.commands);
        link.told = None;
        link.news.update(cx, |_, cx| cx.emit(TriesAgain));
    });
}

/// "Try again" for the part of the readings that the administrator helper gives. The connection stays.
pub fn ask_helper_again(cx: &App) {
    link(cx).read(cx).started.link.try_again();
}

/// Does `work` on a thread of its own: it may wait for the agent or for the person, and holds nobody else up.
#[track_caller]
pub fn beside<T: Send + 'static>(
    cx: &App,
    work: impl FnOnce() -> Result<T, CommandError> + Send + 'static,
) -> Task<Result<T, CommandError>> {
    let (tell, told) = oneshot::channel();
    #[cfg(test)]
    let coming = gpui::test_support::news::comes(cx);
    #[cfg(test)]
    let person = coming.as_ref().map(gpui::test_support::news::Coming::person);
    #[cfg(test)]
    let under_way = background::in_test::UnderWay::begins();
    let runs = background::run("dyno-ask", move || {
        #[cfg(test)]
        gpui::test_support::news::works_for(person);
        // Nobody listens when the page was closed meanwhile.
        let _ = tell.send(work());
        #[cfg(test)]
        drop(under_way);
    });
    cx.foreground_executor().spawn(async move {
        let told = told.await;
        #[cfg(test)]
        if let Some(coming) = coming {
            coming.passes().await;
        }
        told.unwrap_or_else(|_| {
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
pub(crate) mod tests;
