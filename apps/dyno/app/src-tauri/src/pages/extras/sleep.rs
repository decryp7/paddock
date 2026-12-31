//! What keeps the computer awake, and what woke it.

use crate::data::{Asked, Counts, From, How, Question};
use crate::pages::lines::{answered, fixed, hears, list, short, wide, words, Holds, Line, List};
use crate::pages::parts::{column, row, said, title};
use crate::pages::source::source;
use crate::pages::words::{count, duration, moment, Short};
use dyno_core::extras::sleep::{Prevents, SleepBlocker, SleepReport, WakeEvent, WakeLog};
use dyno_core::jobs::{JobOutput, JobSpec};
use dyno_core::metrics::Reading;
use dyno_core::process::ListOrReason;
use dyno_core::read_via::ReadVia;
use dyno_core::time::Timestamp;
use gpui::component::scroll::ScrollableElement;
use gpui::number::Region;
use gpui::theme::Theme;
use gpui::{div, AnyElement, App, Context, Entity, IntoElement, ParentElement, Render, Styled, Subscription, Window};
use jiff::tz::TimeZone;
use paddock_desktop::state::Instead;

/// The tab.
pub(super) struct Sleep {
    read: Entity<Asked<Awake>>,
    blockers: List,
    wakes: List,
    _hears: [Subscription; 2],
}

/// What keeps it awake.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Awake;

impl Question for Awake {
    type Answer = SleepReport;
    const COUNTS: Counts = Counts::Once;

    fn how(&self) -> How<SleepReport> {
        How::Job(JobSpec::SleepBlockers, |output| match output {
            JobOutput::Sleep(answer) => Some(*answer),
            _ => None,
        })
    }

    fn words(&self, _: &Region) -> String {
        "sleep".into()
    }

    fn from(_: &SleepReport) -> From {
        From::Asked
    }
}

impl Sleep {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let blockers = vec![
            wide("name", "Program", 1.4).always(),
            fixed("prevents", "It prevents", 190.0).from_width(560.0),
            wide("reason", "Reason", 2.0).from_width(700.0),
            fixed("held", "Held for", 120.0).number(),
        ];
        let wakes = vec![fixed("when", "When", 190.0).always(), wide("reason", "What woke it", 1.0)];
        let read = Asked::<Awake>::kept(cx);
        read.update(cx, |read, cx| read.first(Awake, cx));
        let mut tab = Self {
            blockers: list(blockers, None, "", cx),
            wakes: list(wakes, None, "", cx),
            _hears: hears(&read, Self::sees, cx),
            read,
        };
        tab.sees(cx);
        tab
    }

    fn sees(&mut self, cx: &mut Context<Self>) {
        let report = answered(&self.read, cx);
        let blockers = report.and_then(|r| r.blockers.items()).map(|all| all.iter().map(blocker).collect());
        let wakes = report.and_then(|r| {
            r.wakes.value().map(|log| {
                let (zone, region) = (TimeZone::system(), Region::get(cx));
                log.events.iter().map(|w| wake(w, r.at, &zone, region)).collect()
            })
        });
        self.blockers.holds_lines(blockers.unwrap_or_default(), cx);
        self.wakes.holds_lines(wakes.unwrap_or_default(), cx);
        cx.notify();
    }

    fn report(&self, report: &SleepReport, cx: &App) -> AnyElement {
        let (t, region) = (Theme::get(cx), Region::get(cx));
        let heading = |name, many: Option<String>| {
            row(t.space.s2)
                .child(title(name, cx))
                .children(many.map(|many| said(t.text.body, many).text_color(t.colors.text_muted)))
        };
        let whole = |list: &List| {
            let high = list.read(cx).whole_height(cx);
            div().h(high).flex_none().child(list.clone()).into_any_element()
        };
        let read = self.read.clone();
        let via = source(
            "sleep-source",
            &report.blockers_via,
            None,
            move |cx| read.update(cx, |read, cx| read.again(cx)),
            cx,
        );
        let blockers = match &report.blockers {
            ListOrReason::Unavailable(why) => {
                // The line above says the reason, and has the button for it.
                let why = if matches!(report.blockers_via, ReadVia::NeedsHelper { .. }) {
                    ""
                } else {
                    why
                };
                Instead::away(
                    "blockers-not-known",
                    "Could not read what keeps this computer awake",
                    why.to_owned(),
                )
                .into_any_element()
            }
            ListOrReason::Items { items, .. } if items.is_empty() => Instead::nothing(
                "no-blockers",
                "Nothing is keeping this computer awake",
                "It can go to sleep when it is idle.",
            )
            .into_any_element(),
            ListOrReason::Items { truncated: false, .. } => whole(&self.blockers),
            ListOrReason::Items { .. } => column(t.space.s2)
                .child(whole(&self.blockers))
                .child(said(t.text.body, "Only the first entries are shown.").text_color(t.colors.text_muted))
                .into_any_element(),
        };
        let wakes = match &report.wakes {
            Reading::Unavailable(why) => {
                Instead::away("wakes-not-known", "Could not read the recent wakes", why.clone()).into_any_element()
            }
            Reading::Available(log) if log.events.is_empty() => Instead::nothing(
                "no-wakes",
                "No wakes recorded",
                reaches(log, report.at, &TimeZone::system(), region),
            )
            .into_any_element(),
            Reading::Available(log) => column(t.space.s2)
                .child(said(t.text.body, reaches(log, report.at, &TimeZone::system(), region)).text_color(t.colors.text_muted))
                .child(whole(&self.wakes))
                .into_any_element(),
        };
        let many = |n: usize, one, more| count(n as u64, one, more, region);
        let blocking = report.blockers.items().map(|all| many(all.len(), "program", "programs"));
        let woken = report.wakes.value().map(|log| many(log.events.len(), "wake", "wakes"));
        let inside = column(t.space.s3)
            .child(
                heading("Keeping this computer awake", blocking)
                    .child(div().flex_1())
                    .child(self.read.read(cx).refresh("read-sleep")),
            )
            .children(via)
            .child(blockers)
            .child(heading("Recent wakes", woken))
            .child(wakes);
        div().size_full().overflow_y_scrollbar().child(inside).into_any_element()
    }
}

