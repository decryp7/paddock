//! The place with the charts: two over the same time, a heat map, small ones, and those that have nothing to show.

use crate::card::{card, column, hero, row, text};
use gpui::chart::{Axis, Bar, Bars, Chart, Data, Line, Mark, MarkKind, Measure, Reading, Ring, Scale, Sparkline, Style};
use gpui::theme::Theme;
use gpui::{
    AppContext, Context, Div, Entity, InteractiveElement, IntoElement, ParentElement, Render, StatefulInteractiveElement, Styled, Window,
    div, px,
};
use jiff::tz::TimeZone;

const SECOND: i64 = 1000;
const MINUTE: i64 = 60 * SECOND;
const HOUR: i64 = 60 * MINUTE;
/// 28 December 2026, 08:00 in UTC.
const START: i64 = 1_798_444_800_000;
/// How many readings the first chart has, one per second.
pub const READINGS: i64 = 100_000;

/// The charts, all over the same 28 hours.
pub struct Charts {
    axis: Entity<Axis>,
    load: Entity<Chart>,
    heat: Entity<Chart>,
    cores: Entity<Chart>,
    /// One without readings, one with a single reading, and one whose sensor does not answer.
    rest: [(&'static str, Entity<Chart>); 3],
}

/// Values that go up and down and are the same each time: slow waves, with a small noise on top.
fn wave(n: i64, slow: f64, noise: f64) -> f64 {
    let grain = (n.wrapping_mul(7919) % 1009) as f64 / 1009.0;
    (n as f64 / slow).sin() * 0.5 + 0.5 + grain * noise
}

fn line(name: &str, count: i64, every: i64, value: impl Fn(i64) -> Option<f64>) -> Line {
    Line::new(
        name.to_owned(),
        (0..count).map(|n| Reading::new(START + n * every, value(n))).collect(),
    )
}

impl Charts {
    /// The charts with their readings.
    pub fn new(cx: &mut Context<Self>) -> Self {
        let axis = cx.new(|_| Axis::new(START, START + READINGS * SECOND).in_zone(TimeZone::UTC));
        let events = vec![
            MarkKind {
                name: "Alert".into(),
                color: |c| c.danger,
            },
            MarkKind {
                name: "Restart".into(),
                color: |c| c.text_muted,
            },
        ];
        let load = cx.new(|cx| {
            let chart = Chart::new("Processor", axis.clone(), cx).scale(Scale::Zero(Some(100.0)));
            let mut chart = chart.measure(Measure::percent()).kinds(events);
            // One second at full load in the middle of a calm hour: it is seen in the picture of the whole day.
            let all = |n| Some(if n == 61_000 { 99.0 } else { 12.0 + 34.0 * wave(n, 9000.0, 0.3) });
            let system = |n| Some(4.0 + 9.0 * wave(n, 5000.0, 0.4));
            let all = line("All programs", READINGS, SECOND, all).style(Style::Area);
            chart.set(Data::Lines(vec![all, line("System", READINGS, SECOND, system)]), cx);
            let mark = |hours: i64, kind, name: &'static str| Mark {
                at: START + hours * HOUR,
                kind,
                name: name.into(),
            };
            let marks = vec![
                mark(5, 0, "Processor above 90 %"),
                mark(12, 1, "The service started again"),
                mark(17, 0, "The disk is hot"),
            ];
            chart.set_marks(marks, cx);
            chart
        });
        let heat = cx.new(|cx| {
            let scale = Scale::Around { least: 20.0, most: 110.0 };
            let mut chart = Chart::new("Temperature", axis.clone(), cx)
                .scale(scale)
                .measure(Measure::unit("°C"));
            // The computer slept from 19:00 to 22:20: nothing was read then.
            let slept = |n: i64| (660..860).contains(&n);
            let cpu = |n| (!slept(n)).then(|| 52.0 + 21.0 * wave(n, 150.0, 0.2));
            let disk = |n| (!slept(n)).then(|| 38.0 + 6.0 * wave(n, 240.0, 0.1));
            let most = |n| (n > 900).then(|| 80.0 - (n - 900) as f64 * 0.01);
            let minutes = READINGS / 60;
            let lines = vec![
                line("Processor", minutes, MINUTE, cpu),
                line("Disk", minutes, MINUTE, disk),
                line("Expected", minutes, MINUTE, most).style(Style::Dashed),
            ];
            chart.set(Data::Lines(lines), cx);
            chart
        });
        let cores = cx.new(|cx| {
            let chart = Chart::new("Cores", axis.clone(), cx).heat().scale(Scale::Zero(Some(100.0)));
            let mut chart = chart.measure(Measure::percent());
            let core = |c: i64| {
                line(&format!("Core {}", c + 1), 166, 10 * MINUTE, move |n| {
                    (!(66..86).contains(&n)).then(|| (wave(n + c * 11, 12.0 + c as f64, 0.2) * 110.0 - 14.0 * c as f64).max(0.0))
                })
            };
            chart.set(Data::Lines((0..8).map(core).collect()), cx);
            chart
        });
        let mut small = |name: &'static str, data: Data| {
            let chart = cx.new(|cx| {
                let mut chart = Chart::new(name, axis.clone(), cx).measure(Measure::unit("W"));
                chart.set(data, cx);
                chart
            });
            (name, chart)
        };
        let rest = [
            small("Just started", Data::Lines(Vec::new())),
            small(
                "One reading",
                Data::Lines(vec![Line::new("Power", vec![Reading::new(START + 14 * HOUR, 42.0)])]),
            ),
            small("No answer", Data::Unknown("The sensor does not answer. Connect it again.".into())),
        ];
        Self {
            axis,
            load,
            heat,
            cores,
            rest,
        }
    }

