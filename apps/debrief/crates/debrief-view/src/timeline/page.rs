//! The timeline in a window. One element draws all of it; it passes on what the person does and draws the picture that the lane engine gives.
//!
//! Dragging moves the time, Shift and dragging chooses a part, as in the kit's charts. The wheel scrolls the lanes; with Ctrl or Command it
//! zooms around the pointer, sideways or with Shift it moves the time.

use super::ask::{Asking, Shown};
use super::counts::{Answer, Lane, Tone, ALL};
use super::draw::{with_room, Block, LanePicture, Pen};
use super::frames::{Frame, Frames};
use super::source::Source;
use super::step::Step;
use super::tiles::Tiles;
use super::view::{Hold, Span, View};
use futures::channel::mpsc::{unbounded, UnboundedSender};
use futures::StreamExt;
use gpui::accesskit::Role;
use gpui::button::{focus_ring, Button, Kind};
use gpui::chart::{Axis, Step as Words};
use gpui::number::Region;
use gpui::table::Scroll;
use gpui::theme::Theme;
use gpui::{
    canvas, div, fill, point, px, size, App, Bounds, ContentMask, Context, FocusHandle, Hsla, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, PathBuilder, Pixels, Point, Render,
    ScrollEvent, ShapedLine, SharedString, StatefulInteractiveElement, Styled, Task, TextAlign, Window,
};
use jiff::tz::TimeZone;
use jiff::Timestamp;
use std::time::{Duration, Instant};

/// The height of a lane, and of the highest bar in it.
const ROW: f32 = 18.0;
const BAR: f32 = 14.0;
/// The room for the names of the lanes.
const NAMES: f32 = 200.0;
/// The heights of the minimap and of the words of the time.
const MAP: f32 = 30.0;
const TIMES: f32 = 20.0;
/// The room for a word of the time.
const APART: f32 = 96.0;
/// So near to an edge of the minimap's window a hand holds the edge.
const EDGE: f32 = 6.0;
/// A shorter way of the pointer is a click.
const CLICK: f32 = 4.0;
/// The counts that are kept, in bytes.
const KEPT: usize = 64 << 20;

/// What the pointer holds.
#[derive(Debug, Clone, Copy)]
enum Drag {
    /// The time, since this place.
    Time(f32),
    /// A part that is being chosen: from, to.
    Part(f32, f32),
    /// The minimap's window or an edge of it: the view and the place at the beginning.
    Map(Hold, View, f32),
}

/// Where the parts of the timeline stand.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Places {
    all: Bounds<Pixels>,
    map: Bounds<Pixels>,
    times: Bounds<Pixels>,
    lanes: Bounds<Pixels>,
}

impl Places {
    fn of(all: Bounds<Pixels>) -> Self {
        let left = all.left() + px(NAMES);
        let wide = (all.size.width - px(NAMES)).max(px(0.0));
        let part = |top: f32, high: Pixels| Bounds::new(point(left, all.top() + px(top)), size(wide, high.max(px(0.0))));
        Self {
            all,
            map: part(0.0, px(MAP)),
            times: part(MAP, px(TIMES)),
            lanes: part(MAP + TIMES, all.size.height - px(MAP + TIMES)),
        }
    }

    fn width(&self) -> f32 {
        self.lanes.size.width.into()
    }

    fn x(&self, at: Point<Pixels>) -> f32 {
        (at.x - self.lanes.left()).into()
    }
}

/// The timeline.
pub struct Timeline {
    source: Box<dyn Source>,
    view: View,
    tiles: Tiles,
    asking: Asking,
    /// The question at work. Whoever lets go of it stops it.
    work: Option<Task<()>>,
    answers: UnboundedSender<Answer>,
    /// The store's ends of questions: a question that ended without an answer has failed.
    ends: UnboundedSender<u64>,
    _listening: [Task<()>; 2],
    scroll: Scroll,
    places: Places,
    drag: Option<Drag>,
    focus: FocusHandle,
    frames: Frames,
    /// What answers cost since the last frame.
    took_in: Duration,
}

