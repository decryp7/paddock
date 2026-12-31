//! What was installed, updated and removed, day by day.

use super::today;
use crate::data::{self, Asked, Counts, From, How, Question};
use crate::pages::lines::{answered, fixed, list, marked, short, wide, words, Group, Holds, List};
use crate::pages::parts::{column, row, said, Tone};
use crate::pages::words::{count, Short};
use dyno_core::extras::changes::{Change, ChangeKind, ChangeTimeline, ChangesQuery};
use dyno_core::protocol::{Reply, Request};
use dyno_core::time::Timestamp;
use gpui::button::{Button, Kind};
use gpui::number::Region;
use gpui::theme::Theme;
use gpui::{div, px, Context, Entity, IntoElement, ParentElement, Render, Styled, Subscription, Window};
use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::Zoned;
use paddock_desktop::state::Instead;

/// How far back a person can look, in hours.
const PERIODS: [(u32, &str); 3] = [(24, "24 hours"), (72, "3 days"), (168, "7 days")];

/// The tab.
pub(super) struct Changes {
    read: Entity<Asked<Past>>,
    list: List,
    /// The day that the headings were made on.
    pub(super) today: Option<Date>,
    _hears: [Subscription; 2],
}

/// The changes of so many hours.
#[derive(Debug, Clone, PartialEq)]
struct Past(u32);

impl Question for Past {
    type Answer = ChangeTimeline;
    const COUNTS: Counts = Counts::Once;

    fn how(&self) -> How<ChangeTimeline> {
        let query = ChangesQuery {
            around: None,
            hours: self.0,
        };
        How::Ask(Request::Changes { query }, |reply| match reply {
            Reply::Changes(timeline) => Some(*timeline),
            _ => None,
        })
    }

    fn words(&self, _: &Region) -> String {
        PERIODS
            .iter()
            .find(|(hours, _)| *hours == self.0)
            .map_or("another period", |(_, name)| name)
            .into()
    }

    fn from(_: &ChangeTimeline) -> From {
        From::Asked
    }
}

impl Changes {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let columns = vec![
            fixed("time", "Time", 96.0).always(),
            fixed("kind", "Kind", 170.0),
            wide("change", "Change", 1.4).always(),
            wide("details", "Details", 2.0).from_width(640.0),
        ];
        let read = Asked::<Past>::kept(cx);
        read.update(cx, |read, cx| read.first(Past(72), cx));
        let mut tab = Self {
            list: list(columns, None, "", cx),
            _hears: super::hears(&read, Self::sees, cx),
            read,
            today: None,
        };
        tab.sees(cx);
        tab
    }

    fn sees(&mut self, cx: &mut Context<Self>) {
        self.today = today(cx);
        let now = data::standing(cx).time();
        let days = answered(&self.read, cx).map(|timeline| days(&timeline.changes, now, &TimeZone::system(), Region::get(cx)));
        self.list.holds(days.unwrap_or_default(), cx);
        cx.notify();
    }

    fn looks_back(&mut self, hours: u32, cx: &mut Context<Self>) {
        if self.read.read(cx).chosen() != Some(&Past(hours)) {
            self.read.update(cx, |read, cx| read.ask(Past(hours), cx));
        }
    }
}

impl Render for Changes {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.today != today(cx) {
            self.sees(cx);
        }
        let t = Theme::get(cx);
        let chosen = self.read.read(cx).chosen().cloned();
        let periods = PERIODS.map(|(h, label)| {
            Button::new(label, Kind::Ordinary, label)
                .chosen(chosen == Some(Past(h)))
                .on_click(cx.listener(move |tab, _, _, cx| tab.looks_back(h, cx)))
        });
        let since = answered(&self.read, cx).map(|timeline| {
            let words = watching(timeline, data::standing(cx).time(), &TimeZone::system(), Region::get(cx));
            said(t.text.body, words).min_w(px(0.0)).text_color(t.colors.text_muted)
        });
        let none = self.list.shows(cx) == 0;
        let bar = row(t.space.s2)
            .flex_wrap()
            .children(periods)
            .children(super::folds(&self.list, none, cx))
            .child(self.read.read(cx).refresh("read-changes"))
            .children(since);
        let list = self.list.clone();
        let body = self.read.read(cx).draw(
            "changes",
            |_| match none {
                true => Instead::nothing(
                    "no-changes",
                    "Nothing changed in this period",
                    "No installs, updates or start-up items were recorded.",
                )
                .into_any_element(),
                false => div().size_full().child(list).into_any_element(),
            },
            cx,
        );
        column(t.space.s3)
            .size_full()
            .child(bar)
            .child(div().flex_1().min_h(px(0.0)).child(body))
    }
}

