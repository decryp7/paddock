//! What came along from the Dyno that was installed before this one, and what did not: a note that stays until the person closes it.

use super::health::{asks, looks};
use super::lines::answered;
use super::parts::{column, note, row, said, Tone};
use super::tabs::{self, Tab};
use super::told::Does;
use super::words::day;
use super::{alarms, power};
use crate::ai_access;
use crate::data::{self, Asked, Counts, From, How, Question, Shows};
use crate::pages;
use dyno_core::old_history::{Again, Behind, OldHistory};
use dyno_core::protocol::{Reply, Request};
use gpui::button::{Button, Kind};
use gpui::component::scroll::{Scrollbar, ScrollbarMode};
use gpui::number::Region;
use gpui::theme::Theme;
use gpui::{
    div, px, AnyElement, App, Context, Entity, FontWeight, Global, InteractiveElement, IntoElement, ParentElement, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window,
};
use jiff::tz::TimeZone;
use paddock_desktop::state::Trouble;
use paddock_desktop::{login, settings};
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
    /// In one sentence, for the dashboard.
    short: String,
    lines: Vec<Behind>,
}

/// `None`: there is nothing to say, or the person has seen it.
fn says(history: &OldHistory, zone: &TimeZone, region: &Region) -> Option<Says> {
    let lines = history.to_tell();
    if let Some(problem) = history.problem() {
        let next = Behind {
            what: problem.next,
            again: None,
        };
        return Some(Says {
            tone: Tone::Warning,
            short: problem.what.clone(),
            title: problem.what,
            lines: [next].into_iter().chain(lines).collect(),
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
        short: "Some things from the earlier Dyno are switched off or stayed behind.".into(),
        lines,
    })
}

/// Where something is set again.
#[derive(Clone, Copy)]
enum Way {
    /// A page by its id.
    Page(&'static str),
    /// A page and one of its tabs.
    Tab {
        page: &'static str,
        tabs: &'static [Tab],
        tab: &'static str,
        turns: fn(&[Tab], &str, &mut App),
    },
    /// A section of the settings, with its title.
    Settings(&'static str, &'static str),
}

impl Way {
    fn to(again: Again) -> Self {
        let power = |tab| Way::Tab {
            page: "power",
            tabs: &power::TABS,
            tab,
            turns: tabs::turns_to::<power::Power>,
        };
        match again {
            Again::StartAtLogin => Way::Settings(login::SECTION, "Start at login"),
            Again::SleepAndShutDown => power("tab-rules"),
            Again::Schedule => power("tab-schedule"),
            Again::WakeDevices => power("tab-devices"),
            Again::AiAccess => Way::Settings(ai_access::SECTION, "AI access"),
            Again::IpLists => Way::Page("lists"),
            Again::AlarmRules => Way::Tab {
                page: "alarms",
                tabs: &alarms::TABS,
                tab: "tab-rules",
                turns: tabs::turns_to::<alarms::Alarms>,
            },
        }
    }

    /// In the words that the person finds there. `None`: there is no such place.
    fn name(self) -> Option<String> {
        match self {
            Way::Page(page) => Some(pages::place(page)?.name.into()),
            Way::Tab { page, tabs, tab, .. } => {
                let tab = tabs.iter().find(|one| one.id == tab)?;
                Some(format!("{} > {}", pages::place(page)?.name, tab.name))
            }
            Way::Settings(_, title) => Some(format!("Settings > {title}")),
        }
    }

    fn goes(self, cx: &mut App) {
        match self {
            Way::Page(page) => pages::go(page, cx),
            Way::Tab { page, tabs, tab, turns } => {
                turns(tabs, tab, cx);
                pages::go(page, cx);
            }
            Way::Settings(section, _) => drop(settings::show_at(section, cx)),
        }
    }
}

/// The note above the page Health, or one line on the dashboard that leads to it.
pub(super) struct Earlier {
    before: Entity<Asked<Before>>,
    is_line: bool,
    scroll: ScrollHandle,
    does: Does,
    _asks: Task<()>,
    _hears: [Subscription; 2],
}

impl Earlier {
    /// The whole note, for Health.
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self::shows(false, cx)
    }

    /// Only that there is one, for the dashboard.
    pub fn line(cx: &mut Context<Self>) -> Self {
        Self::shows(true, cx)
    }

    fn shows(is_line: bool, cx: &mut Context<Self>) -> Self {
        let before = Asked::<Before>::kept(cx);
        asks(&before, Before, cx);
        Self {
            _asks: looks(EACH, |note: &Self| &note.before, cx),
            _hears: [
                cx.observe(&before, |_, _, cx| cx.notify()),
                cx.observe_global::<Closed>(|_, cx| cx.notify()),
            ],
            before,
            is_line,
            scroll: ScrollHandle::new(),
            does: Does::default(),
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        let Some(history) = answered(&self.before, cx).cloned() else {
            return;
        };
        if !matches!(history, OldHistory::TakenOver(_)) {
            return cx.set_global(Closed(Some(history)));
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
        if self.is_line {
            let show = Button::new("show-earlier", Kind::Ordinary, "Show").on_click(|_, _, cx| pages::go("health", cx));
            return note("earlier-line", says.tone, says.short, cx).child(show).into_any_element();
        }
        let close = Button::new("close-earlier", Kind::Ordinary, "Close")
            .off(self.does.now)
            .on_click(cx.listener(|note, _, _, cx| note.close(cx)));
        let line = |line: Behind| {
            let way = line.again.map(Way::to).and_then(|way| Some((way, way.name()?)));
            let leads = way.map(|(way, name)| {
                let id = SharedString::from(format!("again-{name}"));
                div()
                    .flex_none()
                    .child(Button::new(id, Kind::Quiet, name).on_click(move |_, _, cx| way.goes(cx)))
            });
            row(t.space.s3)
                .flex_none()
                .child(said(t.text.body, format!("• {}", line.what)).flex_1().min_w(px(0.0)))
                .children(leads)
        };
        let lines = says.lines.into_iter().map(line);
        let head = note("earlier-dyno", says.tone, says.title, cx)
            .font_weight(FontWeight::MEDIUM)
            .child(close);
        let problem = self.does.problem.clone().map(|why| format!("It stays open: {why}"));
        column(t.space.s2)
            .child(head)
            .child(
                // A long one leaves room for the page, and its bar always says that there is more.
                column(px(0.0))
                    .relative()
                    .max_h(px(180.0))
                    .child(
                        div()
                            .id("earlier-lines")
                            .min_h(px(0.0))
                            .track_scroll(&self.scroll)
                            .overflow_y_scroll()
                            .child(column(t.space.s1).px(t.space.s3).children(lines)),
                    )
                    .child(Scrollbar::vertical(&self.scroll).mode(ScrollbarMode::Always)),
            )
            .children(problem.map(|words| note("close-failed", Tone::Danger, words, cx)))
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
            (None, Shows::Unknown(Trouble::Failed(why))) if !self.is_line => {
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

    pub(in crate::pages) fn taken() -> OldHistory {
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
            muted: 1,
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

    pub(in crate::pages) fn failed() -> OldHistory {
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
        assert!(failed.lines[0].what.starts_with("Start the earlier Dyno once"));
        assert_eq!(failed.lines.len(), 3, "and what is missing and off already");
        for nothing in [OldHistory::NotLooked, OldHistory::NoOldDyno] {
            assert_eq!(of(&nothing), None);
        }
        assert!(of(&OldHistory::NotKnown { why: "locked".into() }).unwrap().title.contains("locked"));
    }

    /// A sentence can't name a place that isn't there.
    #[test]
    fn each_place_is_there() {
        let names = Again::ALL.map(|again| Way::to(again).name().unwrap_or_else(|| panic!("{again:?} leads nowhere")));
        let settings = |title| format!("Settings > {title}");
        assert_eq!(
            names,
            [
                settings("Start at login"),
                "Power > Sleep and shut down".into(),
                "Power > Schedule".into(),
                "Power > Wake devices".into(),
                settings("AI access"),
                "IP lists".into(),
                "Alarms > Rules".into()
            ]
        );
    }
}
