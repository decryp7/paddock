//! What a chart paints by hand: lines, areas, words and the shapes of marks.

use gpui::{
    App, Background, Bounds, Hsla, LineCap, LineJoin, PathBuilder, PathStyle, Pixels, Point, ShapedLine, SharedString, StrokeOptions,
    TextAlign, Window, linear_color_stop, linear_gradient, point, px, size,
};

/// The width of a chart's line.
pub(super) const STROKE: f32 = 1.5;

/// A stroke for a line of many points. Round corners cost about ten times the triangles and are not seen at this width.
pub(super) fn stroke(width: f32, cap: LineCap) -> PathBuilder {
    PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
        line_width: width,
        line_cap: cap,
        line_join: LineJoin::Bevel,
        ..Default::default()
    }))
}

pub(super) fn paint(path: PathBuilder, color: impl Into<Background>, window: &mut Window) {
    match path.build() {
        Ok(path) => window.paint_path(path, color),
        Err(e) => log::warn!("a part of a chart can't be drawn: {e:#}"),
    }
}

pub(super) fn along(points: &[Point<Pixels>], mut path: PathBuilder) -> PathBuilder {
    for (i, p) in points.iter().enumerate() {
        if i == 0 { path.move_to(*p) } else { path.line_to(*p) }
    }
    path
}

/// A line; a single point is a dot, so that nobody overlooks it.
pub(super) fn line(points: &[Point<Pixels>], dashed: bool, color: Hsla, window: &mut Window) {
    match points {
        [] => {}
        [one] => dot(*one, 4.0, color, window),
        _ => {
            let path = stroke(STROKE, LineCap::Butt);
            let path = if dashed { path.dash_array(&[px(6.0), px(4.0)]) } else { path };
            paint(along(points, path), color, window);
        }
    }
}

/// The wash between a line and `floor`.
pub(super) fn area(points: &[Point<Pixels>], floor: Pixels, color: impl Into<Background>, window: &mut Window) {
    if let [first, .., last] = points {
        let mut path = along(points, PathBuilder::fill());
        path.line_to(point(last.x, floor));
        path.line_to(point(first.x, floor));
        path.close();
        paint(path, color, window);
    }
}

/// A colour that fades to nothing downwards.
pub(super) fn fading(color: Hsla) -> Background {
    linear_gradient(
        180.0,
        linear_color_stop(color.opacity(0.28), 0.0),
        linear_color_stop(color.opacity(0.0), 1.0),
    )
}

pub(super) fn dot(at: Point<Pixels>, d: f32, color: Hsla, window: &mut Window) {
    let around = Bounds::new(at - point(px(d / 2.0), px(d / 2.0)), size(px(d), px(d)));
    window.paint_quad(gpui::fill(around, color).corner_radii(px(d / 2.0)));
}

/// Shapes a word in a size of the design guide.
pub(super) fn word(text: impl Into<SharedString>, size: Pixels, color: Hsla, window: &Window) -> ShapedLine {
    let text = text.into();
    let mut run = window.text_style().to_run(text.len());
    run.color = color;
    window.text_system().shape_line(text, size, &[run], None)
}

/// The same with only so much room. A word that is cut ends in "…".
pub(super) fn word_in(room: Pixels, text: &SharedString, size: Pixels, color: Hsla, window: &Window) -> ShapedLine {
    let mut cuts = window.text_system().line_wrapper(window.text_style().font(), size);
    let (text, _) = cuts.truncate_line(text.clone(), room, "…", &[], gpui::TruncateFrom::End);
    word(text, size, color, window)
}

/// Paints a word with its left side and its middle at `at`.
pub(super) fn say(word: &ShapedLine, at: Point<Pixels>, height: Pixels, window: &mut Window, cx: &mut App) {
    if let Err(e) = word.paint(point(at.x, at.y - height / 2.0), height, TextAlign::Left, None, window, cx) {
        log::warn!("a word of a chart can't be drawn: {e:#}");
    }
}

/// The corners of an event's mark: each kind has its own shape, so its colour never stands alone. The round one has none.
fn corners(kind: usize) -> &'static [(f32, f32)] {
    const R: f32 = 4.5;
    match kind % 4 {
        0 => &[(0.0, -R), (R, R * 0.8), (-R, R * 0.8)],
        1 => &[(0.0, -R), (R, 0.0), (0.0, R), (-R, 0.0)],
        2 => &[],
        _ => &[(-R * 0.8, -R * 0.8), (R * 0.8, -R * 0.8), (R * 0.8, R * 0.8), (-R * 0.8, R * 0.8)],
    }
}

/// The mark of an event.
pub(super) fn mark(kind: usize, at: Point<Pixels>, color: Hsla, window: &mut Window) {
    let corners: Vec<_> = corners(kind).iter().map(|(x, y)| at + point(px(*x), px(*y))).collect();
    if corners.is_empty() {
        return dot(at, 8.1, color, window);
    }
    let mut path = along(&corners, PathBuilder::fill());
    path.close();
    paint(path, color, window);
}

/// `part` of the colour `a`, the rest of `b`.
pub(super) fn mix(a: Hsla, b: Hsla, part: f32) -> Hsla {
    let (a, b) = (gpui::Rgba::from(a), gpui::Rgba::from(b));
    let of = |x: f32, y: f32| x * part + y * (1.0 - part);
    gpui::Rgba {
        r: of(a.r, b.r),
        g: of(a.g, b.g),
        b: of(a.b, b.b),
        a: of(a.a, b.a),
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::corners;

    #[test]
    fn each_kind_of_event_has_its_own_shape() {
        let [triangle, diamond, dot, square] = [0, 1, 2, 3].map(corners);
        assert_eq!([triangle, diamond, dot, square].map(<[_]>::len), [3, 4, 0, 4]);
        // One stands on a corner and the other on a side.
        let points_up = |shape: &[(f32, f32)]| shape.iter().any(|(x, _)| *x == 0.0);
        assert!(points_up(diamond) && !points_up(square));
    }
}
