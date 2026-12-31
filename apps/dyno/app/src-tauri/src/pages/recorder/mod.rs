//! What the computer did in the last ten minutes, second by second: saved when an alarm is raised or when the person wants it.
//!
//! The agent records and saves. The page shows a capture, and the person chooses a moment in it.

use super::lines::answered;
use super::parts::{card, column, heading, note, row, said, title, Tone};
use super::saved;
use super::told::{switch, Does, Told};
use super::words::{memory, moment, percent};
use crate::data::{self, Asked, Came, Counts, From, How, Question};
use dyno_core::protocol::{Reply, Request};
use dyno_core::recorder::{RecorderSample, RecorderSnapshot, RecorderSnapshotInfo, MAX_SNAPSHOTS};
use dyno_core::settings::Settings;
use gpui::button::{Button, Kind};
use gpui::chart::{Axis, Chart, Data, Measure, Scale};
use gpui::component::scroll::ScrollableElement;
use gpui::number::{Region, Thousand};
use gpui::theme::Theme;
use gpui::{div, px, AnyElement, AppContext, Context, Div, Entity, IntoElement, ParentElement, Render, Styled, Subscription, Task, Window};
use jiff::tz::TimeZone;
use model::{clock, lines, moved, peak, read, sample, shown, size, Of, CHARTS};
use paddock_desktop::state::Instead;
use std::time::Duration;

mod model;
#[cfg(test)]
mod tests;

/// An alarm can save a capture at any time, and nobody tells the page.
const EACH: Duration = Duration::from_secs(15);

/// The saved captures.
#[derive(Debug, Clone, PartialEq)]
struct Captures;

impl Question for Captures {
    type Answer = Vec<RecorderSnapshotInfo>;
    const COUNTS: Counts = Counts::each(EACH);

    fn how(&self) -> How<Self::Answer> {
        How::Ask(Request::RecorderSnapshots, |reply| match reply {
            Reply::RecorderSnapshots(list) => Some(list),
            _ => None,
        })
    }

    fn words(&self, _: &Region) -> String {
        "the saved captures".into()
    }

    fn from(_: &Self::Answer) -> From {
        From::Asked
    }
}

/// One of them, with all that was recorded.
#[derive(Debug, Clone, PartialEq)]
struct Capture(u64);

impl Question for Capture {
    type Answer = RecorderSnapshot;
    // What was recorded stays as it is.
    const COUNTS: Counts = Counts::Once;

    fn how(&self) -> How<RecorderSnapshot> {
        How::Ask(Request::RecorderSnapshot { id: self.0 }, |reply| match reply {
            Reply::RecorderSnapshot(capture) => Some(*capture),
            _ => None,
        })
    }

    fn words(&self, _: &Region) -> String {
        "the capture".into()
    }

    fn from(_: &RecorderSnapshot) -> From {
        From::Asked
    }
}

/// The page.
pub struct Recorder {
    captures: Entity<Asked<Captures>>,
    capture: Entity<Asked<Capture>>,
    settings: Entity<Told<Settings>>,
    /// The capture that the person chose. `None`: the newest.
    chosen: Option<u64>,
    /// Whether the chosen one stood in the list, and whether it went since.
    listed: bool,
    gone: bool,
    /// The time of all charts, with the moment that the person chose.
    axis: Entity<Axis>,
    charts: [Entity<Chart>; 5],
    captures_now: Does,
    switches: Does,
    _asks: Task<()>,
    _hears: [Subscription; 4],
    _hears_capture: [Subscription; 2],
}

