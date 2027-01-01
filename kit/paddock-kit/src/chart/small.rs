//! Small charts without axes: a sparkline, a ring and bars with their numbers.

use super::draw;
use super::{Line, Reading, Scale, latest_and_highest};
use crate::number::Region;
use crate::text::t;
use crate::theme::Theme;
use crate::tip::named;
use gpui::accesskit::Role;
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, ElementId, FontWeight, Hsla, InteractiveElement, IntoElement, LineCap, ParentElement, RenderOnce, SharedString,
    StatefulInteractiveElement, Styled, Window, canvas, div, point, px, relative,
};

/// The last readings as a small line, the newest at the right. Its height is that of the box around it.
#[derive(IntoElement)]
pub struct Sparkline {
    id: ElementId,
    name: SharedString,
    values: Vec<Option<f64>>,
    slots: usize,
    scale: Scale,
    color: Option<Hsla>,
    area: bool,
}

impl Sparkline {
    /// A sparkline with room for `slots` readings; while there are fewer, it grows in from the right. `None` is a gap. `name` says what was
    /// read, for who doesn't see it.
    pub fn new(id: impl Into<ElementId>, name: impl Into<SharedString>, values: Vec<Option<f64>>, slots: usize) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            values,
            slots,
            scale: Scale::Zero(None),
            color: None,
            area: false,
        }
    }

    /// Where its values begin and end.
    pub fn scale(mut self, scale: Scale) -> Self {
        self.scale = scale;
        self
    }

    /// Its colour from the theme, instead of the chart's first.
    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    /// Adds a wash below the line.
    pub fn area(mut self) -> Self {
        self.area = true;
        self
    }
}

impl RenderOnce for Sparkline {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let color = self.color.unwrap_or(Theme::get(cx).colors.chart_1);
        let slots = self.slots.max(self.values.len()).max(2);
        let first = slots - self.values.len();
        // Times stand for places here: one millisecond is one slot.
        let readings = self.values.iter().enumerate().map(|(i, v)| Reading::new((first + i) as i64, *v));
        let line = Line::new(self.name, readings.collect());
        let said = latest_and_highest(&line, |v| Region::get(cx).number(v, 1).into());
        let axis = super::Axis::new(0, slots as i64 - 1);
        let (scale, area) = (self.scale, self.area);
        div().id(self.id).role(Role::Image).aria_label(said).size_full().child(
            canvas(
                |_, _, _| {},
                move |b, _, window, _| {
                    // The line's own width stays within the box.
                    let edge = px(draw::STROKE / 2.0);
                    let (from, to, _) = scale.range(line.range, 1.0, 4);
                    let part = |v: f64| ((v - from) / (to - from)).clamp(0.0, 1.0) as f32;
                    for places in line.parts(&axis, b.size.width.into()) {
                        let y = |v| b.bottom() - edge - (b.size.height - edge * 2.0) * part(v);
                        let points: Vec<_> = places.iter().map(|(x, v)| point(b.left() + px(*x), y(*v))).collect();
                        if area {
                            draw::area(&points, b.bottom(), color.opacity(0.14), window);
                        }
                        draw::line(&points, false, color, window);
                    }
                },
            )
            .size_full(),
        )
    }
}

/// How much of a whole there is: a ring with its number or whatever else in the middle.
#[derive(IntoElement)]
pub struct Ring {
    id: ElementId,
    name: SharedString,
    part: Option<f64>,
    color: Option<Hsla>,
    middle: Vec<AnyElement>,
}

impl Ring {
    /// A ring that is `part` full, from 0 to 1; `None` when that is not known. `name` says what it measures.
    pub fn new(id: impl Into<ElementId>, name: impl Into<SharedString>, part: Option<f64>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            part: part.filter(|p| p.is_finite()),
            color: None,
            middle: Vec::new(),
        }
    }

    /// Its colour from the theme, instead of the accent. What the colour says stands in words in the middle or beside the ring too.
    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }
}

impl ParentElement for Ring {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.middle.extend(elements);
    }
}

