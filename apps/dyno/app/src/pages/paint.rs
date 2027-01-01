//! Colours made from the theme's, and words in a picture that a page paints itself.

use gpui::{Hsla, Pixels, Rgba, ShapedLine, SharedString, Window};

/// `part` of the colour `a`, the rest of `b`.
pub(super) fn mix(a: Hsla, b: Hsla, part: f32) -> Hsla {
    let (a, b) = (Rgba::from(a), Rgba::from(b));
    let of = |x: f32, y: f32| x * part + y * (1.0 - part);
    Rgba {
        r: of(a.r, b.r),
        g: of(a.g, b.g),
        b: of(a.b, b.b),
        a: 1.0,
    }
    .into()
}

/// How bright a colour is (WCAG 2.2, relative luminance).
pub(super) fn light(color: Hsla) -> f32 {
    let c = Rgba::from(color);
    let part = |v: f32| {
        if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * part(c.r) + 0.7152 * part(c.g) + 0.0722 * part(c.b)
}

pub(super) fn contrast(a: Hsla, b: Hsla) -> f32 {
    let (a, b) = (light(a), light(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Black or white, whichever reads better on this colour.
pub(super) fn ink(on: Hsla) -> Hsla {
    let (black, white) = (gpui::black(), gpui::white());
    if contrast(on, black) >= contrast(on, white) {
        black
    } else {
        white
    }
}

/// One line of words in a picture.
pub(super) fn word(text: &str, size: Pixels, color: Hsla, window: &Window) -> ShapedLine {
    let text = SharedString::from(text.replace(['\n', '\r'], " "));
    let mut run = window.text_style().to_run(text.len());
    run.color = color;
    window.text_system().shape_line(text, size, &[run], None)
}
