//! The Kit's icons and our own (`dyno/<name>.svg`), all in the program.

use gpui::{AssetSource, SharedString};
use std::borrow::Cow;

include!(concat!(env!("OUT_DIR"), "/icons.rs"));

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        match path.strip_prefix("dyno/") {
            Some(name) => Ok(ICONS.binary_search_by_key(&name, |i| i.0).ok().map(|i| Cow::Borrowed(ICONS[i].1))),
            None => gpui_kit::assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        gpui_kit::assets::Assets.list(path)
    }
}
