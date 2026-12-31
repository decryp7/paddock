//! What happened to the alarms, the newest first.

use super::asks::{hears, Changes, Follows, MOST_CHANGES};
use super::list::{clock, own_rules};
use super::model::change;
use crate::pages::lines::{answered, fixed, list, number, wide, words, Holds, Line, List};
use crate::pages::parts::{column, said};
use crate::pages::told::{Newer, Told};
use dyno_core::alarms::names;
use dyno_core::alarms::AlarmChange;
use dyno_core::settings::Settings;
use gpui::number::Region;
use gpui::table::{Order, Sort};
use gpui::theme::Theme;
use gpui::{div, px, Context, Entity, IntoElement, ParentElement, Render, Styled, Subscription, Window};
use paddock_desktop::state::Instead;

/// The tab.
pub(super) struct History {
    pub(super) changes: Entity<Follows<Changes>>,
    pub(super) table: List,
    /// The rows that the table has. It gets others only when they differ: it forgets the selected row then.
    lines: Vec<Line>,
    settings: Entity<Told<Settings>>,
    _sees: [Subscription; 2],
    _hears: Subscription,
}

impl History {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let columns = vec![
            fixed("when", "When", 130.0).always().sorts(Order::Down),
            fixed("change", "Change", 180.0).sorts(Order::Up),
            wide("alarm", "Alarm", 2.0).always().sorts(Order::Up),
            wide("rule", "Rule", 1.0).sorts(Order::Up).from_width(800.0),
        ];
        let newest = Sort {
            column: "when",
            order: Order::Down,
        };
        let table = list(columns, Some(newest), "No change of an alarm is kept.", cx);
        let changes = Follows::shared(Changes(None), cx);
        let settings = Told::<Settings>::kept(cx);
        let mut tab = Self {
            _hears: cx.subscribe(&settings, |tab: &mut Self, _, _: &Newer, cx| tab.came(cx)),
            settings,
            _sees: hears(&changes, Self::came, cx),
            changes,
            table,
            lines: Vec::new(),
        };
        tab.came(cx);
        tab
    }

    fn came(&mut self, cx: &mut Context<Self>) {
        let Some(changes) = answered(&self.changes.read(cx).asked, cx) else {
            return;
        };
        let (clock, own) = (clock(cx), own_rules(&self.settings, cx));
        let line = |c: &AlarmChange| {
            vec![
                number(c.at.millis() as f64, |_| clock.at(c.at)),
                words(change(c)),
                words(c.alarm.title.clone()),
                words(names::of_rule(&c.alarm.rule, &own)),
            ]
        };
        let lines: Vec<Line> = changes.iter().map(line).collect();
        if self.lines != lines {
            self.lines.clone_from(&lines);
            self.table.holds_lines(lines, cx);
        }
    }
}

impl Render for History {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        let body = |changes: &Vec<AlarmChange>| {
            if changes.is_empty() {
                let none = Instead::nothing("no-history", "No alarm history yet", "What happens to alarms is listed here.");
                return none.into_any_element();
            }
            let cut = (changes.len() >= MOST_CHANGES).then(|| {
                let words = format!("The last {} changes.", Region::get(cx).number(MOST_CHANGES as f64, 0));
                said(t.text.label, words).flex_none().text_color(t.colors.text_muted)
            });
            let table = div()
                .flex_1()
                .min_h(px(0.0))
                .rounded(t.radius.card)
                .overflow_hidden()
                .border_1()
                .border_color(t.colors.hairline)
                .bg(t.colors.surface_1)
                .child(self.table.clone());
            column(t.space.s2).size_full().child(table).children(cut).into_any_element()
        };
        self.changes.read(cx).asked.read(cx).draw("alarm-history", body, cx)
    }
}