impl Timeline {
    /// The timeline of this source.
    pub fn new(source: impl Source, cx: &mut Context<Self>) -> Self {
        let (answers, mut heard) = unbounded::<Answer>();
        let (ends, mut ended) = unbounded::<u64>();
        let answered = cx.spawn(async move |this, cx| {
            while let Some(answer) = heard.next().await {
                if this.update(cx, |this, cx| this.answered(answer, cx)).is_err() {
                    break;
                }
            }
        });
        let finished = cx.spawn(async move |this, cx| {
            while let Some(number) = ended.next().await {
                let told = this.update(cx, |this, cx| {
                    this.asking.ended(number);
                    cx.notify();
                });
                if told.is_err() {
                    break;
                }
            }
        });
        let mut scroll = Scroll::new(f64::from(ROW));
        scroll.count = u64::from(source.lanes());
        Self {
            view: View::new(source.whole()),
            source: Box::new(source),
            tiles: Tiles::new(KEPT),
            asking: Asking::default(),
            work: None,
            answers,
            ends,
            _listening: [answered, finished],
            scroll,
            places: Places::default(),
            drag: None,
            focus: cx.focus_handle(),
            frames: Frames::default(),
            took_in: Duration::ZERO,
        }
    }

    /// What is seen of the time.
    pub fn view(&self) -> &View {
        &self.view
    }

