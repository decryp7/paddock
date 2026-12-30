//! Linux, with the crate `ksni`: the desktop's panel asks us over D-Bus what to show.
//!
//! Many desktops show no icons, plain GNOME among them, and one can stop doing so at any time. `ksni` says both.

use super::Pictures;
use crate::tray::{Event, Events, Icon, Place, TrayEntry, TrayView};
use gpui::Result;
use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::{MenuItem, StandardItem, SubMenu};
use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// The icon of the desktop's panel.
pub struct Native {
    pictures: Pictures,
    events: Events,
    seen: Arc<AtomicBool>,
    handle: RefCell<Option<Handle<Shown>>>,
}

impl Native {
    /// Not shown yet.
    pub fn new(pictures: Pictures, events: Events) -> Self {
        Self {
            pictures,
            events,
            seen: Arc::default(),
            handle: RefCell::default(),
        }
    }

    fn picture(&self, name: &str) -> Result<ksni::Icon> {
        let picture = self.pictures.read(name)?;
        let (width, height) = (i32::try_from(picture.width())?, i32::try_from(picture.height())?);
        let mut data = picture.into_raw();
        // From red, green, blue, alpha to alpha first.
        data.chunks_exact_mut(4).for_each(|pixel| pixel.rotate_right(1));
        Ok(ksni::Icon { width, height, data })
    }
}

impl Icon for Native {
    // The panel decides which click opens the menu.
    fn show(&self, view: &TrayView, _: bool) -> Result<()> {
        let picture = self.picture(&view.icon)?;
        let mut handle = self.handle.borrow_mut();
        if let Some(handle) = handle.as_ref() {
            let changed = handle.update(|shown| {
                shown.picture = picture;
                shown.view = view.clone();
            });
            return changed.ok_or_else(|| anyhow::anyhow!("the connection to the panel has ended"));
        }
        let shown = Shown {
            id: self.pictures.id,
            view: view.clone(),
            picture,
            events: self.events.clone(),
            seen: self.seen.clone(),
        };
        // Fails when the desktop has no place for icons.
        *handle = Some(shown.spawn()?);
        self.seen.store(true, Ordering::Relaxed);
        Ok(())
    }

    fn place(&self) -> Option<Place> {
        None
    }

    fn remove(&self) {
        self.seen.store(false, Ordering::Relaxed);
        if let Some(handle) = self.handle.borrow_mut().take() {
            handle.shutdown().wait();
        }
    }

    fn is_shown(&self) -> bool {
        self.seen.load(Ordering::Relaxed) && self.handle.borrow().as_ref().is_some_and(|h| !h.is_closed())
    }
}

struct Shown {
    id: &'static str,
    view: TrayView,
    picture: ksni::Icon,
    events: Events,
    seen: Arc<AtomicBool>,
}

impl Shown {
    fn tell(&self, event: Event) {
        // A program that ends hears nothing more.
        let _ = self.events.unbounded_send(event);
    }
}

impl ksni::Tray for Shown {
    fn id(&self) -> String {
        self.id.into()
    }

    fn title(&self) -> String {
        self.view.tooltip.clone()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        vec![self.picture.clone()]
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: self.view.tooltip.clone(),
            ..Default::default()
        }
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        self.view.menu.iter().map(item).collect()
    }

    fn activate(&mut self, _: i32, _: i32) {
        self.tell(Event::Click);
    }

    fn watcher_online(&self) {
        self.seen.store(true, Ordering::Relaxed);
    }

    fn watcher_offline(&self, _: ksni::OfflineReason) -> bool {
        self.seen.store(false, Ordering::Relaxed);
        self.tell(Event::Gone);
        // The panel may only start again.
        true
    }
}

/// `_` marks a key in these menus; two of them are one that is seen.
fn label(text: &str) -> String {
    text.replace('_', "__")
}

fn item(entry: &TrayEntry) -> MenuItem<Shown> {
    match entry {
        TrayEntry::Item { id, text, enabled } => {
            let id = id.clone();
            StandardItem {
                label: label(text),
                enabled: *enabled,
                activate: Box::new(move |shown: &mut Shown| shown.tell(Event::Menu(id.clone()))),
                ..Default::default()
            }
            .into()
        }
        TrayEntry::Separator => MenuItem::Separator,
        TrayEntry::Submenu { text, items } => SubMenu {
            label: label(text),
            submenu: items.iter().map(item).collect(),
            ..Default::default()
        }
        .into(),
    }
}
