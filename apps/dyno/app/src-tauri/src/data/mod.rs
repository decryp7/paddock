//! What the windows know of the agent. [`Link`] tells each kind of news to whoever subscribed to it, [`ask`] puts a question, and a page
//! keeps a value that comes by itself in a [`Live`]. Nothing here waits on the window's thread.

mod bridge;
pub mod job;
mod pulse;

pub(crate) use bridge::Bridge;
pub use bridge::{Missed, Toast};

use crate::agent_start::Started;
use crate::background;
use crate::commands::Commands;
use crate::dto::{AgentStatus, CommandError};
use crate::front::{Desk, Front, Push};
use crate::link::AgentLink;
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
use gpui::{AnyElement, App, AppContext, Context, Entity, EventEmitter, Global, IntoElement, SharedString, Subscription, Task};
use paddock_desktop::notices;
use paddock_desktop::state::{Reading, Trouble};
use pulse::Pulse;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How often it is looked whether news still comes, while somebody watches.
const LOOKS: Duration = Duration::from_secs(1);

/// Nothing current comes from the agent, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Away(pub SharedString);

/// The person asked for a new connection. What a page shows stays until something comes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TriesAgain;

/// The agent, as the windows see it. Subscribe to a kind of news with `cx.subscribe`.
pub struct Link {
    bridge: Arc<Bridge>,
    started: Started,
    commands: Arc<Commands>,
    pulse: Pulse,
    /// Somebody looks each second.
    looks: bool,
    watchers: u64,
}

macro_rules! tells {
    ($($kind:ty),* $(,)?) => { $(impl EventEmitter<$kind> for Link {})* };
}

tells!(
    ActivityEntry,
    AgentStatus,
    AlarmChange,
    Alert,
    Away,
    DiskScanStatus,
    DynoSurface,
    LiveUpdate,
    Missed,
    Navigate,
    PopoverSurfaceValues,
    PowerView,
    TrayAvailability,
    TriesAgain,
    Vec<Volume>,
    WakesView,
    WolView,
    paddock_jobs::JobSnapshot,
);

struct ThisLink(Entity<Link>);

impl Global for ThisLink {}