impl Render for Sleep {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.read.read(cx).draw("sleep", |report| self.report(report, cx), cx))
    }
}

fn blocker(blocker: &SleepBlocker) -> Line {
    let prevents = match blocker.prevents {
        Prevents::Sleep => "Sleep",
        Prevents::DisplaySleep => "The display turning off",
        Prevents::Other => "Something else",
    };
    vec![
        words(blocker.name.clone()),
        words(prevents),
        words(blocker.reason.clone()),
        short(Short::or(
            blocker.held_for.as_deref().map(held),
            "The system does not say since when.",
        )),
    ]
}

/// macOS writes "00:42:17"; what another system writes stays as it is.
fn held(printed: &str) -> String {
    let parts: Option<Vec<u64>> = printed
        .split(':')
        // conformance: dropped-error — another way to write a time, which is shown as it is
        .map(|part| part.parse().ok())
        .collect();
    match parts.as_deref() {
        Some([hours, minutes @ 0..60, seconds @ 0..60]) => duration(hours.saturating_mul(3600).saturating_add(minutes * 60 + seconds)),
        _ => printed.into(),
    }
}

fn wake(wake: &WakeEvent, now: Timestamp, zone: &TimeZone, region: &Region) -> Line {
    let when = wake.at.map(|at| moment(at, now, zone, region));
    vec![short(Short::or(when, "The system does not say when.")), words(wake.reason.clone())]
}

/// How far the record goes: "From 22 Oct 2026, 08:01 to 14:20."
fn reaches(log: &WakeLog, read: Timestamp, zone: &TimeZone, region: &Region) -> String {
    match log.since {
        Some(since) => format!(
            "From {} to {}.",
            moment(since, read, zone, region),
            moment(read, read, zone, region)
        ),
        None => "The system keeps only the last wake.".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{british, plain};
    use super::*;

    #[test]
    fn times_are_written_for_a_person_and_others_stay() {
        let all = ["00:42:17", "26:00:00", "00:00:09", "since Monday", "1:2", "00:61:00", ""];
        assert_eq!(
            all.map(|t| plain(&held(t))),
            ["42 min 17 s", "1 d 2 h", "9 s", "since Monday", "1:2", "00:61:00", ""]
        );
    }

    /// The time of a wake is its own, and the record says from when to when it goes.
    #[test]
    fn a_wake_has_its_own_time_and_the_record_its_span() {
        let (at, now) = (Timestamp(1_792_656_072_000), Timestamp(1_792_678_800_000));
        let line = |at| {
            let event = WakeEvent {
                at,
                reason: "The lid".into(),
            };
            super::super::tests::line(&wake(&event, now, &TimeZone::UTC, &british()))
        };
        assert_eq!(line(Some(at)), "08:01 | The lid");
        assert_eq!(line(None), "not known | The lid");
        let span = |since| {
            let log = WakeLog { events: Vec::new(), since };
            plain(&reaches(&log, now, &TimeZone::UTC, &british()))
        };
        assert_eq!(span(Some(at)), "From 08:01 to 14:20.");
        assert_eq!(span(Some(Timestamp(at.0 - 86_400_000))), "From 21 Oct 2026, 08:01 to 14:20.");
        assert_eq!(span(None), "The system keeps only the last wake.");
    }

    #[test]
    fn a_blocker_says_what_it_prevents() {
        let said = |prevents, held_for: Option<&str>| {
            let blocker = SleepBlocker {
                name: "Player".into(),
                pid: Some(7),
                prevents,
                reason: "Playing audio".into(),
                held_for: held_for.map(Into::into),
            };
            super::super::tests::line(&super::blocker(&blocker))
        };
        assert_eq!(said(Prevents::Sleep, None), "Player | Sleep | Playing audio | not known");
        assert_eq!(
            said(Prevents::DisplaySleep, Some("00:01:00")),
            "Player | The display turning off | Playing audio | 1 min"
        );
        assert_eq!(said(Prevents::Other, None), "Player | Something else | Playing audio | not known");
    }
}
