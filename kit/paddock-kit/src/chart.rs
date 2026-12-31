//! Charts: readings over time with zoom, a shared cursor and marks of events, a heat map, and small charts without axes.
//!
//! What is not known is a gap in every one of them, and "Not known" in words, never a zero. A chart draws for each pixel at most four
//! readings, so its cost hangs on its width: 100,000 readings need no preparation by the program.

mod axis;
mod draw;
mod line;
mod small;

pub use axis::{Axis, Scale, Step};
pub use line::{Line, Reading, Style};
pub use small::{Bar, Bars, Ring, Sparkline};

use crate::button::{Button, Kind, focus_ring, own_focus};
use crate::number::{Region, Thousand};
use crate::press::Clicks;
use crate::text::t;
use crate::theme::{Colors, Contrast, Theme};
use crate::tip::named;
use gpui::accesskit::{Role, Toggled};
use gpui::prelude::FluentBuilder;
use gpui::{
    App, Bounds, ContentMask, Context, Div, ElementId, Entity, FocusHandle, HoverListenerMode, Hsla, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Render, ScrollEvent, ShapedLine,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Window, canvas, div, point, px, size,
};
use line::Place;
use std::cell::Cell;
use std::collections::BTreeSet;
use std::rc::Rc;

/// A chart has so many colours that are told apart. More lines than that are not drawn, and the legend says so.
const COLORS: usize = 8;
/// The room for a word of the time axis.
const APART: f32 = 96.0;
/// So near to the cursor a mark says its name, in pixels.
const NEAR: f32 = 6.0;

type Write = Rc<dyn Fn(f64, &Region) -> SharedString>;

/// How values are written, and in which units they are round.
#[derive(Clone)]
pub struct Measure {
    thousand: Option<f64>,
    write: Write,
}

impl Measure {
    /// Values that `write` puts into words, the unit included. They are round in tens.
    pub fn new(write: impl Fn(f64, &Region) -> SharedString + 'static) -> Self {
        Self {
            thousand: None,
            write: Rc::new(write),
        }
    }

    /// Numbers of a unit, such as `°C`; an empty one is left out.
    pub fn unit(unit: &'static str) -> Self {
        Self::new(move |v, region| {
            let digits = if v == v.trunc() {
                0
            } else if v.abs() < 10.0 {
                2
            } else {
                1
            };
            format!("{} {unit}", region.number(v, digits)).trim_end().to_owned().into()
        })
    }

    /// Per cent, from 0 to 100.
    pub fn percent() -> Self {
        Self::unit("%")
    }

    /// Bytes, round in the unit that they are written in. `after` stands behind it, such as `/s`.
    pub fn bytes(thousand: Thousand, after: &'static str) -> Self {
        Self {
            thousand: Some(match thousand {
                Thousand::Storage => 1000.0,
                Thousand::Memory => 1024.0,
            }),
            write: Rc::new(move |v, region| format!("{}{after}", region.size(v.max(0.0) as u64, thousand)).into()),
        }
    }

    /// The words for a value.
    pub fn write(&self, value: f64, region: &Region) -> SharedString {
        (self.write)(value, region)
    }

    /// The unit in which values up to `highest` are round.
    fn round(&self, highest: f64) -> f64 {
        match self.thousand {
            Some(thousand) if highest >= thousand => thousand.powf(highest.log(thousand).floor()),
            _ => 1.0,
        }
    }
}

/// What a chart shows.
#[derive(Clone)]
pub enum Data {
    /// These lines. Lines without a reading, and no line at all, say that there are none yet.
    Lines(Vec<Line>),
    /// The readings are not known, and this is why.
    Unknown(SharedString),
}

/// A kind of event that a chart marks. Its place among the kinds gives its shape; there are four.
#[derive(Clone)]
pub struct MarkKind {
    /// Its name in the legend.
    pub name: SharedString,
    /// Its colour from the theme.
    pub color: fn(&Colors) -> Hsla,
}

/// An event at a time.
#[derive(Clone)]
pub struct Mark {
    /// The time, in milliseconds since 1970.
    pub at: i64,
    /// The place of its kind among the chart's kinds.
    pub kind: usize,
    /// What happened.
    pub name: SharedString,
}

/// What the pointer does while its button is down.
#[derive(Clone, Copy)]
enum Drag {
    /// Moves the part of the time that is seen; the place where it was last.
    Pan(f32),
    /// Chooses a part from here to the pointer.
    Part(f32),
}

/// Readings over time. The wheel zooms where the pointer is, a drag moves, a drag with Shift chooses a part. The arrow keys move the cursor,
/// `+` and `-` zoom, `0` shows all. Where the axis lets the person choose a time, a click or Enter does.
pub struct Chart {
    name: SharedString,
    axis: Entity<Axis>,
    data: Data,
    kinds: Vec<MarkKind>,
    marks: Rc<[Mark]>,
    scale: Scale,
    measure: Measure,
    heat: bool,
    /// The names in the legend that the person switched off.
    off: BTreeSet<SharedString>,
    drag: Option<(Drag, f32)>,
    /// Where the button went down, for as long as it can still be a click.
    click: Option<f32>,
    focus: FocusHandle,
    /// The row of a heat map that the cursor is in.
    row: usize,
    /// Where all was drawn last, and in it the readings without the words around them.
    places: Rc<Cell<(Bounds<Pixels>, Bounds<Pixels>)>>,
}

impl Chart {
    /// A chart over the time of `axis`, which other charts may share. `name` says what it shows.
    pub fn new(name: impl Into<SharedString>, axis: Entity<Axis>, cx: &mut Context<Self>) -> Self {
        cx.observe(&axis, |_, _, cx| cx.notify()).detach();
        Self {
            name: name.into(),
            axis,
            data: Data::Lines(Vec::new()),
            kinds: Vec::new(),
            marks: Rc::default(),
            scale: Scale::Zero(None),
            measure: Measure::unit(""),
            heat: false,
            off: BTreeSet::new(),
            drag: None,
            click: None,
            focus: cx.focus_handle(),
            row: 0,
            places: Rc::default(),
        }
    }

