//! How the world and what stands on it are painted.

use super::geometry::{edge, is_inside, outline, tall, Place};
use super::model::{radius, step_of, Scene, Spot, MOST_WORDS, STEPS};
use super::world::WORLD;
use crate::pages::paint::{light, mix, word};
use dyno_core::geo::CountryCount;
use gpui::theme::Theme;
use gpui::{
    fill, pattern_slash, point, px, size, App, Background, Bounds, Hsla, Path, PathBuilder, Pixels, Point, SharedString, Size, TextAlign,
    Window,
};
use std::rc::Rc;

/// So near, in pixels, a dot is meant and not the country under it.
const NEAR: f32 = 8.0;

/// The land between the sea and the lowest step.
pub(super) fn land(t: &Theme) -> Hsla {
    let is_dark = light(t.colors.surface_1) < 0.5;
    mix(t.colors.text, t.colors.surface_1, if is_dark { 0.17 } else { 0.2 })
}

/// The shades of the five steps: the accent, each step further away from the land in brightness, so that they can be told apart without
/// seeing colours.
pub(super) fn shades(t: &Theme) -> [Hsla; STEPS.len()] {
    let land = light(land(t)) + 0.05;
    let is_dark = light(t.colors.surface_1) < 0.5;
    let mut steps = 0;
    STEPS.map(|_| {
        let away = 1.55 * 1.32_f32.powi(steps);
        steps += 1;
        with_light(t.accent.control, if is_dark { land * away } else { land / away } - 0.05)
    })
}

/// The colour as bright as this.
fn with_light(color: Hsla, wanted: f32) -> Hsla {
    let (mut low, mut high) = (0.0, 1.0);
    let mut now = color;
    for _ in 0..16 {
        now.l = (low + high) / 2.0;
        if light(now) < wanted {
            low = now.l;
        } else {
            high = now.l;
        }
    }
    now
}

/// Where the picture stands in the room it has.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Fit {
    middle: Point<Pixels>,
    half: f32,
}

impl Fit {
    pub fn new(room: Bounds<Pixels>) -> Self {
        let (width, height) = (f32::from(room.size.width), f32::from(room.size.height));
        let half = (width / 2.0).min(height / 2.0 / tall() as f32) - 2.0;
        Self {
            middle: room.center(),
            half: half.max(0.0),
        }
    }

    pub fn at(&self, place: Place) -> Point<Pixels> {
        self.middle + point(px(place.x as f32 * self.half), px(place.y as f32 * self.half))
    }

    fn back(&self, at: Point<Pixels>) -> Place {
        let from = at - self.middle;
        let of = |v: Pixels| f64::from(f32::from(v) / self.half.max(1.0));
        Place {
            x: of(from.x),
            y: of(from.y),
        }
    }
}

/// The outlines of all countries with this longitude in the middle.
pub(super) struct Land {
    pub middle: f64,
    pub countries: Vec<(&'static str, Vec<Vec<Place>>)>,
}

impl Land {
    pub fn new(middle: f64) -> Self {
        let countries = WORLD.iter().filter(|c| !c.rings.is_empty());
        Self {
            middle,
            countries: countries.map(|c| (c.code, outline(c, middle))).collect(),
        }
    }

    /// The country with connections that is at this point: the nearest dot, else the outline around the point.
    pub fn spot_at(&self, scene: &Scene, fit: &Fit, at: Point<Pixels>) -> Option<usize> {
        let away = |spot: &Spot| {
            let from = fit.at(spot.at) - at;
            f32::from(from.x).hypot(f32::from(from.y))
        };
        let near = scene.spots.iter().enumerate().map(|(i, spot)| (i, away(spot)));
        let near = near.filter(|(i, away)| *away <= NEAR.max(radius(scene.spots[*i].step)));
        if let Some((i, _)) = near.min_by(|a, b| a.1.total_cmp(&b.1)) {
            return Some(i);
        }
        let at = fit.back(at);
        let (code, _) = self.countries.iter().find(|(_, outline)| is_inside(outline, at))?;
        scene.spots.iter().position(|spot| spot.code == *code)
    }
}

/// The world in pixels. It is made again only when the room or the middle changes.
pub(super) struct Drawn {
    of: Rc<Land>,
    pub fit: Fit,
    sea: Vec<Path>,
    countries: Vec<(&'static str, Path, Path)>,
}

impl Drawn {
    pub fn new(of: Rc<Land>, fit: Fit) -> Self {
        let line = |path: &mut PathBuilder, line: &[Place]| {
            path.move_to(fit.at(line[0]));
            line[1..].iter().for_each(|place| path.line_to(fit.at(*place)));
            path.close();
        };
        let shape = |mut path: PathBuilder, lines: &[Vec<Place>]| {
            lines.iter().for_each(|l| line(&mut path, l));
            built(path)
        };
        let edge = [edge()];
        let country = |(code, lines): &(&'static str, Vec<Vec<Place>>)| {
            let border = shape(PathBuilder::stroke(px(0.5)), lines)?;
            Some((*code, shape(PathBuilder::fill(), lines)?, border))
        };
        Self {
            fit,
            sea: [PathBuilder::fill(), PathBuilder::stroke(px(1.0))]
                .into_iter()
                .filter_map(|path| shape(path, &edge))
                .collect(),
            countries: of.countries.iter().filter_map(country).collect(),
            of,
        }
    }