    /// The time that all of them show.
    pub fn axis(&self) -> &Entity<Axis> {
        &self.axis
    }
}

impl Render for Charts {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let (c, gap) = (t.colors, t.density.card_gap);
        let wide = |title, id: &'static str, chart: &Entity<Chart>, height: f32| {
            let chart = div().debug_selector(|| id.into()).h(px(height)).child(chart.clone());
            card(title, cx).child(chart)
        };
        let part = |card: Div| card.flex_1().min_w(px(0.0));
        let rest = self
            .rest
            .iter()
            .map(|(name, chart)| part(card(name, cx).child(div().h(px(120.0)).child(chart.clone()))));
        let values = |slow: f64, gap: bool| -> Vec<_> {
            (0..60)
                .map(|n| (!gap || !(24..36).contains(&n)).then(|| wave(n, slow, 0.3)))
                .collect()
        };
        let spark = |id, name, slow, gap| {
            let line = Sparkline::new(id, name, values(slow, gap), 60).area();
            let word = text(t.text.label).text_color(c.text_muted).w(px(80.0)).child(name);
            row(t.space.s3).child(word).child(div().flex_1().h(px(28.0)).child(line))
        };
        let sparks = column(t.space.s2)
            .child(spark("spark-in", "Received", 6.0, false))
            .child(spark("spark-out", "Sent", 4.0, true));
        let ring = |id, name: &'static str, part: Option<f64>, says: &'static str, unit| {
            let ring = div().size(px(96.0)).child(Ring::new(id, name, part).child(hero(says, unit, cx)));
            column(t.space.s1)
                .items_center()
                .child(ring)
                .child(text(t.text.label).text_color(c.text_muted).child(name))
        };
        let rings = row(t.space.s6)
            .child(ring("ring-memory", "Memory", Some(0.72), "72", "%"))
            .child(ring("ring-battery", "Battery", None, "–", ""));
        let bars = Bars::new(
            "programs",
            vec![
                Bar::new("Compiler", 6.4, "6.4 GB"),
                Bar::new("A browser with many tabs open", 3.1, "3.1 GB"),
                Bar::new("Mail", 0.4, "0.4 GB"),
                Bar::unknown("Backup"),
            ],
        );
        div().id("charts").size_full().overflow_y_scroll().child(
            column(gap)
                .p(t.space.s6)
                .child(wide("Processor", "chart-load", &self.load, 200.0))
                .child(wide("Temperature", "chart-heat", &self.heat, 200.0))
                .child(wide("Cores", "chart-cores", &self.cores, 170.0))
                .child(
                    div()
                        .flex()
                        .gap(gap)
                        .child(part(card("Network", cx).child(sparks)))
                        .child(part(card("Now", cx).child(rings)))
                        .child(part(card("Memory", cx).child(bars))),
                )
                .child(div().flex().gap(gap).children(rest)),
        )
    }
}