    /// Where its values begin and end.
    pub fn scale(mut self, scale: Scale) -> Self {
        self.scale = scale;
        self
    }

    /// How its values are written.
    pub fn measure(mut self, measure: Measure) -> Self {
        self.measure = measure;
        self
    }

    /// Draws each line as a row of cells, the stronger the higher the value: a heat map. The scale's highest value has the full colour.
    pub fn heat(mut self) -> Self {
        self.heat = true;
        self
    }

    /// The kinds of events that it marks.
    pub fn kinds(mut self, kinds: Vec<MarkKind>) -> Self {
        self.kinds = kinds;
        self
    }

    /// Shows this data.
    pub fn set(&mut self, data: Data, cx: &mut Context<Self>) {
        self.data = data;
        cx.notify();
    }

    /// Marks these events.
    pub fn set_marks(&mut self, marks: Vec<Mark>, cx: &mut Context<Self>) {
        self.marks = marks.into();
        cx.notify();
    }

    /// The time that it shows.
    pub fn axis(&self) -> &Entity<Axis> {
        &self.axis
    }

    fn lines(&self) -> &[Line] {
        match &self.data {
            Data::Lines(lines) => lines,
            Data::Unknown(_) => &[],
        }
    }

    /// The lines that are drawn, each with its colour. A line keeps its colour when another is switched off.
    fn shown<'a>(&'a self, colors: &'a Colors) -> impl Iterator<Item = (&'a Line, Hsla)> {
        let room = if self.heat { usize::MAX } else { COLORS };
        let lines = self.lines().iter().enumerate().take(room);
        lines
            .filter(|(_, line)| !self.off.contains(&line.name))
            .map(|(n, line)| (line, line.color.unwrap_or(colors.chart()[n % COLORS])))
    }

    /// Whether a reading of this line fills a cell or a column, which begins at its time.
    fn fills(&self, line: &Line) -> bool {
        self.heat || line.style == Style::Columns
    }

    /// Where the line for a time stands, when it is seen: in the middle of a column that begins then. Over a heat map it stands at the time
    /// itself, as in the other charts of its axis.
    fn place(&self, at: i64, axis: &Axis) -> Option<f32> {
        let columns = self.lines().iter().filter(|line| !self.heat && line.style == Style::Columns);
        columns
            .filter_map(|line| line.cell_x(at, axis, self.width()))
            .next()
            .or_else(|| axis.place(at, self.width()))
    }

    /// Changes the axis, for all charts that share it.
    fn turn(&self, cx: &mut Context<Self>, change: impl FnOnce(&mut Axis)) {
        self.axis.update(cx, |axis, cx| {
            change(axis);
            cx.notify();
        });
    }

    fn plot(&self) -> Bounds<Pixels> {
        self.places.get().1
    }

    fn width(&self) -> f32 {
        self.plot().size.width.into()
    }

    /// Pixels from the left side of the plot.
    fn x(&self, at: gpui::Point<Pixels>) -> f32 {
        (at.x - self.plot().left()).into()
    }

    /// Points the cursor to the reading nearest to a place.
    fn point_to(&mut self, place: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        let (x, plot) = (self.x(place), self.plot());
        let rows = self.shown(&Theme::get(cx).colors).count();
        let row = (place.y - plot.top()) / plot.size.height.max(px(1.0)) * rows as f32;
        let row = (row.max(0.0) as usize).min(rows.saturating_sub(1));
        if std::mem::replace(&mut self.row, row) != row {
            cx.notify();
        }
        let near = self.nearest(x, cx);
        let me = cx.entity_id();
        if self.axis.read(cx).cursor() != near {
            self.turn(cx, |axis| axis.point_in(me, near));
        } else {
            // Nothing to draw, but it is this chart now.
            self.axis.update(cx, |axis, _| axis.point_in(me, near));
        }
    }

    /// The time of the reading nearest to a place.
    fn nearest(&self, x: f32, cx: &App) -> Option<i64> {
        let at = self.axis.read(cx).at(x.clamp(0.0, self.width()), self.width()) as i64;
        let near = self
            .shown(&Theme::get(cx).colors)
            .filter_map(|(line, _)| if self.fills(line) { line.holding(at) } else { line.nearest(at) })
            .map(|r| r.at);
        near.min_by_key(|r| r.abs_diff(at))
    }

    fn pressed(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let x = self.x(e.position);
        window.focus(&self.focus, cx);
        self.drag = Some((if e.modifiers.shift { Drag::Part(x) } else { Drag::Pan(x) }, x));
        self.click = (!e.modifiers.shift).then_some(x);
        cx.notify();
    }

    /// The pointer moves with its button down, wherever it is.
    fn dragged(&mut self, x: f32, cx: &mut Context<Self>) {
        let (width, Some((drag, _))) = (self.width(), self.drag) else {
            return;
        };
        self.click = self.click.filter(|from| (from - x).abs() < NEAR);
        if let Drag::Pan(from) = drag {
            self.turn(cx, |axis| axis.pan(f64::from(from - x) / f64::from(width.max(1.0)) * axis.span()));
            self.drag = Some((Drag::Pan(x), x));
        } else {
            self.drag = Some((drag, x.clamp(0.0, width)));
        }
        cx.notify();
    }

    fn released(&mut self, cx: &mut Context<Self>) {
        if let Some((Drag::Part(from), to)) = self.drag.take()
            // A click is no part.
            && (from - to).abs() >= NEAR
        {
            let width = self.width();
            self.turn(cx, |axis| axis.show(axis.at(from, width), axis.at(to, width)));
        }
        if let Some(x) = self.click.take() {
            let near = self.nearest(x, cx);
            self.turn(cx, |axis| axis.clicked(near));
        }
        cx.notify();
    }

    fn wheel(&mut self, e: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let delta = e.delta.pixel_delta(window.line_height());
        let (dx, dy) = (f64::from(f32::from(delta.x)), f64::from(f32::from(delta.y)));
        let (x, width) = (self.x(e.position).clamp(0.0, self.width()), self.width());
        let before = self.axis.read(cx).seen();
        self.turn(cx, |axis| {
            if dx.abs() > dy.abs() {
                axis.pan(-dx / f64::from(width.max(1.0)) * axis.span());
            } else {
                axis.zoom(axis.at(x, width), (-dy * 0.004).exp());
            }
        });
        // When all is seen already, the page scrolls.
        if self.axis.read(cx).seen() != before {
            cx.stop_propagation();
        }
    }

    fn key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let held = e.keystroke.modifiers;
        if held.control || held.platform || held.alt {
            return;
        }
        let middle = |axis: &Axis| axis.cursor().map_or_else(|| axis.at(1.0, 2.0), |c| c as f64);
        match e.keystroke.key.as_str() {
            "left" if held.shift => self.turn(cx, |axis| axis.pan(-0.1 * axis.span())),
            "right" if held.shift => self.turn(cx, |axis| axis.pan(0.1 * axis.span())),
            "up" if self.heat => self.choose_row(self.row.saturating_sub(1), cx),
            "down" if self.heat => self.choose_row(self.row + 1, cx),
            "left" => self.step(false, cx),
            "right" => self.step(true, cx),
            "+" | "=" | "up" => self.turn(cx, |axis| axis.zoom(middle(axis), 0.8)),
            "-" | "down" => self.turn(cx, |axis| axis.zoom(middle(axis), 1.25)),
            "home" | "end" => self.point_to_end(e.keystroke.key == "end", cx),
            "enter" if self.axis.read(cx).cursor().is_some() => self.turn(cx, |axis| axis.clicked(axis.cursor())),
            "0" => self.turn(cx, Axis::show_whole),
            "escape" if self.axis.read(cx).cursor().is_some() => self.turn(cx, |axis| axis.point_to(None)),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// Moves the cursor to the next reading that stands on another pixel, and the part that is seen along with it. Without a cursor it begins at
    /// the chosen time.
    fn step(&self, forward: bool, cx: &mut Context<Self>) {
        let axis = self.axis.read(cx);
        let pixel = axis.span() / f64::from(self.width().max(1.0));
        let from = match (axis.cursor().or(axis.chosen()), forward) {
            (Some(at), true) => at.saturating_add(pixel as i64),
            (Some(at), false) => at.saturating_sub(pixel as i64),
            // From outside: the first or the last one that is seen.
            (None, true) => (axis.seen().0 as i64).saturating_sub(1),
            (None, false) => (axis.seen().1 as i64).saturating_add(1),
        };
        let colors = &Theme::get(cx).colors;
        let next = self.shown(colors).filter_map(|(line, _)| line.next(from, forward));
        // At an end it stays, and comes back into sight.
        let Some(next) = (if forward { next.min() } else { next.max() }).or(axis.cursor()) else {
            return;
        };
        self.turn(cx, |axis| axis.point_at(next));
    }

    /// The first or the last reading of all.
    fn point_to_end(&self, last: bool, cx: &mut Context<Self>) {
        let colors = &Theme::get(cx).colors;
        let ends = self
            .shown(colors)
            .filter_map(|(line, _)| if last { line.readings.last() } else { line.readings.first() });
        let end = if last { ends.map(|r| r.at).max() } else { ends.map(|r| r.at).min() };
        if let Some(at) = end {
            self.turn(cx, |axis| axis.point_at(at));
        }
    }

    fn choose_row(&mut self, row: usize, cx: &mut Context<Self>) {
        self.row = row.min(self.shown(&Theme::get(cx).colors).count().saturating_sub(1));
        cx.notify();
    }

    fn switch(&mut self, name: &SharedString, cx: &mut Context<Self>) {
        if !self.off.remove(name) {
            self.off.insert(name.clone());
        }
        cx.notify();
    }

    /// The names with their colours; a click switches one off or on.
    fn legend(&self, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let colors = &theme.colors;
        let mut items = Vec::new();
        let more = self.lines().len().saturating_sub(COLORS);
        // One line has its name in the chart's own.
        if self.lines().len() > 1 && !self.heat {
            let lines = self.lines().iter().take(COLORS).enumerate();
            let lines: Vec<_> = lines
                .map(|(n, line)| (line.name.clone(), line.style, line.color.unwrap_or(colors.chart()[n])))
                .collect();
            for (n, (name, style, color)) in lines.into_iter().enumerate() {
                let key = canvas(
                    |_, _, _| {},
                    move |b, _, window, _| match style {
                        Style::Columns => window.paint_quad(gpui::fill(b, color).corner_radii(px(2.0))),
                        _ => draw::line(&[b.left_center(), b.right_center()], style == Style::Dashed, color, window),
                    },
                );
                let key = key.w(px(if style == Style::Columns { 8.0 } else { 16.0 })).h(px(8.0));
                items.push(self.item(("chart-line", n).into(), name, key, theme, window, cx));
            }
        }
        for (n, kind) in self.kinds.clone().into_iter().enumerate() {
            let color = (kind.color)(colors);
            let key = canvas(|_, _, _| {}, move |b, _, window, _| draw::mark(n, b.center(), color, window));
            items.push(self.item(("chart-kind", n).into(), kind.name, key.size(px(12.0)), theme, window, cx));
        }
        if more > 0 && !self.heat {
            let more = t("chart-more").replace("{count}", &more.to_string());
            items.push(div().debug_selector(|| "chart-more".into()).child(more).into_any_element());
        }
        items
    }

    fn item(
        &self,
        id: ElementId,
        name: SharedString,
        key: impl IntoElement,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let off = self.off.contains(&name);
        let focus = own_focus(&id, window, cx);
        let ring = focus_ring(&focus, px(2.0), window, cx);
        let label = words((id.clone(), "name"), name.clone(), px(180.0), theme, window);
        let switches = {
            let name = name.clone();
            cx.listener(move |chart: &mut Self, _: &gpui::ClickEvent, _, cx| chart.switch(&name, cx))
        };
        gpui_kit::base::Button::new(id)
            .accessibility_label(name.clone())
            .aria_toggled(Toggled::from(!off))
            .track_focus(&focus)
            .relative()
            .flex()
            .items_center()
            .gap(theme.space.s1)
            .cursor_pointer()
            // A button's own line is lower, and cuts the letters below.
            .line_height(theme.text.label.line)
            .child(div().flex_none().when(off, |d| d.opacity(0.3)).child(key))
            .child(label.when(off, |d| d.line_through()))
            .clicks(format!("{name} {off}"), switches)
            .children(ring)
            .into_any_element()
    }

    /// What was read at the cursor, when its time is seen.
    fn at_cursor(&self, cx: &App) -> Option<AtCursor> {
        let (axis, region) = (self.axis.read(cx), Region::get(cx));
        let at = axis.cursor()?;
        let (x, place) = (self.place(at, axis)?, axis.x(at as f64, self.width()));
        let when = axis.date_time(at);
        // Within minutes the seconds count, and nobody asks for the day.
        let when = when.map_or_else(
            || t("chart-not-known"),
            |when| match axis.span() < 600_000.0 {
                true => region.time_with_seconds(when.time()).into(),
                false => region.date_time(when).into(),
            },
        );
        // Of a heat map only the row under the cursor speaks.
        let (first, most) = if self.heat { (self.row, 1) } else { (0, COLORS) };
        let values = self.shown(&Theme::get(cx).colors).skip(first).take(most).map(|(line, color)| {
            // Another line may have been read at other times: a value counts as long as the place is the same for the eye.
            let near = line
                .nearest(at)
                .filter(|r| (axis.x(r.at as f64, self.width()) - place).abs() <= NEAR);
            let says = near.and_then(|r| {
                let value = r.value?;
                Some(match &line.says {
                    Some(says) => says(&r, region),
                    None => self.measure.write(value, region),
                })
            });
            Value {
                name: line.name.clone(),
                color,
                known: says.is_some(),
                says: says.unwrap_or_else(|| t("chart-not-known")),
            }
        });
        Some(AtCursor {
            x,
            when,
            values: values.collect(),
            marks: self.marks_near(x, axis).map(|m| m.name.clone()).take(4).collect(),
        })
    }

    /// The values at the cursor, beside it.
    fn readout(&self, theme: &Theme, cx: &App) -> Option<impl IntoElement + use<>> {
        let (all, plot) = self.places.get();
        let AtCursor { x, when, values, marks } = self.at_cursor(cx).filter(|_| self.drag.is_none())?;
        let (c, space, text) = (theme.colors, theme.space, theme.text.label);
        let rows = values.into_iter().map(|v| {
            div()
                .flex()
                .items_center()
                .gap(space.s2)
                .when(!self.heat, |d| d.child(div().flex_none().w(px(10.0)).h(px(2.0)).bg(v.color)))
                // A tooltip can't be reached here, so a long name takes more lines.
                .child(div().flex_1().min_w(px(0.0)).text_color(c.text_muted).child(v.name.clone()))
                .child(
                    div()
                        .debug_selector({
                            let said = v.said();
                            move || said
                        })
                        .flex_none()
                        .text_color(if v.known { c.text } else { c.text_subtle })
                        .child(v.says),
                )
        });
        let rows: Vec<_> = rows.collect();
        let marks = marks
            .into_iter()
            .map(|m| div().debug_selector(|| format!("mark: {m}")).child(m.clone()));
        let marks: Vec<_> = marks.collect();
        let right = x > self.width() / 2.0;
        let from_left = plot.left() - all.left() + px(x);
        Some(
            div()
                .debug_selector(|| "chart-readout".into())
                .absolute()
                .top(plot.top() - all.top() + space.s1)
                .when(!right, |d| d.left(from_left + space.s2))
                .when(right, |d| d.right(all.size.width - from_left + space.s2))
                .max_w(px(280.0))
                .flex()
                .flex_col()
                .px(space.s2)
                .py(space.s1)
                .text_size(text.size)
                .line_height(text.line)
                .bg(c.surface_3)
                .border_1()
                .border_color(c.border_strong)
                .rounded(theme.radius.control)
                .child(div().text_color(c.text_muted).child(when))
                .children(rows)
                .children(marks),
        )
    }

    fn marks_near<'a>(&'a self, x: f32, axis: &'a Axis) -> impl Iterator<Item = &'a Mark> {
        let near = move |m: &&Mark| (axis.x(m.at as f64, self.width()) - x).abs() <= NEAR;
        self.marks.iter().filter(|m| self.is_on(m)).filter(near)
    }

    fn is_on(&self, mark: &Mark) -> bool {
        self.kinds.get(mark.kind).is_some_and(|kind| !self.off.contains(&kind.name))
    }
}