/// The changes below the day they belong to. They come with the newest first.
fn days(changes: &[Change], now: Timestamp, zone: &TimeZone, region: &Region) -> Vec<Group> {
    let mut days: Vec<(Option<jiff::civil::Date>, Vec<&Change>)> = Vec::new();
    for change in changes {
        let day = zoned(change.at, zone).map(|z| z.date());
        match days.last_mut() {
            Some((last, changes)) if *last == day => changes.push(change),
            _ => days.push((day, vec![change])),
        }
    }
    let today = zoned(now, zone).map(|z| z.date());
    days.into_iter()
        .map(|(day, changes)| {
            let name = match (day, today) {
                (Some(day), Some(today)) if day == today => "Today".into(),
                // conformance: dropped-error — the first day of the calendar has no day before it
                (Some(day), Some(today)) if today.yesterday().ok() == Some(day) => "Yesterday".into(),
                (Some(day), _) => region.date(day),
                (None, _) => "Day not known".into(),
            };
            let many = count(changes.len() as u64, "change", "changes", region);
            let line = |change: &&Change| {
                let (kind, tone) = kind(change.kind);
                vec![
                    short(Short::or(
                        zoned(change.at, zone).map(|z| region.time(z.time())),
                        "No calendar has this time.",
                    )),
                    tone.map_or_else(|| words(kind), |tone| marked(kind, tone)),
                    words(change.title.clone()),
                    words(change.detail.clone()),
                ]
            };
            Group {
                heading: Some(format!("{name} ({many})")),
                lines: changes.iter().map(line).collect(),
            }
        })
        .collect()
}

fn zoned(at: Timestamp, zone: &TimeZone) -> Option<Zoned> {
    // conformance: dropped-error — a time beyond all calendars has no day, and the page says so
    let at = jiff::Timestamp::from_millisecond(at.millis()).ok()?;
    Some(at.to_zoned(zone.clone()))
}

/// The words for a kind. A new program that starts by itself is worth a look.
fn kind(kind: ChangeKind) -> (&'static str, Option<Tone>) {
    match kind {
        ChangeKind::Installed => ("Installed", None),
        ChangeKind::Updated => ("Updated", None),
        ChangeKind::Removed => ("Removed", None),
        ChangeKind::StartupAdded => ("New at start-up", Some(Tone::Warning)),
        ChangeKind::StartupRemoved => ("Gone from start-up", None),
    }
}

/// Since when Dyno knows anything.
fn watching(timeline: &ChangeTimeline, now: Timestamp, zone: &TimeZone, region: &Region) -> String {
    let Some(since) = timeline.watching_since else {
        return "Dyno has not recorded anything yet. New installs and updates will appear here.".into();
    };
    let line = format!(
        "Dyno has been watching since {}.",
        crate::pages::words::moment(since, now, zone, region)
    );
    if since > timeline.from {
        format!("{line} Changes before that are not known.")
    } else {
        line
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{british, plain, said_by};
    use super::*;
    use dyno_core::time::{DAY, HOUR};

    /// 31 December 2026, 12:00.
    const NOON: Timestamp = Timestamp(1_798_718_400_000);

    fn change(hours_ago: i64, kind: ChangeKind) -> Change {
        Change {
            at: NOON.minus(hours_ago * HOUR),
            kind,
            title: "Player".into(),
            detail: "2.0".into(),
        }
    }

    #[test]
    fn changes_stand_below_their_day() {
        let changes = [
            change(1, ChangeKind::Installed),
            change(11, ChangeKind::StartupAdded),
            change(13, ChangeKind::Updated),
            change(60, ChangeKind::Removed),
            change(61, ChangeKind::StartupRemoved),
        ];
        let days = days(&changes, NOON, &TimeZone::UTC, &british());
        assert_eq!(
            said_by(&days),
            [
                "Today (2 changes)",
                "11:00 | Installed | Player | 2.0",
                "01:00 | New at start-up | Player | 2.0",
                "Yesterday (1 change)",
                "23:00 | Updated | Player | 2.0",
                "29 Dec 2026 (1 change)",
                "00:00 | Removed | Player | 2.0",
                "28 Dec 2026 (1 change)",
                "23:00 | Gone from start-up | Player | 2.0",
            ]
        );
        assert_eq!(days[0].lines[1][1], marked("New at start-up", Tone::Warning));
    }

    #[test]
    fn it_is_said_since_when_dyno_watches() {
        let timeline = |since: Option<i64>| ChangeTimeline {
            from: NOON.minus(3 * DAY),
            to: NOON,
            changes: Vec::new(),
            watching_since: since.map(|days| NOON.minus(days * DAY)),
        };
        let says = |since| plain(&watching(&timeline(since), NOON, &TimeZone::UTC, &british()));
        assert_eq!(
            says(None),
            "Dyno has not recorded anything yet. New installs and updates will appear here."
        );
        assert_eq!(says(Some(4)), "Dyno has been watching since 27 Dec 2026, 12:00.");
        assert_eq!(
            says(Some(1)),
            "Dyno has been watching since 30 Dec 2026, 12:00. Changes before that are not known."
        );
    }
}
