//! What the page asks the agent, and when it asks again.

use crate::data::{self, Asked, Came, Counts, From, How, Question};
use dyno_core::alarms::{Alarm, AlarmChange, AlarmFilter, AlarmStats};
use dyno_core::protocol::{Reply, Request};
use gpui::number::Region;
use gpui::{App, AppContext, Context, Entity, EventEmitter, Global, SharedString, Subscription, Task, WeakEntity};
use std::time::Duration;

/// So many alarms and changes are listed.
pub(super) const MOST: usize = 500;
/// So many changes of all alarms are listed.
pub(super) const MOST_CHANGES: usize = 200;
/// So many changes of one alarm.
pub(super) const MOST_OF_ONE: usize = 50;
/// Everything is asked again so often, also without news: news can get lost, and times such as "today" pass.
const EACH: Duration = Duration::from_secs(30);

/// The open alarms, shelved ones too, the last one seen first.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Open;

impl Question for Open {
    type Answer = Vec<Alarm>;
    const COUNTS: Counts = Counts::each(EACH);

    fn how(&self) -> How<Vec<Alarm>> {
        let filter = AlarmFilter {
            include_shelved: true,
            limit: MOST as u32,
            ..Default::default()
        };
        How::Ask(Request::Alarms { filter }, |reply| match reply {
            // Why some may be missing stands in the statistics, with the rules that could not be read.
            Reply::AlarmList(list) => Some(list.alarms),
            _ => None,
        })
    }

    fn words(&self, _: &Region) -> String {
        "the open alarms".into()
    }

    fn from(_: &Vec<Alarm>) -> From {
        From::Asked
    }
}

/// How the rules behave, which ones are muted, and what of an earlier run could not be read.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Stats;

impl Question for Stats {
    type Answer = AlarmStats;
    const COUNTS: Counts = Counts::each(EACH);

    fn how(&self) -> How<AlarmStats> {
        How::Ask(Request::AlarmStats, |reply| match reply {
            Reply::AlarmStats(stats) => Some(*stats),
            _ => None,
        })
    }

    fn words(&self, _: &Region) -> String {
        "the rules".into()
    }

    fn from(_: &AlarmStats) -> From {
        From::Asked
    }
}

/// What happened, the newest first: to one alarm, or to all.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Changes(pub Option<u64>);

impl Question for Changes {
    type Answer = Vec<AlarmChange>;
    const COUNTS: Counts = Counts::each(EACH);

    fn how(&self) -> How<Vec<AlarmChange>> {
        let limit = if self.0.is_some() { MOST_OF_ONE } else { MOST_CHANGES } as u32;
        How::Ask(Request::AlarmHistory { alarm_id: self.0, limit }, |reply| match reply {
            Reply::AlarmChanges(changes) => Some(changes),
            _ => None,
        })
    }

    fn words(&self, _: &Region) -> String {
        "the changes".into()
    }

    fn from(_: &Vec<AlarmChange>) -> From {
        From::Asked
    }
}

/// A question that is asked again after each change of an alarm. The agent's answer is taken as it is, so nothing is put together here.
pub(super) struct Follows<Q: Question> {
    pub asked: Entity<Asked<Q>>,
    /// Something changed while the answer was on its way. Nobody can tell whether it is in the answer, so it is asked once more.
    crossed: bool,
    _hears: [Subscription; 3],
    _asks: Task<()>,
}

impl<Q: Question> EventEmitter<Came> for Follows<Q> {}

struct Shared<Q: Question>(WeakEntity<Follows<Q>>);

impl<Q: Question> Global for Shared<Q> {}

impl<Q: Question> Follows<Q> {
    /// The one for all tabs that ask the same, for as long as one of them is there.
    pub fn shared(question: Q, cx: &mut App) -> Entity<Self> {
        if let Some(there) = cx.try_global::<Shared<Q>>().and_then(|shared| shared.0.upgrade()) {
            return there;
        }
        let asked = Asked::kept(cx);
        let new = cx.new(|cx| Self::new(asked, question, cx));
        cx.set_global(Shared(new.downgrade()));
        new
    }

    pub fn new(asked: Entity<Asked<Q>>, question: Q, cx: &mut Context<Self>) -> Self {
        asked.update(cx, |asked, cx| {
            if asked.chosen() == Some(&question) {
                asked.again_quietly(cx);
            } else {
                asked.ask(question, cx);
            }
        });
        Self {
            crossed: false,
            _hears: [
                data::news::<AlarmChange, Self>(cx, |this, _, cx| this.again(cx)),
                cx.subscribe(&asked, |this, _, _: &Came, cx| {
                    if std::mem::take(&mut this.crossed) {
                        this.again(cx);
                    }
                    cx.emit(Came);
                }),
                cx.observe(&asked, |_, _, cx| cx.notify()),
            ],
            _asks: cx.spawn(async move |this, cx| loop {
                cx.background_executor().timer(EACH).await;
                if this.update(cx, Self::again).is_err() {
                    // The page is closed.
                    return;
                }
            }),
            asked,
        }
    }

    /// Asks once more, after something that changed or may have.
    pub fn again(&mut self, cx: &mut Context<Self>) {
        if self.asked.read(cx).is_asking() {
            self.crossed = true;
        } else {
            self.asked.update(cx, |asked, cx| asked.again_quietly(cx));
        }
    }
}

/// Has `sees` called after each answer, and the tab drawn again with everything that changes about the question.
pub(super) fn hears<V: 'static, Q: Question>(
    follows: &Entity<Follows<Q>>,
    sees: fn(&mut V, &mut Context<V>),
    cx: &mut Context<V>,
) -> [Subscription; 2] {
    let came = cx.subscribe(follows, move |tab, _, _: &Came, cx| sees(tab, cx));
    [came, cx.observe(follows, |_, _, cx| cx.notify())]
}

/// What a change of this alarm is of. Its two settings don't wait for each other.
pub(super) fn acknowledging(id: u64) -> SharedString {
    format!("acknowledge-{id}").into()
}

pub(super) fn shelving(id: u64) -> SharedString {
    format!("shelve-{id}").into()
}

/// The answer to every request that changes alarms.
pub(super) fn changed(reply: Reply) -> Option<()> {
    matches!(reply, Reply::Alarms(_)).then_some(())
}