/// What was read at the time of the cursor.
struct AtCursor {
    /// Pixels from the left side of the plot.
    x: f32,
    when: SharedString,
    values: Vec<Value>,
    marks: Vec<SharedString>,
}

/// One line's reading at the cursor.
struct Value {
    name: SharedString,
    color: Hsla,
    known: bool,
    says: SharedString,
}

impl Value {
    fn said(&self) -> String {
        format!("{}: {}", self.name, self.says)
    }
}

impl AtCursor {
    fn said(&self) -> String {
        let values = self.values.iter().map(Value::said);
        let marks = self.marks.iter().map(ToString::to_string);
        let all = std::iter::once(self.when.to_string()).chain(values).chain(marks);
        all.collect::<Vec<_>>().join("; ")
    }
}

/// What of a chart is painted by hand, without the chart itself.
struct Drawing {
    axis: Axis,
    lines: Vec<(Line, Hsla)>,
    names: Vec<SharedString>,
    marks: Vec<(f32, usize, Hsla)>,
    /// The times of the columns and where their middles stand: the words of the time stand under some of them.
    columns: Option<Vec<(i64, f32)>>,
    /// Where the lines of the cursor and of the chosen time stand.
    cursor: Option<f32>,
    chosen: Option<f32>,
    /// The lowest and the highest value.
    ends: (f64, f64),
    /// The values with a word.
    values: Vec<(f64, SharedString)>,
    heat: bool,
    row: Option<usize>,
    part: Option<(f32, f32)>,
    /// The height of the lane with the marks.
    lane: Pixels,
    theme: Theme,
}

