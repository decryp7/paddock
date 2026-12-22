//! The history chart: CPU and memory over a range, the events of the range on their own lane, a cursor with the values, zoom
//! with the wheel and pan with a drag.

use super::controls::{Look, button, check, icon, icon_button, segments};
use super::data::{Data, EventKind, History, HistoryPoint, Range};
use super::format;
use crate::axis::TimeAxis;
use crate::draw::{self, Anchor};
use crate::theme::{Pd, dyno};
use gpui::{
    App, Bounds, Context, Entity, EventEmitter, Hsla, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    ParentElement, Pixels, Render, ScrollEvent, SharedString, StatefulInteractiveElement, Styled, Window, canvas, div, point,
    prelude::FluentBuilder, px, size,
};
use gpui_kit::component::{h_flex, v_flex};
use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;

/// The user asks for another range, or for the same one again.
pub struct Wanted(pub Range);

pub const EVENT_KINDS: [(EventKind, &str); 3] = [
    (EventKind::Alert, "Alert"),
    (EventKind::Boot, "Restart"),
    (EventKind::Network, "Network"),
];

pub fn event_colour(kind: EventKind, t: &Pd) -> Hsla {
    match kind {
        EventKind::Alert => t.danger,
        EventKind::Boot => t.chart_4,
        EventKind::Network => t.chart_7,
    }
}

const LEFT: f32 = 40.0;
const RIGHT: f32 = 16.0;
const TOP: f32 = 34.0;
const BOTTOM: f32 = 58.0;

pub struct HistoryView {
    data: Entity<Data>,
    pub range: Range,
    pub axis: TimeAxis,
    pub hidden: HashSet<EventKind>,
    hover: Option<f32>,
    pan_from: Option<f32>,
    /// Where the plot was drawn last.
    plot: Rc<Cell<Bounds<Pixels>>>,
    /// The height of the chart, from the widget's rows.
    pub height: f32,
}

impl EventEmitter<Wanted> for HistoryView {}

fn axis_of(h: &History) -> TimeAxis {
    TimeAxis::new(h.from as f64, h.to as f64, 5.0 * 60_000.0)
}

impl HistoryView {
    pub fn new(data: Entity<Data>, cx: &mut Context<Self>) -> Self {
        let range = Range::Day;
        let axis = axis_of(data.read(cx).history(range));
        Self {
            data,
            range,
            axis,
            hidden: HashSet::new(),
            hover: None,
            pan_from: None,
            plot: Rc::default(),
            height: 146.0,
        }
    }

    pub fn show(&mut self, range: Range, cx: &mut Context<Self>) {
        self.range = range;
        self.axis = axis_of(self.data.read(cx).history(range));
        self.hover = None;
        cx.notify();
    }

    fn width(&self) -> f32 {
        self.plot.get().size.width.into()
    }

    /// The reading nearest to the cursor.
    pub fn under_cursor(&self, cx: &App) -> Option<HistoryPoint> {
        let at = self.axis.at(self.hover?, self.width());
        let points = &self.data.read(cx).history(self.range).points;
        let i = points.partition_point(|p| (p.at as f64) < at);
        let near = points[i.saturating_sub(1)..(i + 1).min(points.len())].iter();
        near.min_by(|a, b| (a.at as f64 - at).abs().total_cmp(&(b.at as f64 - at).abs()))
            .cloned()
    }

    fn moved(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let x = f32::from(e.position.x - self.plot.get().left());
        if e.pressed_button != Some(MouseButton::Left) {
            self.pan_from = None;
        }
        if let Some(from) = self.pan_from {
            self.axis.pan(f64::from(from - x) / f64::from(self.width()) * self.axis.span());
            self.pan_from = Some(x);
        }
        self.hover = (0.0..=self.width()).contains(&x).then_some(x);
        cx.notify();
    }

    fn wheel(&mut self, e: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let y = f32::from(e.delta.pixel_delta(window.line_height()).y);
        // As in Dyno, the wheel over the chart zooms and does not scroll the page.
        cx.stop_propagation();
        let x = f32::from(e.position.x - self.plot.get().left()).clamp(0.0, self.width());
        self.axis.zoom(self.axis.at(x, self.width()), f64::from((-y * 0.004).exp()));
        cx.notify();
    }

