//! How the rings are painted.

use super::rings::{room, Part, Radii, Rings, What};
use super::words;
use crate::pages::paint::{ink, mix, word};
use gpui::number::Region;
use gpui::theme::Theme;
use gpui::{
    canvas, pattern_slash, point, px, App, Background, Bounds, ContentMask, Div, Hsla, InteractiveElement, IntoElement, ParentElement,
    PathBuilder, Pixels, Point, Styled, TextAlign, Window,
};
use std::f64::consts::TAU;

/// The colour of a branch in a ring. Further out it goes towards the background, so that the inner folders count most.
pub(super) fn color(branch: Option<usize>, ring: u8, second: bool, t: &Theme) -> Hsla {
    let chart = t.colors.chart();
    let own = branch.and_then(|b| chart.get(b)).unwrap_or(&t.colors.chart_8);
    let part = 1.0 - 0.17 * f32::from(ring.saturating_sub(1)) - if second { 0.1 } else { 0.0 };
    mix(*own, t.colors.surface_1, part)
}

/// What fills a part: space that nobody can name is hatched.
pub(super) fn fill(what: What, color: Hsla, t: &Theme) -> Background {
    match what {
        What::Hidden => pattern_slash(t.colors.text_muted, 1.0, 5.0),
        What::Pending => t.colors.surface_2.into(),
        What::Node(_) | What::Small(_) | What::Loose(_) => color.into(),
    }
}

/// How far apart the lines of [`leaning`] stand, and how thick they are.
const APART: f32 = 5.0;
const THICK: f32 = 1.5;

/// Looks in the bar and in its legend: like the part, and `None` is free space. `id` says which of the two it is. What nobody counted yet is
/// used all the same, so it is hatched, the other way than hidden space.
pub(super) fn looks(div: Div, what: Option<What>, id: &'static str, t: &Theme) -> Div {
    match what {
        None => div.bg(t.colors.surface_1),
        Some(What::Pending) => div
            .overflow_hidden()
            .debug_selector(move || format!("not-counted-{id}"))
            .child(leaning(t.colors.meter_neutral)),
        Some(what) => div.bg(fill(what, t.accent.control, t)),
    }
}

/// Lines from the upper left to the lower right. GPUI's own pattern leans only the other way.
fn leaning(color: Hsla) -> impl IntoElement {
    let lines = move |all: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
        let (wide, high) = (f32::from(all.size.width), f32::from(all.size.height));
        let mut path = PathBuilder::stroke(px(THICK));
        let mut left = -high;
        while left < wide {
            path.move_to(all.origin + point(px(left), px(0.0)));
            path.line_to(all.origin + point(px(left + high), px(high)));
            left += APART * std::f32::consts::SQRT_2;
        }
        window.with_content_mask(Some(ContentMask { bounds: all }), |window| paint(path, color, window));
    };
    canvas(|_, _, _| (), lines).size_full()
}

fn on_circle(middle: Point<Pixels>, radius: f32, turn: f64) -> Point<Pixels> {
    let (sin, cos) = (turn * TAU).sin_cos();
    middle + point(px((f64::from(radius) * sin) as f32), px((-f64::from(radius) * cos) as f32))
}

/// Along a circle. An arc of a whole turn would end where it begins, and nothing would be drawn, so it goes in steps.
fn arc(path: &mut PathBuilder, middle: Point<Pixels>, radius: f32, from: f64, to: f64) {
    let steps = ((to - from).abs() / 0.25).ceil().max(1.0) as u32;
    for step in 1..=steps {
        let turn = from + (to - from) * f64::from(step) / f64::from(steps);
        let radii = point(px(radius), px(radius));
        path.arc_to(radii, px(0.0), false, to > from, on_circle(middle, radius, turn));
    }
}

/// The edge of a part; a full ring has two edges and no sides.
fn around(mut path: PathBuilder, part: &Part, radii: &Radii, middle: Point<Pixels>) -> PathBuilder {
    let (near, far) = radii.ring(part.ring);
    path.move_to(on_circle(middle, far, part.from));
    arc(&mut path, middle, far, part.from, part.to);
    if part.to - part.from > 0.9999 {
        path.close();
        path.move_to(on_circle(middle, near, part.to));
    } else {
        path.line_to(on_circle(middle, near, part.to));
    }
    arc(&mut path, middle, near, part.to, part.from);
    path.close();
    path
}