impl Recorder {
    /// The page with the newest capture.
    pub fn new(cx: &mut Context<Self>) -> Self {
        let (captures, capture) = (Asked::<Captures>::kept(cx), cx.new(Asked::<Capture>::new));
        captures.update(cx, |captures, cx| {
            if captures.chosen().is_some() {
                captures.again_quietly(cx);
            } else {
                captures.ask(Captures, cx);
            }
        });
        let settings = Told::<Settings>::kept(cx);
        let axis = cx.new(|_| Axis::new(0, 1).choosing());
        let charts = CHARTS.map(|(of, name)| {
            let chart = |cx: &mut Context<Chart>| Chart::new(name, axis.clone(), cx);
            cx.new(|cx| match of {
                Of::Processor => chart(cx).scale(Scale::Zero(Some(100.0))).measure(Measure::percent()),
                Of::Memory => chart(cx).measure(Measure::bytes(Thousand::Memory, "")),
                Of::Disk | Of::Network => chart(cx).measure(Measure::bytes(Thousand::Memory, "/s")),
                Of::Cores => chart(cx).scale(Scale::Zero(Some(100.0))).measure(Measure::percent()).heat(),
            })
        });
        let mut page = Self {
            _asks: Self::looks(cx),
            _hears: [
                cx.observe(&captures, |_, _, cx| cx.notify()),
                cx.subscribe(&captures, |page: &mut Self, _, _: &Came, cx| page.opens(cx)),
                cx.observe(&settings, |_, _, cx| cx.notify()),
                cx.observe(&axis, |page: &mut Self, _, cx| page.points(cx)),
            ],
            _hears_capture: Self::hears(&capture, cx),
            captures,
            capture,
            settings,
            chosen: None,
            listed: false,
            gone: false,
            axis,
            charts,
            captures_now: Does::default(),
            switches: Does::default(),
        };
        page.opens(cx);
        page
    }

    fn looks(cx: &Context<Self>) -> Task<()> {
        cx.spawn(async move |page, cx| loop {
            cx.background_executor().timer(EACH).await;
            let asks = |page: &mut Self, cx: &mut Context<Self>| page.captures.update(cx, |captures, cx| captures.again_quietly(cx));
            if page.update(cx, asks).is_err() {
                // The page is closed.
                return;
            }
        })
    }

    fn hears(capture: &Entity<Asked<Capture>>, cx: &mut Context<Self>) -> [Subscription; 2] {
        [
            cx.observe(capture, |_, _, cx| cx.notify()),
            cx.subscribe(capture, |page: &mut Self, _, _: &Came, cx| page.sees(cx)),
        ]
    }

    /// The capture that is to be shown, asked for once. The one before goes, so that it never stands under the name of another.
    fn opens(&mut self, cx: &mut Context<Self>) {
        let Some(list) = answered(&self.captures, cx) else { return };
        let is_there = self.chosen.is_some_and(|id| list.iter().any(|info| info.id == id));
        let first = shown(list, self.chosen);
        if self.listed && !is_there {
            (self.chosen, self.gone) = (None, true);
        }
        self.listed = is_there;
        let Some(id) = first else { return };
        if self.capture.read(cx).chosen() != Some(&Capture(id)) {
            self.capture = cx.new(Asked::new);
            self._hears_capture = Self::hears(&self.capture, cx);
            self.capture.update(cx, |capture, cx| capture.ask(Capture(id), cx));
        }
    }

    fn chooses(&mut self, id: u64, cx: &mut Context<Self>) {
        (self.chosen, self.listed, self.gone) = (Some(id), false, false);
        self.opens(cx);
        cx.notify();
    }

    /// Another capture came: all of its time is seen, and its busiest second is chosen.
    fn sees(&mut self, cx: &mut Context<Self>) {
        let Some(capture) = answered(&self.capture, cx) else {
            return;
        };
        let samples = &capture.samples;
        let (Some(first), Some(last)) = (samples.first(), samples.last()) else {
            return;
        };
        let (first, last) = (first.at.millis(), last.at.millis());
        let (peak, data) = (peak(samples), CHARTS.map(|(of, _)| lines(of, samples)));
        for (chart, lines) in self.charts.iter().zip(data) {
            chart.update(cx, |chart, cx| chart.set(Data::Lines(lines), cx));
        }
        self.axis.update(cx, |axis, cx| {
            axis.set_whole(first, last);
            axis.show_whole();
            axis.point_to(None);
            axis.choose(peak);
            cx.notify();
        });
    }

    /// The person chose a moment or shows another part of the time.
    fn points(&mut self, cx: &mut Context<Self>) {
        let Some(capture) = answered(&self.capture, cx) else {
            return;
        };
        let axis = self.axis.read(cx);
        let Some(at) = axis.chosen() else { return };
        if let Some(inside) = moved(&capture.samples, at, axis.seen()) {
            return self.axis.update(cx, |axis, cx| {
                axis.choose(Some(inside));
                cx.notify();
            });
        }
        cx.notify();
    }

