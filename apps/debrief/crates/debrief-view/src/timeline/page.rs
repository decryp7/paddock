//! The timeline in a window. One element draws all of it; it passes on what the person does and draws the picture that the lane engine gives.
//!
//! Dragging moves the time, Shift and dragging chooses a part, as in the kit's charts. The wheel scrolls the lanes; with Ctrl or Command it
//! zooms around the pointer, sideways or with Shift it moves the time.

use super::ask::Shown;
use super::counts::{Lane, ALL};
use super::draw::{with_room, LanePicture, Pen, HALF};
use super::frames::{Frame, Frames};
use super::hold::{self, Hand};
use super::known::{At, Event, Known, Says};
use super::lanes::{LaneKey, LaneOrder};
use super::source::{Heard, Reply, Source};
use super::step::Step;
use super::view::{Follow, Hold, Span, View};
use crate::markers::glyph::{self, Outline};
use futures::channel::mpsc::{unbounded, UnboundedSender};
use futures::StreamExt;
use gpui::accesskit::Role;
use gpui::button::{focus_ring, Button, Kind};
use gpui::chart::{Axis, Step as Words};
use gpui::number::Region;
use gpui::table::Scroll;
use gpui::theme::Theme;
use gpui::tip;
use gpui::{
    canvas, div, fill, point, px, size, App, Bounds, ContentMask, Context, FocusHandle, Hsla, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, PathBuilder, Pixels, Point, Render,
    ScrollEvent, ShapedLine, SharedString, StatefulInteractiveElement, Styled, Task, TextAlign, TruncateFrom, Window,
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
/// The height of the strip below the lanes that says what failed.
const STRIP: f32 = 40.0;
/// The room for a word of the time.
const APART: f32 = 96.0;
/// So near to an edge of the minimap's window a hand holds the edge.
const EDGE: f32 = 6.0;
/// A shorter way of the pointer is a click.
const CLICK: f32 = 4.0;
/// The counts that are kept, in bytes and in tiles: about eight times what 200 lanes need at once.
const KEPT: (usize, usize) = (64 << 20, 32_768);
/// So many characters of a name are looked at. A longer one has no room in any case.
const LETTERS: usize = 120;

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

/// How much is kept, and what keeping it in bounds did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kept {
    /// The tiles.
    pub tiles: usize,
    /// Their bytes.
    pub bytes: usize,
    /// The clean-up.
    pub cleaned: super::tiles::Cleaned,
}

/// The timeline.
pub struct Timeline {
    source: Box<dyn Source>,
    /// The time. Before the first list of lanes nobody knows it, and nothing is drawn by it.
    view: View,
    follow: Follow,
    known: Known,
    /// The questions at work, for lanes and for bars. Whoever lets go of one stops it.
    work: [Option<Task<()>>; 2],
    heard: UnboundedSender<Heard>,
    _listening: Task<()>,
    scroll: Scroll,
    /// Whether the last frame had the strip that says what failed.
    strip: bool,
    places: Places,
    drag: Option<Drag>,
    /// The pointer is over the timeline.
    over: bool,
    focus: FocusHandle,
    frames: Frames,
    /// What answers and changes cost since the last frame.
    took_in: Duration,
}

impl Timeline {
    /// The timeline of this source.
    pub fn new(source: impl Source, cx: &mut Context<Self>) -> Self {
        let (heard, mut news) = unbounded::<Heard>();
        let listening = cx.spawn(async move |this, cx| {
            while let Some(heard) = news.next().await {
                if this.update(cx, |this, cx| this.hear(heard, cx)).is_err() {
                    break;
                }
            }
        });
        Self {
            source: Box::new(source),
            view: View::new(Span::new(0, 1)),
            follow: Follow::Off,
            known: Known::new(KEPT.0, KEPT.1),
            work: [None, None],
            heard,
            _listening: listening,
            scroll: Scroll::new(f64::from(ROW)),
            strip: false,
            places: Places::default(),
            drag: None,
            over: false,
            focus: cx.focus_handle(),
            frames: Frames::default(),
            took_in: Duration::ZERO,
        }
    }

    /// What is seen of the time.
    pub fn view(&self) -> &View {
        &self.view
    }

