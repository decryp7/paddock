//! Small drawings painted by hand: lines, areas, rings, bars and text in a chart.

use crate::theme::SANS;
use gpui::{
    App, Background, Bounds, Hsla, IntoElement, LineCap, LineJoin, PathBuilder, PathStyle, Pixels, Point, Rgba, SharedString,
    StrokeOptions, Styled, TextAlign, TextRun, Window, canvas, font, linear_color_stop, linear_gradient, point, px, size,
};

/// `color-mix(in srgb, a part, b)`.
pub fn mix(a: Hsla, b: Hsla, part: f32) -> Hsla {
    let (a, b) = (Rgba::from(a), Rgba::from(b));
    let m = |x: f32, y: f32| x * part + y * (1.0 - part);
    Rgba {
        r: m(a.r, b.r),
        g: m(a.g, b.g),
        b: m(a.b, b.b),
        a: m(a.a, b.a),
    }
    .into()
}

pub fn round_stroke(width: f32) -> PathBuilder {
    let style = StrokeOptions {
        line_width: width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Default::default()
    };
    PathBuilder::default().with_style(PathStyle::Stroke(style))
}

/// For a line of many points: round corners cost about ten times the triangles and are not seen at this width.
pub fn plain_stroke(width: f32) -> PathBuilder {
    let style = StrokeOptions {
        line_width: width,
        line_cap: LineCap::Butt,
        line_join: LineJoin::Bevel,
        ..Default::default()
    };
    PathBuilder::default().with_style(PathStyle::Stroke(style))
}

pub fn paint(path: PathBuilder, colour: impl Into<Background>, window: &mut Window) {
    // An empty line has no path; there is nothing to draw then.
    if let Ok(p) = path.build() {
        window.paint_path(p, colour);
    }
}

pub fn line(points: &[Point<Pixels>], mut path: PathBuilder) -> PathBuilder {
    for (i, p) in points.iter().enumerate() {
        if i == 0 { path.move_to(*p) } else { path.line_to(*p) }
    }
    path
}

/// The area between a line and `floor`.
pub fn area(points: &[Point<Pixels>], floor: Pixels, colour: impl Into<Background>, window: &mut Window) {
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return;
    };
    let mut path = line(points, PathBuilder::fill());
    path.line_to(point(last.x, floor));
    path.line_to(point(first.x, floor));
    path.close();
    paint(path, colour, window);
}

/// A colour that fades to nothing at the bottom.
pub fn fading(colour: Hsla, from: f32) -> Background {
    linear_gradient(
        180.0,
        linear_color_stop(colour.opacity(from), 0.0),
        linear_color_stop(colour.opacity(0.0), 1.0),
    )
}

pub fn rule(b: Bounds<Pixels>, colour: Hsla, window: &mut Window) {
    window.paint_quad(gpui::fill(b, colour));
}

pub fn dashed(from: Point<Pixels>, to: Point<Pixels>, width: f32, dash: [f32; 2], colour: Hsla, window: &mut Window) {
    paint(
        line(&[from, to], PathBuilder::stroke(px(width)).dash_array(&dash.map(px))),
        colour,
        window,
    );
}

pub fn dot(at: Point<Pixels>, d: f32, fill: Hsla, ring: Option<Hsla>, window: &mut Window) {
    let b = Bounds::new(at - point(px(d / 2.0), px(d / 2.0)), size(px(d), px(d)));
    let quad = gpui::fill(b, fill).corner_radii(px(d / 2.0));
    window.paint_quad(match ring {
        Some(c) => quad.border_widths(px(1.5)).border_color(c),
        None => quad,
    });
}

/// Which part of the text is at `at.x`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Anchor {
    Left,
    Middle,
    Right,
}

