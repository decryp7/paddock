//! A timeline of 500 instances and a time chart below it, on one axis and with one cursor: the wheel zooms, dragging moves, and a
//! stretch marked on the histogram or the chart is what shows next.

pub mod data;
pub mod marks;

use crate::axis::TimeAxis;
use crate::draw::Anchor;
use crate::dyno::controls::{Look, STRONG, button, icon};
use crate::dyno::format::{clock_fine, date};
use crate::scene::{At, Scene, Shape};
use crate::shell;
use crate::theme::{Pd, pd};
use data::{BUCKETS, Data, FROM, Mark, SERIES, TO, count};
use gpui::{
    Bounds, Context, FocusHandle, Hsla, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement, Pixels, Point, Render, ScrollEvent, ScrollHandle, SharedString, StatefulInteractiveElement, Styled,
    Window, canvas, div, prelude::FluentBuilder, px, relative,
};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{TitleBar, h_flex, v_flex};
use marks::{Marker, hit, layout};
use std::cell::Cell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;

/// The column with the names, left of every plot, and the free edge at the right.
pub const NAMES: f32 = 230.0;
const RIGHT: f32 = 16.0;
pub const LANE: f32 = 40.0;
const HISTOGRAM: f32 = 104.0;
const CHART: f32 = 220.0;
/// The axis below the histogram and below the chart.
const AXIS: f32 = 22.0;
/// The shortest stretch that shows, ms.
const LEAST: f64 = 1000.0;
/// A press that moves less is a click.
const SLOP: f32 = 4.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Area {
    Histogram,
    Lanes,
    Chart,
}

const AREAS: [Area; 3] = [Area::Histogram, Area::Lanes, Area::Chart];

#[derive(Clone, Copy)]
struct Drag {
    area: Area,
    from: Point<Pixels>,
    /// The time and the scroll offset under the pointer at the press.
    axis: TimeAxis,
    top: f32,
    moved: bool,
}

pub struct Timeline {
    pub data: Rc<Data>,
    pub axis: TimeAxis,
    pub hidden: HashSet<Mark>,
    /// The lane and the event of the marker that was clicked.
    pub selected: Option<(usize, usize)>,
    pub scroll: ScrollHandle,
    /// Where the pointer is, in the window.
    pointer: Option<Point<Pixels>>,
    drag: Option<Drag>,
    /// Where the three areas were drawn last.
    areas: Rc<Cell<[Bounds<Pixels>; 3]>>,
    pub said: SharedString,
    focus: FocusHandle,
}

pub fn colour(mark: Mark, t: &Pd) -> Hsla {
    match mark {
        Mark::Warning => t.warning,
        Mark::Error => t.danger,
        Mark::Exception => t.chart_5,
        Mark::Crash => t.chart_4,
    }
}

/// The shape of a marker: every kind has its own, so that colour is never the only sign.
fn glyph(mark: Mark, (x, y): At, t: &Pd) -> Shape {
    let (fill, ring) = (colour(mark, t), t.bg);
    let polygon = |points: &[At]| Shape::Polygon {
        points: points.iter().map(|p| (x + p.0, y + p.1)).collect(),
        fill,
        ring,
    };
    match mark {
        Mark::Warning => polygon(&[(0.0, -6.0), (6.0, 5.0), (-6.0, 5.0)]),
        Mark::Exception => polygon(&[(0.0, -7.0), (7.0, 0.0), (0.0, 7.0), (-7.0, 0.0)]),
        Mark::Error => Shape::Circle {
            at: (x, y),
            r: 5.0,
            fill,
            ring,
        },
        Mark::Crash => polygon(&[(-6.0, -6.0), (6.0, -6.0), (6.0, 6.0), (-6.0, 6.0)]),
    }
}