impl Drawing {
    /// Where the readings stand in `all`: beside the longest word of the values, above the lane and the times.
    fn plot(&self, all: Bounds<Pixels>, window: &Window) -> Bounds<Pixels> {
        let (space, text) = (self.theme.space, self.theme.text.caption);
        let words = if self.heat {
            &self.names
        } else {
            &self.values.iter().map(|(_, w)| w.clone()).collect()
        };
        let widths = words
            .iter()
            .map(|w| draw::word(w.clone(), text.size, self.theme.colors.text, window).width());
        let left = widths.fold(px(0.0), Pixels::max).min(px(160.0)) + space.s2;
        let (above, below) = (text.line / 2.0, text.line + space.s1 + self.lane);
        let room = size(all.size.width - left - space.s2, all.size.height - above - below);
        Bounds::new(
            all.origin + point(left, above),
            size(room.width.max(px(0.0)), room.height.max(px(0.0))),
        )
    }

    /// The words below the plot, each with the place where it begins.
    fn times(&self, all: Bounds<Pixels>, plot: Bounds<Pixels>, region: &Region, window: &Window) -> Vec<(ShapedLine, Pixels)> {
        let (space, width) = (self.theme.space, f32::from(plot.size.width));
        let word = |at: i64, step: Step| {
            let when = self.axis.date_time(at)?;
            let midnight = when.time() == jiff::civil::Time::midnight();
            let word: SharedString = match step {
                Step::Part(millis) if !midnight && millis < 60_000 => region.time_with_seconds(when.time()).into(),
                Step::Part(_) if !midnight => region.time(when.time()).into(),
                _ => region.date(when.date()).into(),
            };
            Some(draw::word(
                word,
                self.theme.text.caption.size,
                self.theme.colors.text_subtle,
                window,
            ))
        };
        let Some(columns) = &self.columns else {
            let (ticks, step) = self.axis.ticks(width, APART);
            let words = ticks.into_iter().filter_map(|at| {
                let (w, x) = (word(at, step)?, plot.left() + px(self.axis.x(at as f64, width)));
                // At an end a word moves in; it never leaves the chart.
                let end = (plot.right() + space.s2 - w.width()).max(plot.left());
                let left = (x - w.width() / 2.0).clamp(plot.left() - space.s2, end);
                Some((w, left))
            });
            return words.collect();
        };
        // Between two columns nobody knows which one a word means. So each stands under the middle of its own, the newest first.
        let apart = columns.windows(2).map(|two| (two[1].0 - two[0].0, two[1].1 - two[0].1));
        let (time, room) = apart.reduce(|a, b| (a.0.min(b.0), a.1.min(b.1))).unwrap_or((i64::MAX, APART));
        // A day has 23 hours when the clocks go forward.
        let step = if time >= 20 * 3_600_000 { Step::Days(1) } else { Step::Part(time) };
        let every = (APART / room.max(0.01)).ceil() as usize;
        let place = |&(at, x): &(i64, f32)| {
            let (w, x) = (word(at, step)?, plot.left() + px(x));
            let left = x - w.width() / 2.0;
            let is_whole = left >= all.left() && left + w.width() <= plot.right() + space.s2;
            ((plot.left()..=plot.right()).contains(&x) && is_whole).then_some((w, left))
        };
        let newest = columns.iter().rposition(|column| place(column).is_some());
        let some = newest.into_iter().flat_map(|newest| (0..=newest).rev().step_by(every.max(1)));
        some.filter_map(|n| place(&columns[n])).collect()
    }

