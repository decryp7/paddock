//! Paddock's look and parts for programs made with GPUI.
//!
//! This crate gives out all of GPUI and GPUI Kit at its root, and nobody else names them. A program writes
//! `extern crate paddock_kit as gpui;`, because GPUI's macros write `::gpui::...` and find only a crate of that name.

pub use gpui_kit::*;
// The glob brings GPUI Kit's own hidden `gpui`. Without this line `use gpui::*;` in a program makes the name ambiguous for the macros.
#[doc(hidden)]
pub use crate as gpui;

pub mod button;
pub mod chart;
pub mod field;
pub mod focus;
pub mod font;
pub mod keys;
pub mod menu;
pub mod number;
pub mod path;
#[cfg(target_os = "linux")]
pub mod seat;
pub mod select;
pub mod table;
#[cfg(feature = "test-support")]
pub mod test_support;
pub mod text;
pub mod theme;
pub mod tip;

/// Prepares GPUI Kit, the fonts, the user's region and the look. Call it before the first window; again, it only changes the look.
pub fn init(look: theme::Look, cx: &mut App) -> Result<()> {
    if cx.has_global::<theme::Theme>() {
        theme::apply(look, cx);
        return Ok(());
    }
    gpui_kit::init(cx);
    font::load(cx)?;
    cx.set_global(number::Region::of_system());
    theme::apply(look, cx);
    Ok(())
}
