//! A drawing as data: a chart describes itself once, and the window and the SVG export both draw that description, so the export
//! is the same picture by construction.

use crate::draw::{self, Anchor};
use crate::theme::SANS;
use gpui::{App, Bounds, Hsla, PathBuilder, Pixels, Point, Rgba, Window, point, px, size};
use std::fmt::Write;

pub type At = (f32, f32);

/// One thing in a drawing. All places are px from the drawing's top left corner.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    Rect {
        at: At,
        size: At,
        round: f32,
        fill: Hsla,
        stroke: Option<Hsla>,
    },
    /// Many rectangles of one colour that end at `floor`: a histogram's columns as (left, top, width).
    Columns {
        floor: f32,
        bars: Vec<(f32, f32, f32)>,
        fill: Hsla,
    },
    Line {
        points: Vec<At>,
        width: f32,
        colour: Hsla,
    },
    /// A closed shape with an outline in the colour behind it, so neighbours stay apart.
    Polygon {
        points: Vec<At>,
        fill: Hsla,
        ring: Hsla,
    },
    Circle {
        at: At,
        r: f32,
        fill: Hsla,
        ring: Hsla,
    },
    Text {
        text: String,
        at: At,
        size: f32,
        colour: Hsla,
        anchor: Anchor,
    },
    /// Another drawing at a place, cut at its own edges.
    Part(At, Scene),
}

/// A drawing of a size; nothing of it shows outside.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Scene {
    pub size: At,
    pub shapes: Vec<Shape>,
}

impl Scene {
    pub fn new(width: f32, height: f32) -> Self {
        Self {
            size: (width, height),
            shapes: Vec::new(),
        }
    }

    pub fn rect(&mut self, at: At, size: At, fill: Hsla) {
        self.shapes.push(Shape::Rect {
            at,
            size,
            round: 0.0,
            fill,
            stroke: None,
        });
    }

    pub fn text(&mut self, text: impl Into<String>, at: At, size: f32, colour: Hsla, anchor: Anchor) {
        self.shapes.push(Shape::Text {
            text: text.into(),
            at,
            size,
            colour,
            anchor,
        });
    }

    /// Draws into the window with the drawing's corner at `origin`.
    pub fn paint(&self, origin: Point<Pixels>, window: &mut Window, cx: &mut App) {
        let to = |a: At| origin + point(px(a.0), px(a.1));
        let mask = gpui::ContentMask {
            bounds: Bounds::new(origin, size(px(self.size.0), px(self.size.1))),
        };
        window.with_content_mask(Some(mask), |window| {
            for shape in &self.shapes {
                match shape {
                    Shape::Rect {
                        at,
                        size: s,
                        round,
                        fill,
                        stroke,
                    } => {
                        let mut quad = gpui::fill(Bounds::new(to(*at), size(px(s.0), px(s.1))), *fill).corner_radii(px(*round));
                        if let Some(stroke) = stroke {
                            quad = quad.border_widths(px(1.0)).border_color(*stroke);
                        }
                        window.paint_quad(quad);
                    }
                    Shape::Columns { floor, bars, fill } => {
                        for (x, y, w) in bars {
                            let b = Bounds::new(to((*x, *y)), size(px(*w), px(floor - y)));
                            window.paint_quad(gpui::fill(b, *fill));
                        }
                    }
                    Shape::Line { points, width, colour } => {
                        let points: Vec<_> = points.iter().map(|p| to(*p)).collect();
                        draw::paint(draw::line(&points, draw::plain_stroke(*width)), *colour, window);
                    }
                    Shape::Polygon { points, fill, ring } => {
                        let points: Vec<_> = points.iter().map(|p| to(*p)).collect();
                        let mut path = PathBuilder::fill();
                        path.add_polygon(&points, true);
                        draw::paint(path, *fill, window);
                        let mut edge = draw::round_stroke(1.0);
                        edge.add_polygon(&points, true);
                        draw::paint(edge, *ring, window);
                    }
                    Shape::Part(at, scene) => scene.paint(to(*at), window, cx),
                    Shape::Circle { at, r, fill, ring } => draw::dot(to(*at), r * 2.0, *fill, Some(*ring), window),
                    Shape::Text {
                        text,
                        at,
                        size,
                        colour,
                        anchor,
                    } => {
                        draw::text(text.clone(), to(*at), *size, *colour, *anchor, window, cx);
                    }
                }
            }
        });
    }

