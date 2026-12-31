//! Every page in windows of the usual sizes: nothing is cut off at a side, and nothing lies over something else.

use super::extras;
use super::opened_again::{each_page, stage};
use gpui::test_support::Page;
use gpui::TestAppContext;

/// Usual displays, and the smallest window.
const SIZES: [(f32, f32); 5] = [(1920.0, 1080.0), (1440.0, 900.0), (1280.0, 800.0), (1024.0, 768.0), (900.0, 600.0)];

/// The page as it is now, in a window of each size.
pub(super) fn fits_everywhere(main: &Page) {
    let mut faults = Vec::new();
    for (width, height) in SIZES {
        main.resize(width, height);
        faults.extend(main.cut_off().into_iter().map(|what| format!("at {width}: {what}")));
    }
    assert!(faults.is_empty(), "{} faults:\n{}", faults.len(), faults.join("\n"));
}

/// The page doesn't jump when the person changes the tab.
#[gpui::test]
fn the_tables_of_the_extras_are_as_wide_on_every_tab(cx: &mut TestAppContext) {
    let (stage, main) = stage(cx);
    main.resize(1920.0, 1080.0);
    let mut widths = Vec::new();
    each_page(&stage, &main, |id, _| {
        if extras::TABS.iter().any(|tab| tab.id == id) {
            widths.extend(main.bounds("table").map(|b| (id, f32::from(b.size.width))));
        }
    });
    assert!(widths.len() >= 4, "{widths:?}");
    assert!(widths.iter().all(|(_, width)| (width - widths[0].1).abs() < 1.0), "{widths:?}");
}

#[gpui::test]
fn every_page_fits_into_every_window(cx: &mut TestAppContext) {
    let (stage, main) = stage(cx);
    let (mut faults, mut looked) = (Vec::new(), 0);
    each_page(&stage, &main, |id, _| {
        for (width, height) in SIZES {
            main.resize(width, height);
            looked += 1;
            faults.extend(main.cut_off().into_iter().map(|what| format!("{id} at {width}: {what}")));
        }
        main.resize(1200.0, 1000.0);
    });
    assert!(looked >= 100, "{looked}");
    assert!(faults.is_empty(), "{} faults:\n{}", faults.len(), faults.join("\n"));
}