fn paint(path: PathBuilder, color: impl Into<Background>, window: &mut Window) {
    match path.build() {
        Ok(path) => window.paint_path(path, color),
        Err(e) => log::warn!("a part of the disk map can't be drawn: {e:#}"),
    }
}

/// Level words where they fit whole; the others stand in the line below the rings and in the list.
fn say(part: &Part, radii: &Radii, middle: Point<Pixels>, color: Hsla, window: &mut Window, cx: &mut App) {
    let t = *Theme::get(cx);
    let text = t.text.caption;
    let line = f32::from(text.line);
    let two = [part.name.clone(), words::size(part.bytes, Region::get(cx))];
    for lines in [&two[..], &two[..1]] {
        let (x, y, most) = room(part, radii, line * lines.len() as f32);
        if most < 24.0 {
            continue;
        }
        let shaped: Vec<_> = lines.iter().map(|l| word(l, text.size, color, window)).collect();
        if shaped.iter().any(|l| f32::from(l.width) > most) {
            continue;
        }
        let top = y - line * lines.len() as f32 / 2.0;
        for (i, shaped) in shaped.iter().enumerate() {
            let at = middle + point(px(x) - shaped.width / 2.0, px(top + line * i as f32));
            if let Err(e) = shaped.paint(at, text.line, TextAlign::Left, None, window, cx) {
                log::warn!("a name in the disk map can't be drawn: {e:#}");
            }
        }
        return;
    }
}

/// The circle that the rings have in this room: its middle, and how far out they go.
pub(super) fn circle(bounds: Bounds<Pixels>) -> (Point<Pixels>, Radii) {
    let outer = f32::from(bounds.size.width.min(bounds.size.height)) / 2.0 - 4.0;
    (bounds.center(), Radii::new(outer.max(0.0)))
}

/// Paints all parts; `marked` has a strong edge, and what it is inside of a weaker one.
pub(super) fn rings(rings: &Rings, marked: Option<usize>, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let t = *Theme::get(cx);
    let c = t.colors;
    let (middle, radii) = circle(bounds);
    if radii.middle() < 8.0 {
        return;
    }
    for part in &rings.parts {
        let own = color(part.branch, part.ring, part.second, &t);
        let shape = |path| around(path, part, &radii, middle);
        paint(shape(PathBuilder::fill()), fill(part.what, own, &t), window);
        match part.what {
            What::Pending => paint(
                shape(PathBuilder::stroke(px(1.0)).dash_array(&[px(3.0), px(3.0)])),
                c.text_muted,
                window,
            ),
            _ => paint(shape(PathBuilder::stroke(px(1.0))), c.surface_1, window),
        }
        // On hatching no word can be read.
        if part.what != What::Hidden {
            let back = if part.what == What::Pending { c.surface_2 } else { own };
            say(part, &radii, middle, ink(back), window, cx);
        }
    }
    let Some(marked) = marked else { return };
    for (i, part) in rings.parts.iter().enumerate().filter(|(i, _)| rings.holds(*i, marked)) {
        let width = if i == marked { 2.5 } else { 1.0 };
        paint(around(PathBuilder::stroke(px(width)), part, &radii, middle), c.text, window);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::paint::contrast;
    use gpui::theme::{Accent, Look, Scheme};

    #[test]
    fn the_words_on_every_part_can_be_read() {
        for scheme in [Scheme::Light, Scheme::Dark] {
            let t = Theme::of(Look {
                scheme,
                ..Look::new(Accent::MAGENTA)
            });
            // The bar and the legend tell what is used from what is free.
            let seen = contrast(t.colors.meter_neutral, t.colors.surface_1);
            assert!(seen >= 3.0, "{scheme:?}: {seen}");
            for branch in [None, Some(0), Some(1), Some(2), Some(3), Some(4)] {
                for (ring, second) in (1..=4).flat_map(|ring| [(ring, false), (ring, true)]) {
                    let back = color(branch, ring, second, &t);
                    let reads = contrast(back, ink(back));
                    assert!(reads >= 4.5, "{scheme:?} {branch:?} {ring} {second}: {reads}");
                }
            }
        }
    }
}