    /// The same drawing as an SVG file.
    pub fn svg(&self) -> String {
        self.svg_at((0.0, 0.0))
    }

    fn svg_at(&self, (x, y): At) -> String {
        let (w, h) = self.size;
        let mut s = String::new();
        // Writing to a String cannot fail.
        let _ = writeln!(
            s,
            "<svg xmlns=\"http://www.w3.org/2000/svg\" x=\"{x}\" y=\"{y}\" overflow=\"hidden\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\" font-family=\"{SANS}, IBM Plex Sans, sans-serif\">"
        );
        for shape in &self.shapes {
            let _ = match shape {
                Shape::Part(at, scene) => s.write_str(&scene.svg_at(*at)),
                Shape::Rect {
                    at: (x, y),
                    size: (w, h),
                    round,
                    fill,
                    stroke,
                } => {
                    // The window draws a border inside the rectangle; SVG draws a stroke on its edge.
                    let inset = if stroke.is_some() { 0.5 } else { 0.0 };
                    let edge = stroke.map_or(String::new(), |c| paint("stroke", c));
                    let (x, y, w, h) = (x + inset, y + inset, w - 2.0 * inset, h - 2.0 * inset);
                    let fill = paint("fill", *fill);
                    writeln!(
                        s,
                        "<rect x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\" rx=\"{}\"{fill}{edge}/>",
                        (round - inset).max(0.0)
                    )
                }
                Shape::Columns { floor, bars, fill } => {
                    let path: String = bars
                        .iter()
                        .map(|(x, y, w)| format!("M{} {}h{}V{}h{}z", x, y, w, floor, -w))
                        .collect();
                    writeln!(s, "<path d=\"{path}\"{}/>", paint("fill", *fill))
                }
                Shape::Line { points, width, colour } => writeln!(
                    s,
                    "<polyline points=\"{}\" fill=\"none\" stroke-width=\"{width}\" stroke-linejoin=\"bevel\"{}/>",
                    list(points),
                    paint("stroke", *colour)
                ),
                Shape::Polygon { points, fill, ring } => writeln!(
                    s,
                    "<polygon points=\"{}\" stroke-linejoin=\"round\"{}{}/>",
                    list(points),
                    paint("fill", *fill),
                    paint("stroke", *ring)
                ),
                Shape::Circle { at: (x, y), r, fill, ring } => writeln!(
                    s,
                    "<circle cx=\"{x}\" cy=\"{y}\" r=\"{r}\"{}{}/>",
                    paint("fill", *fill),
                    paint("stroke", *ring)
                ),
                Shape::Text {
                    text,
                    at: (x, y),
                    size,
                    colour,
                    anchor,
                } => {
                    let anchor = match anchor {
                        Anchor::Left => "start",
                        Anchor::Middle => "middle",
                        Anchor::Right => "end",
                    };
                    let text = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
                    writeln!(
                        s,
                        "<text x=\"{x}\" y=\"{}\" font-size=\"{size}\" text-anchor=\"{anchor}\"{}>{text}</text>",
                        y + size * 0.36,
                        paint("fill", *colour)
                    )
                }
            };
        }
        s + "</svg>\n"
    }
}

fn list(points: &[At]) -> String {
    points.iter().map(|p| format!("{},{} ", p.0, p.1)).collect()
}

/// ` fill="#rrggbb" fill-opacity="0.5"`.
fn paint(what: &str, colour: Hsla) -> String {
    let c = Rgba::from(colour);
    let byte = |v: f32| (v * 255.0).round() as u8;
    let opacity = if c.a < 1.0 {
        format!(" {what}-opacity=\"{:.3}\"", c.a)
    } else {
        String::new()
    };
    format!(" {what}=\"#{:02x}{:02x}{:02x}\"{opacity}", byte(c.r), byte(c.g), byte(c.b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foreign_text_stays_text_in_the_svg() {
        let mut s = Scene::new(10.0, 10.0);
        s.text("a<script>&", (1.0, 1.0), 10.0, gpui::black(), Anchor::Left);
        let svg = s.svg();
        assert!(svg.contains(">a&lt;script&gt;&amp;</text>") && !svg.contains("<script"), "{svg}");
    }
}