    /// Changes what is seen.
    pub fn turn(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut View)) {
        let before = self.view;
        change(&mut self.view);
        if self.view != before {
            cx.notify();
        }
    }

    /// Scrolls the lanes by this many points.
    pub fn scroll_by(&mut self, points: f64, cx: &mut Context<Self>) {
        self.scroll.by(points);
        cx.notify();
    }

    /// What the last frames cost.
    pub fn frames(&mut self) -> &mut Frames {
        &mut self.frames
    }

    /// New rows came, or old ones changed, within this time.
    pub fn changed(&mut self, span: Span, cx: &mut Context<Self>) {
        self.view.set_whole(self.source.whole());
        self.scroll.count = u64::from(self.source.lanes());
        self.asking.changed(span, &mut self.tiles);
        cx.notify();
    }

    fn lanes(&self) -> [Vec<Lane>; 2] {
        let visible = self.scroll.visible();
        let many = visible.end - visible.start;
        let near = visible.start.saturating_sub(many / 2)..(visible.end + many / 2).min(self.scroll.count);
        let lane = |n: u64| Lane(u32::try_from(n).unwrap_or(u32::MAX - 1));
        let seen = visible.clone().map(lane).collect();
        [seen, near.filter(|n| !visible.contains(n)).map(lane).collect()]
    }

    fn answered(&mut self, answer: Answer, cx: &mut Context<Self>) {
        let began = Instant::now();
        let [lanes, near] = self.lanes();
        let shown = Shown {
            view: self.view,
            width: self.places.width(),
            lanes: &lanes,
            near: &near,
        };
        if self.asking.answered(answer, &mut self.tiles, &shown) {
            cx.notify();
        }
        self.took_in += began.elapsed();
    }

    /// Asks for what is missing, if the question at work doesn't bring it.
    fn ask(&mut self, lanes: &[Lane], near: &[Lane], cx: &mut Context<Self>) {
        let shown = Shown {
            view: self.view,
            width: self.places.width(),
            lanes,
            near,
        };
        let Some(question) = self.asking.next(&self.tiles, &shown) else {
            return;
        };
        let (number, ends) = (question.number, self.ends.clone());
        let work = self.source.ask(question, self.answers.clone(), cx);
        // The old task goes here, and its work with it.
        self.work = Some(cx.spawn(async move |_, _| {
            work.await;
            gpui::if_there(ends.unbounded_send(number));
        }));
    }

    /// Makes the picture for these bounds. It never waits: what isn't there yet is drawn from what is.
    fn picture(&mut self, all: Bounds<Pixels>, window: &Window, cx: &mut Context<Self>) -> Picture {
        let began = Instant::now();
        self.places = Places::of(all);
        self.scroll.view = f64::from(f32::from(self.places.lanes.size.height));
        self.scroll.to(self.scroll.top);
        let [lanes, near] = self.lanes();
        self.ask(&lanes, &near, cx);
        let (view, width, scale) = (self.view, self.places.width(), window.scale_factor());
        let shown = Shown {
            view,
            width,
            lanes: &lanes,
            near: &near,
        };
        let pen = Pen {
            view,
            width,
            step: shown.step(),
            high: BAR,
            scale,
        };
        let whole = Pen {
            view: View::new(view.whole()),
            step: shown.whole(),
            high: MAP - 4.0,
            ..pen
        };
        let rows = lanes.iter().map(|lane| Row {
            top: self.scroll.y(u64::from(lane.0)),
            name: self.source.name(*lane),
            picture: pen.lane(&self.tiles, *lane),
        });
        let rows: Vec<Row> = rows.collect();
        let sum = |of: fn(&LanePicture) -> usize| rows.iter().map(|row| of(&row.picture)).sum();
        let frame = Frame {
            drew: Duration::ZERO,
            took_in: std::mem::take(&mut self.took_in),
            lanes: rows.len(),
            blocks: sum(|p| p.blocks.len()),
            rough: sum(|p| p.blocks.iter().filter(|b| b.rough).count()),
            signs: sum(|p| p.signs.len()),
            gaps: sum(|p| p.gaps.len()),
            step: pen.step.micros(),
        };
        Picture {
            places: self.places,
            map: whole.lane(&self.tiles, ALL).blocks,
            window: view.window(),
            part: match self.drag {
                Some(Drag::Part(a, b)) => Some((a.min(b), a.max(b))),
                _ => None,
            },
            times: times(&view, width, Region::get(cx)),
            rows,
            frame,
            began,
        }
    }

    fn pressed(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let x = self.places.x(e.position);
        if x < 0.0 {
            return;
        }
        self.drag = Some(if self.places.map.contains(&e.position) {
            let width = self.places.width();
            let (left, wide) = self.view.window();
            let (left, right) = (left * width, (left + wide) * width);
            let hold = match () {
                () if (x - left).abs() <= EDGE => Hold::From,
                () if (x - right).abs() <= EDGE => Hold::To,
                () => Hold::Whole,
            };
            if hold == Hold::Whole && !(left..right).contains(&x) {
                // Beside the window: it comes to the pointer, and goes on from there.
                self.view.centre(x / width.max(1.0));
            }
            Drag::Map(hold, self.view, x)
        } else if e.modifiers.shift {
            Drag::Part(x, x)
        } else {
            Drag::Time(x)
        });
        cx.notify();
    }

    fn dragged(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let (x, width) = (self.places.x(at), self.places.width());
        match &mut self.drag {
            Some(Drag::Time(from)) => {
                let by = *from - x;
                *from = x;
                self.turn(cx, |view| view.pan(by, width));
            }
            Some(Drag::Part(_, to)) => {
                *to = x.clamp(0.0, width);
                cx.notify();
            }
            Some(Drag::Map(hold, before, from)) => {
                let now = before.dragged(*hold, f64::from((x - *from) / width.max(1.0)));
                self.turn(cx, |view| *view = now);
            }
            None => {}
        }
    }

    fn released(&mut self, cx: &mut Context<Self>) {
        if let Some(Drag::Part(a, b)) = self.drag.take() {
            let width = self.places.width();
            if (a - b).abs() >= CLICK {
                self.view.choose(a, b, width);
            }
        }
        cx.notify();
    }

    fn wheel(&mut self, e: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let delta = e.delta.pixel_delta(window.line_height());
        let (dx, dy) = (f32::from(delta.x), f32::from(delta.y));
        let (x, width) = (self.places.x(e.position).clamp(0.0, self.places.width()), self.places.width());
        let (view, top) = (self.view, self.scroll.top);
        if e.modifiers.control || e.modifiers.platform {
            self.turn(cx, |view| view.zoom(x, width, (f64::from(-dy) * 0.004).exp()));
        } else if e.modifiers.shift || dx.abs() > dy.abs() {
            let by = if dx == 0.0 { dy } else { dx };
            self.turn(cx, |view| view.pan(-by, width));
        } else {
            self.scroll_by(f64::from(-dy), cx);
        }
        // At an end the page around it scrolls.
        if self.view != view || self.scroll.top != top {
            cx.stop_propagation();
        }
    }

    fn key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let held = e.keystroke.modifiers;
        if held.control || held.platform || held.alt {
            return;
        }
        let (width, page) = (self.places.width(), self.scroll.view);
        let part = if held.shift { 0.5 } else { 0.1 };
        match e.keystroke.key.as_str() {
            "left" => self.turn(cx, |view| view.pan(-part * width, width)),
            "right" => self.turn(cx, |view| view.pan(part * width, width)),
            "+" | "=" => self.turn(cx, |view| view.zoom(width / 2.0, width, 0.8)),
            "-" => self.turn(cx, |view| view.zoom(width / 2.0, width, 1.25)),
            "0" => self.turn(cx, View::show_whole),
            "up" => self.scroll_by(f64::from(-ROW), cx),
            "down" => self.scroll_by(f64::from(ROW), cx),
            "pageup" => self.scroll_by(-page, cx),
            "pagedown" => self.scroll_by(page, cx),
            "home" => self.scroll_by(f64::MIN, cx),
            "end" => self.scroll_by(f64::MAX, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// Why the picture isn't up to date, when it isn't.
    fn news(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let t = Theme::get(cx);
        let (words, retry) = match (self.asking.failed(), self.asking.counting()) {
            (Some(why), _) => (format!("Not up to date. {why}"), true),
            (None, Some((done, of))) => (format!("Counting: {} %", done.min(of) * 100 / of.max(1)), false),
            (None, None) => return None,
        };
        let again = cx.listener(|this: &mut Self, _, _, cx| {
            this.asking.retry();
            cx.notify();
        });
        let words: SharedString = words.into();
        let name = words.clone();
        let news = div()
            .absolute()
            .left(px(0.0))
            .top(px(0.0))
            .w(px(NAMES))
            .flex()
            .flex_col()
            .gap(t.space.s1)
            .p(t.space.s2)
            .bg(t.colors.surface_2)
            .text_size(t.text.label.size)
            .line_height(t.text.label.line)
            .text_color(t.colors.text)
            .child(div().debug_selector(move || name.to_string()).child(words));
        Some(news.children(retry.then(|| Button::new("timeline-retry", Kind::Ordinary, "Try again").on_click(again))))
    }
}

struct Row {
    top: f32,
    name: SharedString,
    picture: LanePicture,
}

/// All that a frame paints.
struct Picture {
    places: Places,
    map: Vec<Block>,
    window: (f32, f32),
    part: Option<(f32, f32)>,
    /// The words of the time, and where each stands.
    times: Vec<(f32, SharedString)>,
    rows: Vec<Row>,
    frame: Frame,
    began: Instant,
}

impl Picture {
    fn paint(&self, window: &mut Window, cx: &mut App) {
        let theme = *Theme::get(cx);
        let (c, text) = (&theme.colors, theme.text.caption);
        let Places { all, map, times, lanes } = self.places;
        let word = |words: SharedString, color: Hsla, window: &Window| -> ShapedLine {
            let mut run = window.text_style().to_run(words.len());
            run.color = color;
            window.text_system().shape_line(words, text.size, &[run], None)
        };
        let say = |word: &ShapedLine, at: Point<Pixels>, window: &mut Window, cx: &mut App| {
            if let Err(e) = word.paint(point(at.x, at.y - text.line / 2.0), text.line, TextAlign::Left, None, window, cx) {
                log::warn!("a word of the timeline can't be drawn: {e:#}");
            }
        };
        let color = |block: &Block| {
            let color = match block.tone {
                Tone::Plain => c.chart_1,
                Tone::Warning => c.warning,
                Tone::Error => c.danger,
            };
            if block.rough {
                color.opacity(0.55)
            } else {
                color
            }
        };
        let bar = |block: &Block, left: Pixels, floor: Pixels| {
            let corners = (
                point(left + px(block.from), floor - px(block.high)),
                point(left + px(block.to), floor),
            );
            fill(Bounds::from_corners(corners.0, corners.1), color(block))
        };

        for block in &self.map {
            window.paint_quad(bar(block, map.left(), map.bottom()));
        }
        let (left, wide) = self.window;
        let held = Bounds::new(
            point(map.left() + map.size.width * left, map.top()),
            size(map.size.width * wide, map.size.height),
        );
        window.paint_quad(fill(held, theme.accent.tint).border_widths(px(1.0)).border_color(theme.accent.text));

        // The words first: what has no room is left out.
        let shaped: Vec<_> = self
            .times
            .iter()
            .map(|(x, w)| (*x, word(w.clone(), c.text_subtle, window)))
            .collect();
        let rooms: Vec<_> = shaped.iter().map(|(x, w)| (*x, f32::from(w.width()))).collect();
        for n in with_room(&rooms, 8.0) {
            let (x, w) = &shaped[n];
            let line = Bounds::new(point(times.left() + px(*x), times.top()), size(px(1.0), all.bottom() - times.top()));
            window.paint_quad(fill(line, c.chart_grid));
            say(w, point(times.left() + px(x + 4.0), times.center().y), window, cx);
        }

        let bounds = Bounds::from_corners(point(all.left(), lanes.top()), all.bottom_right());
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for row in &self.rows {
                let top = lanes.top() + px(row.top);
                let (floor, middle) = (top + px(ROW - 1.0), top + px(ROW / 2.0));
                say(
                    &word(row.name.clone(), c.text_muted, window),
                    point(all.left() + px(8.0), middle),
                    window,
                    cx,
                );
                window.paint_quad(fill(
                    Bounds::new(point(lanes.left(), floor), size(lanes.size.width, px(1.0))),
                    c.hairline,
                ));
                for (from, to) in &row.picture.gaps {
                    let gap = Bounds::new(point(lanes.left() + px(*from), top + px(4.0)), size(px(to - from), px(ROW - 8.0)));
                    window.paint_quad(fill(gap, c.skeleton));
                    if to - from > 60.0 {
                        say(
                            &word("loading".into(), c.text_subtle, window),
                            point(gap.left() + px(4.0), middle),
                            window,
                            cx,
                        );
                    }
                }
                for block in &row.picture.blocks {
                    window.paint_quad(bar(block, lanes.left(), floor));
                }
                for sign in &row.picture.signs {
                    let at = point(lanes.left() + px(sign.x), middle);
                    paint_sign(sign.kind, at, c.text, c.bg, window);
                    if sign.says {
                        say(
                            &word(sign.n.to_string().into(), c.text, window),
                            at + point(px(8.0), px(0.0)),
                            window,
                            cx,
                        );
                    }
                }
            }
            if let Some((a, b)) = self.part {
                let part = Bounds::from_corners(
                    point(lanes.left() + px(a), lanes.top()),
                    point(lanes.left() + px(b), lanes.bottom()),
                );
                window.paint_quad(fill(part, theme.accent.tint).border_widths(px(1.0)).border_color(theme.accent.text));
            }
        });
    }
}

