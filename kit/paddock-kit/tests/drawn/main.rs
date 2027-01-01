//! What only the system's real fonts can show.
#![allow(clippy::unwrap_used, clippy::expect_used, reason = "a test ends at its first fault")]

extern crate paddock_kit as gpui;

use gpui::font::{MONO, SANS};
use gpui::test_support::pictures::{NotMeasured, Studio, run};
use gpui::theme::{Accent, Look};
use gpui::{Font, FontStyle, FontWeight, font, px};

mod editor;
mod table;

fn main() {
    run(
        env!("CARGO_PKG_NAME"),
        &[
            ("every_weight_is_a_file_of_its_own", every_weight_is_a_file_of_its_own),
            ("the_tables_pictures", table::pictures),
            (
                "a_mark_and_a_part_are_drawn_in_each_look",
                editor::a_mark_and_a_part_are_drawn_in_each_look,
            ),
        ],
    );
}

fn every_weight_is_a_file_of_its_own() -> Result<(), NotMeasured> {
    let mut studio = Studio::new(Look::new(Accent::GRAPHITE), ());
    studio.update(|cx| {
        // How wide "M" and "a" are in thousandths of the size, as the font's file says: a number of GPUI's doesn't tell one file from another.
        let widths = |font: Font| {
            let id = cx.text_system().resolve_font(&font);
            ['M', 'a'].map(|c| f32::from(cx.text_system().advance(id, px(1000.0), c).unwrap().width).round())
        };
        let sans = |weight| widths(Font { weight, ..font(SANS) });
        let italic = Font {
            style: FontStyle::Italic,
            ..font(SANS)
        };
        assert_eq!(sans(FontWeight::NORMAL), [812.0, 534.0]);
        assert_eq!(sans(FontWeight::MEDIUM), [814.0, 549.0]);
        assert_eq!(sans(FontWeight::SEMIBOLD), [816.0, 559.0]);
        assert_eq!(widths(italic), [784.0, 583.0]);
        assert_eq!(widths(font(MONO)), [600.0, 600.0]);
        // The test can see a weight without a file: there is none for the thinnest, so it takes the nearest.
        assert_eq!(sans(FontWeight::THIN), sans(FontWeight::NORMAL));
    });
    Ok(())
}