    pub fn is_of(&self, of: &Rc<Land>, fit: Fit) -> bool {
        Rc::ptr_eq(&self.of, of) && self.fit == fit
    }
}

fn built(path: PathBuilder) -> Option<Path> {
    path.build()
        .inspect_err(|e| log::warn!("a part of the map can't be drawn: {e:#}"))
        // conformance: dropped-error — it is in the log, and the rest of the map is drawn
        .ok()
}

fn paint(path: PathBuilder, color: impl Into<Background>, window: &mut Window) {
    if let Some(path) = built(path) {
        window.paint_path(path, color);
    }
}

fn disc(at: Point<Pixels>, radius: f32, mut path: PathBuilder) -> PathBuilder {
    let side = point(px(radius), px(0.0));
    let radii = point(px(radius), px(radius));
    path.move_to(at - side);
    path.arc_to(radii, px(0.0), false, true, at + side);
    path.arc_to(radii, px(0.0), false, true, at - side);
    path.close();
    path
}

/// Words on a plate of their own, so that they can be read over land and lines.
struct Words {
    line: gpui::ShapedLine,
    size: Size<Pixels>,
}

impl Words {
    fn new(words: impl Into<SharedString>, window: &Window, cx: &App) -> Self {
        let t = Theme::get(cx);
        let line = word(&words.into(), t.text.caption.size, t.colors.text, window);
        let size = size(line.width + t.space.s1 * 2.0, t.text.caption.line);
        Self { line, size }
    }