    /// The columns of a line. There is a gap of two pixels between those that have the room, and none is wider than 24.
    fn columns_of(&self, line: &Line, plot: Bounds<Pixels>) -> Vec<Bounds<Pixels>> {
        let floor = self.y(0f64.clamp(self.ends.0, self.ends.1), plot);
        let cells = line.cells(&self.axis, plot.size.width.into()).into_iter();
        let one = |(left, right, value): (f32, f32, f64)| {
            let wide = if right - left > 6.0 {
                (right - left - 2.0).min(24.0)
            } else {
                right - left
            };
            let left = plot.left() + px(left + (right - left - wide) / 2.0);
            let y = self.y(value, plot);
            Bounds::from_corners(point(left, y.min(floor)), point(left + px(wide), y.max(floor)))
        };
        cells.map(one).collect()
    }

    /// Where a value stands.
    fn y(&self, value: f64, plot: Bounds<Pixels>) -> Pixels {
        let (from, to) = self.ends;
        plot.bottom() - plot.size.height * ((value - from) / (to - from)) as f32
    }

    fn paint(&self, all: Bounds<Pixels>, plot: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let (c, space, text) = (&self.theme.colors, self.theme.space, self.theme.text.caption);
        let width = f32::from(plot.size.width);
        let word = |w: &SharedString, window: &Window| draw::word(w.clone(), text.size, c.text_subtle, window);
        let (from, to) = self.ends;
        let y = |v: f64| self.y(v, plot);
        if self.heat {
            let row = plot.size.height / self.names.len().max(1) as f32;
            // Rows that are lower than a word name only every second or third.
            let every = (text.line / row.max(px(1.0))).ceil().max(1.0) as usize;
            for (n, name) in self.names.iter().enumerate().step_by(every) {
                let w = draw::word_in(px(160.0), name, text.size, c.text_subtle, window);
                let at = point(plot.left() - space.s2 - w.width(), plot.top() + row * (n as f32 + 0.5));
                draw::say(&w, at, text.line, window, cx);
            }
        } else {
            for (value, name) in &self.values {
                let w = word(name, window);
                draw::say(&w, point(plot.left() - space.s2 - w.width(), y(*value)), text.line, window, cx);
                let rule = Bounds::new(point(plot.left(), y(*value).round()), size(plot.size.width, px(1.0)));
                window.paint_quad(gpui::fill(rule, c.chart_grid));
            }
        }
        for (w, left) in self.times(all, plot, Region::get(cx), window) {
            let middle = plot.bottom() + self.lane + space.s1 + text.line / 2.0;
            draw::say(&w, point(left, middle), text.line, window, cx);
        }
        let floor = y(0f64.clamp(from, to));
        // A line at the highest value is as thick as elsewhere.
        let bounds = plot.dilate(px(1.0));
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for (n, (line, color)) in self.lines.iter().enumerate() {
                if self.heat {
                    self.row(n, line, *color, plot, window);
                } else if line.style == Style::Columns {
                    for column in self.columns_of(line, plot) {
                        window.paint_quad(gpui::fill(column, *color));
                    }
                } else {
                    for part in line.parts(&self.axis, width) {
                        let place = |(x, v): &Place| point(plot.left() + px(*x), y(*v));
                        let points: Vec<_> = part.iter().map(place).collect();
                        if line.style == Style::Area {
                            draw::area(&points, floor, draw::fading(*color), window);
                        }
                        draw::line(&points, line.style == Style::Dashed, *color, window);
                    }
                }
            }
            if let Some((a, b)) = self.part {
                let part = Bounds::from_corners(
                    point(plot.left() + px(a.min(b)), plot.top()),
                    point(plot.left() + px(a.max(b)), plot.bottom()),
                );
                window.paint_quad(
                    gpui::fill(part, self.theme.accent.tint)
                        .border_widths(px(1.0))
                        .border_color(self.theme.accent.text),
                );
            }
        });
        for (x, kind, color) in &self.marks {
            draw::mark(*kind, point(plot.left() + px(*x), plot.bottom() + self.lane / 2.0), *color, window);
        }
        if let Some(x) = self.chosen {
            let line = Bounds::new(point(plot.left() + px(x - 1.0), plot.top()), size(px(2.0), plot.size.height));
            window.paint_quad(gpui::fill(line, self.theme.accent.text));
        }
        if let Some(x) = self.cursor {
            let x = plot.left() + px(x);
            window.paint_quad(gpui::fill(
                Bounds::new(point(x, plot.top()), size(px(1.0), plot.size.height)),
                c.text_subtle,
            ));
            for (line, color) in self.lines.iter().filter(|(line, _)| !self.heat && line.style != Style::Columns) {
                let near = self.axis.cursor().and_then(|at| line.nearest(at).filter(|r| r.at == at)?.value);
                if let Some(value) = near.filter(|v| (from..=to).contains(v)) {
                    draw::dot(point(x, y(value)), 10.0, c.surface_1, window);
                    draw::dot(point(x, y(value)), 7.0, *color, window);
                }
            }
        }
    }

    /// One row of a heat map. Zero is a cell too, in a quiet grey; what is not known has none.
    fn row(&self, n: usize, line: &Line, color: Hsla, plot: Bounds<Pixels>, window: &mut Window) {
        let (width, high) = (f32::from(plot.size.width), plot.size.height / self.lines.len().max(1) as f32);
        let gap = if high > px(6.0) { px(1.0) } else { px(0.0) };
        let (from, to) = self.ends;
        let (top, bottom) = (plot.top() + high * n as f32, plot.top() + high * (n + 1) as f32 - gap);
        // How faint the lowest values are. In more contrast a zero stands out from a gap.
        let least = match self.theme.look.contrast {
            Contrast::Standard => 0.35,
            Contrast::More => 1.0,
        };
        for (left, right, value) in line.cells(&self.axis, width) {
            let part = ((value - from) / (to - from)).clamp(0.0, 1.0) as f32;
            let fill = draw::mix(color, self.theme.colors.chart_neutral_bar, part).opacity(least + (1.0 - least) * part);
            let cell = Bounds::from_corners(point(plot.left() + px(left), top), point(plot.left() + px(right), bottom));
            window.paint_quad(gpui::fill(cell, fill));
        }
        if self.row == Some(n) {
            let row = Bounds::from_corners(point(plot.left(), top), point(plot.right(), bottom));
            window.paint_quad(gpui::outline(row, self.theme.colors.text, gpui::BorderStyle::Solid));
        }
    }
}