    /// Saves the last ten minutes, unless that is on its way.
    pub(super) fn captures(&mut self, cx: &mut Context<Self>) {
        if self.captures_now.begins() {
            let read = |reply| match reply {
                Reply::Captured(info) => Some(info.id),
                _ => None,
            };
            let begun = data::act(Request::Capture, read, cx);
            let then = |page: &mut Self, outcome: data::Outcome<u64>, cx: &mut Context<Self>| {
                // at once: which capture is chosen; why it didn't work stands on the page already
                if let Ok(id) = outcome.into_result() {
                    (page.chosen, page.listed, page.gone) = (Some(id), false, false);
                    page.captures.update(cx, |captures, cx| captures.again(cx));
                }
            };
            Does::waits(begun, |page: &mut Self| &mut page.captures_now, then, cx);
        }
    }

    fn records(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.switches.begins() {
            let change = move |settings: &mut Settings| {
                settings.flight_recorder = on;
                Ok(())
            };
            Does::waits(saved::change(change, cx), |page: &mut Self| &mut page.switches, |_, _, _| {}, cx);
        }
    }

    fn head(&self, cx: &Context<Self>) -> Div {
        let t = Theme::get(cx);
        let about = "The last ten minutes, second by second. They are saved when an alarm is raised or when you capture them.";
        // now: what the button does
        let now = Button::new("capture", Kind::Main, "Capture now")
            .off(self.captures_now.now)
            .on_click(cx.listener(|page, _, _, cx| page.captures(cx)));
        let problem = |id, does: &Does| does.problem.clone().map(|why| note(id, Tone::Danger, why, cx));
        column(t.space.s2)
            .flex_none()
            .child(
                row(t.space.s3)
                    .flex_wrap()
                    .child(heading("Flight recorder", about, cx).flex_1())
                    .child(now),
            )
            .child(
                self.settings
                    .read(cx)
                    .live
                    .draw("recording", |settings| self.recording(settings.flight_recorder, cx), cx),
            )
            .children(problem("capture-problem", &self.captures_now))
            .children(problem("recording-problem", &self.switches))
    }

    fn recording(&self, on: bool, cx: &Context<Self>) -> Div {
        let change = cx.listener(|page: &mut Self, on: &bool, _, cx| page.records(*on, cx));
        let words = "Recording is off, so an alarm can't save the minutes before it, and there is nothing to capture.";
        column(Theme::get(cx).space.s2)
            .child(
                div()
                    .max_w(px(360.0))
                    .child(switch("record", "Record continuously", "", (on, self.switches.now), change, cx)),
            )
            .children((!on).then(|| note("not-recording", Tone::Info, words, cx)))
    }

    fn saved(&self, captures: &[RecorderSnapshotInfo], cx: &Context<Self>) -> Div {
        let (t, region, zone) = (Theme::get(cx), Region::get(cx), TimeZone::system());
        let now = data::standing(cx).time();
        let shown = shown(captures, self.chosen);
        let mut newest: Vec<_> = captures.iter().collect();
        newest.sort_by_key(|info| std::cmp::Reverse((info.at, info.id)));
        let lines = newest.into_iter().map(|info| {
            let id = info.id;
            let choose = cx.listener(move |page: &mut Self, _, _, cx| page.chooses(id, cx));
            column(px(0.0))
                .child(
                    row(px(0.0)).child(
                        Button::new(("captured", id as usize), Kind::Quiet, moment(info.at, now, &zone, region))
                            .chosen(shown == Some(id))
                            .on_click(choose),
                    ),
                )
                .child(
                    column(px(0.0))
                        .px(t.space.s3)
                        .child(said(t.text.label, info.reason.label()))
                        .child(said(t.text.label, size(info, region)).text_color(t.colors.text_muted)),
                )
        });
        let gone = "The capture that you had open is no longer kept. This is the newest one.";
        let keeps = format!("Dyno keeps the last {MAX_SNAPSHOTS}. An older one goes when a new one comes.");
        card(cx)
            .w(px(260.0))
            .flex_none()
            .child(title("Saved captures", cx))
            .child(said(t.text.label, keeps).text_color(t.colors.text_muted))
            .children(self.gone.then(|| note("capture-gone", Tone::Info, gone, cx)))
            .children(lines)
    }

