//! How long this computer was on and asleep, and an estimate of the energy.

use super::energy_model::{columns, from, has_some, lines, own_numbers, processor, totals, RANGES};
use super::{facts, last_sent, off_in_settings, Newer, Told};
use crate::data::{Asked, Came, Counts, From, How, Question};
use crate::pages::lines::{answered, fixed, list, wide, Holds, List};
use crate::pages::parts::{card, column, row, said, title};
use crate::pages::source::source;
use dyno_core::power::energy::{EnergyReport, EnergySettings};
use dyno_core::protocol::{Reply, Request};
use dyno_core::settings::Settings;
use dyno_core::time::DAY;
use gpui::button::{Button, Kind};
use gpui::chart::{Axis, Chart, Data, Measure, Scale};
use gpui::component::scroll::ScrollableElement;
use gpui::number::Region;
use gpui::theme::Theme;
use gpui::{div, px, AnyElement, App, AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Subscription, Window};
use jiff::tz::TimeZone;
use paddock_desktop::settings;
use paddock_desktop::state::Instead;

/// The report over so many days.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Days(u32);

impl Question for Days {
    type Answer = EnergyReport;
    const COUNTS: Counts = Counts::Once;

    fn how(&self) -> How<EnergyReport> {
        How::Ask(Request::EnergyReport { days: self.0 }, |reply| match reply {
            Reply::Energy(report) => Some(*report),
            _ => None,
        })
    }

    fn words(&self, _: &Region) -> String {
        format!("the last {} days", self.0)
    }

    fn from(_: &EnergyReport) -> From {
        From::Asked
    }
}

/// The tab.
pub(super) struct Energy {
    read: Entity<Asked<Days>>,
    settings: Entity<Told<Settings>>,
    /// The person's numbers.
    own: Option<EnergySettings>,
    /// The numbers changed while a report was on its way. Nobody can tell which ones it has, so it is asked for once more.
    crossed: bool,
    axis: Entity<Axis>,
    chart: Entity<Chart>,
    days: List,
    _hears: [Subscription; 3],
}

impl Energy {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let (read, settings) = (Asked::<Days>::kept(cx), Told::<Settings>::kept(cx));
        read.update(cx, |read, cx| match read.chosen() {
            Some(_) => read.again_quietly(cx),
            None => read.ask(Days(RANGES[1].0), cx),
        });
        let axis = cx.new(|_| Axis::new(0, DAY));
        let hours = Measure::unit("h");
        let chart = cx.new(|cx| {
            Chart::new("Hours per day", axis.clone(), cx)
                .scale(Scale::Zero(Some(24.0)))
                .measure(hours)
        });
        let time = |id, name| fixed(id, name, 110.0).number();
        let days = vec![
            wide("day", "Day", 1.0).always(),
            time("on", "On"),
            time("asleep", "Asleep"),
            time("not-seen", "Not seen").from_width(560.0),
            time("energy", "Energy (estimated)").from_width(480.0),
            time("cost", "Cost").from_width(680.0),
            time("co2", "CO₂").from_width(780.0),
        ];
        let mut tab = Self {
            days: list(days, None, "", cx),
            _hears: [
                cx.subscribe(&read, |tab, _, _: &Came, cx| {
                    tab.asks_anew(cx);
                    tab.sees(cx);
                }),
                cx.observe(&read, |_, _, cx| cx.notify()),
                cx.subscribe(&settings, |tab, _, _: &Newer, cx| tab.numbers(cx)),
            ],
            own: None,
            crossed: false,
            read,
            settings,
            axis,
            chart,
        };
        tab.numbers(cx);
        tab.sees(cx);
        tab
    }

    /// The person's numbers changed, so the figures of the report are old.
    fn numbers(&mut self, cx: &mut Context<Self>) {
        // at once: whether the report is asked for again
        let own = last_sent(&self.settings.read(cx).live).map(|s| s.power.energy.clone());
        if own.is_some() && own != self.own {
            self.own = own;
            self.crossed = true;
            self.asks_anew(cx);
            cx.notify();
        }
    }

    fn asks_anew(&mut self, cx: &mut Context<Self>) {
        if self.crossed && !self.read.read(cx).is_asking() {
            self.crossed = false;
            self.read.update(cx, |read, cx| read.again_quietly(cx));
        }
    }

    fn sees(&mut self, cx: &mut Context<Self>) {
        let zone = TimeZone::system();
        let Some(report) = answered(&self.read, cx) else { return };
        let lines = lines(report, &zone, Region::get(cx));
        let data = Data::Lines(columns(&report.days).into());
        let first = report.totals.day_start.millis();
        let last = report.days.last().map_or(first, |day| day.day_start.millis()) + DAY;
        self.days.holds_lines(lines, cx);
        self.chart.update(cx, |chart, cx| chart.set(data, cx));
        self.axis.update(cx, |axis, cx| {
            axis.set_whole(first, last);
            axis.show_whole();
            cx.notify();
        });
        cx.notify();
    }

    fn report(&self, report: &EnergyReport, cx: &App) -> AnyElement {
        let (t, region) = (Theme::get(cx), Region::get(cx));
        let chosen = self.read.read(cx).chosen().map(|days| days.0);
        let ranges = RANGES.map(|(days, name)| {
            let read = self.read.clone();
            Button::new(("range", days as usize), Kind::Ordinary, name)
                .chosen(chosen == Some(days))
                .on_click(move |_, _, cx| read.update(cx, |read, cx| read.ask(Days(days), cx)))
        });
        let open =
            Button::new("open-energy-settings", Kind::Quiet, "Open settings").on_click(|_, _, cx| drop(settings::show_at("energy", cx)));
        let head = row(t.space.s2)
            .flex_none()
            .flex_wrap()
            .children(ranges)
            .child(div().flex_1())
            .child(open)
            .child(self.read.read(cx).refresh("read-energy"));
        let quiet = |words: String| said(t.text.label, words).text_color(t.colors.text_muted);
        let inside = if !report.enabled {
            let words = "The energy log is off. Turn it on in the settings, and Dyno notes when this computer is on or asleep.";
            column(t.space.s3).child(off_in_settings(words, "energy", cx))
        } else if !has_some(report) {
            let words = "Dyno notes when it starts and stops, and when the computer sleeps or wakes. Come back after a day or two.";
            column(t.space.s3)
                .child(head)
                .child(Instead::nothing("no-energy", "Nothing recorded yet", words))
        } else {
            let read = self.read.clone();
            let again = move |cx: &mut App| read.update(cx, |read, cx| read.again(cx));
            let via = source("energy-source", &report.cpu_via, None, again, cx);
            let own = self.own.as_ref().and_then(|own| own_numbers(own, region));
            column(t.space.s3)
                .child(head)
                .child(
                    card(cx)
                        .child(facts(totals(report, region), cx))
                        .child(quiet(from(report).into()))
                        .children(own.map(quiet))
                        .children(processor(report, region).map(quiet))
                        .children(via),
                )
                .child(title("Hours per day", cx))
                .child(div().h(px(240.0)).flex_none().child(self.chart.clone()))
                .child(quiet("What is missing from a day is time that Dyno did not see.".into()))
                .child(title("By day", cx))
                .child(div().h(self.days.read(cx).whole_height(cx)).flex_none().child(self.days.clone()))
        };
        div().size_full().overflow_y_scrollbar().child(inside).into_any_element()
    }
}

impl Render for Energy {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let drawn = self.read.read(cx).draw("energy", |report| self.report(report, cx), cx);
        div().size_full().flex().flex_col().child(drawn)
    }
}
