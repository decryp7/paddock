//! Pictures of the sample's pages, compared with the stored ones. `UPDATE_PICTURES=1` stores new ones; a person looks at them then.
#![allow(clippy::unwrap_used, clippy::expect_used, reason = "a test ends at its first fault")]

extern crate paddock_kit as gpui;

use gpui::AppContext;
use gpui::test_support::image::RgbaImage;
use gpui::test_support::pictures::{NotMeasured, Studio, compare, difference, run, storing};
use gpui::theme::{Accent, Density, Look, Scheme, Shade};
use paddock_sample::Page;
use std::path::Path;

fn main() {
    run(
        env!("CARGO_PKG_NAME"),
        &[
            ("the_first_page_looks_as_stored", the_first_page_looks_as_stored),
            ("a_planted_colour_turns_the_picture_red", a_planted_colour_turns_the_picture_red),
        ],
    );
}

fn first_page(look: Look) -> Result<RgbaImage, NotMeasured> {
    Studio::new(look, gpui::assets::Assets).shoot(1200.0, 940.0, |window, cx| cx.new(|cx| Page::new(window, cx)))
}

fn the_first_page_looks_as_stored() -> Result<(), NotMeasured> {
    let look = Look::new(Accent::GRAPHITE);
    let looks = [
        ("first-page-dark", look),
        (
            "first-page-light",
            Look {
                scheme: Scheme::Light,
                ..look
            },
        ),
        (
            "first-page-dark-compact",
            Look {
                density: Density::Compact,
                ..look
            },
        ),
    ];
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pictures");
    let out = Path::new(env!("CARGO_TARGET_TMPDIR"));
    for (name, look) in looks {
        compare(&folder, out, name, &first_page(look)?, storing()).check(name)?;
    }
    Ok(())
}

fn a_planted_colour_turns_the_picture_red() -> Result<(), NotMeasured> {
    let look = Look::new(Accent::GRAPHITE);
    let (once, again) = (first_page(look)?, first_page(look)?);
    assert_eq!(difference(&once, &again), 0, "the same look gives two pictures");
    // One step of blue in the accent.
    let accent = Accent {
        dark: Shade {
            fill: Accent::GRAPHITE.dark.fill + 1,
            ..Accent::GRAPHITE.dark
        },
        ..Accent::GRAPHITE
    };
    assert!(
        difference(&once, &first_page(Look { accent, ..look })?) > 0,
        "another colour was not seen"
    );
    Ok(())
}