    fn timeline(&self, capture: &RecorderSnapshot, cx: &Context<Self>) -> AnyElement {
        let (t, region) = (Theme::get(cx), Region::get(cx));
        let Some(at) = self.axis.read(cx).chosen().and_then(|at| sample(&capture.samples, at)) else {
            return Instead::nothing("no-readings", "Nothing was recorded in it", "Choose another capture.").into_any_element();
        };
        let muted = t.colors.text_muted;
        let charts = CHARTS.into_iter().zip(&self.charts).map(|((of, name), chart)| {
            let cores = at.cpu_cores.len() as f32;
            let high = if of == Of::Cores {
                px((cores * 8.0).clamp(110.0, 260.0))
            } else {
                px(130.0)
            };
            let head = row(t.space.s3)
                .child(said(t.text.body, name).font_weight(gpui::FontWeight::MEDIUM))
                .child(div().flex_1())
                .child(said(t.text.body, read(of, at, region)).text_color(muted));
            column(px(0.0))
                .flex_none()
                .child(head)
                .child(div().h(high).flex_none().child(chart.clone()))
        });
        let peak = peak(&capture.samples);
        let jump = Button::new("to-peak", Kind::Quiet, "Go to the busiest second").on_click(cx.listener(move |page, _, _, cx| {
            page.axis.update(cx, |axis, cx| {
                if let Some(peak) = peak {
                    axis.choose(Some(peak));
                    axis.point_at(peak);
                }
                cx.notify();
            });
        }));
        let when = format!(
            "At {}, processor {}",
            clock(at.at, &TimeZone::system(), region),
            read(Of::Processor, at, region)
        );
        let busy = card(cx)
            .child(
                row(t.space.s3)
                    .flex_wrap()
                    .child(title("Who was busiest", cx))
                    .child(said(t.text.body, when).text_color(muted))
                    .child(div().flex_1())
                    .child(jump),
            )
            .child(Self::programs(at, cx));
        let help = "Click in a chart to choose a moment. The wheel shows a shorter time, and a drag with Shift chooses a part.";
        column(t.space.s3)
            .children(charts)
            .child(said(t.text.label, help).text_color(muted))
            .child(busy)
            .into_any_element()
    }

    /// Who was busiest in that second: five programs at most.
    fn programs(at: &RecorderSample, cx: &Context<Self>) -> Div {
        let (t, region) = (Theme::get(cx), Region::get(cx));
        if at.top.is_empty() {
            return said(t.text.body, "No program was recorded for this second.").text_color(t.colors.text_muted);
        }
        let number = |words: String| said(t.text.body, words).w(px(100.0)).flex_none().text_right();
        column(t.space.s1).children(at.top.iter().map(|program| {
            row(t.space.s3)
                .child(said(t.text.body, program.name.clone()).flex_1().min_w(px(0.0)).truncate())
                .child(number(percent(program.cpu.into(), region)))
                .child(number(memory(program.memory, region)))
        }))
    }

    fn both(&self, captures: &[RecorderSnapshotInfo], cx: &Context<Self>) -> AnyElement {
        if captures.is_empty() {
            // now: the name of the button
            let words = "Choose \"Capture now\", or wait: Dyno saves the last ten minutes when an alarm is raised.";
            return Instead::nothing("no-captures", "Nothing saved yet", words).into_any_element();
        }
        let shows = self.capture.read(cx).draw("timeline", |capture| self.timeline(capture, cx), cx);
        let inside = row(Theme::get(cx).space.s4)
            .items_start()
            .child(self.saved(captures, cx))
            .child(div().flex_1().min_w(px(320.0)).child(shows));
        div().size_full().overflow_y_scrollbar().child(inside).into_any_element()
    }
}

impl Render for Recorder {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        let drawn = self.captures.read(cx).draw("captures", |captures| self.both(captures, cx), cx);
        column(t.space.s3)
            .size_full()
            .p(t.space.s4)
            .child(self.head(cx))
            .child(div().flex_1().min_h(px(0.0)).child(drawn))
    }
}