impl Chart {
    fn drawing(&self, cx: &App) -> Drawing {
        let theme = *Theme::get(cx);
        let axis = self.axis.read(cx).clone();
        let lines: Vec<_> = self.shown(&theme.colors).map(|(line, color)| (line.clone(), color)).collect();
        // One colour for all rows: how strong it is says how high the value is.
        let lines: Vec<_> = lines
            .into_iter()
            .map(|(line, color)| if self.heat { (line, theme.colors.chart_1) } else { (line, color) })
            .collect();
        let ranges = lines.iter().filter_map(|(line, _)| line.range);
        let range = ranges.reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)));
        let all = self.places.get().0;
        // A word for about every 44 pixels.
        let count = ((f32::from(all.size.height) / 44.0) as usize).clamp(2, 6);
        let highest = match self.scale {
            Scale::Zero(Some(most)) => most,
            _ => range.map_or(0.0, |r| r.1),
        };
        let (from, to, values) = self.scale.range(range, self.measure.round(highest), count);
        let region = Region::get(cx);
        let width = self.width();
        // Marks of one kind on one pixel are one.
        let mut marks: Vec<(f32, usize)> = Vec::new();
        for mark in self.marks.iter().filter(|m| self.is_on(m)) {
            let x = axis.x(mark.at as f64, width).round();
            if (0.0..=width).contains(&x) && !marks.contains(&(x, mark.kind)) {
                marks.push((x, mark.kind));
            }
        }
        let color = |kind: usize| (self.kinds[kind].color)(&theme.colors);
        let columns = self.lines().iter().find(|line| !self.heat && line.style == Style::Columns);
        Drawing {
            columns: columns.map(|line| line.middles(&axis, width)),
            cursor: axis.cursor().and_then(|at| self.place(at, &axis)),
            chosen: axis.chosen().and_then(|at| self.place(at, &axis)),
            names: lines.iter().map(|(line, _)| line.name.clone()).collect(),
            lines,
            marks: marks.into_iter().map(|(x, kind)| (x, kind, color(kind))).collect(),
            ends: (from, to),
            values: values.into_iter().map(|v| (v, self.measure.write(v, region))).collect(),
            heat: self.heat,
            row: (self.heat && axis.cursor().is_some()).then_some(self.row),
            part: match self.drag {
                Some((Drag::Part(from), to)) => Some((from, to)),
                _ => None,
            },
            lane: if self.kinds.is_empty() { px(0.0) } else { theme.layout.chart_lane },
            axis,
            theme,
        }
    }

    /// What a chart without a picture says: why nothing is known, or that nothing was read yet, or not in this time.
    fn nothing(&self, cx: &App) -> Option<(SharedString, Option<SharedString>)> {
        match &self.data {
            Data::Unknown(why) => Some((t("chart-not-known"), Some(why.clone()))),
            Data::Lines(lines) if lines.iter().all(|l| l.range.is_none()) => Some((t("chart-empty"), None)),
            Data::Lines(lines) if !lines.iter().any(|l| l.is_in(self.axis.read(cx).all())) => Some((t("chart-empty-here"), None)),
            Data::Lines(_) => None,
        }
    }

    /// The chart in words, for who doesn't see it.
    fn said(&self, cx: &App) -> String {
        let region = Region::get(cx);
        let said = match self.nothing(cx) {
            Some((what, why)) => [Some(what), why].into_iter().flatten().map(|s| s.to_string()).collect::<Vec<_>>(),
            None => {
                let lines = self.lines().iter().take(if self.heat { usize::MAX } else { COLORS });
                lines
                    .map(|line| latest_and_highest(line, |v| self.measure.write(v, region)))
                    .collect()
            }
        };
        format!("{}: {}", self.name, said.join("; "))
    }
}

