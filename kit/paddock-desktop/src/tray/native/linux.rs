//! Linux, with the crate `ksni`: the desktop's panel asks us over D-Bus what to show.
//!
//! Many desktops show no icons, plain GNOME among them, and one can stop doing so at any time. `ksni` says both.
//!
//! `ksni` waits for the panel's answers, and a panel that hangs gives none. So a thread of its own talks to it, never the window's.

use super::Pictures;
use crate::tray::{Event, Events, Icon, Place, TrayEntry, TrayView};
use gpui::Result;
use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::{MenuItem, StandardItem, SubMenu};
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

/// The icon of the desktop's panel.
pub struct Native {
    pictures: Pictures,
    events: Events,
    seen: Arc<AtomicBool>,
    talks: RefCell<Option<(JoinHandle<()>, Next)>>,
}

/// What the thread does next. A newer order takes the place of one that it hasn't seen.
type Next = Arc<Mutex<Option<Order>>>;

enum Order {
    Show(TrayView, ksni::Icon),
    Remove,
}

impl Native {
    /// Not shown yet.
    pub fn new(pictures: Pictures, events: Events) -> Self {
        Self {
            pictures,
            events,
            seen: Arc::default(),
            talks: RefCell::default(),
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
        let order = Order::Show(view.clone(), self.picture(&view.icon)?);
        let mut talks = self.talks.borrow_mut();
        // One that couldn't show the icon has ended; a new one tries again.
        if let Some(thread) = talks.as_ref().filter(|t| !t.0.is_finished()) {
            tell(thread, order);
            return Ok(());
        }
        let next: Next = Arc::new(Mutex::new(Some(order)));
        let (orders, id) = (next.clone(), self.pictures.id);
        let (events, seen) = (self.events.clone(), self.seen.clone());
        // Taken for shown until the panel says otherwise: its answer takes a while, and `Gone` leads back to a program without a window.
        seen.store(true, Ordering::Relaxed);
        let thread = std::thread::Builder::new()
            .name("tray".into())
            .spawn(move || talk(id, &orders, &events, &seen))
            .inspect_err(|_| self.seen.store(false, Ordering::Relaxed))?;
        *talks = Some((thread, next));
        Ok(())
    }

    fn place(&self) -> Option<Place> {
        None
    }

    fn remove(&self) {
        self.seen.store(false, Ordering::Relaxed);
        if let Some(thread) = self.talks.borrow_mut().take() {
            tell(&thread, Order::Remove);
        }
    }

    fn is_shown(&self) -> bool {
        self.seen.load(Ordering::Relaxed)
    }
}

fn tell((thread, next): &(JoinHandle<()>, Next), order: Order) {
    *next.lock().unwrap_or_else(PoisonError::into_inner) = Some(order);
    thread.thread().unpark();
}

/// The thread: does one order after the other, until the icon is removed or can't be shown.
fn talk(id: &'static str, next: &Next, events: &Events, seen: &Arc<AtomicBool>) {
    let mut handle: Option<Handle<Shown>> = None;
    loop {
        let order = next.lock().unwrap_or_else(PoisonError::into_inner).take();
        match (order, &handle) {
            (None, _) => std::thread::park(),
            (Some(Order::Remove), handle) => {
                if let Some(handle) = handle {
                    handle.shutdown().wait();
                }
                return;
            }
            (Some(Order::Show(view, picture)), Some(handle)) => {
                let changed = handle.update(|shown| (shown.view, shown.picture) = (view, picture));
                if changed.is_none() {
                    return gone("the connection to the panel has ended", events, seen);
                }
            }
            (Some(Order::Show(view, picture)), None) => {
                let shown = Shown {
                    id,
                    view,
                    picture,
                    events: events.clone(),
                    seen: seen.clone(),
                };
                // A program that starts with the session is often there before the panel. Then `ksni` says that it is offline, and waits.
                match shown.assume_sni_available(true).spawn() {
                    Ok(shown) => handle = Some(shown),
                    Err(e) => return gone(e, events, seen),
                }
            }
        }
    }
}

fn gone(why: impl std::fmt::Display, events: &Events, seen: &AtomicBool) {
    log::warn!("there is no tray icon: {why}");
    seen.store(false, Ordering::Relaxed);
    // A program that ends hears nothing more.
    let _ = events.unbounded_send(Event::Gone);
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

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;
    use futures::{StreamExt, channel::mpsc::unbounded, executor::block_on};

    /// Without a desktop there is no panel. The program hears of it each time, because a later try may meet one.
    #[cfg(unix)]
    #[test]
    fn an_icon_that_could_not_be_shown_is_tried_again() {
        // Where zbus looks for a session bus. A folder without one is no desktop: the CI image has that.
        let named = std::env::var_os("XDG_RUNTIME_DIR").map(|d| std::path::PathBuf::from(d).join("bus"));
        let users = std::fs::read_dir("/run/user")
            .into_iter()
            .flatten()
            .flatten()
            .map(|d| d.path().join("bus"));
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some() || users.chain(named).any(|bus| bus.exists()) {
            paddock_testkit::not_measured!("here is a desktop, and it would show the icon", "run it in the CI image");
        }
        let (events, mut heard) = unbounded();
        let picture = |_: &str| include_bytes!("../../../../sample/assets/tray.png").as_slice();
        let icon = Native::new(Pictures { id: "test", picture }, events);
        for _ in 0..2 {
            icon.show(&TrayView::new("", vec![], ""), false).unwrap();
            assert_eq!(block_on(heard.next()), Some(Event::Gone));
            assert!(!icon.is_shown());
            // It ends after it said so.
            while !icon.talks.borrow().as_ref().unwrap().0.is_finished() {
                std::thread::yield_now();
            }
        }
    }
}
