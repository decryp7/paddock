//! The bundled fonts, so that a program looks the same on every system. IBM Plex Sans 1.3.6 and JetBrains Mono 2.304, as published, under
//! the licences beside them.

use gpui::{App, Result};
use std::borrow::Cow;

/// The font of every text.
pub const SANS: &str = "IBM Plex Sans";
/// The font of code, paths and logs.
pub const MONO: &str = "JetBrains Mono";

/// The licences of the fonts, each with its id and its title. Whoever hands the fonts on, hands these on too.
pub const LICENCES: [(&str, &str, &str); 2] = [
    ("ibm-plex-sans", "IBM Plex Sans", include_str!("../fonts/OFL-IBMPlexSans.txt")),
    ("jetbrains-mono", "JetBrains Mono", include_str!("../fonts/OFL-JetBrainsMono.txt")),
];

const FILES: [&[u8]; 5] = [
    include_bytes!("../fonts/IBMPlexSans-Regular.ttf"),
    include_bytes!("../fonts/IBMPlexSans-Medium.ttf"),
    include_bytes!("../fonts/IBMPlexSans-SemiBold.ttf"),
    include_bytes!("../fonts/IBMPlexSans-Italic.ttf"),
    include_bytes!("../fonts/JetBrainsMono-Regular.ttf"),
];

pub(crate) fn load(cx: &App) -> Result<()> {
    cx.text_system().add_fonts(FILES.map(Cow::Borrowed).to_vec())
}