/// A line in words: its latest and its highest value.
fn latest_and_highest(line: &Line, write: impl Fn(f64) -> SharedString) -> String {
    let Some((_, highest)) = line.range else {
        return format!("{}: {}", line.name, t("chart-empty"));
    };
    let latest = line.last().and_then(|r| r.value).map_or_else(|| t("chart-not-known"), &write);
    format!(
        "{}: {} {latest}, {} {}",
        line.name,
        t("chart-latest"),
        t("chart-highest"),
        write(highest)
    )
}

/// A name with only so much room. When it is cut, the tooltip has all of it.
fn words(id: impl Into<ElementId>, name: SharedString, room: Pixels, theme: &Theme, window: &Window) -> Stateful<Div> {
    let cut = draw::word(name.clone(), theme.text.label.size, theme.colors.text, window).width() > room;
    div()
        .id(id)
        .min_w(px(0.0))
        .max_w(room)
        .truncate()
        .child(name.clone())
        .when(cut, |d| d.tooltip(named("whole-text", name)))
}

impl Render for Chart {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *Theme::get(cx);
        let (c, space, text) = (theme.colors, theme.space, theme.text.label);
        let legend = self.legend(&theme, window, cx);
        let nothing = self.nothing(cx);
        let zoomed = nothing.is_none() && self.axis.read(cx).is_zoomed();
        // The button that comes with a zoom has its room before, so that nothing moves under the pointer.
        let head = (nothing.is_none() || !legend.is_empty()).then(|| {
            let reset = zoomed.then(|| {
                let all = cx.listener(|chart, _, _, cx| chart.turn(cx, Axis::show_whole));
                Button::new("chart-reset", Kind::Quiet, t("chart-reset")).on_click(all)
            });
            let names = div()
                .flex()
                .flex_1()
                .flex_wrap()
                .items_center()
                .gap_x(space.s4)
                .gap_y(space.s1)
                .children(legend);
            div()
                .flex()
                .flex_none()
                .items_center()
                .min_h(theme.density.button_height)
                .child(names)
                .children(reset)
        });
        let body = match nothing {
            Some((what, why)) => {
                let why = why.map(|why| {
                    div()
                        .max_w(px(480.0))
                        .debug_selector(|| "chart-why".into())
                        .text_color(c.text_subtle)
                        .child(why)
                });
                let said = what.clone();
                let what = div().debug_selector(move || said.to_string()).child(what);
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .text_center()
                    .child(what)
                    .children(why)
                    .into_any_element()
            }
            None => self.plotted(&theme, window, cx).into_any_element(),
        };
        div()
            .id("chart")
            .debug_selector(|| "chart".into())
            .role(Role::Group)
            .aria_label(self.said(cx))
            .size_full()
            .flex()
            .flex_col()
            .gap(space.s1)
            .text_size(text.size)
            .line_height(text.line)
            .text_color(c.text_muted)
            .children(head)
            .child(div().flex_1().min_h(px(0.0)).child(body))
    }
}

impl Chart {
    fn plotted(&self, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (drawing, places, chart) = (self.drawing(cx), self.places.clone(), cx.entity());
        let dragging = self.drag.is_some();
        let picture = canvas(
            move |all, window, cx| {
                let plot = drawing.plot(all, window);
                if places.replace((all, plot)) != (all, plot) {
                    // What hangs on the size is right from the next time on.
                    let chart = chart.clone();
                    window.defer(cx, move |_, cx| chart.update(cx, |_, cx| cx.notify()));
                }
                (drawing, plot, chart)
            },
            move |all, (drawing, plot, chart), window, cx| {
                drawing.paint(all, plot, window, cx);
                if dragging {
                    let up = chart.clone();
                    window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                        if phase.capture() {
                            chart.update(cx, |chart, cx| match e.pressed_button {
                                Some(_) => chart.dragged(chart.x(e.position), cx),
                                // The button was let go outside the window.
                                None => chart.released(cx),
                            });
                        }
                    });
                    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                        if phase.capture() {
                            up.update(cx, |chart, cx| chart.released(cx));
                        }
                    });
                }
            },
        );
        div()
            .id("chart-plot")
            .debug_selector(|| "chart-plot".into())
            .relative()
            .size_full()
            .track_focus(&self.focus)
            .tab_index(0)
            // The arrow keys move the cursor, and a screen reader says the value then.
            .role(Role::Slider)
            .aria_label(self.name.clone())
            .aria_value(self.at_cursor(cx).map_or_else(|| t("chart-no-cursor"), |read| read.said().into()))
            .cursor_crosshair()
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::pressed))
            // A click can be over before the next frame, and only from then on the whole window is listened to.
            .on_mouse_up(MouseButton::Left, cx.listener(|chart, _, _, cx| chart.released(cx)))
            .on_mouse_move(cx.listener(|chart, e: &MouseMoveEvent, _, cx| {
                if chart.drag.is_none() {
                    chart.point_to(e.position, cx);
                }
            }))
            // A key moves the cursor too, and that is no leaving.
            .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
            .on_hover(cx.listener(|chart, on: &bool, _, cx| {
                if !on {
                    let me = cx.entity_id();
                    chart.turn(cx, |axis| axis.leave(me));
                }
            }))
            .on_scroll(cx.listener(Self::wheel))
            .child(picture.size_full())
            .children(self.readout(theme, cx))
            .children(focus_ring(&self.focus, px(0.0), window, cx))
    }
}

