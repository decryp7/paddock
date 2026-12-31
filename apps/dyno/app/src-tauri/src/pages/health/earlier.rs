//! What came along from the Dyno that was installed before this one, and what did not: a note that stays until the person closes it.

use super::{asks, looks};
use crate::data::{self, Asked, Counts, From, How, Question, Shows};
use crate::pages::lines::answered;
use crate::pages::parts::{column, note, said, Tone};
use crate::pages::told::Does;
use crate::pages::words::day;
use dyno_core::old_history::OldHistory;
use dyno_core::protocol::{Reply, Request};
use gpui::button::{Button, Kind};
use gpui::component::scroll::ScrollableElement;
use gpui::number::Region;
use gpui::theme::Theme;
use gpui::{
    div, px, AnyElement, Context, Entity, FontWeight, Global, IntoElement, ParentElement, Render, Styled, Subscription, Task, Window,
};
use jiff::tz::TimeZone;
use paddock_desktop::state::Trouble;
use std::time::Duration;

/// The agent looks only when it starts, but another window can close the note.
const EACH: Duration = Duration::from_secs(600);

/// What became of the history of the earlier Dyno.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Before;

impl Question for Before {
    type Answer = OldHistory;
    const COUNTS: Counts = Counts::each(EACH);

    fn how(&self) -> How<OldHistory> {
        How::Ask(Request::OldHistory, read)
    }

    fn words(&self, _: &Region) -> String {
        "the earlier Dyno".into()
    }

    fn from(_: &OldHistory) -> From {
        From::Asked
    }
}

fn read(reply: Reply) -> Option<OldHistory> {
    match reply {
        Reply::OldHistory(history) => Some(*history),
        _ => None,
    }
}

/// A copy that failed is tried again at each start, so the agent keeps no mark that somebody saw it. This program keeps it until it ends.
#[derive(Default)]
struct Closed(Option<OldHistory>);

impl Global for Closed {}

/// What the note says.
#[derive(Debug, PartialEq)]
struct Says {
    tone: Tone,
    title: String,
    lines: Vec<String>,
}

/// `None`: there is nothing to say, or the person has seen it.
fn says(history: &OldHistory, zone: &TimeZone, region: &Region) -> Option<Says> {
    let mut lines = history.to_tell();
    if let Some(problem) = history.problem() {
        lines.insert(0, problem.next);
        return Some(Says {
            tone: Tone::Warning,
            title: problem.what,
            lines,
        });
    }
    let OldHistory::TakenOver(taken) = history else { return None };
    let title = match taken.until {
        Some(until) => format!(
            "The history of the earlier Dyno came along, up to {}. Some things did not.",
            day(until, zone, region)
        ),
        None => "The earlier Dyno had no measurements to bring along. Some other things did not come either.".into(),
    };
    (!lines.is_empty()).then_some(Says {
        tone: Tone::Info,
        title,
        lines,
    })
}

/// The note, above the page's two parts.
pub(super) struct Earlier {
    before: Entity<Asked<Before>>,
    does: Does,
    _asks: Task<()>,
    _hears: Subscription,
}

impl Earlier {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let before = Asked::<Before>::kept(cx);
        asks(&before, Before, cx);
        Self {
            _asks: looks(EACH, |note: &Self| &note.before, cx),
            _hears: cx.observe(&before, |_, _, cx| cx.notify()),
            before,
            does: Does::default(),
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        let Some(history) = answered(&self.before, cx).cloned() else {
            return;
        };
        if !matches!(history, OldHistory::TakenOver(_)) {
            cx.default_global::<Closed>().0 = Some(history);
            return cx.notify();
        }
        if self.does.begins() {
            let seen = data::act(Request::OldHistorySeen, read, cx);
            let then = |note: &mut Self, outcome, cx: &mut Context<Self>| {
                note.before.update(cx, |before, cx| {
                    before.takes_whole(outcome);
                    cx.notify();
                });
            };
            Does::waits(seen, |note: &mut Self| &mut note.does, then, cx);
        }
    }