    fn chart(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = dyno(cx);
        let h = self.data.read(cx).history(self.range);
        let axis = self.axis;
        let plot_cell = self.plot.clone();
        // One point more on each side, so the line runs to the edge.
        let from = h.points.partition_point(|p| (p.at as f64) < axis.from).saturating_sub(1);
        let to = (h.points.partition_point(|p| (p.at as f64) <= axis.to) + 1).min(h.points.len());
        let points: Vec<_> = h.points[from.min(to)..to].iter().map(|p| (p.at as f64, p.cpu, p.memory)).collect();
        let events: Vec<_> = h
            .events
            .iter()
            .filter(|e| !self.hidden.contains(&e.kind))
            .map(|e| (e.at as f64, e.kind))
            .collect();
        let long = matches!(self.range, Range::Week | Range::Month) && axis.span() > 2.0 * 86_400_000.0;
        let cursor = self.under_cursor(cx).map(|p| p.at as f64);
        canvas(
            move |b, _, _| {
                let at = point(b.left() + px(LEFT), b.top() + px(TOP));
                let plot = Bounds::new(at, size(b.size.width - px(LEFT + RIGHT), b.size.height - px(TOP + BOTTOM)));
                plot_cell.set(plot);
                plot
            },
            move |b, plot, window, cx| {
                let width = f32::from(plot.size.width);
                let x = |at: f64| plot.left() + px(axis.px(at, width));
                let y = |v: f64| plot.bottom() - plot.size.height * (v / 100.0) as f32;
                for (name, colour, left) in [("CPU", t.chart_1, 4.0), ("Memory", t.chart_2, 66.0)] {
                    let at = point(b.left() + px(left), b.top() + px(9.0));
                    let bar = Bounds::new(at - point(px(0.0), px(1.5)), size(px(14.0), px(3.0)));
                    window.paint_quad(gpui::fill(bar, colour).corner_radii(px(1.5)));
                    draw::text(name, at + point(px(19.0), px(0.0)), 12.0, t.text_muted, Anchor::Left, window, cx);
                }
                for v in [0.0, 50.0, 100.0] {
                    draw::text(
                        format!("{v}%"),
                        point(plot.left() - px(8.0), y(v)),
                        11.0,
                        t.text_subtle,
                        Anchor::Right,
                        window,
                        cx,
                    );
                    let (from, to) = (point(plot.left(), y(v).round()), point(plot.right(), y(v).round()));
                    if v == 0.0 {
                        draw::rule(Bounds::from_corners(from, to + point(px(0.0), px(1.0))), t.hairline, window);
                    } else {
                        draw::dashed(from, to, 1.0, [4.0, 4.0], t.chart_grid, window);
                    }
                }
                for at in axis.ticks(width, 140.0).0 {
                    let word = if long { format::date(at) } else { format::clock(at) };
                    draw::text(
                        word,
                        point(x(at as f64), plot.bottom() + px(14.0)),
                        11.0,
                        t.text_subtle,
                        Anchor::Middle,
                        window,
                        cx,
                    );
                }
                let mask = Bounds::new(plot.origin - point(px(0.0), px(2.0)), plot.size + size(px(0.0), px(4.0)));
                window.with_content_mask(Some(gpui::ContentMask { bounds: mask }), |window| {
                    let of = |pick: fn(&(f64, f64, f64)) -> f64| points.iter().map(|p| point(x(p.0), y(pick(p)))).collect::<Vec<_>>();
                    draw::paint(draw::line(&of(|p| p.2), draw::round_stroke(1.5)), t.chart_2, window);
                    let cpu = of(|p| p.1);
                    draw::area(&cpu, plot.bottom(), draw::fading(t.chart_1, 0.28), window);
                    draw::paint(draw::line(&cpu, draw::round_stroke(1.5)), t.chart_1, window);
                });
                let lane = b.bottom() - px(21.0);
                for (at, kind) in &events {
                    if (axis.from..=axis.to).contains(at) {
                        marker(*kind, point(x(*at), lane), &t, window);
                    }
                }
                if let Some(at) = cursor {
                    let from = point(x(at).round(), plot.top());
                    draw::rule(Bounds::new(from, size(px(1.0), plot.size.height)), t.border_strong, window);
                }
            },
        )
        .size_full()
    }
}

/// Each kind has its own shape, so the colour is never the only sign.
pub fn marker(kind: EventKind, at: gpui::Point<Pixels>, t: &Pd, window: &mut Window) {
    let colour = event_colour(kind, t);
    let to = |x: f32, y: f32| at + point(px(x), px(y));
    match kind {
        EventKind::Network => draw::dot(at, 11.0, t.surface_1, Some(colour), window),
        EventKind::Alert => {
            draw::dot(to(0.0, -4.0), 7.0, colour, None, window);
            let mut tip = gpui::PathBuilder::fill();
            tip.add_polygon(&[to(-3.0, -2.5), to(3.0, -2.5), to(0.0, 3.0)], true);
            draw::paint(tip, colour, window);
        }
        EventKind::Boot => {
            let mut arrow = gpui::PathBuilder::fill();
            arrow.add_polygon(&[to(0.0, -5.5), to(5.0, 5.0), to(0.0, 2.5), to(-5.0, 5.0)], true);
            draw::paint(arrow, colour, window);
        }
    }
}

