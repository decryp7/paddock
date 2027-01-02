//! The open alarms as the kit's table shows them.

use super::active::Active;
use super::asks::{acknowledging, shelving, Open};
use super::model::{self, also, waits, Clock};
use crate::data::{self, Asked};
use crate::pages::parts::{row, said, text};
use crate::pages::told::{last_sent, Told};
use dyno_core::alarms::custom::CustomAlertRule;
use dyno_core::alarms::names;
use dyno_core::alarms::{Alarm, AlarmState, ShelveFor};
use dyno_core::health::Severity;
use dyno_core::settings::Settings;
use gpui::button::IconButton;
use gpui::component::IconName;
use gpui::menu::Entry;
use gpui::number::Region;
use gpui::table::{Column, Order, Rows, Sort, Width};
use gpui::theme::Theme;
use gpui::tip::tip;
use gpui::{
    div, px, AnyElement, App, Context, Div, Entity, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, WeakEntity, Window,
};
use jiff::tz::TimeZone;
use std::cmp::Ordering;

/// The person's own rules, for their names. Until they are known, a rule is called by the words of its key.
pub(super) fn own_rules(settings: &Entity<Told<Settings>>, cx: &App) -> Vec<CustomAlertRule> {
    // at once: only names
    last_sent(&settings.read(cx).live).map_or_else(Vec::new, |settings| settings.custom_alerts.clone())
}

/// How long a click can keep an alarm quiet: the entry of the menu, the button of the details, and what the agent gets.
pub(super) const SHELVES: [(&str, &str, &str, ShelveFor); 3] = [
    ("shelve-hour", "Shelve for 1 hour", "1 hour", ShelveFor::OneHour),
    (
        "shelve-tomorrow",
        "Shelve until tomorrow",
        "Until tomorrow",
        ShelveFor::UntilTomorrow,
    ),
    ("shelve-restart", "Shelve until restart", "Until restart", ShelveFor::UntilReboot),
];

pub(super) const FIRST: Sort = Sort {
    column: "last",
    order: Order::Down,
};

pub(super) fn columns() -> Vec<Column> {
    let fixed = |id, title, width| Column::new(id, title).width(Width::Fixed(width));
    vec![
        fixed("severity", "Severity", 108.0).always().sorts(Order::Down),
        Column::new("alarm", "Alarm")
            .always()
            .width(Width::Share { share: 2.4, least: 200.0 })
            .sorts(Order::Up),
        Column::new("detail", "Detail")
            .width(Width::Share { share: 1.6, least: 160.0 })
            .sorts(Order::Up)
            .from_width(1_450.0),
        fixed("rule", "Rule", 170.0).sorts(Order::Up).from_width(1_000.0),
        fixed("state", "State", 188.0).sorts(Order::Up),
        // Room for a date with its year and time.
        fixed("first", "First seen", 148.0).number().sorts(Order::Down).from_width(1_260.0),
        fixed("last", "Last seen", 148.0).number().sorts(Order::Down),
        fixed("count", "Count", 70.0).number().sorts(Order::Down),
        fixed("do", "", 64.0).always(),
    ]
}

/// The time, for one drawing.
pub(super) fn clock(cx: &App) -> Clock<'_> {
    Clock {
        now: data::standing(cx).time(),
        zone: TimeZone::system(),
        region: Region::get(cx),
    }
}

/// A dot in the colour of what the word beside it says.
fn dot(color: Hsla, filled: bool) -> Div {
    let dot = div().flex_none().size(px(8.0)).rounded_full();
    if filled {
        dot.bg(color)
    } else {
        dot.border_1().border_color(color)
    }
}

pub(super) fn severity(severity: Severity, cx: &App) -> Div {
    let t = Theme::get(cx);
    let color = match severity {
        Severity::Critical => t.colors.danger,
        Severity::Warning => t.colors.warning,
        Severity::Info => t.colors.info,
    };
    row(t.space.s2).child(dot(color, true)).child(model::severity(severity))
}

pub(super) fn state(state: AlarmState, cx: &App) -> Div {
    let t = Theme::get(cx);
    let (color, filled) = match state {
        AlarmState::Active => (t.colors.danger, true),
        AlarmState::ClearedUnacknowledged => (t.colors.warning, true),
        AlarmState::Acknowledged | AlarmState::Cleared => (t.colors.text_muted, false),
    };
    row(t.space.s2)
        .min_w(px(0.0))
        .child(dot(color, filled))
        .child(said(t.text.body, model::state(state)).min_w(px(0.0)).truncate())
}