    /// `at` is the middle of the left edge.
    fn paint(self, at: Point<Pixels>, window: &mut Window, cx: &mut App) {
        let t = *Theme::get(cx);
        let plate = plate(at, self.size);
        window.paint_quad(
            fill(plate, t.colors.surface_1)
                .corner_radii(px(4.0))
                .border_widths(px(1.0))
                .border_color(t.colors.border_strong),
        );
        let corner = plate.origin + point(t.space.s1, px(0.0));
        if let Err(e) = self.line.paint(corner, self.size.height, TextAlign::Left, None, window, cx) {
            log::warn!("words on the map can't be drawn: {e:#}");
        }
    }
}

/// So far right of the own place "You" begins.
const YOU: f32 = 10.0;
/// The most room that "You" takes with its dot, from the middle of the dot: to the left, to the right, and up and down.
const HOME: [f32; 3] = [8.0, 56.0, 10.0];

fn plate(at: Point<Pixels>, size: Size<Pixels>) -> Bounds<Pixels> {
    Bounds::new(at - point(px(0.0), size.height / 2.0), size)
}

/// The room of the own dot and its word.
fn at_home(home: Point<Pixels>) -> Bounds<Pixels> {
    let [left, right, high] = HOME;
    Bounds::from_corners(home - point(px(left), px(high)), home + point(px(right), px(high)))
}

/// Where a word stands at a dot: right of it, or left of it near the edge of the map; above or below when "You" is there.
fn beside(dot: Point<Pixels>, radius: f32, at_edge: bool, size: Size<Pixels>, home: Option<Point<Pixels>>) -> Point<Pixels> {
    let aside = if at_edge {
        -size.width - px(radius + 8.0)
    } else {
        px(radius + 8.0)
    };
    let at = dot + point(aside, px(0.0));
    let Some(home) = home.map(at_home).filter(|home| home.intersects(&plate(at, size))) else {
        return at;
    };
    let half = size.height / 2.0 + px(1.0);
    let high = if dot.y > home.center().y {
        home.bottom() + half
    } else {
        home.top() - half
    };
    point(at.x, high)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 515: the word that warns stood below "You" at the own country.
    #[test]
    fn the_word_at_a_dot_never_lies_under_you() {
        let (word, home) = (size(px(58.0), px(16.0)), point(px(300.0), px(200.0)));
        let mut moved = 0;
        for away in -70..=70 {
            for down in -30..=30 {
                for (at_edge, radius) in [(false, 3.0), (true, 7.0)] {
                    let dot = home + point(px(away as f32), px(down as f32));
                    let at = beside(dot, radius, at_edge, word, Some(home));
                    assert!(!plate(at, word).intersects(&at_home(home)), "{away} {down} {at_edge}");
                    let alone = beside(dot, radius, at_edge, word, None);
                    assert_eq!((at.x, alone.y), (alone.x, dot.y));
                    assert!((at.y - dot.y).abs() <= px(40.0), "it stays at its dot");
                    moved += u32::from(at != alone);
                }
            }
        }
        assert!(moved > 1000, "{moved}");
    }
}

/// The words for many flagged countries. Few have the word beside each.
pub(super) fn flagged(scene: &Scene) -> Option<String> {
    let many = scene.spots.iter().filter(|s| s.flagged).count();
    (many > MOST_WORDS).then(|| format!("{many} countries with flagged connections"))
}

/// Paints the world, and on it the lines, the dots and the words. `marked` is the country that is pointed at or chosen.
pub(super) fn map(world: &Drawn, scene: &Scene, counts: &[CountryCount], marked: Option<usize>, window: &mut Window, cx: &mut App) {
    let t = *Theme::get(cx);
    let (c, fit) = (t.colors, world.fit);
    if fit.half < 40.0 {
        return;
    }
    let (shades, land) = (shades(&t), land(&t));
    for (path, color) in world.sea.iter().zip([c.surface_1, c.hairline]) {
        window.paint_path(path.clone(), color);
    }
    for (code, inside, border) in &world.countries {
        let of = counts.iter().find(|c| c.code == *code);
        window.paint_path(inside.clone(), of.map_or(land, |of| shades[step_of(of.connections)]));
        window.paint_path(border.clone(), c.surface_1);
    }
    for line in &scene.lines {
        let width = 1.4 + line.step as f32 * 0.7;
        for (width, color) in [(width + 2.0, c.surface_1), (width, t.accent.text)] {
            let mut path = PathBuilder::stroke(px(width));
            for part in &line.parts {
                path.move_to(fit.at(part[0]));
                part[1..].iter().for_each(|place| path.line_to(fit.at(*place)));
            }
            paint(path, color, window);
        }
    }
    // The flagged ones last, so that no other dot lies over them.
    let (flags, plain): (Vec<_>, Vec<_>) = scene.spots.iter().partition(|spot| spot.flagged);
    let many = flagged(scene);
    for spot in plain.into_iter().chain(flags.iter().copied()) {
        let (at, radius) = (fit.at(spot.at), radius(spot.step));
        if spot.flagged {
            paint(disc(at, radius + 5.0, PathBuilder::fill()), c.surface_1, window);
            paint(
                disc(at, radius + 5.0, PathBuilder::fill()),
                pattern_slash(c.warning, 1.5, 4.0),
                window,
            );
            paint(disc(at, radius + 5.0, PathBuilder::stroke(px(1.5))), c.warning, window);
        }
        paint(disc(at, radius + 1.5, PathBuilder::fill()), c.surface_1, window);
        paint(disc(at, radius, PathBuilder::fill()), c.text, window);
    }
    if many.is_none() {
        let home = scene.home.map(|home| fit.at(home));
        for spot in &flags {
            let words = Words::new("flagged", window, cx);
            let at = beside(fit.at(spot.at), radius(spot.step), spot.at.x > 0.85, words.size, home);
            words.paint(at, window, cx);
        }
    }
    if let Some(home) = scene.home.map(|home| fit.at(home)) {
        paint(disc(home, 6.0, PathBuilder::fill()), c.surface_1, window);
        paint(disc(home, 6.0, PathBuilder::stroke(px(3.0))), c.text, window);
        Words::new("You", window, cx).paint(home + point(px(YOU), px(0.0)), window, cx);
    }
    if let Some(words) = many {
        let corner = point(px(-fit.half), px(-fit.half * tall() as f32 + 12.0));
        Words::new(words, window, cx).paint(fit.middle + corner, window, cx);
    }
    if let Some(spot) = marked.and_then(|i| scene.spots.get(i)) {
        let away = radius(spot.step) + if spot.flagged { 7.5 } else { 3.0 };
        paint(disc(fit.at(spot.at), away, PathBuilder::stroke(px(2.0))), t.accent.text, window);
    }
}