/// A line of text in a chart, centred on `at.y`; returns its width.
pub fn text(
    text: impl Into<SharedString>,
    at: Point<Pixels>,
    pt: f32,
    colour: Hsla,
    anchor: Anchor,
    window: &mut Window,
    cx: &mut App,
) -> Pixels {
    let text = text.into();
    let run = TextRun {
        len: text.len(),
        font: font(SANS),
        color: colour,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let shaped = window.text_system().shape_line(text, px(pt), &[run], None);
    let left = match anchor {
        Anchor::Left => at.x,
        Anchor::Middle => at.x - shaped.width() / 2.0,
        Anchor::Right => at.x - shaped.width(),
    };
    let high = px(pt * 1.4);
    // Text that cannot be drawn is left out; the chart stays.
    let _ = shaped.paint(point(left, at.y - high / 2.0), high, TextAlign::Left, None, window, cx);
    shaped.width()
}

/// A gauge of `d` px: the track and the value (0 to 100) as an arc from the top.
pub fn ring(value: f32, d: f32, track: Hsla, colour: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |b, _, window, _| {
            let scale = d / 120.0;
            let (r, width) = (52.0 * scale, 9.0 * scale);
            let c = b.center();
            let at = |turn: f32| {
                let a = turn * std::f32::consts::TAU;
                point(c.x + px(r * a.sin()), c.y - px(r * a.cos()))
            };
            let arc = |to: f32| {
                let mut p = round_stroke(width);
                p.move_to(at(0.0));
                // Two arcs: one alone cannot be a whole turn.
                for part in [to / 2.0, to] {
                    p.arc_to(point(px(r), px(r)), px(0.0), false, true, at(part));
                }
                p
            };
            paint(arc(1.0), track, window);
            let part = (value / 100.0).clamp(0.0, 1.0);
            if part > 0.0 {
                paint(arc(part), colour, window);
            }
        },
    )
    .absolute()
    .inset_0()
}

/// Where a small chart's scale begins and ends.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Scale {
    /// From zero to this, or to the highest value and a little more.
    Zero(Option<f64>),
    /// Close around the values, for a level that hardly moves.
    Zoom(f64),
}

impl Scale {
    pub fn range(self, values: &[f64]) -> (f64, f64) {
        let top = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let low = values.iter().copied().fold(f64::INFINITY, f64::min);
        match self {
            Scale::Zero(Some(max)) => (0.0, max),
            Scale::Zero(None) => (0.0, if top > 0.0 { top * 1.15 } else { 1.0 }),
            Scale::Zoom(ceiling) if values.is_empty() => (0.0, ceiling),
            Scale::Zoom(ceiling) => {
                let span = ((top - low) * 1.3).max(8.0);
                let min = (top + low) / 2.0 - span / 2.0;
                if min < 0.0 {
                    (0.0, span)
                } else if min + span > ceiling {
                    ((ceiling - span).max(0.0), ceiling)
                } else {
                    (min, min + span)
                }
            }
        }
    }
}

/// A small chart of the last `slots` readings, newest at the right.
pub fn sparkline(values: Vec<f64>, scale: Scale, slots: usize, fill: bool, colour: Hsla) -> impl IntoElement + Styled {
    canvas(
        |_, _, _| {},
        move |b, _, window, _| {
            let (min, max) = scale.range(&values);
            let step = b.size.width / (slots.max(2) - 1) as f32;
            let first = slots.saturating_sub(values.len());
            let points: Vec<_> = values
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    let part = ((v - min) / (max - min)).clamp(0.0, 1.0) as f32;
                    point(b.origin.x + step * (first + i) as f32, b.bottom() - b.size.height * part)
                })
                .collect();
            if fill {
                area(&points, b.bottom(), colour.opacity(0.14), window);
            }
            paint(line(&points, round_stroke(1.5)), colour, window);
        },
    )
    .w_full()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_follow_dynos_rules() {
        assert_eq!(Scale::Zero(Some(100.0)).range(&[3.0]), (0.0, 100.0));
        assert_eq!(Scale::Zero(None).range(&[0.0, 0.0]), (0.0, 1.0));
        assert_eq!(Scale::Zoom(100.0).range(&[50.0, 52.0]), (47.0, 55.0));
        assert_eq!(Scale::Zoom(100.0).range(&[1.0, 2.0]), (0.0, 8.0));
        assert_eq!(Scale::Zoom(100.0).range(&[99.0]), (92.0, 100.0));
        assert_eq!(mix(gpui::white(), gpui::black(), 0.5).l, 0.5);
    }
}