pub(super) struct List {
    alarms: Vec<Alarm>,
    own: Vec<CustomAlertRule>,
    sort: Sort,
    page: WeakEntity<Active>,
    /// It knows what is being changed.
    asked: Entity<Asked<Open>>,
}

impl List {
    pub fn new(page: WeakEntity<Active>, asked: Entity<Asked<Open>>) -> Self {
        Self {
            alarms: Vec::new(),
            own: Vec::new(),
            sort: FIRST,
            page,
            asked,
        }
    }

    pub fn holds(&mut self, alarms: Vec<Alarm>, own: Vec<CustomAlertRule>) {
        (self.alarms, self.own) = (alarms, own);
        self.arrange();
    }

    fn arrange(&mut self) {
        let Sort { column, order } = self.sort;
        let own = &self.own;
        self.alarms.sort_by(|a, b| {
            let by = compare(a, b, column, own);
            let by = if order == Order::Down { by.reverse() } else { by };
            by.then(b.last_seen.cmp(&a.last_seen)).then(b.id.cmp(&a.id))
        });
    }

    fn is_off(&self, name: &str, cx: &App) -> bool {
        !self.asked.read(cx).is_at_rest(name)
    }

    fn at(&self, place: u64) -> Option<&Alarm> {
        self.alarms.get(usize::try_from(place).ok()?)
    }
}

fn by_name(a: &str, b: &str) -> Ordering {
    a.to_lowercase().cmp(&b.to_lowercase())
}

/// The least severe is the smallest, so that the arrow down shows the worst first.
fn compare(a: &Alarm, b: &Alarm, column: &str, own: &[CustomAlertRule]) -> Ordering {
    let name = |alarm: &Alarm| alarm.title.to_lowercase();
    match column {
        "severity" => a.severity.cmp(&b.severity),
        "detail" => a.detail.to_lowercase().cmp(&b.detail.to_lowercase()),
        "rule" => by_name(&names::of_rule(&a.rule, own), &names::of_rule(&b.rule, own)),
        "state" => model::state(a.state).cmp(model::state(b.state)),
        "first" => a.first_seen.cmp(&b.first_seen),
        "last" => a.last_seen.cmp(&b.last_seen),
        "count" => a.repeat_count.cmp(&b.repeat_count),
        _ => name(a).cmp(&name(b)),
    }
}

type Does = Box<dyn Fn(&mut Active, &mut Window, &mut Context<Active>)>;

impl Rows for List {
    type Key = u64;
    const MENU: bool = true;

    fn count(&self) -> u64 {
        self.alarms.len() as u64
    }

    fn key(&self, place: u64) -> Option<u64> {
        self.at(place).map(|a| a.id)
    }

    fn place(&self, key: &u64) -> Option<u64> {
        self.alarms.iter().position(|a| a.id == *key).map(|p| p as u64)
    }

    fn text(&self, place: u64, column: &'static str, cx: &App) -> SharedString {
        let Some(alarm) = self.at(place) else {
            return SharedString::default();
        };
        let clock = clock(cx);
        match column {
            "severity" => model::severity(alarm.severity).into(),
            "alarm" => match also(alarm, false, &clock) {
                also if also.is_empty() => alarm.title.clone().into(),
                also => format!("{} · {also}", alarm.title).into(),
            },
            "detail" => alarm.detail.clone().into(),
            "rule" => names::of_rule(&alarm.rule, &self.own).into(),
            "state" => model::state(alarm.state).into(),
            "first" => clock.at(alarm.first_seen).into(),
            "last" => clock.at(alarm.last_seen).into(),
            "count" => format!("×{}", clock.region.number(alarm.repeat_count.into(), 0)).into(),
            _ => SharedString::default(),
        }
    }

    fn cell(&self, place: u64, column: &'static str, _: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let alarm = self.at(place)?;
        match column {
            "severity" => Some(severity(alarm.severity, cx).into_any_element()),
            "state" => Some(state(alarm.state, cx).into_any_element()),
            "alarm" => Some(self.title(alarm, place, cx)),
            "do" => Some(self.buttons(alarm, cx)),
            _ => None,
        }
    }

    fn sort(&mut self, by: Sort, _: &mut App) {
        self.sort = by;
        self.arrange();
    }

