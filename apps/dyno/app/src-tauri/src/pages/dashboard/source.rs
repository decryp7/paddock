//! Asks the engine for what the widgets in view show.

use super::facts::{Answer, Known, Topic};
use super::model::EVENTS;
use crate::data::{self, Missed};
use dyno_core::activity::ActivityEntry;
use dyno_core::alerts::Alert;
use dyno_core::history::HistoryRange;
use dyno_core::protocol::{LiveUpdate, Reply, Request};
use dyno_core::widgets::DashboardWidget;
use gpui::{App, Context, Entity, Subscription};

/// What the page knows, and the way to more.
pub(super) struct Source {
    pub known: Known,
    _hears: [Subscription; 4],
}

impl Source {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let link = data::link(cx).clone();
        Self {
            known: Known::default(),
            _hears: [
                cx.subscribe(&link, |source, _, update: &LiveUpdate, cx| {
                    source.known.heard(update.clone());
                    // The readings are the clock too: without them there is nobody to ask.
                    source.asks(cx);
                    cx.notify();
                }),
                cx.subscribe(&link, |source, _, _: &Alert, cx| {
                    source.happens(&[Topic::Alerts, Topic::Health], cx)
                }),
                cx.subscribe(&link, |source, _, _: &ActivityEntry, cx| source.happens(&[Topic::Activities], cx)),
                cx.subscribe(&link, |source, _, _: &Missed, cx| {
                    source.happens(&[Topic::Alerts, Topic::Activities, Topic::Health], cx);
                }),
            ],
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
            let answer = data::ask(question(topic, range, self.known.paths()), read, cx);
            cx.spawn(async move |source, cx| {
                let answer = answer.await;
                if let Err(e) = &answer {
                    log::warn!("the dashboard has no answer to {topic:?}: {} ({:?})", e.message, e.code);
                }
                let told = source.update(cx, |source, cx| {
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

/// Asks for a topic again, from a button.
pub(super) fn again(source: &Entity<Source>, topic: Topic, cx: &mut App) {
    source.update(cx, |source, cx| {
        source.happens(&[topic], cx);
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

fn read(reply: Reply) -> Option<Answer> {
    Some(match reply {
        Reply::Health(v) => Answer::Health(v),
        Reply::Report(v) => Answer::Week(v),
        Reply::Diagnosis(v) => Answer::Diagnosis(v),
        Reply::Anomalies(v) => Answer::Anomalies(v),
        Reply::Activities(v) => Answer::Activities(v),
        Reply::Alerts(v) => Answer::Alerts(v),
        Reply::Baselines(v) => Answer::Usual(v),
        Reply::CounterValues(v) => Answer::Counters(v),
        Reply::History(v) => Answer::History(v),
        _ => return None,
    })
}

/// So that a test can put an answer where the engine has none.
#[cfg(test)]
impl Source {
    pub fn answer(&mut self, topic: Topic, answer: Result<Answer, crate::dto::CommandError>, cx: &mut Context<Self>) {
        self.known.came(topic, self.known.chosen.range, answer);
        cx.notify();
    }
}
