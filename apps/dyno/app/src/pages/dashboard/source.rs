//! Asks the engine for what the widgets in view show.

use super::facts::{Chosen, Found, Known, Topic};
use super::model::EVENTS;
use crate::data::{self, Answer, Asker, Live};
use crate::dto::CommandError;
use crate::pages::why_slow;
use dyno_core::activity::ActivityEntry;
use dyno_core::alerts::Alert;
use dyno_core::diagnosis::Diagnosis;
use dyno_core::history::HistoryRange;
use dyno_core::protocol::{LiveDetail, Reply, Request};
use dyno_core::widgets::DashboardWidget;
use gpui::{App, Context, Entity, Global, Subscription};

/// What stays while another page is open.
struct Left {
    chosen: Chosen,
    diagnosis: Live<Diagnosis>,
}

impl Global for Left {}

/// What the page knows, and the way to more.
pub(super) struct Source {
    pub known: Known,
    asker: Asker,
    _hears: [Subscription; 2],
    /// What a test has put there stays, whatever the agent says.
    #[cfg(test)]
    planted: Vec<Topic>,
}

impl Source {
    pub fn new(cx: &mut Context<Self>) -> Self {
        // The readings are the clock too: without them there is nobody to ask.
        let then = |source: &mut Self, cx: &mut Context<Self>| {
            source.known.heard(&data::standing(cx));
            source.asks(cx);
        };
        let now = Live::new(
            LiveDetail::Summary,
            cx,
            |source: &mut Self| &mut source.known.now,
            |update| Some(update.clone()),
            then,
        );
        let mut known = Known::default();
        known.now = now;
        if cx.has_global::<Left>() {
            let left = cx.remove_global::<Left>();
            (known.chosen, known.diagnosis) = (left.chosen, left.diagnosis);
        }
        cx.on_release(|source, cx| {
            let known = &mut source.known;
            let (chosen, diagnosis) = (
                std::mem::take(&mut known.chosen),
                std::mem::replace(&mut known.diagnosis, Live::counting(data::Counts::Once)),
            );
            cx.set_global(Left { chosen, diagnosis });
        })
        .detach();
        Self {
            known,
            asker: Asker::new(cx, |source: &mut Self, cx| {
                source.known.anew();
                source.asks(cx);
            }),
            _hears: [
                data::news(cx, |source: &mut Self, _: Answer<Alert>, cx| {
                    source.happens(&[Topic::Alerts, Topic::Health], cx);
                }),
                data::news(cx, |source: &mut Self, _: Answer<ActivityEntry>, cx| {
                    source.happens(&[Topic::Activities], cx);
                }),
            ],
            #[cfg(test)]
            planted: Vec::new(),
        }
    }

    /// These widgets are in view.
    pub fn sees<'a>(&mut self, widgets: impl Iterator<Item = &'a DashboardWidget>, cx: &mut Context<Self>) {
        self.known.sees(widgets);
        self.asks(cx);
    }

    /// Something changed the answers to these topics, or the person asks for them.
    pub fn happens(&mut self, topics: &[Topic], cx: &mut Context<Self>) {
        for topic in topics {
            self.known.soon(*topic);
        }
        self.asks(cx);
    }

    /// Another choice of the person.
    pub fn choose(&mut self, change: impl FnOnce(&mut Known), cx: &mut Context<Self>) {
        let was = self.known.chosen.range;
        change(&mut self.known);
        if self.known.chosen.range != was {
            self.known.soon(Topic::History);
            self.asks(cx);
        }
        cx.notify();
    }

    fn asks(&mut self, cx: &mut Context<Self>) {
        for topic in self.known.due(cx.background_executor().now()) {
            let range = self.known.chosen.range;
            let answer = self.asker.ask(question(topic, range, self.known.paths()), read, cx);
            cx.spawn(async move |source, cx| {
                let answer = answer.await.and_then(|found| found);
                if let Some(e) = answer.problem() {
                    log::warn!("the dashboard has no answer to {topic:?}: {} ({:?})", e.message, e.code);
                }
                let told = source.update(cx, |source, cx| {
                    #[cfg(test)]
                    if source.planted.contains(&topic) {
                        return;
                    }
                    source.known.came(topic, range, answer);
                    // Something may have happened meanwhile.
                    source.asks(cx);
                    cx.notify();
                });
                if told.is_err() {
                    log::debug!("the dashboard was closed before the answer to {topic:?} came");
                }
            })
            .detach();
        }
    }
}

/// Asks for these again, from a button. When nobody can be asked it makes a new connection.
pub(super) fn again(source: &Entity<Source>, topics: &[Topic], cx: &mut App) {
    if data::standing(cx).away().is_some() {
        return data::again(cx);
    }
    source.update(cx, |source, cx| {
        source.happens(topics, cx);
        cx.notify();
    });
}

fn question(topic: Topic, range: HistoryRange, paths: &[String]) -> Request {
    match topic {
        Topic::Health => Request::Health,
        Topic::Week => Request::WeeklyReport { weeks_ago: 0 },
        Topic::Diagnosis => Request::WhySlow,
        Topic::Anomalies => Request::Anomalies,
        Topic::Activities => Request::Activity { limit: EVENTS },
        Topic::Alerts => Request::Alerts { limit: EVENTS },
        Topic::Usual => Request::Baselines,
        Topic::Counters => Request::CounterValues { paths: paths.to_vec() },
        Topic::LastHour => Request::History {
            range: HistoryRange::Hour,
            end: None,
        },
        Topic::History => Request::History { range, end: None },
    }
}

fn read(reply: Reply) -> Option<Result<Found, CommandError>> {
    Some(Ok(match reply {
        Reply::Health(v) => Found::Health(v),
        Reply::Report(v) => Found::Week(v),
        Reply::Diagnosis(v) => return Some(why_slow::checks::known(v).map(Found::Diagnosis)),
        Reply::Anomalies(v) => Found::Anomalies(v),
        Reply::Activities(v) => Found::Activities(v),
        Reply::Alerts(v) => Found::Alerts(v),
        Reply::Baselines(v) => Found::Usual(v),
        Reply::CounterValues(v) => Found::Counters(v),
        Reply::History(v) => Found::History(v),
        _ => return None,
    }))
}

/// So that a test can put an answer where the engine has none.
#[cfg(test)]
impl Source {
    pub fn answer(&mut self, topic: Topic, answer: Result<Found, CommandError>, cx: &mut Context<Self>) {
        let answer = data::said(answer, cx);
        self.known.came(topic, self.known.chosen.range, answer);
        cx.notify();
    }

    /// The same for the rest of the test: no answer of the agent takes its place, neither one on its way nor one after news.
    pub fn plants(&mut self, topic: Topic, found: Found, cx: &mut Context<Self>) {
        self.planted.push(topic);
        self.answer(topic, Ok(found), cx);
    }
}