#[cfg(all(test, feature = "test-support"))]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;
    use crate::test_support::{Page, start};
    use crate::theme::{Accent, Look};
    use gpui::{AppContext, TestAppContext, WindowHandle, WindowOptions};
    use jiff::ToSpan;
    use jiff::civil::date;
    use jiff::tz::TimeZone;

    #[expect(clippy::disallowed_methods, reason = "a window in memory, below the crate that opens windows")]
    fn shown(cx: &TestAppContext, axis: Axis, with: fn(Chart) -> Chart, line: Line) -> (Page, WindowHandle<Chart>) {
        cx.update(|cx| {
            let axis = cx.new(|_| axis);
            let build = move |cx: &mut Context<Chart>| {
                let mut chart = with(Chart::new("Hours", axis, cx));
                chart.set(Data::Lines(vec![line]), cx);
                chart
            };
            cx.open_window(WindowOptions::default(), |_, cx| cx.new(build)).detach();
        });
        cx.run_until_parked();
        let window = cx.windows().last().unwrap().downcast::<Chart>().unwrap();
        let page = Page::new("chart", window.into(), cx);
        page.resize(900.0, 300.0);
        (page, window)
    }

    /// Who reads a column needs its own day under it.
    #[gpui::test]
    fn a_word_of_the_time_stands_under_the_middle_of_its_own_column(cx: &mut TestAppContext) {
        let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
        // The clocks go forward on the 28th of March, and nobody knows the 26th.
        let zone = TimeZone::get("Europe/Berlin").unwrap();
        let days: Vec<_> = date(2027, 3, 18).series(1.day()).take(15).collect();
        let starts: Vec<_> = days
            .iter()
            .map(|day| day.to_zoned(zone.clone()).unwrap().timestamp().as_millisecond())
            .collect();
        let readings = starts[..14]
            .iter()
            .enumerate()
            .map(|(n, at)| Reading::new(*at, (n != 8).then_some(5.0)));
        let line = Line::new("Hours", readings.collect()).style(Style::Columns);
        let (from, to) = (starts[0], starts[14]);
        let axis = Axis::new(from, to).in_zone(zone);
        let (page, window) = shown(&cx, axis, |chart| chart, line);
        for (width, every) in [(1700.0, 1), (700.0, 3), (380.0, 4)] {
            page.resize(width, 300.0);
            let (words, columns) = cx.update(|cx| {
                let look = |chart: &mut Chart, window: &mut Window, cx: &mut Context<Chart>| {
                    let (all, plot) = chart.places.get();
                    let drawing = chart.drawing(cx);
                    let words = drawing.times(all, plot, Region::get(cx), window);
                    let middle = |(w, left): (ShapedLine, Pixels)| (w.text.clone(), left + w.width() / 2.0);
                    let columns = drawing.columns_of(&drawing.lines[0].0, plot);
                    (words.into_iter().map(middle).collect::<Vec<_>>(), columns)
                };
                window.update(cx, look).unwrap()
            });
            let known: Vec<_> = days[..14].iter().filter(|day| **day != date(2027, 3, 26)).collect();
            assert_eq!(columns.len(), known.len());
            let mut places = Vec::new();
            for (word, middle) in &words {
                let place = days.iter().position(|day| *word == cx.read(|cx| Region::get(cx).date(*day)));
                places.push(place.unwrap());
                if let Some(n) = known.iter().position(|day| **day == days[place.unwrap()]) {
                    let of = columns[n].center().x;
                    assert!(
                        (of - *middle).abs() < px(0.6),
                        "{width}: {word} at {middle:?}, its column at {of:?}"
                    );
                }
            }
            assert!(places.windows(2).all(|two| two[0] - two[1] == every), "{width}: {places:?}");
            assert!(places.len() > 1 && places[0] >= 12, "{width}: the newest that has room: {places:?}");
        }
    }

    /// A column or a cell stands for the time from its left side on. Each place in it says its own value. In a column the cursor stands in the
    /// middle.
    #[gpui::test]
    fn the_whole_of_a_column_says_its_own_value(cx: &mut TestAppContext) {
        const HOUR: i64 = 3_600_000;
        let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
        let readings = || (0..10).map(|n| Reading::new(n * HOUR, Some(n as f64 * 100.0))).collect();
        let line = Line::new("On", readings()).style(Style::Columns);
        let as_columns = shown(&cx, Axis::new(0, 10 * HOUR), |chart| chart, line);
        let as_cells = shown(&cx, Axis::new(0, 10 * HOUR), Chart::heat, Line::new("On", readings()));
        for ((page, window), stands) in [(as_columns, 0.35), (as_cells, 0.3)] {
            let (all, plot) = cx.read(|cx| window.read(cx).unwrap().places.get());
            let mut places = Vec::new();
            // The left, the middle and the right of the fourth.
            for part in [0.05, 0.5, 0.95] {
                let x = plot.left() + plot.size.width * ((3.0 + part) / 10.0);
                page.point_at("chart-plot", (x - all.center().x).into(), 0.0);
                assert!(page.shows("On: 300"), "{stands}, {part}");
                let look = |chart: &Chart, cx: &App| (chart.axis.read(cx).cursor(), chart.drawing(cx).cursor.unwrap());
                let (at, line) = cx.read(|cx| look(window.read(cx).unwrap(), cx));
                assert_eq!(at, Some(3 * HOUR));
                places.push(line);
            }
            let wanted = f32::from(plot.size.width) * stands;
            assert!(places.iter().all(|x| (x - wanted).abs() < 0.1), "{places:?}, not {wanted}");
        }
    }
}