    /// Everything here works on the alarm by its number: the list can move while the menu is open.
    fn menu(&self, key: &u64, cx: &App) -> Vec<Entry> {
        let Some(alarm) = self.alarms.iter().find(|a| a.id == *key) else {
            return Vec::new();
        };
        let (id, rule, mutes) = (alarm.id, alarm.rule.clone(), !alarm.muted);
        let entry = |name: &'static str, label: &'static str, does: Does| {
            let page = self.page.clone();
            // A page that was left has no rows any more.
            Entry::new(label, move |window, cx| {
                gpui::if_there(page.update(cx, |page, cx| does(page, window, cx)))
            })
            .id(name)
        };
        let acknowledge = entry(
            "acknowledge",
            "Acknowledge",
            Box::new(move |page, _, cx| page.acknowledges(vec![id], cx)),
        );
        let mut all = vec![acknowledge.off(!waits(alarm) || self.is_off(&acknowledging(id), cx))];
        let shelves = self.is_off(&shelving(id), cx);
        all.extend(SHELVES.map(|(name, label, _, until)| {
            let shelve = entry(name, label, Box::new(move |page, _, cx| page.shelves(id, until, cx)));
            shelve.off(shelves)
        }));
        if alarm.is_shelved(clock(cx).now) {
            let unshelve = entry("unshelve", "Unshelve", Box::new(move |page, _, cx| page.unshelves(id, cx)));
            all.push(unshelve.off(shelves));
        }
        all.push(entry(
            "note",
            "Add note…",
            Box::new(move |page, window, cx| page.notes(id, window, cx)),
        ));
        let label = if mutes { "Mute this rule" } else { "Unmute this rule" };
        let mute = entry("mute", label, Box::new(move |page, _, cx| page.mutes(rule.clone(), mutes, cx)));
        all.push(mute.off(self.is_off(&alarm.rule, cx)));
        all.push(entry(
            "changes",
            "Show history",
            Box::new(move |page, window, cx| page.opens(id, window, cx)),
        ));
        all
    }
}

impl List {
    /// The title with a dot before it while nobody has acknowledged it, and what else is so behind it.
    fn title(&self, alarm: &Alarm, place: u64, cx: &App) -> AnyElement {
        let t = Theme::get(cx);
        let mark = waits(alarm).then(|| {
            div()
                .id(("waits", place as usize))
                .debug_selector(move || format!("waits-{place}"))
                .child(dot(t.accent.text, true))
                .tooltip(tip("Not acknowledged"))
        });
        let id = alarm.id;
        let short = also(alarm, true, &clock(cx));
        let also = (!short.is_empty()).then(|| said(t.text.label, short).flex_none().text_color(t.colors.text_muted));
        row(t.space.s2)
            .id(("title", place as usize))
            .debug_selector(move || format!("alarm-{id}"))
            .min_w(px(0.0))
            .tooltip(tip(self.text(place, "alarm", cx)))
            .child(div().flex_none().w(px(8.0)).children(mark))
            .child(
                text(t.text.body)
                    .debug_selector({
                        let title = alarm.title.clone();
                        move || format!("title {title}")
                    })
                    .min_w(px(0.0))
                    .truncate()
                    .child(alarm.title.clone()),
            )
            .children(also)
            .into_any_element()
    }

    fn buttons(&self, alarm: &Alarm, cx: &App) -> AnyElement {
        let id = alarm.id;
        let does = |does: Does| {
            let page = self.page.clone();
            move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
                gpui::if_there(page.update(cx, |page, cx| does(page, window, cx)));
            }
        };
        let named = |name: &str| SharedString::from(format!("{name}-{id}"));
        let acknowledge = IconButton::new(named("acknowledge"), IconName::Check, "Acknowledge")
            .off(!waits(alarm) || self.is_off(&acknowledging(id), cx))
            .on_click(does(Box::new(move |page, _, cx| page.acknowledges(vec![id], cx))));
        let (_, label, _, hour) = SHELVES[0];
        let shelve = IconButton::new(named("shelve"), IconName::Pause, label)
            .off(self.is_off(&shelving(id), cx))
            .on_click(does(Box::new(move |page, _, cx| page.shelves(id, hour, cx))));
        row(Theme::get(cx).space.s1)
            // The row must not take it as its own click, which opens the details.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(acknowledge)
            .child(shelve)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_are_sorted_as_a_person_reads_them() {
        assert_eq!(by_name("busy", "Low disk"), Ordering::Less, "small and capital letters are one");
        assert_eq!(by_name("LOW", "low"), Ordering::Equal);
    }
}