/// The sign of a mark. Each kind has a shape of its own.
fn paint_sign(kind: u8, at: Point<Pixels>, color: Hsla, edge: Hsla, window: &mut Window) {
    const R: f32 = 4.0;
    let square = |r: f32| Bounds::new(at - point(px(r), px(r)), size(px(2.0 * r), px(2.0 * r)));
    let corners: &[(f32, f32)] = match kind {
        0 => &[(0.0, -R), (R, R), (-R, R)],
        1 => &[(0.0, -R), (R, 0.0), (0.0, R), (-R, 0.0)],
        _ => {
            window.paint_quad(fill(square(R), color).corner_radii(px(R)).border_widths(px(1.0)).border_color(edge));
            return;
        }
    };
    let mut path = PathBuilder::fill();
    for (n, (x, y)) in corners.iter().enumerate() {
        let to = at + point(px(*x), px(*y));
        if n == 0 {
            path.move_to(to)
        } else {
            path.line_to(to)
        }
    }
    path.close();
    match path.build() {
        Ok(path) => window.paint_path(path, color),
        Err(e) => log::warn!("a mark of the timeline can't be drawn: {e:#}"),
    }
}

/// The words of the time, each with its place. From five seconds on the kit's axis finds the round ones; closer it knows none.
fn times(view: &View, width: f32, region: &Region) -> Vec<(f32, SharedString)> {
    let seen = view.seen();
    if view.long() >= 5e6 {
        let mut axis = Axis::new(view.whole().from().div_euclid(1_000), view.whole().to().div_euclid(1_000) + 1);
        axis.show(seen.from() as f64 / 1e3, seen.to() as f64 / 1e3);
        let (ticks, step) = axis.ticks(width, APART);
        let word = |at: i64| {
            let when = axis.date_time(at)?;
            let midnight = when.time() == jiff::civil::Time::midnight();
            let word = match step {
                Words::Part(millis) if !midnight && millis < 60_000 => region.time_with_seconds(when.time()),
                Words::Part(_) if !midnight => region.time(when.time()),
                _ => region.date(when.date()),
            };
            Some((view.x(at.saturating_mul(1_000), width), word.into()))
        };
        return ticks.into_iter().filter_map(word).collect();
    }
    let step = Step::at_least(view.long() * f64::from(APART) / f64::from(width.max(1.0))).micros();
    let digits = if step >= 1_000 { 3 } else { 6 };
    let zone = TimeZone::system();
    let first = seen.from().div_euclid(step) * step;
    let places = (0..50)
        .map(|n| first + n * step)
        .skip_while(|at| *at < seen.from())
        .take_while(|at| *at < seen.to());
    let word = |at: i64| {
        // conformance: dropped-error — a time that no calendar holds has no word
        let when = Timestamp::from_microsecond(at).ok()?.to_zoned(zone.clone());
        let part = at.rem_euclid(1_000_000) / if digits == 3 { 1_000 } else { 1 };
        let word = format!("{}.{part:0digits$}", region.time_with_seconds(when.time()));
        Some((view.x(at, width), word.into()))
    };
    places.filter_map(word).collect()
}