impl Render for HistoryView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = dyno(cx);
        let view = cx.entity();
        let history = self.data.read(cx).history(self.range);
        let counts: Vec<_> = EVENT_KINDS
            .iter()
            .map(|(k, name)| (*k, *name, history.events.iter().filter(|e| e.kind == *k).count()))
            .filter(|(.., n)| *n > 0)
            .collect();
        let on = Range::ALL.iter().position(|(r, _)| *r == self.range).unwrap_or_default();
        let long = matches!(self.range, Range::Week | Range::Month);
        let tip = self.hover.zip(self.under_cursor(cx)).map(|(_, p)| {
            let left = LEFT + self.axis.px(p.at as f64, self.width());
            let when = if long {
                format!("{} {}", format::date(p.at), format::clock(p.at))
            } else {
                format::clock(p.at)
            };
            // On the other side of the cursor near the right edge.
            let flip = left > self.width() - 100.0;
            v_flex()
                .debug_selector(|| "history-tip".into())
                .absolute()
                .top(px(TOP - 8.0))
                .left(px(if flip { left - 132.0 } else { left + 12.0 }))
                .w(px(120.0))
                .p_2()
                .rounded(px(6.0))
                .bg(t.surface_3)
                .border_1()
                .border_color(t.hairline)
                .text_size(px(12.0))
                .child(when)
                .child(h_flex().justify_between().child("CPU").child(format::percent(p.cpu)))
                .child(h_flex().justify_between().child("Memory").child(format::percent(p.memory)))
        });
        v_flex()
            .gap(px(8.0))
            .child(
                h_flex()
                    .gap(px(8.0))
                    .child(segments("range", Range::ALL.map(|r| r.1), on, &t, {
                        let view = view.clone();
                        move |i, _, _, cx| view.update(cx, |_, cx| cx.emit(Wanted(Range::ALL[i].0)))
                    }))
                    .child(
                        icon_button("history-refresh", "refresh", "Refresh history", &t)
                            .on_click(cx.listener(|v, _, _, cx| cx.emit(Wanted(v.range)))),
                    )
                    .when(self.axis.zoomed(), |r| {
                        r.child(
                            button("history-reset", Look::Text, true, &t)
                                .child(icon("undo", 16.0, t.text))
                                .child("Reset zoom")
                                .on_click(cx.listener(|v, _, _, cx| {
                                    let range = v.range;
                                    v.show(range, cx);
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .id("history-chart")
                    .debug_selector(|| "history-chart".into())
                    .relative()
                    .h(px(self.height))
                    .child(self.chart(cx))
                    .children(tip)
                    .on_mouse_move(cx.listener(Self::moved))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|v, e: &MouseDownEvent, _, _| v.pan_from = Some(f32::from(e.position.x - v.plot.get().left()))),
                    )
                    .on_scroll(cx.listener(Self::wheel))
                    .on_hover(cx.listener(|v, over: &bool, _, cx| {
                        if !over {
                            v.hover = None;
                            cx.notify();
                        }
                    })),
            )
            .child(h_flex().flex_wrap().gap(px(8.0)).map(|row| {
                if counts.is_empty() {
                    let words = "No alerts, restarts or network changes in this range.";
                    return row.child(div().text_size(px(11.0)).text_color(t.text_subtle).child(words));
                }
                row.children(counts.into_iter().map(|(kind, name, n)| {
                    let id = SharedString::from(format!("show-{name}"));
                    h_flex()
                        .id(id.clone())
                        .debug_selector(move || id.to_string())
                        .gap(px(6.0))
                        .child(check(!self.hidden.contains(&kind), &t))
                        .child(canvas(|_, _, _| {}, move |b, _, w, _| marker(kind, b.center(), &t, w)).size(px(12.0)))
                        .child(name)
                        .child(div().text_color(t.text_subtle).child(n.to_string()))
                        .on_click(cx.listener(move |v, _, _, cx| {
                            if !v.hidden.remove(&kind) {
                                v.hidden.insert(kind);
                            }
                            cx.notify();
                        }))
                }))
            }))
    }
}