impl Timeline {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            data: Rc::new(Data::new()),
            axis: TimeAxis::new(FROM, TO, LEAST),
            hidden: HashSet::new(),
            selected: None,
            scroll: ScrollHandle::new(),
            pointer: None,
            drag: None,
            areas: Rc::default(),
            said: SharedString::default(),
            focus,
        }
    }

    fn bounds(&self, area: Area) -> Bounds<Pixels> {
        self.areas.get()[area as usize]
    }

    /// The width of every plot.
    pub fn width(&self) -> f32 {
        (f32::from(self.bounds(Area::Lanes).size.width) - NAMES - RIGHT).max(1.0)
    }

    /// How far the lanes are scrolled, px.
    fn top(&self) -> f32 {
        -f32::from(self.scroll.offset().y)
    }

    /// The area under a place of the window, and the place in it from the plot's left and the area's top.
    fn find(&self, at: Point<Pixels>) -> Option<(Area, f32, f32)> {
        let area = AREAS.into_iter().find(|a| self.bounds(*a).contains(&at))?;
        let p = at - self.bounds(area).origin;
        Some((area, f32::from(p.x) - NAMES, f32::from(p.y)))
    }

    /// The time under the pointer, when it is over a plot.
    pub fn cursor(&self) -> Option<f64> {
        let (_, x, _) = self.find(self.pointer?)?;
        (0.0..=self.width()).contains(&x).then(|| self.axis.at(x, self.width()))
    }

    /// The marker under the pointer: its lane and what it stands for.
    pub fn under_pointer(&self) -> Option<(usize, Marker)> {
        let (Area::Lanes, x, y) = self.find(self.pointer?)? else {
            return None;
        };
        let lane = ((y + self.top()) / LANE) as usize;
        let events = &self.data.lanes.get(lane)?.events;
        hit(&layout(events, &self.axis, self.width(), &self.hidden), x).map(|m| (lane, m.clone()))
    }

    fn ticks(&self, scene: &mut Scene, y: f32, t: &Pd) {
        let width = self.width();
        let (ticks, step) = self.axis.ticks(width, 110.0);
        for at in ticks {
            let x = NAMES + self.axis.px(at as f64, width);
            scene.text(clock_fine(at, step), (x, y), 11.0, t.text_subtle, Anchor::Middle);
        }
    }

    /// All lines of the visible time by kind, stacked.
    pub fn histogram(&self, t: &Pd) -> Scene {
        let width = self.width();
        let mut s = Scene::new(NAMES + width + RIGHT, HISTOGRAM);
        let floor = HISTOGRAM - AXIS;
        let columns = (width / 3.0) as usize;
        let edge = |i: usize| self.axis.from + self.axis.span() * i as f64 / columns.max(1) as f64;
        let counts: Vec<Vec<usize>> = self
            .data
            .all
            .iter()
            .map(|times| (0..columns).map(|i| count(times, edge(i), edge(i + 1))).collect())
            .collect();
        let most = (0..columns)
            .map(|i| counts.iter().map(|c| c[i]).sum::<usize>())
            .max()
            .unwrap_or(0)
            .max(1);
        s.text("events / column", (12.0, 24.0), 12.0, t.text_muted, Anchor::Left);
        s.text(format!("max {most}"), (12.0, 42.0), 12.0, t.text_subtle, Anchor::Left);
        let mut below = vec![0usize; columns];
        for kind in [4, 3, 2, 1, 0] {
            let fill = if kind == 0 {
                t.border_strong
            } else {
                colour(Mark::ALL[kind - 1], t)
            };
            let y = |n: usize| floor - (floor - 6.0) * n as f32 / most as f32;
            for i in (0..columns).filter(|i| counts[kind][*i] > 0) {
                let bottom = y(below[i]);
                below[i] += counts[kind][i];
                let top = y(below[i]);
                s.rect((NAMES + i as f32 * 3.0, top), (2.0, bottom - top), fill);
            }
        }
        s.rect((NAMES, floor), (width, 1.0), t.hairline);
        self.ticks(&mut s, floor + 12.0, t);
        s
    }

    /// The lanes that are in the view of this height.
    pub fn lanes(&self, height: f32, t: &Pd) -> Scene {
        let width = self.width();
        let mut s = Scene::new(NAMES + width + RIGHT, height);
        let top = self.top();
        let first = (top / LANE).max(0.0) as usize;
        let last = (((top + height) / LANE).ceil() as usize).min(self.data.lanes.len());
        for (i, lane) in self.data.lanes.iter().enumerate().take(last).skip(first) {
            let y = i as f32 * LANE - top;
            let hue = [
                t.chart_1, t.chart_2, t.chart_3, t.chart_4, t.chart_5, t.chart_6, t.chart_7, t.chart_8,
            ][i % 8];
            s.rect((0.0, y + LANE - 1.0), (NAMES + width + RIGHT, 1.0), t.hairline);
            s.rect((0.0, y + 4.0), (3.0, LANE - 9.0), hue);
            s.text(lane.name.clone(), (12.0, y + 13.0), 12.0, t.text, Anchor::Left);
            let span = format!("{} lines · {}", lane.lines.len(), date(lane.from as i64));
            s.text(span, (12.0, y + 28.0), 11.0, t.text_subtle, Anchor::Left);
            // The run, cut at the edges of the plot so that its rounded ends show only where it really ends.
            let (a, b) = (
                self.axis.px(lane.from, width).max(-9.0),
                self.axis.px(lane.to, width).min(width + 9.0),
            );
            let plot = (NAMES, NAMES + width);
            if b > a {
                let (x0, x1) = ((NAMES + a).max(plot.0), (NAMES + b).min(plot.1));
                s.shapes.push(Shape::Rect {
                    at: (x0, y + 5.0),
                    size: ((x1 - x0).max(1.0), LANE - 11.0),
                    round: 4.0,
                    fill: hue.opacity(0.12),
                    stroke: Some(hue.opacity(0.45)),
                });
                let step = 6.0;
                let columns = (width / step) as usize;
                let edge = |c: usize| self.axis.from + self.axis.span() * f64::from(step) * c as f64 / f64::from(width);
                let counts: Vec<_> = (0..columns).map(|c| count(&lane.lines, edge(c), edge(c + 1))).collect();
                let most = counts.iter().copied().max().unwrap_or(0).max(1) as f32;
                let floor = y + LANE - 7.0;
                let bars = counts.iter().enumerate().filter(|(_, n)| **n > 0);
                let bars = bars
                    .map(|(c, n)| (NAMES + c as f32 * step, floor - 18.0 * *n as f32 / most, step - 1.0))
                    .collect();
                s.shapes.push(Shape::Columns {
                    floor,
                    bars,
                    fill: t.text_subtle.opacity(0.35),
                });
            }
            let markers = layout(&lane.events, &self.axis, width, &self.hidden);
            for m in &markers {
                let at = (NAMES + m.x, y + LANE / 2.0 - 0.5);
                if !(plot.0..=plot.1).contains(&at.0) {
                    continue;
                }
                if self.selected == Some((i, m.first)) {
                    s.shapes.push(Shape::Circle {
                        at,
                        r: 11.0,
                        fill: t.accent_tint(),
                        ring: t.accent,
                    });
                }
                s.shapes.push(glyph(m.mark, at, t));
                // A count shows where it covers no other marker.
                let room = markers.iter().all(|o| o.x <= m.x || o.x - m.x > 28.0);
                if m.count > 1 && room {
                    s.text(m.count.to_string(), (at.0 + 9.0, y + 12.0), 10.0, t.text, Anchor::Left);
                }
            }
        }
        s.rect((0.0, 0.0), (s.size.0, 1.0), t.hairline);
        s
    }

    fn series_colours(t: &Pd) -> [Hsla; 8] {
        [
            t.chart_1, t.chart_2, t.chart_3, t.chart_4, t.chart_5, t.chart_6, t.chart_7, t.chart_8,
        ]
    }

    /// The eight series over the visible time.
    pub fn chart(&self, t: &Pd) -> Scene {
        let width = self.width();
        let mut s = Scene::new(NAMES + width + RIGHT, CHART);
        s.rect((0.0, 0.0), (s.size.0, 1.0), t.border_strong);
        let (top, floor) = (10.0, CHART - AXIS);
        let y = |v: f32| floor - (floor - top) * v;
        for v in [0.0, 0.25, 0.5, 0.75, 1.0] {
            s.rect(
                (NAMES, y(v).round()),
                (width, 1.0),
                if v == 0.0 { t.hairline } else { t.chart_grid },
            );
            s.text(
                format!("{:.0}%", v * 100.0),
                (NAMES - 8.0, y(v)),
                11.0,
                t.text_subtle,
                Anchor::Right,
            );
        }
        let from = Data::bucket_at(self.axis.from).saturating_sub(1);
        let to = (Data::bucket_at(self.axis.to) + 1).min(BUCKETS - 1);
        for (values, colour) in self.data.series.iter().zip(Self::series_colours(t)) {
            let points = (from..=to)
                .map(|i| (NAMES + self.axis.px(Data::bucket_time(i), width), y(values[i])))
                .collect();
            s.shapes.push(Shape::Line {
                points: clip(points, NAMES, NAMES + width),
                width: 1.5,
                colour,
            });
        }
        let at = self.cursor().map(Data::bucket_at);
        for (i, (name, colour)) in SERIES.iter().zip(Self::series_colours(t)).enumerate() {
            let y = 18.0 + i as f32 * 22.0;
            s.shapes.push(Shape::Rect {
                at: (12.0, y - 1.5),
                size: (14.0, 3.0),
                round: 1.5,
                fill: colour,
                stroke: None,
            });
            s.text(*name, (32.0, y), 12.0, t.text_muted, Anchor::Left);
            if let Some(b) = at {
                s.text(
                    format!("{:.0}%", self.data.series[i][b] * 100.0),
                    (178.0, y),
                    12.0,
                    t.text,
                    Anchor::Right,
                );
            }
        }
        self.ticks(&mut s, floor + 12.0, t);
        s
    }

    /// The whole picture as it is on the screen, without the pointer's marks.
    pub fn picture(&self, t: &Pd) -> Scene {
        let height = f32::from(self.bounds(Area::Lanes).size.height);
        let parts = [self.histogram(t), self.lanes(height, t), self.chart(t)];
        let mut all = Scene::new(parts[0].size.0, parts.iter().map(|p| p.size.1).sum());
        all.rect((0.0, 0.0), all.size, t.bg);
        let mut y = 0.0;
        for p in parts {
            let next = y + p.size.1;
            all.shapes.push(Shape::Part((0.0, y), p));
            y = next;
        }
        all
    }

    /// Writes the picture beside the app's settings and says where.
    pub fn export(&mut self, cx: &mut Context<Self>) -> Option<PathBuf> {
        let path = shell::folder(cx).join("timeline.svg");
        let svg = self.picture(&pd(cx)).svg();
        cx.notify();
        match std::fs::write(&path, svg) {
            Ok(()) => {
                self.said = format!("Saved {}", path.display()).into();
                Some(path)
            }
            Err(e) => {
                self.said = format!("The picture was not saved: {}: {e}", path.display()).into();
                log::error!("{}", self.said);
                None
            }
        }
    }

    fn zoom(&mut self, factor: f64, cx: &mut Context<Self>) {
        let at = self.cursor().unwrap_or((self.axis.from + self.axis.to) / 2.0);
        self.axis.zoom(at, factor);
        cx.notify();
    }

    pub fn fit(&mut self, cx: &mut Context<Self>) {
        self.axis = TimeAxis::new(FROM, TO, LEAST);
        cx.notify();
    }

    /// Up and down zooms, over the lanes with Cmd or Ctrl; sideways moves in time. Over the lanes alone it scrolls them.
    fn wheel(&mut self, e: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some((area, _, _)) = self.find(e.position) else { return };
        self.pointer = Some(e.position);
        let d = e.delta.pixel_delta(window.line_height());
        let (x, y) = (f32::from(d.x), f32::from(d.y));
        if x.abs() > y.abs() {
            self.axis.pan(f64::from(-x / self.width()) * self.axis.span());
        } else if area != Area::Lanes || e.modifiers.secondary(cx) {
            self.zoom(f64::from((-y * 0.004).exp()), cx);
        } else {
            return;
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn press(&mut self, e: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.pointer = Some(e.position);
        if let Some((area, x, _)) = self.find(e.position).filter(|f| f.1 >= 0.0) {
            debug_assert!(x >= 0.0);
            self.drag = Some(Drag {
                area,
                from: e.position,
                axis: self.axis,
                top: self.top(),
                moved: false,
            });
        }
        cx.notify();
    }

    fn drag_to(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.pointer = Some(at);
        let width = self.width();
        if let Some(d) = &mut self.drag {
            let by = at - d.from;
            d.moved |= by.x.abs() > px(SLOP) || by.y.abs() > px(SLOP);
            if d.moved && d.area == Area::Lanes {
                let d = *d;
                self.axis = d.axis;
                self.axis.pan(f64::from(-f32::from(by.x) / width) * d.axis.span());
                let most = f32::from(self.scroll.max_offset().y);
                self.scroll
                    .set_offset(gpui::point(px(0.0), px(-(d.top - f32::from(by.y)).clamp(0.0, most))));
            }
        }
        cx.notify();
    }

    /// The stretch of time marked on the histogram or the chart, while the button is down.
    pub fn marked(&self) -> Option<(f64, f64)> {
        let d = self.drag.filter(|d| d.moved && d.area != Area::Lanes)?;
        let width = self.width();
        let left = f32::from(self.bounds(d.area).left()) + NAMES;
        let time = |p: Point<Pixels>| self.axis.at((f32::from(p.x) - left).clamp(0.0, width), width);
        let (a, b) = (time(d.from), time(self.pointer?));
        Some((a.min(b), a.max(b)))
    }

    fn release(&mut self, cx: &mut Context<Self>) {
        let marked = self.marked();
        if let Some(d) = self.drag.take() {
            if let Some((from, to)) = marked {
                self.axis.show(from, to);
            } else if !d.moved && d.area == Area::Lanes {
                self.selected = self.under_pointer().map(|(lane, m)| (lane, m.first));
            }
        }
        cx.notify();
    }

    fn key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        match e.keystroke.key.as_str() {
            "left" => self.axis.pan(-self.axis.span() / 10.0),
            "right" => self.axis.pan(self.axis.span() / 10.0),
            "=" | "+" => self.zoom(0.7, cx),
            "-" => self.zoom(1.0 / 0.7, cx),
            "0" | "f" => self.fit(cx),
            "escape" => (self.drag, self.selected) = (None, None),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// The cursor through all three parts, the marked stretch, and what is under the pointer.
    fn overlay(&self, area: Area, t: &Pd) -> Vec<gpui::Div> {
        let width = self.width();
        let line = |x: f32, colour: Hsla| div().absolute().top_0().bottom_0().left(px(NAMES + x)).w(px(1.0)).bg(colour);
        let mut out = vec![];
        if let Some((from, to)) = self.marked() {
            let (a, b) = (self.axis.px(from, width), self.axis.px(to, width));
            out.push(
                line(a, t.accent)
                    .w(px(b - a))
                    .bg(t.accent.opacity(0.18))
                    .border_x_1()
                    .border_color(t.accent),
            );
        } else if let Some(at) = self.cursor() {
            out.push(line(self.axis.px(at, width), t.text_muted));
        }
        if let (Area::Lanes, Some((lane, m)), None) = (area, self.under_pointer(), self.drag.filter(|d| d.moved)) {
            let event = self.data.lanes[lane].events[m.first];
            let y = lane as f32 * LANE - self.top();
            let words = if m.count > 1 {
                format!("{} {:?}s, the first", m.count, m.mark)
            } else {
                format!("{:?}", m.mark)
            };
            let left = (NAMES + m.x + 14.0).min(NAMES + width - 240.0);
            out.push(
                div()
                    .debug_selector(|| "marker-tip".into())
                    .absolute()
                    .left(px(left))
                    .top(px(if y > 40.0 { y - 34.0 } else { y + LANE }))
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .bg(t.surface_3)
                    .border_1()
                    .border_color(t.border_strong)
                    .text_size(px(12.0))
                    .child(format!(
                        "{words} at {} · {}",
                        clock_fine(event.at as i64, 1),
                        self.data.lanes[lane].name
                    )),
            );
        }
        out
    }

    /// One of the three parts: its drawing, and the pointer's marks over it.
    fn part(&self, area: Area, t: &Pd, cx: &Context<Self>) -> gpui::Stateful<gpui::Div> {
        let (page, areas, t) = (cx.entity(), self.areas.clone(), *t);
        let name = ["timeline-histogram", "timeline-lanes", "timeline-chart"][area as usize];
        div()
            .id(name)
            .debug_selector(move || name.into())
            .relative()
            .overflow_hidden()
            .child(
                canvas(
                    move |b, _, _| {
                        let mut all = areas.get();
                        all[area as usize] = b;
                        areas.set(all);
                    },
                    move |b, _, window, cx| {
                        let page = page.read(cx);
                        let scene = match area {
                            Area::Histogram => page.histogram(&t),
                            Area::Lanes => page.lanes(b.size.height.into(), &t),
                            Area::Chart => page.chart(&t),
                        };
                        scene.paint(b.origin, window, cx);
                    },
                )
                .absolute()
                .inset_0(),
            )
            .children(self.overlay(area, &t))
    }

    fn toolbar(&self, t: &Pd, cx: &Context<Self>) -> impl IntoElement + use<> {
        let kinds = Mark::ALL.map(|m| {
            let on = !self.hidden.contains(&m);
            let sign = canvas(|_, _, _| {}, {
                let t = *t;
                move |b, _, window, cx| {
                    let mut s = Scene::new(16.0, 16.0);
                    s.shapes.push(glyph(m, (8.0, 8.0), &t));
                    s.paint(b.origin, window, cx);
                }
            });
            button(format!("kind-{m:?}"), Look::Text, true, t)
                .child(sign.size(px(16.0)))
                .child(format!("{m:?}"))
                .when(!on, |b| b.opacity(0.4).line_through())
                .on_click(cx.listener(move |p, _, _, cx| {
                    if !p.hidden.remove(&m) {
                        p.hidden.insert(m);
                    }
                    cx.notify();
                }))
        });
        let (from, to) = (self.axis.from as i64, self.axis.to as i64);
        let fine = if to - from < 120_000 { 1 } else { 1000 };
        let act = |id: &'static str, name: &'static str| button(id, Look::Text, true, t).child(name);
        h_flex()
            .h(px(44.0))
            .flex_none()
            .px(px(12.0))
            .gap(px(4.0))
            .border_b_1()
            .border_color(t.hairline)
            .children(kinds)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(t.text_subtle)
                    .text_size(px(12.0))
                    .child(self.said.clone()),
            )
            .child(div().text_color(t.text_muted).text_size(px(12.0)).child(format!(
                "{} {} – {}",
                date(from),
                clock_fine(from, fine),
                clock_fine(to, fine)
            )))
            .child(act("zoom-in", "Zoom in").on_click(cx.listener(|p, _, _, cx| p.zoom(0.7, cx))))
            .child(act("zoom-out", "Zoom out").on_click(cx.listener(|p, _, _, cx| p.zoom(1.0 / 0.7, cx))))
            .child(act("fit", "Fit").on_click(cx.listener(|p, _, _, cx| p.fit(cx))))
            .child(
                button("export", Look::Outlined, true, t)
                    .child(icon("file", 16.0, t.text))
                    .child("Export as SVG")
                    .on_click(cx.listener(|p, _, _, cx| drop(p.export(cx)))),
            )
    }
}

/// The part of a line between two edges, cut exactly there.
fn clip(points: Vec<At>, left: f32, right: f32) -> Vec<At> {
    let cut = |a: At, b: At, x: f32| (x, a.1 + (b.1 - a.1) * (x - a.0) / (b.0 - a.0));
    let mut out = Vec::with_capacity(points.len());
    for (i, p) in points.iter().enumerate() {
        if let Some(q) = i.checked_sub(1).map(|j| points[j]) {
            for edge in [left, right] {
                if q.0 < edge && p.0 > edge {
                    out.push(cut(q, *p, edge));
                }
            }
        }
        if (left..=right).contains(&p.0) {
            out.push(*p);
        }
    }
    out
}

impl Render for Timeline {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = pd(cx);
        let page = cx.entity();
        // While the button is down the pointer counts everywhere.
        let hold = self.drag.is_some().then(|| {
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let up = page.clone();
                    window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                        if phase.capture() {
                            page.update(cx, |p, cx| {
                                if e.pressed_button.is_some() {
                                    p.drag_to(e.position, cx)
                                } else {
                                    p.release(cx)
                                }
                            });
                        }
                    });
                    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                        if phase.capture() {
                            up.update(cx, |p, cx| p.release(cx));
                        }
                    });
                },
            )
            .absolute()
        });
        v_flex()
            .id("timeline")
            .size_full()
            .track_focus(&self.focus)
            .bg(t.bg)
            .text_color(t.text)
            .text_size(px(13.0))
            .line_height(relative(1.45))
            .on_key_down(cx.listener(Self::key))
            .on_mouse_move(cx.listener(|p, e: &MouseMoveEvent, _, cx| {
                if p.drag.is_none() {
                    p.pointer = Some(e.position);
                    cx.notify();
                }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::press))
            .child(
                TitleBar::new()
                    .h(px(41.0))
                    .bg(t.surface_1)
                    .border_b_1()
                    .border_color(t.hairline)
                    .child(div().font_weight(STRONG).child("Timeline · 500 instances, 12 hours")),
            )
            .child(self.toolbar(&t, cx))
            .child(
                self.part(Area::Histogram, &t, cx)
                    .h(px(HISTOGRAM))
                    .flex_none()
                    .on_scroll(cx.listener(Self::wheel)),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(self.part(Area::Lanes, &t, cx).size_full())
                    .child(
                        // The scroll area over the drawing: empty, as high as all lanes.
                        div()
                            .id("timeline-scroll")
                            .absolute()
                            .inset_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .child(
                                div()
                                    .w_full()
                                    .h(px(self.data.lanes.len() as f32 * LANE))
                                    .on_scroll(cx.listener(Self::wheel)),
                            ),
                    )
                    .vertical_scrollbar(&self.scroll),
            )
            .child(
                self.part(Area::Chart, &t, cx)
                    .h(px(CHART))
                    .flex_none()
                    .on_scroll(cx.listener(Self::wheel)),
            )
            .children(hold)
    }
}
