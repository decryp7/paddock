//! How a marker looks: its letters, else its picture, else the shape of its kind. The timeline, the legend and the tables all ask `resolve`, so a
//! marker looks the same everywhere.

use super::icons::{self, Icon};
use debrief_core::icons::CustomIcon;

/// A colour: red, green and blue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Colour(pub u32);

/// The colour of letters' ground when a marker has none of its own.
pub const GREY: Colour = Colour(0x008a_91a3);
/// So many letters fit.
pub const LETTERS: usize = 3;

impl Colour {
    /// Reads `#abc` or `#aabbcc`. Anything else is none.
    pub fn read(text: &str) -> Option<Self> {
        let digits = text.trim().strip_prefix('#')?;
        if !digits.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let number = u32::from_str_radix(digits, 16).ok()?;
        match digits.len() {
            6 => Some(Self(number)),
            3 => Some(Self(
                ((number & 0xf00) * 0x1100) | ((number & 0x0f0) * 0x110) | ((number & 0x00f) * 0x11),
            )),
            _ => None,
        }
    }

    /// How bright it is, from 0 to 1 (WCAG 2, "relative luminance").
    fn bright(self) -> f64 {
        let part = |shift: u32| {
            let part = f64::from((self.0 >> shift) & 0xff) / 255.0;
            if part <= 0.03928 {
                part / 12.92
            } else {
                ((part + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * part(16) + 0.7152 * part(8) + 0.0722 * part(0)
    }

    /// How well one is read on the other: from 1, not at all, to 21.
    pub fn contrast(self, other: Self) -> f64 {
        let (a, b) = (self.bright(), other.bright());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// Black or white, whichever is read better on it. The better one always has a contrast of 4.5 or more.
    pub fn ink(self) -> Self {
        let (black, white) = (Self(0), Self(0x00ff_ffff));
        if self.contrast(black) >= self.contrast(white) {
            black
        } else {
            white
        }
    }
}

/// An edge. Corners are given around the middle: -1 and 1 are the ends of the field.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Outline {
    /// A circle with this radius.
    Round(f32),
    /// A square, and how round its corners are.
    Square(f32, f32),
    /// Lines from corner to corner.
    Corners(&'static [(f32, f32)]),
}

/// What letters stand in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Shape {
    /// A circle.
    #[default]
    Circle,
    /// A square.
    Square,
    /// A square that stands on a corner.
    Diamond,
    /// Six corners.
    Hexagon,
}

impl Shape {
    /// The shape with this name in a profile. An unknown one is a circle.
    pub fn read(name: Option<&str>) -> Self {
        match name {
            Some("square") => Self::Square,
            Some("diamond") => Self::Diamond,
            Some("hexagon") => Self::Hexagon,
            _ => Self::Circle,
        }
    }

    /// Its edge.
    pub fn outline(self) -> Outline {
        match self {
            Self::Circle => Outline::Round(0.917),
            Self::Square => Outline::Square(0.875, 0.333),
            Self::Diamond => Outline::Corners(&[(0.0, -0.933), (0.933, 0.0), (0.0, 0.933), (-0.933, 0.0)]),
            Self::Hexagon => Outline::Corners(&[
                (0.0, -0.917),
                (0.792, -0.458),
                (0.792, 0.458),
                (0.0, 0.917),
                (-0.792, 0.458),
                (-0.792, -0.458),
            ]),
        }
    }

    /// How high the letters are, as a part of the field, so that all of them fit in.
    pub fn letters(self, count: usize) -> f32 {
        let sizes = if self == Self::Diamond {
            [0.5, 0.396, 0.312]
        } else {
            [0.583, 0.479, 0.375]
        };
        sizes[count.clamp(1, LETTERS) - 1]
    }
}

/// No shape of a kind reaches further from the middle than this. Whoever draws them alone divides by it, so that they fill their place.
pub const WIDEST: f32 = 0.94;

/// The edge of a kind that has neither letters nor a picture. The kinds that Debrief knows have one each, so that the colour is never the only
/// difference.
pub fn own(kind: &str) -> Outline {
    match kind {
        "start" => Outline::Corners(&[(-0.67, -0.83), (0.83, 0.0), (-0.67, 0.83)]),
        "stop" => Outline::Square(0.75, 0.17),
        "warning" => Outline::Corners(&[(0.0, -0.83), (0.83, 0.83), (-0.83, 0.83)]),
        "exception" => Outline::Corners(&[(0.0, -0.94), (0.94, 0.0), (0.0, 0.94), (-0.94, 0.0)]),
        "fatal" => Outline::Corners(&[
            (-0.5, -0.83),
            (0.0, -0.33),
            (0.5, -0.83),
            (0.83, -0.5),
            (0.33, 0.0),
            (0.83, 0.5),
            (0.5, 0.83),
            (0.0, 0.33),
            (-0.5, 0.83),
            (-0.83, 0.5),
            (-0.33, 0.0),
            (-0.83, -0.5),
        ]),
        "error" => Outline::Round(0.75),
        _ => Outline::Round(0.58),
    }
}

/// What a marker says about its look: the keys of a rule, of a kind that the engine reports, or of a window in which somebody tries one out.
#[derive(Debug, Clone, Copy, Default)]
pub struct Look<'a> {
    /// Its kind.
    pub kind: &'a str,
    /// Its colour.
    pub colour: Option<&'a str>,
    /// Its letters.
    pub badge: Option<&'a str>,
    /// What they stand in.
    pub shape: Option<&'a str>,
    /// The name of its picture.
    pub icon: Option<&'a str>,
}

/// What is drawn. Without a colour it takes that of the text.
#[derive(Debug, Clone, PartialEq)]
pub enum Glyph<'a> {
    /// Letters in a shape.
    Letters {
        /// One to three.
        text: String,
        /// What they stand in.
        shape: Shape,
        /// Its colour.
        fill: Colour,
        /// The colour of the letters.
        ink: Colour,
    },
    /// One of the 36 pictures.
    Icon(&'static Icon, Option<Colour>),
    /// A picture of the profile, which `debrief-core` has cleaned.
    Svg(&'a str, Option<Colour>),
    /// A picture of the profile as `data:image/png;base64,...`, which `debrief-core` has checked.
    Png(&'a str),
    /// The shape of the kind.
    Kind(Outline, Option<Colour>),
}

/// What is drawn for a marker. `icons` are the profile's own pictures.
pub fn resolve<'a>(look: &Look<'_>, icons: &'a [CustomIcon]) -> Glyph<'a> {
    let colour = look.colour.and_then(Colour::read);
    let text: String = look.badge.unwrap_or("").trim().chars().take(LETTERS).collect();
    if !text.is_empty() {
        let fill = colour.unwrap_or(GREY);
        return Glyph::Letters {
            text,
            shape: Shape::read(look.shape),
            fill,
            ink: fill.ink(),
        };
    }
    let name = look.icon.unwrap_or("");
    if let Some(icon) = icons::icon(name) {
        return Glyph::Icon(icon, colour);
    }
    match icons.iter().find(|icon| icon.name == name) {
        Some(CustomIcon { svg: Some(svg), .. }) => Glyph::Svg(svg, colour),
        Some(CustomIcon {
            png_data_url: Some(png), ..
        }) => Glyph::Png(png),
        _ => Glyph::Kind(own(look.kind), colour),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plugin and a file of markers bring their own colours.
    #[test]
    fn whatever_stands_where_a_colour_should_reading_it_never_panics() {
        paddock_testkit::assert_never_panics(&[b"#abc", b"#aabbcc", "#\u{e9}bc".as_bytes()], |bytes| {
            Colour::read(&String::from_utf8_lossy(bytes))
        });
    }

    #[test]
    fn the_shapes_of_the_kinds_fill_their_place_and_stay_in_it() {
        let kinds = ["start", "stop", "warning", "exception", "fatal", "error", "else"];
        let far = kinds.map(|kind| match own(kind) {
            Outline::Round(far) | Outline::Square(far, _) => far,
            Outline::Corners(corners) => corners.iter().flat_map(|(x, y)| [x.abs(), y.abs()]).fold(0.0, f32::max),
        });
        assert_eq!(far.into_iter().fold(0.0, f32::max), WIDEST);
    }

    #[test]
    fn a_colour_has_three_or_six_digits() {
        let cases = [
            ("#ABC", Some(0x00aa_bbcc)),
            (" #A1B2C3 ", Some(0x00a1_b2c3)),
            ("red", None),
            ("", None),
            ("#12", None),
            ("#+12", None),
            ("#1234567", None),
        ];
        for (text, want) in cases {
            assert_eq!(Colour::read(text), want.map(Colour), "{text}");
        }
    }

    #[test]
    fn letters_are_read_on_every_colour() {
        let (black, white) = (Colour(0), Colour(0x00ff_ffff));
        assert!((black.contrast(white) - 21.0).abs() < 1e-9);
        assert!((Colour(0x0077_7777).contrast(Colour(0x0077_7777)) - 1.0).abs() < 1e-9);
        assert_eq!((white.ink(), black.ink()), (black, white));
        let steps = || (0..=0xff_u32).step_by(15);
        for fill in steps().flat_map(|r| steps().flat_map(move |g| steps().map(move |b| Colour(r << 16 | g << 8 | b)))) {
            assert!(fill.contrast(fill.ink()) >= 4.5, "{fill:?}");
        }
    }

    #[test]
    fn letters_get_smaller_the_more_there_are() {
        assert!(Shape::Circle.letters(1) > Shape::Circle.letters(3));
        assert!(Shape::Diamond.letters(2) < Shape::Square.letters(2));
        assert_eq!(Shape::Circle.letters(0), Shape::Circle.letters(1));
        assert_eq!(Shape::Circle.letters(9), Shape::Circle.letters(3));
    }

    #[test]
    fn letters_come_first_then_the_picture_then_the_shape() {
        let own_icon = |name: &str, svg: Option<&str>, png: Option<&str>| CustomIcon {
            name: name.into(),
            svg: svg.map(Into::into),
            png_data_url: png.map(Into::into),
        };
        let icons = [
            own_icon("mine", Some("<svg/>"), None),
            own_icon("photo", None, Some("data:image/png;base64,AA")),
        ];
        let look = Look {
            kind: "error",
            ..Look::default()
        };
        let letters = |text: &str, shape, fill, ink| Glyph::Letters {
            text: text.into(),
            shape,
            fill: Colour(fill),
            ink: Colour(ink),
        };
        let red = Some(Colour(0x00ff_0000));
        let bug = icons::icon("bug");
        let cases = [
            (
                "letters before a picture",
                Look {
                    badge: Some("7"),
                    icon: Some("bug"),
                    shape: Some("square"),
                    colour: Some("#fff"),
                    ..look
                },
                letters("7", Shape::Square, 0x00ff_ffff, 0),
            ),
            (
                "without a colour or a known shape",
                Look {
                    badge: Some(" ABCDE "),
                    shape: Some("blob"),
                    ..look
                },
                letters("ABC", Shape::Circle, GREY.0, 0),
            ),
            (
                "a picture of Debrief",
                Look {
                    badge: Some("  "),
                    icon: Some("bug"),
                    colour: Some("#f00"),
                    ..look
                },
                bug.map_or(Glyph::Png(""), |bug| Glyph::Icon(bug, red)),
            ),
            (
                "one of the profile",
                Look {
                    icon: Some("mine"),
                    ..look
                },
                Glyph::Svg("<svg/>", None),
            ),
            (
                "a photo",
                Look {
                    icon: Some("photo"),
                    ..look
                },
                Glyph::Png("data:image/png;base64,AA"),
            ),
            (
                "a picture that isn't there",
                Look {
                    icon: Some("unicorn"),
                    colour: Some("#f00"),
                    ..look
                },
                Glyph::Kind(Outline::Round(0.75), red),
            ),
            ("nothing said", look, Glyph::Kind(Outline::Round(0.75), None)),
        ];
        for (name, look, want) in cases {
            assert_eq!(resolve(&look, &icons), want, "{name}");
        }
    }

    #[test]
    fn every_known_kind_and_every_shape_has_an_edge_of_its_own() {
        let kinds = ["start", "stop", "fatal", "exception", "error", "warning", "a kind of the profile"].map(own);
        let shapes = [Shape::Circle, Shape::Square, Shape::Diamond, Shape::Hexagon].map(Shape::outline);
        for all in [&kinds[..], &shapes[..]] {
            for (n, edge) in all.iter().enumerate() {
                assert!(!all[..n].contains(edge), "{edge:?} stands twice");
            }
        }
    }
}