impl Render for Timeline {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (chart, holds) = (cx.entity(), self.drag.is_some());
        let drawn = chart.clone();
        let picture = canvas(
            move |all, window, cx| chart.update(cx, |this, cx| this.picture(all, window, cx)),
            move |_, picture, window, cx| {
                picture.paint(window, cx);
                let Picture { mut frame, began, .. } = picture;
                frame.drew = began.elapsed();
                drawn.update(cx, |this, _| this.frames.add(frame));
                if holds {
                    let up = drawn.clone();
                    window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                        if phase.capture() {
                            drawn.update(cx, |this, cx| match e.pressed_button {
                                Some(_) => this.dragged(e.position, cx),
                                // The button was let go outside the window.
                                None => this.released(cx),
                            });
                        }
                    });
                    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                        if phase.capture() {
                            up.update(cx, |this, cx| this.released(cx));
                        }
                    });
                }
            },
        );
        let news = self.news(cx);
        let t = Theme::get(cx);
        div()
            .id("timeline")
            .debug_selector(|| "timeline".into())
            .relative()
            .size_full()
            .bg(t.colors.bg)
            .track_focus(&self.focus)
            .tab_index(0)
            .role(Role::Group)
            .aria_label("Timeline")
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::pressed))
            // A click can be over before the next frame, and only from then on the whole window is listened to.
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.released(cx)))
            .on_scroll(cx.listener(Self::wheel))
            .child(picture.size_full())
            .children(news)
            .children(focus_ring(&self.focus, px(0.0), window, cx))
    }
}