/// Shows what comes over `bridge` from now on.
pub(crate) fn start(bridge: Arc<Bridge>, mut called: UnboundedReceiver<()>, started: Started, desk: Arc<dyn Desk>, cx: &mut App) {
    let commands = Commands::new(started.link.clone(), started.shell.clone(), desk);
    let link = cx.new(|cx| Link {
        pulse: Pulse::new(cx.background_executor().now(), started.shell.sampling_interval()),
        bridge,
        started,
        commands: Arc::new(commands),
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
}

/// The one link of this program.
pub fn link(cx: &App) -> &Entity<Link> {
    &cx.global::<ThisLink>().0
}

impl Link {
    /// What this program started.
    pub fn started(&self) -> &Started {
        &self.started
    }

    /// What the windows may ask. Its functions wait for the agent, so call them on a thread of their own.
    pub fn commands(&self) -> &Arc<Commands> {
        &self.commands
    }

    /// The windows, as the shell sees them.
    #[cfg(test)]
    pub(crate) fn front(&self) -> Arc<dyn Front> {
        self.bridge.clone()
    }

    fn hears(&mut self, waiting: Waiting, cx: &mut Context<Self>) {
        for push in waiting.newest.into_iter().chain(waiting.in_order) {
            self.hear(push, cx);
        }
        if waiting.missed != Missed::default() {
            log::warn!("the window was too busy for all news: {:?}", waiting.missed);
            cx.emit(waiting.missed);
        }
        for notice in waiting.notices {
            notices::post(notice, cx);
        }
    }

    fn hear(&mut self, push: Push, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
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
                    cx.emit(*update);
                }
            }
            Push::Agent(status) => {
                let away = self.pulse.stands(status.clone(), now).map(away);
                cx.emit(status);
                if let Some(away) = away {
                    cx.emit(away);
                }
            }
            Push::Alert(x) => cx.emit(*x),
            Push::Activity(x) => cx.emit(*x),
            Push::Alarm(x) => cx.emit(*x),
            Push::DiskScan(x) => cx.emit(*x),
            Push::DiskVolumes(x) => cx.emit(x),
            Push::Job(x) => cx.emit(*x),
            Push::PopoverValues(x) => cx.emit(*x),
            Push::WidgetLayout(x) => cx.emit(x),
            Push::Navigate(x) => cx.emit(x),
            Push::Power(x) => cx.emit(*x),
            Push::Wol(x) => cx.emit(*x),
            Push::Wakes(x) => cx.emit(*x),
            Push::Tray(x) => cx.emit(x),
        }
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
                        cx.emit(away);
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

/// A value that comes by itself with the readings, for as long as its page is there.
pub struct Live<T> {
    reading: Reading<T>,
    /// Since when it is waited for while readings come. `None`: the next reading begins the wait.
    since: Option<Instant>,
    _watched: Watched,
    _hears: [Subscription; 3],
}

impl<T: 'static> Live<T> {
    /// `place` is where the page keeps it, and `read` takes it out of the readings (`None`: they don't have it this time;
    /// when that goes on, the page says so).
    pub fn new<V: 'static>(
        detail: LiveDetail,
        cx: &mut Context<V>,
        place: fn(&mut V) -> &mut Live<T>,
        read: impl Fn(&LiveUpdate) -> Option<T> + 'static,
    ) -> Live<T> {
        let link = link(cx).clone();
        let watched = link.update(cx, |link, cx| link.watch(detail, cx));
        let mut reading = Reading::default();
        match link.read(cx).pulse.trouble() {
            Some(why) => reading.troubled(Trouble::Away(why.to_string().into())),
            None => reading.asks(),
        }
        let came = cx.subscribe(&link, move |page, _, update: &LiveUpdate, cx| {
            let now = cx.background_executor().now();
            let live = place(page);
            let since = *live.since.get_or_insert(now);
            if let Some(value) = read(update) {
                live.reading.came(value, jiff::Zoned::now().datetime());
                live.since = Some(now);
                cx.notify();
            } else if freshness_of(now.saturating_duration_since(since), comes_each(detail, &update.overhead)) == Freshness::Stale {
                live.reading.troubled(Trouble::Away(MISSING.into()));
                cx.notify();
            }
        });
        let away = cx.subscribe(&link, move |page, _, Away(why), cx| {
            let live = place(page);
            live.reading.troubled(Trouble::Away(why.clone()));
            live.since = None;
            cx.notify();
        });
        let again = cx.subscribe(&link, move |page, _, _: &TriesAgain, cx| {
            let live = place(page);
            live.reading.asks();
            live.since = None;
            cx.notify();
        });
        Live {
            reading,
            since: None,
            _watched: watched,
            _hears: [came, away, again],
        }
    }

    /// What is known of it.
    pub fn reading(&self) -> &Reading<T> {
        &self.reading
    }

    /// Draws it, with "Try again" where nothing current is there.
    pub fn draw<E: IntoElement>(&self, id: &'static str, draw: impl FnOnce(&T) -> E, cx: &App) -> AnyElement {
        self.reading.draw(id, |_, _, cx| again(cx), None, draw, cx)
    }
}

/// Makes a new connection to the agent.
pub fn again(cx: &mut App) {
    link(cx).clone().update(cx, |link, cx| {
        link.pulse.tries_again(cx.background_executor().now());
        cx.emit(TriesAgain);
        link.started.link.reconnect();
    });
}

/// "Try again" for the part of the readings that the administrator helper gives. The connection stays.
pub fn ask_helper_again(cx: &App) {
    link(cx).read(cx).started.link.try_again();
}

/// Asks the agent. `read` takes the answer apart; an answer of another kind is an error.
pub fn ask<T: Send + 'static>(request: Request, read: fn(Reply) -> Option<T>, cx: &App) -> Task<Result<T, CommandError>> {
    let commands = link(cx).read(cx).commands.clone();
    beside(cx, move || {
        let answer = commands.ask(request)?;
        read(answer)
            .ok_or_else(|| CommandError::internal("The agent gave an answer of another kind. Restart Dyno, and if it stays, reinstall it."))
    })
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

#[cfg(test)]
mod tests;