    fn told(&self, says: Says, cx: &Context<Self>) -> AnyElement {
        let t = Theme::get(cx);
        let close = Button::new("close-earlier", Kind::Ordinary, "Close")
            .off(self.does.now)
            .on_click(cx.listener(|note, _, _, cx| note.close(cx)));
        let lines = says.lines.into_iter().map(|line| said(t.text.body, format!("• {line}")));
        let head = note("earlier-dyno", says.tone, says.title, cx)
            .font_weight(FontWeight::MEDIUM)
            .child(close);
        column(t.space.s2)
            .child(head)
            .child(
                // A long one leaves room for the page.
                div()
                    .max_h(px(180.0))
                    .overflow_y_scrollbar()
                    .child(column(t.space.s1).px(t.space.s3).children(lines)),
            )
            .children(
                self.does
                    .problem
                    .clone()
                    .map(|why| note("close-failed", Tone::Danger, format!("It stays open: {why}"), cx)),
            )
            .into_any_element()
    }
}

impl Render for Earlier {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cx = &*cx;
        let before = self.before.read(cx);
        let note = match (answered(&self.before, cx), data::all(before).shows(&data::standing(cx))) {
            (Some(history), _) => {
                let closed = cx.try_global::<Closed>().is_some_and(|closed| closed.0.as_ref() == Some(history));
                let says = says(history, &TimeZone::system(), Region::get(cx)).filter(|_| !closed);
                says.map(|says| self.told(says, cx))
            }
            // Without an agent the other parts of the page say so.
            (None, Shows::Unknown(Trouble::Failed(why))) => {
                let words = format!("It is not known what came along from an earlier Dyno. {why}");
                Some(
                    note("earlier-not-known", Tone::Warning, words, cx)
                        .child(before.refresh("earlier-again"))
                        .into_any_element(),
                )
            }
            _ => None,
        };
        div().flex_none().children(note)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use dyno_core::old_history::{Failed, NotTaken, SwitchedOff, TakenFiles, TakenOver};
    use dyno_core::time::{Timestamp, DAY};

    pub(in super::super) fn taken() -> OldHistory {
        OldHistory::TakenOver(TakenOver {
            at: Timestamp(20_000 * DAY),
            until: Some(Timestamp(20_000 * DAY)),
            folder: "/earlier".into(),
            rows: Vec::new(),
            missing: Vec::new(),
            unknown: Vec::new(),
            set_aside: Vec::new(),
            wakes: 2,
            wol_devices: 3,
            files: files(),
            seen: false,
        })
    }

    fn files() -> TakenFiles {
        TakenFiles {
            switched_off: vec![SwitchedOff::StartAtLogin],
            plugins: Some(0),
            ..TakenFiles::default()
        }
    }

    pub(in super::super) fn failed() -> OldHistory {
        OldHistory::Failed(Failed {
            why: NotTaken::NotFinished,
            folder: "/earlier".into(),
            files: files(),
        })
    }

    #[test]
    fn it_says_what_came_and_what_did_not() {
        let region = Region::new("en-GB").unwrap();
        let of = |history: &OldHistory| says(history, &TimeZone::UTC, &region);
        let came = of(&taken()).unwrap();
        assert_eq!(
            (came.tone, came.title.as_str()),
            (
                Tone::Info,
                "The history of the earlier Dyno came along, up to 4 Oct 2024. Some things did not."
            )
        );
        assert_eq!(came.lines, taken().to_tell());
        let OldHistory::TakenOver(mut seen) = taken() else { panic!() };
        seen.until = None;
        let empty = of(&OldHistory::TakenOver(seen.clone())).unwrap();
        assert!(empty.title.contains("no measurements"));
        seen.seen = true;
        assert_eq!(of(&OldHistory::TakenOver(seen)), None);

        let failed = of(&failed()).unwrap();
        assert_eq!(failed.tone, Tone::Warning);
        assert!(failed.title.contains("was not copied: the earlier Dyno was stopped"));
        assert!(failed.lines[0].starts_with("Start the earlier Dyno once"));
        assert_eq!(failed.lines.len(), 2, "and what is off already");
        for nothing in [OldHistory::NotLooked, OldHistory::NoOldDyno] {
            assert_eq!(of(&nothing), None);
        }
        assert!(of(&OldHistory::NotKnown { why: "locked".into() }).unwrap().title.contains("locked"));
    }
}
