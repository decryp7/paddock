//! The sample as a person uses it, with its windows in memory. That these tests and the derived view compile shows that a program needs
//! neither GPUI nor GPUI Kit in its Cargo.toml.
#![allow(clippy::unwrap_used, clippy::expect_used, reason = "a test ends at its first fault")]

extern crate paddock_kit as gpui;

use gpui::number::Region;
use gpui::test_support::Page as Window;
use gpui::theme::{Density, Scheme, Theme};
use gpui::{App, IntoElement, ParentElement, RenderOnce, TestAppContext, div};
use paddock_desktop::{dialogs, windows};

/// A view made by GPUI's macro.
#[derive(IntoElement)]
struct Derived;

impl RenderOnce for Derived {
    fn render(self, _: &mut gpui::Window, _: &mut App) -> impl IntoElement {
        div().child("derived")
    }
}

fn started(cx: &mut TestAppContext) -> Window {
    cx.update(|cx| drop(paddock_sample::start(cx).unwrap()));
    cx.run_until_parked();
    Window::new("main window", cx.read(|cx| windows::get("main", cx)).unwrap(), cx)
}

#[gpui::test(iterations = 20)]
fn the_sample_changes_its_look(cx: &mut TestAppContext) {
    let main = started(cx);
    let look = || cx.read(|cx| (Theme::get(cx).look.scheme, Theme::get(cx).look.density));
    assert_eq!(look(), (Scheme::Dark, Density::Standard));
    main.click("light").click("compact");
    assert_eq!(look(), (Scheme::Light, Density::Compact));
    main.click("dark");
    assert_eq!(look(), (Scheme::Dark, Density::Compact));
}

#[gpui::test(iterations = 20)]
fn the_keys_change_the_look_and_close_the_window(cx: &mut TestAppContext) {
    let main = started(cx);
    let scheme = || cx.read(|cx| Theme::get(cx).look.scheme);
    cx.update(|cx| main.window().update(cx, |_, w, _| w.activate_window())).unwrap();
    main.press("secondary-shift-d");
    assert_eq!(scheme(), Scheme::Light);
    main.press("secondary-shift-d");
    assert_eq!(scheme(), Scheme::Dark);
    main.press("secondary-w");
    assert_eq!(cx.windows().len(), 0);
}

#[gpui::test(iterations = 20)]
fn the_sample_asks_and_says_what_came_of_it(cx: &mut TestAppContext) {
    let main = started(cx);
    let dialog = |button: &str| {
        main.click("dialogs").click(button);
        cx.run_until_parked();
        let dialog = cx
            .read(|cx| dialogs::blocking(main.window().window_id(), cx))
            .expect("a dialog is open");
        Window::new("dialog", dialog, cx)
    };
    dialog("rename").type_text("letters.md").press("enter");
    assert!(main.shows("Renamed notes.md to letters.md"));
    dialog("delete-file").press("escape");
    assert!(main.shows("Nothing was deleted"));
    dialog("delete-file").click("delete");
    assert!(main.shows("Deleted notes.md"));
}

#[gpui::test]
fn a_derived_view_is_an_element(cx: &mut TestAppContext) {
    cx.update(|cx| drop(paddock_sample::start(cx).unwrap()));
    let _: gpui::AnyElement = Derived.into_any_element();
    // The system's region was taken, whatever it is.
    assert!(!cx.read(|cx| Region::get(cx).name().is_empty()));
}
