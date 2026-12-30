//! What only the system's real fonts can show.
#![allow(clippy::unwrap_used, clippy::expect_used, reason = "a test ends at its first fault")]

extern crate paddock_kit as gpui;

use gpui::font::{MONO, SANS};
use gpui::test_support::pictures::{NotMeasured, Studio, run};
use gpui::theme::{Accent, Look};
use gpui::{Font, FontStyle, FontWeight, font};

fn main() {
    run(
        env!("CARGO_PKG_NAME"),
        &[("every_weight_is_a_file_of_its_own", every_weight_is_a_file_of_its_own)],
    );
}

fn every_weight_is_a_file_of_its_own() -> Result<(), NotMeasured> {
    if cfg!(windows) {
        let next = "look at the text of a real window there";
        return Err(NotMeasured::new("GPUI reads no fonts on Windows without a window", next));
    }
    let mut studio = Studio::new(Look::new(Accent::GRAPHITE), ());
    studio.update(|cx| {
        let of = |font: Font| cx.text_system().resolve_font(&font);
        let sans = |weight| of(Font { weight, ..font(SANS) });
        let italic = of(Font {
            style: FontStyle::Italic,
            ..font(SANS)
        });
        let faces = [
            sans(FontWeight::NORMAL),
            sans(FontWeight::MEDIUM),
            sans(FontWeight::SEMIBOLD),
            italic,
            of(font(MONO)),
            of(font("a font that nobody has")),
        ];
        for (i, a) in faces.iter().enumerate() {
            assert!(!faces[..i].contains(a), "face {i} is another one again: {faces:?}");
        }
        // The test can see a weight without a file: there is none for the thinnest, so it takes the nearest.
        assert_eq!(sans(FontWeight::THIN), faces[0]);
    });
    Ok(())
}
