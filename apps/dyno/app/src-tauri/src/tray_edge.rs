//! From the threads of the shell to the icons, which only the window's thread may touch. Here stands what every icon shows now. The window's
//! thread is called when that changes and gives the kit's tray the whole state; the tray draws only what differs.

use crate::shell::TrayPixels;
use crate::tray_menu::Menus;
use crate::tray_model::{Frame, ItemSpec};
use crate::{logging, power_menu, wol_menu, APP_NAME};
use futures::channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender};
use paddock_desktop::tray::{Drawn, Item, Pictures, TrayView};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Dyno's own icon, which stands there while the person has no item. macOS colours the shape itself.
pub const PICTURES: Pictures = Pictures {
    id: dyno_core::names::SHORT,
    picture: |taskbar| {
        if cfg!(target_os = "macos") {
            include_bytes!("../icons/tray/dyno-tray-normal-18ptTemplate@2x.png")
        } else if taskbar == DARK {
            include_bytes!("../icons/tray/dyno-tray-normal-dark-32.png")
        } else {
            include_bytes!("../icons/tray/dyno-tray-normal-light-32.png")
        }
    },
};
const DARK: &str = "dark";
const LIGHT: &str = "light";

/// Whether the taskbar or the panel is dark. Where nobody can say, it counts as dark: that is the usual one.
pub fn dark_taskbar() -> bool {
    #[cfg(windows)]
    {
        use winreg::enums::HKEY_CURRENT_USER;
        // Asked at each drawing, so a missing value is not logged each second.
        winreg::RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
            .and_then(|k| k.get_value::<u32, _>("SystemUsesLightTheme"))
            .map_or(true, |light| light == 0)
    }
    #[cfg(not(windows))]
    {
        true
    }
}

/// The height in pixels that an icon has now. On Windows it follows the scale of the taskbar.
pub fn icon_px() -> u32 {
    paddock_desktop::tray::heights().first().copied().unwrap_or(16)
}

/// What the icons and their menu show.
pub struct Edge {
    state: Mutex<State>,
    call: UnboundedSender<()>,
}

#[derive(Default)]
struct State {
    /// In the person's order, each with what it was made from.
    items: Vec<(ItemSpec, Item)>,
    menus: Menus,
    /// The window's thread was called and hasn't looked yet.
    called: bool,
}

impl Edge {
    /// The state, and what calls the window's thread. One call is out at a time.
    pub fn new() -> (Arc<Self>, UnboundedReceiver<()>) {
        let (call, called) = unbounded();
        let state = Mutex::default();
        (Arc::new(Self { state, call }), called)
    }