    /// Whether the time goes along with the end. Who decides that, and what ends it, is the page's work.
    pub fn follow(&mut self, follow: Follow) {
        self.follow = follow;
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

    /// The whole names of the lanes in view.
    pub fn names(&self) -> Vec<String> {
        let (seen, _) = self.places();
        let names = seen.into_iter().filter_map(|(_, lane)| self.known.lanes().name(lane?));
        names.map(|name| name.0.to_string()).collect()
    }

    /// How much is kept.
    pub fn kept(&self) -> Kept {
        Kept {
            tiles: self.known.tiles().many(),
            bytes: self.known.tiles().bytes(),
            cleaned: self.known.tiles().cleaned(),
        }
    }

    /// Only the lanes whose names hold this, in this order.
    pub fn choose(&mut self, search: Option<std::sync::Arc<str>>, order: LaneOrder, cx: &mut Context<Self>) {
        self.scroll.to(0.0);
        self.tell(Event::Choose(search, order), cx);
    }

    /// New rows came, or old ones changed, within this time.
    pub fn changed(&mut self, span: Span, cx: &mut Context<Self>) {
        self.tell(Event::Changed(span), cx);
    }

    /// The lanes in view, each with its place as far as it is known, and those just above and below.
    fn places(&self) -> (Vec<(u64, Option<Lane>)>, Vec<Lane>) {
        let visible = self.scroll.visible();
        let many = visible.end - visible.start;
        let near = visible.start.saturating_sub(many / 2)..(visible.end + many / 2).min(self.scroll.count);
        let seen = visible.clone().map(|place| (place, self.known.lanes().at(place))).collect();
        let near = near
            .filter(|n| !visible.contains(n))
            .filter_map(|place| self.known.lanes().at(place));
        (seen, near.collect())
    }

    /// The names of the lanes in view, with their places.
    fn seen(&self) -> Vec<(u64, LaneKey)> {
        let lanes = self.known.lanes();
        let named = |place| Some((place, lanes.name(lanes.at(place)?)?.clone()));
        self.scroll.visible().filter_map(named).collect()
    }

    /// Says whether the hand is there. As long as it is, no lane changes its place under it.
    fn hand(&mut self, cx: &mut Context<Self>) {
        let hand = Hand {
            over: self.over,
            held: self.drag.is_some(),
        };
        self.tell(Event::Hand(hand), cx);
    }

    fn hear(&mut self, heard: Heard, cx: &mut Context<Self>) {
        let event = match heard {
            Heard::List(number, list) => Event::List(number, list),
            Heard::Bars(number, bars) => Event::Bars(number, bars),
        };
        self.tell(event, cx);
    }

    /// Tells what happened, and does what follows from it.
    fn tell(&mut self, event: Event<'_>, cx: &mut Context<Self>) {
        let (began, frame) = (Instant::now(), matches!(event, Event::Seen(..)));
        // With another order the lanes in view stay where they are.
        let seen = matches!(event, Event::List(..)).then(|| self.seen());
        let todo = self.known.on(event);
        if let Some(seen) = seen {
            let now = |key: &LaneKey| self.known.lanes().place(key);
            self.scroll.to(hold::top(self.scroll.top, f64::from(ROW), &seen, now));
        }
        if let Some(whole) = todo.whole {
            self.view.set_whole(whole, self.follow);
        }
        for (work, away) in self.work.iter_mut().zip(self.known.on_their_way()) {
            if !away {
                // The work goes with its task.
                *work = None;
            }
        }
        if let Some(wanted) = todo.list {
            let reply = Reply::new(wanted.number, Heard::List, self.heard.clone());
            self.work[0] = Some(self.source.lanes(wanted, reply, cx));
        }
        if let Some((number, request)) = todo.bars {
            let reply = Reply::new(number, Heard::Bars, self.heard.clone());
            self.work[1] = Some(self.source.bars(request, reply, cx));
        }
        if todo.news {
            cx.notify();
        }
        if !frame {
            // What a frame does itself is counted there.
            self.took_in += began.elapsed();
        }
    }

    /// Makes the picture for these bounds. It never waits: what isn't there yet is drawn from what is.
    fn picture(&mut self, all: Bounds<Pixels>, window: &Window, cx: &mut Context<Self>) -> Picture {
        let began = Instant::now();
        self.places = Places::of(all);
        self.scroll.view = f64::from(f32::from(self.places.lanes.size.height));
        self.scroll.to(self.scroll.top);
        // As long as nobody knows how many lanes there are, the whole height says "loading".
        let screen = (self.scroll.view / f64::from(ROW)).ceil() as u64;
        self.scroll.count = self.known.lanes().found().unwrap_or(screen);
        self.scroll.to(self.scroll.top);
        let (seen, near) = self.places();
        let lanes: Vec<Lane> = seen.iter().filter_map(|(_, lane)| *lane).collect();
        let (view, width, scale) = (self.view, self.places.width(), window.scale_factor());
        let shown = Shown {
            view,
            width,
            lanes: &lanes,
            near: &near,
        };
        self.tell(Event::Seen(self.scroll.visible(), shown), cx);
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
        let (muted, tiles) = (Theme::get(cx).colors.text_muted, self.known.tiles());
        // Where nothing is on its way any more, a gap has no data.
        let close = |picture: &mut LanePicture, at: At| {
            if self.known.gap(at) == Says::NoData {
                picture.unknown.append(&mut picture.gaps);
            }
        };
        let rows = seen.iter().map(|(place, lane)| {
            let mut picture = match lane {
                Some(lane) => pen.lane(tiles, *lane),
                None => LanePicture {
                    gaps: vec![(0.0, width)],
                    ..LanePicture::default()
                },
            };
            close(&mut picture, lane.map_or(At::Unnamed, |_| At::Lane));
            let name = lane.and_then(|lane| self.known.lanes().name(lane));
            Row {
                top: self.scroll.y(*place),
                name: name.map(|name| short(&name.0, muted, window, cx)),
                picture,
            }
        });
        let rows: Vec<Row> = rows.collect();
        let sum = |of: fn(&LanePicture) -> usize| rows.iter().map(|row| of(&row.picture)).sum();
        let names = rows.iter().filter_map(|row| row.name.as_ref()).map(|name| f32::from(name.width()));
        let mut map = whole.lane(tiles, ALL);
        close(&mut map, At::Map);
        let frame = Frame {
            drew: Duration::ZERO,
            took_in: std::mem::take(&mut self.took_in),
            lanes: rows.len(),
            blocks: sum(|p| p.blocks.len() + p.warnings.len() + p.errors.len()),
            rough: sum(|p| {
                [&p.blocks, &p.warnings, &p.errors]
                    .into_iter()
                    .flatten()
                    .filter(|b| b.rough)
                    .count()
            }),
            signs: sum(|p| p.signs.len()),
            gaps: sum(|p| p.gaps.len()),
            unknown: sum(|p| p.unknown.len()),
            map: (map.gaps.len(), map.unknown.len()),
            names: names.fold(0.0, f32::max),
            step: pen.step.micros(),
        };
        Picture {
            places: self.places,
            map,
            window: view.window(),
            part: match self.drag {
                Some(Drag::Part(a, b)) => Some((a.min(b), a.max(b))),
                _ => None,
            },
            times: match self.known.lanes().rule() {
                Some(_) => times(&view, width, Region::get(cx)),
                None => Vec::new(),
            },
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
        self.hand(cx);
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
                // New rows can have come since.
                before.set_whole(self.view.whole(), Follow::Off);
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
        self.hand(cx);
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

    /// What stands above the names, and the strip below the lanes when something failed.
    fn news(&mut self, cx: &mut Context<Self>) -> (impl IntoElement + use<>, Option<impl IntoElement + use<>>) {
        let t = Theme::get(cx);
        let lanes: Vec<Lane> = self.places().0.into_iter().filter_map(|(_, lane)| lane).collect();
        let shown = Shown {
            view: self.view,
            width: self.places.width(),
            lanes: &lanes,
            near: &[],
        };
        // The strip takes room from the lanes. So it is asked for with the lanes that are there without it: otherwise it would hide the lane that
        // it speaks of, go, show that lane, and come again, with each frame.
        let mut without = self.scroll;
        without.view += if self.strip { f64::from(STRIP) } else { 0.0 };
        let all: Vec<Lane> = without.visible().filter_map(|place| self.known.lanes().at(place)).collect();
        let failure = self.known.failure(&Shown { lanes: &all, ..shown });
        self.strip = failure.is_some();
        let region = Region::get(cx);
        let words = |says: &Says<'_>| -> SharedString { says.words(|n| region.number(n as f64, 0)).into() };
        let line = |words: SharedString| {
            let name = words.clone();
            div().debug_selector(move || name.to_string()).child(words)
        };
        let head = div()
            .absolute()
            .left(px(0.0))
            .top(px(0.0))
            .w(px(NAMES))
            .h(px(MAP + TIMES))
            .flex()
            .flex_col()
            .px(t.space.s2)
            .py(t.space.s1)
            .bg(t.colors.surface_2)
            .text_size(t.text.label.size)
            .line_height(t.text.label.line)
            .text_color(t.colors.text)
            .children(self.known.head(&shown).iter().map(|says| line(words(says))));
        let again = cx.listener(|this: &mut Self, _, _, cx| this.tell(Event::Retry, cx));
        let strip = failure.map(|says| {
            let why = words(&says);
            div()
                .debug_selector(|| "timeline-failure".into())
                .flex()
                .flex_none()
                .h(px(STRIP))
                .items_center()
                .gap(t.space.s2)
                .px(t.space.s2)
                .bg(t.colors.surface_2)
                .text_size(t.text.label.size)
                .line_height(t.text.label.line)
                .text_color(t.colors.text)
                .child(
                    // One line. What is cut off is read under the pointer.
                    div()
                        .id("timeline-why")
                        .flex_1()
                        .min_w(px(0.0))
                        .tooltip(tip::whole(why.clone()))
                        .child(line(why).truncate()),
                )
                .child(Button::new("timeline-retry", Kind::Ordinary, "Try again").on_click(again))
        });
        (head, strip)
    }
}

/// A name as it fits into its column. In a long one the middle is left out: paths and hosts differ at their ends.
fn short(name: &str, color: Hsla, window: &Window, cx: &App) -> ShapedLine {
    let most = name.char_indices().rev().nth(LETTERS / 2);
    let ends = name.char_indices().nth(LETTERS / 2).zip(most);
    let name: SharedString = match ends {
        Some(((first, _), (last, _))) if first < last => format!("{}…{}", &name[..first], &name[last..]).into(),
        _ => name.to_owned().into(),
    };
    let (style, text) = (window.text_style(), Theme::get(cx).text.caption);
    let mut wrapper = window.text_system().line_wrapper(style.font(), text.size);
    let (name, _) = wrapper.truncate_line(name, px(NAMES - 16.0), "…", &[], TruncateFrom::Middle);
    let mut run = style.to_run(name.len());
    run.color = color;
    window.text_system().shape_line(name, text.size, &[run], None)
}

struct Row {
    top: f32,
    /// None: its page isn't there yet.
    name: Option<ShapedLine>,
    picture: LanePicture,
}

/// All that a frame paints.
struct Picture {
    places: Places,
    map: LanePicture,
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
        // The bar in its own colour, and over its lower part the warnings and the errors.
        let bars = |picture: &LanePicture, left: Pixels, floor: Pixels, window: &mut Window| {
            for (blocks, color) in [
                (&picture.blocks, c.chart_1),
                (&picture.warnings, c.warning),
                (&picture.errors, c.danger),
            ] {
                // Mixed with the window's colour and not half transparent: a part lies over its bar, and the two would mix.
                let paler = c.bg.blend(color.opacity(0.55));
                for block in blocks {
                    let corners = (
                        point(left + px(block.from), floor - px(block.high)),
                        point(left + px(block.to), floor),
                    );
                    let color = if block.rough { paler } else { color };
                    window.paint_quad(fill(Bounds::from_corners(corners.0, corners.1), color));
                }
            }
        };

        // Where there is no picture, and why.
        let holes = |picture: &LanePicture, within: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
            let gaps = picture.gaps.iter().map(|gap| (gap, Says::Loading));
            for ((from, to), says) in gaps.chain(picture.unknown.iter().map(|gap| (gap, Says::NoData))) {
                let (left, wide) = (within.left() + px(*from), px(to - from));
                let gap = Bounds::new(point(left, within.top()), size(wide, within.size.height));
                window.paint_quad(fill(gap, c.skeleton));
                if to - from > 60.0 {
                    let word = word(says.words(|n| n.to_string()).into(), c.text_subtle, window);
                    say(&word, point(left + px(4.0), gap.center().y), window, cx);
                }
            }
        };

        holes(&self.map, map, window, cx);
        bars(&self.map, map.left(), map.bottom(), window);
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
        for n in with_room(&rooms, times.size.width.into(), 8.0) {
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
                if let Some(name) = &row.name {
                    say(name, point(all.left() + px(8.0), middle), window, cx);
                }
                window.paint_quad(fill(
                    Bounds::new(point(lanes.left(), floor), size(lanes.size.width, px(1.0))),
                    c.hairline,
                ));
                let within = Bounds::new(point(lanes.left(), top + px(4.0)), size(lanes.size.width, px(ROW - 8.0)));
                holes(&row.picture, within, window, cx);
                bars(&row.picture, lanes.left(), floor, window);
                for sign in &row.picture.signs {
                    let at = point(lanes.left() + px(sign.x), middle);
                    paint_sign(sign.kind, at, c.text, c.bg, window);
                    if sign.says {
                        let more = if sign.more { "+" } else { "" };
                        let number = word(format!("{}{more}", sign.n).into(), c.text, window);
                        let at = at + point(px(8.0), px(0.0));
                        // A plate in the window's colour: on a bar nobody could read the number.
                        let plate = Bounds::new(at - point(px(1.0), px(6.0)), size(number.width() + px(2.0), px(12.0)));
                        window.paint_quad(fill(plate, c.bg).corner_radii(px(2.0)));
                        say(&number, at, window, cx);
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

/// The sign of a mark: the shape that `markers` gives its kind, with an edge, so that it is seen on a bar too.
fn paint_sign(kind: u8, at: Point<Pixels>, color: Hsla, edge: Hsla, window: &mut Window) {
    // The source names no kinds yet. Until it does, the three shapes stand for the first, the second and all others.
    let name = match kind {
        0 => "warning",
        1 => "exception",
        _ => "error",
    };
    let outline = glyph::own(name);
    for (half, color) in [(HALF, edge), (HALF - 1.0, color)] {
        let corners = match outline {
            Outline::Corners(corners) => corners,
            Outline::Round(part) | Outline::Square(part, _) => {
                let half = px(half * part / glyph::WIDEST);
                let round = match outline {
                    Outline::Square(_, round) => half * round,
                    _ => half,
                };
                let square = Bounds::new(at - point(half, half), size(half * 2.0, half * 2.0));
                window.paint_quad(fill(square, color).corner_radii(round));
                continue;
            }
        };
        let mut path = PathBuilder::fill();
        for (n, (x, y)) in corners.iter().enumerate() {
            let to = at + point(px(x * half / glyph::WIDEST), px(y * half / glyph::WIDEST));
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
}

/// The words of the time, each with its place. From five seconds on the kit's axis finds the round ones; closer it knows none.
fn times(view: &View, width: f32, region: &Region) -> Vec<(f32, SharedString)> {
    let seen = view.seen();
    if view.long() >= 5e6 {
        let whole = view.whole().millis();
        let mut axis = Axis::new(whole.from(), whole.until().unwrap_or(i64::MAX));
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
        let (head, failure) = self.news(cx);
        let t = Theme::get(cx);
        div()
            .id("timeline-all")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.colors.bg)
            .track_focus(&self.focus)
            .tab_index(0)
            .role(Role::Group)
            .aria_label("Timeline")
            .on_key_down(cx.listener(Self::key))
            .child(
                div()
                    .id("timeline")
                    .debug_selector(|| "timeline".into())
                    .relative()
                    .flex_1()
                    .min_h(px(0.0))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::pressed))
                    // A click can be over before the next frame, and only from then on the whole window is listened to.
                    .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.released(cx)))
                    .on_scroll(cx.listener(Self::wheel))
                    .on_hover(cx.listener(|this, over, _, cx| {
                        this.over = *over;
                        this.hand(cx);
                    }))
                    .child(picture.size_full())
                    .child(
                        // Nothing to see: it gives the minimap a name.
                        div()
                            .debug_selector(|| "timeline-map".into())
                            .absolute()
                            .left(px(NAMES))
                            .right(px(0.0))
                            .top(px(0.0))
                            .h(px(MAP)),
                    )
                    .child(head),
            )
            .children(failure)
            .children(focus_ring(&self.focus, px(0.0), window, cx))
    }
}
