//! The two charts with a time axis: the history, and the free space of a drive. Each keeps its zoom while the readings are renewed.

use super::model::{chosen_drive, restarts};
use super::source::Source;
use crate::data;
use dyno_core::forecast::{DiskTrend, Forecast};
use dyno_core::history::HistoryRange;
use dyno_core::protocol::{History, TimelineEventKind};
use gpui::chart::{Axis, Chart, Data, Line, Mark, MarkKind, Measure, Reading, Scale, Style};
use gpui::number::Thousand;
use gpui::{AppContext, Context, Entity, IntoElement, Render, Window};
use jiff::tz::TimeZone;
use std::rc::Rc;

const DAY: f64 = 86_400_000.0;
/// The line has a gap when so many readings in a row are missing: the computer was off or slept.
const MISSING: i64 = 3;
/// The kinds of marks, in the order of the chart's.
const KINDS: [TimelineEventKind; 3] = [TimelineEventKind::Alert, TimelineEventKind::Boot, TimelineEventKind::Network];

/// What a chart shows of the history.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Of {
    /// The load and the memory, with what has happened.
    Load,
    /// The free space of the chosen drive.
    Free,
}

/// A chart that takes the history of the range that the person chose.
pub(super) struct Past {
    of: Of,
    chart: Entity<Chart>,
    /// What stands in the chart now: the history with its range, and the drive.
    now: Option<(Rc<History>, HistoryRange, Option<String>)>,
}

impl Past {
    pub fn new(of: Of, zone: &TimeZone, source: &Entity<Source>, cx: &mut Context<Self>) -> Self {
        let axis = cx.new(|_| Axis::new(0, 1).in_zone(zone.clone()));
        let chart = cx.new(|cx| match of {
            Of::Load => Chart::new("Processor and memory", axis, cx)
                .scale(Scale::Zero(Some(100.0)))
                .measure(Measure::percent())
                .kinds(kinds()),
            Of::Free => Chart::new("Free space", axis, cx).measure(Measure::bytes(Thousand::Storage, "")),
        });
        let mut this = Self { of, chart, now: None };
        this.take(source, cx);
        cx.observe(source, |this, source, cx| this.take(&source, cx)).detach();
        this
    }

    /// The history as it is now. The part that the person zoomed to stays, unless they chose another range or drive.
    fn take(&mut self, source: &Entity<Source>, cx: &mut Context<Self>) {
        let known = &source.read(cx).known;
        let (range, drive) = (known.chosen.range, known.chosen.drive.clone());
        // The widget around the chart says when it is an old one.
        let Some(history) = data::all(known.history()).shows(&data::standing(cx)).however_old() else {
            return;
        };
        let history = history.clone();
        let chosen = |r: HistoryRange, d: &Option<String>| r == range && *d == drive;
        if self.now.as_ref().is_some_and(|(h, r, d)| Rc::ptr_eq(h, &history) && chosen(*r, d)) {
            return;
        }
        let another = self.now.as_ref().is_none_or(|(_, r, d)| !chosen(*r, d));
        let (lines, marks, to) = match self.of {
            Of::Load => (load(&history), marks(&history), history.to.millis()),
            Of::Free => {
                let lines = chosen_drive(&history, drive.as_deref()).map(free).unwrap_or_default();
                let to = lines.iter().filter_map(|l| Some(l.last()?.at)).fold(history.to.millis(), i64::max);
                (lines, Vec::new(), to)
            }
        };
        self.chart.update(cx, |chart, cx| {
            chart.axis().clone().update(cx, |axis, cx| {
                axis.set_whole(history.from.millis(), to);
                if another {
                    axis.show_whole();
                }
                cx.notify();
            });
            chart.set(Data::Lines(lines), cx);
            chart.set_marks(marks, cx);
        });
        self.now = Some((history, range, drive));
        cx.notify();
    }

    #[cfg(test)]
    pub fn chart(&self) -> &Entity<Chart> {
        &self.chart
    }
}

impl Render for Past {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.chart.clone()
    }
}

fn kinds() -> Vec<MarkKind> {
    let kind = |kind: &TimelineEventKind| match kind {
        TimelineEventKind::Alert => MarkKind {
            name: "Alert".into(),
            color: |c| c.danger,
        },
        TimelineEventKind::Boot => MarkKind {
            name: "Restart".into(),
            color: |c| c.chart_4,
        },
        TimelineEventKind::Network => MarkKind {
            name: "Network change".into(),
            color: |c| c.chart_7,
        },
    };
    KINDS.iter().map(kind).collect()
}

