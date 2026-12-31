//! Several icons that the program draws itself, such as one for each value that it measures. While there is one, the program's own icon isn't
//! shown.

use super::{Tray, look_soon, now_shown};
use gpui::{App, Result};
use std::collections::HashSet;
use std::sync::Arc;

/// The most icons at once. More of them leave no room for the person's others.
pub const MAX_ITEMS: usize = 32;

/// One drawn picture: four bytes for a pixel, red, green, blue and alpha, line by line from the top. The colours are not multiplied with alpha.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drawn {
    /// In pixels.
    pub width: u32,
    /// In pixels.
    pub height: u32,
    /// The pixels.
    pub rgba: Arc<[u8]>,
}

impl Drawn {
    /// Whether there are as many bytes as the size says, and any at all.
    fn is_whole(&self) -> bool {
        let pixels = u64::from(self.width) * u64::from(self.height);
        pixels > 0 && pixels.checked_mul(4) == u64::try_from(self.rgba.len()).ok()
    }
}

/// One of several icons.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// Its name for good: the system keeps the place that the person gave it under this name. Printable ASCII.
    pub id: String,
    /// What it says under the pointer.
    pub tooltip: String,
    /// The same picture in each of the heights that [`heights`] gives, in that order.
    pub pictures: Vec<Drawn>,
    /// macOS takes only the shape and colours it for the menu bar.
    pub shape_only: bool,
}

/// The heights in pixels that an icon has now. macOS has displays of both kinds at once, so it takes two. On Windows the height follows the
/// scale of the taskbar: ask before each drawing.
pub fn heights() -> Vec<u32> {
    super::native::heights()
}

/// The height of an icon for the scale of the taskbar; 96 is 100 %.
#[cfg_attr(not(windows), allow(dead_code, reason = "only Windows has such a scale"))]
pub(super) fn height_for(dpi: u32) -> u32 {
    match dpi {
        0..=108 => 16,
        109..=132 => 20,
        133..=167 => 24,
        _ => 32,
    }
}

/// Shows these icons in the place of the program's own; with none of them that one comes back. All have the program's menu, and a click opens
/// the popover at the icon that was clicked. Only what changed is drawn again. Wrong items are refused, and everything stays as it was. What the
/// system refuses is an error too; it is tried again after a while.
pub fn set_items(items: Vec<Item>, cx: &App) -> Result<()> {
    check(&items)?;
    let tray = cx.global::<Tray>();
    let old = tray.items.replace(items);
    if tray.items.borrow().iter().any(|new| old.iter().all(|o| o.id != new.id)) {
        look_soon(cx);
    }
    now_shown(cx)
}

/// Whether the system shows the item with this id. Windows may refuse an icon without a word, for example at login; such a one is made again
/// after a while. macOS always says yes for an icon that was made: nobody can ask it.
pub fn shows(id: &str, cx: &App) -> bool {
    cx.global::<Tray>().icon.shows(id)
}

pub(super) fn check(items: &[Item]) -> Result<()> {
    anyhow::ensure!(items.len() <= MAX_ITEMS, "{} icons are more than {MAX_ITEMS}", items.len());
    let mut ids = HashSet::new();
    for item in items {
        let id = &item.id;
        anyhow::ensure!(
            !id.is_empty() && id.bytes().all(|b| b.is_ascii_graphic()),
            "{id:?} is no name for an icon"
        );
        anyhow::ensure!(ids.insert(id), "two icons have the name {id:?}");
        anyhow::ensure!(
            !item.pictures.is_empty() && item.pictures.iter().all(Drawn::is_whole),
            "the icon {id:?} has no whole picture"
        );
    }
    Ok(())
}

/// The number under which Windows keeps the place of an icon: the same for the same names, and in no other program. (FNV-1a with 128 bits; it
/// protects nothing.)
#[cfg_attr(not(windows), allow(dead_code, reason = "only Windows asks for it"))]
pub(super) fn number_of(program: &str, item: &str) -> u128 {
    let name = format!("{program}.tray-icon.{item}");
    name.bytes().fold(0x6c62_272e_07bb_0142_62b8_2175_6295_c58d, |number: u128, byte| {
        (number ^ u128::from(byte)).wrapping_mul(0x0000_0000_0100_0000_0000_0000_0000_013b)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_has_the_same_number_for_good() {
        // A change here moves the icons of everybody.
        assert_eq!(
            number_of("net.example.app", "cpu"),
            73_344_432_918_444_179_414_251_139_525_218_373_173
        );
        let all: HashSet<_> = (0..200).map(|n| number_of("net.example.app", &format!("item-{n}"))).collect();
        assert_eq!(all.len(), 200);
        assert_ne!(number_of("net.example.other", "cpu"), number_of("net.example.app", "cpu"));
    }

    #[test]
    fn the_height_follows_the_scale_of_the_taskbar() {
        assert_eq!([96, 120, 144, 192, 288].map(height_for), [16, 20, 24, 32, 32]);
    }
}