impl RenderOnce for Ring {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = Theme::get(cx);
        let (track, color) = (theme.colors.pressed, self.color.unwrap_or(theme.accent.text));
        let part = self.part;
        let said = match part {
            Some(part) => format!("{}: {} %", self.name, Region::get(cx).number(part * 100.0, 0)),
            None => format!("{}: {}", self.name, t("chart-not-known")),
        };
        div()
            .id(self.id)
            .role(Role::Image)
            .aria_label(said)
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .size_full()
            .child(
                canvas(
                    |_, _, _| {},
                    move |b, _, window, _| {
                        let d = f32::from(b.size.width.min(b.size.height));
                        let width = d * 0.075;
                        let r = (d - width) / 2.0;
                        let center = b.center();
                        let at = |turn: f32| {
                            let angle = turn * std::f32::consts::TAU;
                            center + point(px(r * angle.sin()), px(-r * angle.cos()))
                        };
                        let arc = |to: f32, dashed: bool| {
                            let mut path = draw::stroke(width, if dashed { LineCap::Butt } else { LineCap::Round });
                            if dashed {
                                path = path.dash_array(&[px(width * 0.6), px(width * 0.8)]);
                            }
                            path.move_to(at(0.0));
                            // One arc alone can't be a whole turn.
                            for part in [to / 2.0, to] {
                                path.arc_to(point(px(r), px(r)), px(0.0), false, true, at(part));
                            }
                            path
                        };
                        // What is not known has a broken track; an empty ring has a whole one.
                        draw::paint(arc(1.0, part.is_none()), track, window);
                        if let Some(part) = part.map(|p| p.clamp(0.0, 1.0) as f32).filter(|p| *p > 0.0) {
                            draw::paint(arc(part, false), color, window);
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
            .children(self.middle)
    }
}

/// One of [`Bars`].
pub struct Bar {
    name: SharedString,
    value: Option<f64>,
    says: SharedString,
    more: Option<SharedString>,
}

impl Bar {
    /// A bar for `value`; `says` is the value as a person reads it.
    pub fn new(name: impl Into<SharedString>, value: f64, says: impl Into<SharedString>) -> Self {
        Self {
            name: name.into(),
            value: Some(value).filter(|v| v.is_finite()),
            says: says.into(),
            more: None,
        }
    }

    /// What else is known of it. It stands beside the pointer, behind the name and the value.
    pub fn more(mut self, more: impl Into<SharedString>) -> Self {
        self.more = Some(more.into());
        self
    }

    /// A row whose value is not known: it says so and has no bar.
    pub fn unknown(name: impl Into<SharedString>) -> Self {
        Self::new(name, f64::NAN, "")
    }
}

/// Names with a bar and a number each, in the order given. The longest bar is the highest value, or `full`.
#[derive(IntoElement)]
pub struct Bars {
    id: SharedString,
    bars: Vec<Bar>,
    full: Option<f64>,
    color: Option<Hsla>,
}

impl Bars {
    /// These bars.
    pub fn new(id: impl Into<SharedString>, bars: Vec<Bar>) -> Self {
        Self {
            id: id.into(),
            bars,
            full: None,
            color: None,
        }
    }

    /// The value of a bar that takes all the room.
    pub fn full(mut self, full: f64) -> Self {
        self.full = Some(full);
        self
    }

    /// Their colour from the theme, instead of the chart's first.
    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }
}

impl RenderOnce for Bars {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *Theme::get(cx);
        let (c, space, text) = (theme.colors, theme.space, theme.text.label);
        let color = self.color.unwrap_or(c.chart_1);
        let highest = self.bars.iter().filter_map(|b| b.value).fold(0.0, f64::max);
        let full = self.full.unwrap_or(highest).max(f64::MIN_POSITIVE);
        let id = self.id.clone();
        let names = px(130.0);
        let rows = self.bars.into_iter().enumerate().map(|(n, bar)| {
            let part = bar.value.map(|v| (v / full).clamp(0.0, 1.0) as f32);
            let says = if part.is_some() { bar.says } else { t("chart-not-known") };
            let short = format!("{}: {says}", bar.name);
            let whole = bar.more.map(|more| format!("{short}, {more}"));
            div()
                .id((id.clone(), n))
                .role(Role::ListItem)
                .aria_label(whole.clone().unwrap_or(short))
                .when_some(whole, |d, whole| d.tooltip(named("bar-more", whole)))
                .flex()
                // In a narrow place the bar and its number go below the name, so that no number is cut off.
                .flex_wrap()
                .items_center()
                .gap_x(space.s2)
                .child(
                    super::words((SharedString::from(format!("{id}-name")), n), bar.name, names, &theme, window)
                        .w(names)
                        .flex_none(),
                )
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w(px(104.0))
                        .items_center()
                        .gap(space.s2)
                        .children(part.map(|part| {
                            // The number stands behind the bar, so the longest bar leaves room for it.
                            let bar = div().h(px(10.0)).rounded_r(theme.radius.tag).bg(color).min_w(px(2.0));
                            div().flex_1().min_w(px(0.0)).child(bar.w(relative(part)))
                        }))
                        .child(
                            div()
                                .debug_selector({
                                    let says = says.clone();
                                    move || says.to_string()
                                })
                                .flex_none()
                                .when(part.is_some(), |d| d.min_w(px(72.0)))
                                .when(part.is_none(), |d| d.text_color(c.text_subtle))
                                .child(says),
                        ),
                )
        });
        let rows: Vec<_> = rows.collect();
        div()
            .debug_selector({
                let id = self.id.clone();
                move || id.to_string()
            })
            .flex()
            .flex_col()
            .gap(space.s2)
            .text_size(text.size)
            .line_height(text.line)
            .font_weight(FontWeight::NORMAL)
            .text_color(c.text_muted)
            .when(rows.is_empty(), |d| d.child(t("chart-empty")))
            .children(rows)
    }
}