fn load(history: &History) -> Vec<Line> {
    // The history without a point is an empty chart, which says so.
    if history.points.is_empty() {
        return Vec::new();
    }
    let line = |name, value: fn(&dyno_core::history::HistoryPoint) -> f32| {
        let readings = history.points.iter().map(|p| Reading::new(p.at.millis(), f64::from(value(p))));
        Line::new(name, readings.collect()).gap_after(history.resolution_ms * MISSING)
    };
    vec![line("CPU", |p| p.cpu).style(Style::Area), line("Memory", |p| p.memory)]
}

fn marks(history: &History) -> Vec<Mark> {
    let place = |kind| KINDS.iter().position(|k| *k == kind);
    let mark = |e: &dyno_core::protocol::TimelineEvent| {
        Some(Mark {
            at: e.at.millis(),
            kind: place(e.kind)?,
            name: e.label.clone().into(),
        })
    };
    let happened = history.events.iter().filter(|e| e.kind != TimelineEventKind::Boot).filter_map(mark);
    let restart = |at| {
        Some(Mark {
            at,
            kind: place(TimelineEventKind::Boot)?,
            name: "The computer was started".into(),
        })
    };
    happened.chain(restarts(history).filter_map(restart)).collect()
}

/// What was free, and where that leads to. The way to a day far away is shown only so far that the past can still be seen.
fn free(trend: &DiskTrend) -> Vec<Line> {
    let readings: Vec<_> = trend.points.iter().map(|p| Reading::new(p.at.millis(), p.free as f64)).collect();
    let (first, last) = (readings.first().copied(), readings.last().copied());
    let mut lines = vec![Line::new("Free", readings).style(Style::Area)];
    if let (Forecast::FullInDays(days), Some(first), Some(last)) = (trend.forecast, first, last) {
        let left = (f64::from(days) * DAY).max(1.0);
        let shown = left.min((last.at - first.at).max(1) as f64 * 3.0);
        let then = last.value.map(|v| v * (1.0 - shown / left));
        lines.push(Line::new("At this pace", vec![last, Reading::new(last.at + shown as i64, then)]).style(Style::Dashed));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_core::forecast::DiskTrendPoint;
    use dyno_core::time::Timestamp;

    #[test]
    fn the_way_to_a_full_drive_leaves_room_for_the_past() {
        let trend = |days| DiskTrend {
            disk: "Main".into(),
            total: 1000,
            points: [(0, 900), (DAY as i64, 800)]
                .map(|(at, free)| DiskTrendPoint { at: Timestamp(at), free })
                .into(),
            forecast: Forecast::FullInDays(days),
        };
        let end = |days| free(&trend(days))[1].last().unwrap();
        assert_eq!(end(2.0), Reading::new(3 * DAY as i64, 0.0), "the day itself");
        assert_eq!(
            end(300.0),
            Reading::new(4 * DAY as i64, 800.0 * (1.0 - 3.0 / 300.0)),
            "only the way there"
        );
        let calm = DiskTrend {
            forecast: Forecast::NotFilling,
            ..trend(1.0)
        };
        assert_eq!(free(&calm).len(), 1);
    }

    #[test]
    fn the_history_has_its_two_lines_and_a_mark_for_each_event() {
        use dyno_core::protocol::{BootRecord, TimelineEvent};
        let event = |at, kind| TimelineEvent {
            at: Timestamp(at),
            kind,
            label: format!("at {at}"),
        };
        let start = |at| BootRecord {
            at: Timestamp(at),
            boot_secs: None,
            ready_secs: None,
        };
        let mut sample = dyno_platform::fake::quiet_sample(Timestamp(300));
        sample.cpu.total = 20.0;
        let mut history = History {
            range: HistoryRange::Day,
            from: Timestamp(100),
            to: Timestamp(300),
            resolution_ms: 100,
            points: vec![dyno_core::history::point_from(&sample)],
            events: vec![event(290, TimelineEventKind::Alert), event(150, TimelineEventKind::Network)],
            top_consumers: Vec::new(),
            disk_trends: Vec::new(),
            // One before the range.
            boots: [190, 50].map(start).into(),
            crashes: Vec::new(),
            core_points: Vec::new(),
        };
        let lines = load(&history);
        assert_eq!(lines.iter().map(|l| l.name.as_ref()).collect::<Vec<_>>(), ["CPU", "Memory"]);
        assert_eq!(lines[0].last(), Some(Reading::new(300, 20.0)));
        let names = kinds();
        let stand: Vec<_> = marks(&history)
            .into_iter()
            .map(|m| (m.at, names[m.kind].name.to_string(), m.name.to_string()))
            .collect();
        let want = [
            (290, "Alert", "at 290"),
            (150, "Network change", "at 150"),
            (190, "Restart", "The computer was started"),
        ];
        assert_eq!(stand, want.map(|(at, kind, name)| (at, kind.to_owned(), name.to_owned())));
        history.points.clear();
        assert!(load(&history).is_empty(), "the chart says that nothing was measured");
    }
}