    /// All of it as it is now.
    pub fn take(&self) -> (TrayView, Vec<Item>) {
        let mut state = self.lock();
        state.called = false;
        let taskbar = if dark_taskbar() { DARK } else { LIGHT };
        let view = TrayView::new(APP_NAME, state.menus.entries(), taskbar);
        (view, state.items.iter().map(|(_, item)| item.clone()).collect())
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `change` says whether anything looks different now.
    fn change(&self, change: impl FnOnce(&mut State) -> bool) {
        let mut state = self.lock();
        if change(&mut state) && !std::mem::replace(&mut state.called, true) {
            // Nobody listens only when the program ends.
            let _ = self.call.unbounded_send(());
        }
    }
}

impl State {
    /// An item that is gone meanwhile is not drawn any more.
    fn paint(&mut self, id: &str, frame: &Frame) -> bool {
        let Some((_, item)) = self.items.iter_mut().find(|(spec, _)| spec.id == id) else {
            return false;
        };
        let new = drawn(id, frame);
        let differs = *item != new;
        *item = new;
        differs
    }
}

fn drawn(id: &str, frame: &Frame) -> Item {
    let picture = |p: &crate::tray_model::Picture| Drawn {
        width: p.width,
        height: p.height,
        rgba: p.rgba.as_slice().into(),
    };
    Item {
        id: id.into(),
        tooltip: frame.tooltip.clone(),
        pictures: frame.look.pictures.iter().map(picture).collect(),
        shape_only: frame.look.template,
    }
}

impl TrayPixels for Edge {
    fn sync_items(&self, specs: &[ItemSpec], initial: &[(String, Frame)]) {
        self.change(|state| {
            let old = std::mem::take(&mut state.items);
            let of = |spec: &ItemSpec| {
                // What an item showed stays until the next reading, unless it was changed.
                let same = old.iter().find(|(s, _)| s == spec).map(|(_, item)| item.clone());
                same.or_else(|| initial.iter().find(|(id, _)| *id == spec.id).map(|(id, f)| drawn(id, f)))
            };
            for spec in specs {
                match of(spec) {
                    Some(item) => state.items.push((spec.clone(), item)),
                    None => logging::warn(&format!("the tray item {} has no first picture and is left out", spec.id)),
                }
            }
            let ids: Vec<_> = specs.iter().map(|s| s.id.as_str()).collect();
            logging::info(&format!("tray items: {}", ids.join(", ")));
            state.items != old
        });
    }
    fn paint(&self, item: &str, frame: &Frame) {
        self.change(|state| state.paint(item, frame));
    }
    fn show_disconnected(&self, frames: &[(String, Frame)]) {
        self.change(|state| frames.iter().fold(false, |differs, (id, f)| state.paint(id, f) || differs));
    }
    fn set_power_menu(&self, menu: Option<&power_menu::Menu>) {
        self.change(|state| state.menus.set_power(menu.cloned()));
    }
    fn set_wol_menu(&self, menu: Option<&wol_menu::Menu>) {
        self.change(|state| state.menus.set_wol(menu.cloned()));
    }
    fn set_keeps_measuring(&self, keeps: bool) {
        self.change(|state| state.menus.set_keeps_measuring(keeps));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tray_look::Look;
    use crate::tray_model::{Glyph, Picture};
    use dyno_core::widgets::Metric;

    fn frame(tooltip: &str) -> Frame {
        Frame {
            look: Look {
                pictures: vec![Picture {
                    rgba: vec![7; 4],
                    width: 1,
                    height: 1,
                }],
                width: 1,
                height: 1,
                template: true,
            },
            tooltip: tooltip.into(),
        }
    }

    fn spec(id: &str) -> ItemSpec {
        ItemSpec::new(id, Metric::CpuTotal, Glyph::Number)
    }

    fn firsts(ids: &[&str]) -> Vec<(String, Frame)> {
        ids.iter().map(|id| (id.to_string(), frame("first"))).collect()
    }

    fn shown(edge: &Edge) -> Vec<String> {
        edge.take().1.iter().map(|i| format!("{} {}", i.id, i.tooltip)).collect()
    }

    #[test]
    fn an_item_that_was_not_changed_keeps_its_picture() {
        let (edge, _called) = Edge::new();
        edge.sync_items(&[spec("a"), spec("b")], &firsts(&["a", "b"]));
        edge.paint("a", &frame("5 %"));
        edge.paint("b", &frame("6 %"));
        let mut other = spec("b");
        other.glyph = Glyph::Ring;
        edge.sync_items(&[spec("c"), other, spec("a")], &firsts(&["c", "b", "a"]));
        assert_eq!(shown(&edge), ["c first", "b first", "a 5 %"]);
        edge.sync_items(&[spec("a")], &firsts(&["a"]));
        // It comes late, for an item that is gone.
        edge.paint("c", &frame("7 %"));
        assert_eq!(shown(&edge), ["a 5 %"]);
    }

    #[test]
    fn the_window_is_called_once_until_it_looks_and_only_when_something_looks_different() {
        let (edge, mut called) = Edge::new();
        let mut calls = || std::iter::from_fn(|| called.try_recv().ok()).count();
        edge.sync_items(&[spec("a"), spec("b")], &firsts(&["a", "b"]));
        edge.paint("a", &frame("5 %"));
        edge.set_keeps_measuring(false);
        assert_eq!(calls(), 1);
        edge.take();
        edge.paint("a", &frame("5 %"));
        edge.set_keeps_measuring(false);
        edge.show_disconnected(&[("a".into(), frame("5 %")), ("b".into(), frame("first"))]);
        assert_eq!(calls(), 0);
        edge.show_disconnected(&[("a".into(), frame("away")), ("b".into(), frame("first"))]);
        assert_eq!(calls(), 1);
        edge.take();
        edge.set_keeps_measuring(true);
        assert_eq!(calls(), 1);
    }

    /// One step on the window's thread draws the icons, however many changed.
    #[test]
    fn the_edge_brings_32_changes_in_one_step() {
        let (edge, mut called) = Edge::new();
        let ids: Vec<_> = (0..32).map(|n| format!("item-{n}")).collect();
        let ids: Vec<_> = ids.iter().map(String::as_str).collect();
        edge.sync_items(&ids.iter().map(|id| spec(id)).collect::<Vec<_>>(), &firsts(&ids));
        for id in &ids {
            edge.paint(id, &frame("5 %"));
        }
        assert_eq!(std::iter::from_fn(|| called.try_recv().ok()).count(), 1);
        assert!(shown(&edge).len() == 32 && shown(&edge).iter().all(|i| i.ends_with(" 5 %")));
    }

    /// The names of 1.1.0's icons began with `net.decryptology.dyno`; the kit makes the new ones from this.
    #[test]
    fn no_icon_id_of_the_preview_is_an_old_one() {
        assert_eq!(PICTURES.id, "paddock-dyno");
    }

    #[test]
    fn a_picture_goes_to_the_system_as_it_was_drawn() {
        let (edge, _called) = Edge::new();
        edge.sync_items(&[spec("a")], &firsts(&["a"]));
        let (view, items) = edge.take();
        assert_eq!((view.tooltip.as_str(), items.len()), ("Paddock Dyno", 1));
        assert!(items[0].shape_only && *items[0].pictures[0].rgba == [7; 4]);
        for taskbar in [DARK, LIGHT] {
            assert!((PICTURES.picture)(taskbar).starts_with(b"\x89PNG"));
        }
    }
}
