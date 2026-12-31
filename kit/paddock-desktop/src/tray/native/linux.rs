//! Linux, with the crate `ksni`: the desktop's panel asks us over D-Bus what to show.
//!
//! Many desktops show no icons, plain GNOME among them, and one can stop doing so at any time. `ksni` says both.
//!
//! `ksni` waits for the panel's answers, and a panel that hangs gives none. So a thread of its own talks to it, never the window's.

use super::{Face, Pictures, faces};
use crate::tray::{Event, Events, Icon, Item, Place, TrayEntry, TrayView};
use gpui::Result;
use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::{CheckmarkItem, MenuItem, StandardItem, SubMenu};
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

/// The icons of the desktop's panel.
pub struct Native {
    pictures: Pictures,
    events: Events,
    shown: RefCell<Vec<Talk>>,
}

/// One icon, and the thread that shows it.
struct Talk {
    item: Option<String>,
    thread: JoinHandle<()>,
    next: Next,
    seen: Arc<AtomicBool>,
    /// What it was told last.
    face: Face,
    menu: Vec<TrayEntry>,
}

/// What the thread does next. A newer order takes the place of one that it hasn't seen.
type Next = Arc<Mutex<Option<Order>>>;

enum Order {
    Show(Look),
    Remove,
}

/// What the panel is told of one icon.
struct Look {
    tooltip: String,
    menu: Vec<TrayEntry>,
    pictures: Vec<ksni::Icon>,
}

impl Native {
    /// Not shown yet.
    pub fn new(pictures: Pictures, events: Events, _: &gpui::App) -> Self {
        Self::of(pictures, events)
    }

    fn of(pictures: Pictures, events: Events) -> Self {
        Self {
            pictures,
            events,
            shown: RefCell::default(),
        }
    }

    fn pictures(&self, look: &super::Look) -> Result<Vec<ksni::Icon>> {
        match look {
            super::Look::Named(name) => {
                let picture = self.pictures.read(name)?;
                let (width, height) = picture.dimensions();
                Ok(vec![picture_of(width, height, picture.into_raw())?])
            }
            super::Look::Drawn(item) => {
                let parts = item.pictures.iter();
                parts.map(|p| picture_of(p.width, p.height, p.rgba.to_vec())).collect()
            }
        }
    }

    fn change(&self, shown: &mut Vec<Talk>, face: Face, menu: &[TrayEntry]) -> Result<()> {
        let at = shown.iter().position(|t| t.item == face.item);
        if at.is_some_and(|at| shown[at].face == face && shown[at].menu == menu) {
            return Ok(());
        }
        let order = Order::Show(Look {
            tooltip: face.tooltip.clone(),
            menu: menu.to_vec(),
            pictures: self.pictures(&face.look)?,
        });
        if let Some(at) = at {
            let talk = &mut shown[at];
            talk.tell(order);
            (talk.face, talk.menu) = (face, menu.to_vec());
            return Ok(());
        }
        let next: Next = Arc::new(Mutex::new(Some(order)));
        // Taken for shown until the panel says otherwise: its answer takes a while, and `Gone` leads back to a program without a window.
        let seen = Arc::new(AtomicBool::new(true));
        let teller = Teller {
            id: self.pictures.name(face.item.as_deref()),
            item: face.item.clone(),
            events: self.events.clone(),
            seen: seen.clone(),
        };
        let orders = next.clone();
        let thread = std::thread::Builder::new()
            .name("tray".into())
            .spawn(move || talk(&teller, &orders))?;
        let talk = Talk {
            item: face.item.clone(),
            thread,
            next,
            seen,
            face,
            menu: menu.to_vec(),
        };
        shown.push(talk);
        Ok(())
    }
}

/// Of red, green, blue and alpha. The panel wants alpha first.
fn picture_of(width: u32, height: u32, mut data: Vec<u8>) -> Result<ksni::Icon> {
    data.as_chunks_mut::<4>().0.iter_mut().for_each(|pixel| pixel.rotate_right(1));
    Ok(ksni::Icon {
        width: width.try_into()?,
        height: height.try_into()?,
        data,
    })
}

/// See [`crate::tray::heights`]. The panel takes the nearest.
pub(in crate::tray) fn heights() -> Vec<u32> {
    vec![24, 48]
}

impl Icon for Native {
    // The panel decides which click opens the menu.
    fn show(&self, view: &TrayView, items: &[Item], _: bool) -> Result<()> {
        let faces = faces(view, items);
        let mut shown = self.shown.borrow_mut();
        shown.retain(|t| {
            let stays = faces.iter().any(|f| f.item == t.item);
            if !stays {
                t.tell(Order::Remove);
            }
            stays
        });
        let mut failed = None;
        for face in faces {
            // One that fails doesn't hold the others up.
            if let Err(e) = self.change(&mut shown, face, &view.menu) {
                failed = failed.or(Some(e));
            }
        }
        failed.map_or(Ok(()), Err)
    }

    fn place(&self, _: Option<&str>) -> Option<Place> {
        None
    }

    fn shows(&self, item: &str) -> bool {
        let shown = self.shown.borrow();
        shown
            .iter()
            .any(|t| t.item.as_deref() == Some(item) && t.seen.load(Ordering::Relaxed))
    }

    // One that couldn't show its icon has ended, and hears no order any more.
    fn forget_refused(&self) -> bool {
        let mut shown = self.shown.borrow_mut();
        let before = shown.len();
        shown.retain(|t| !t.thread.is_finished());
        shown.len() != before
    }

    fn remove(&self) {
        for talk in self.shown.take() {
            talk.tell(Order::Remove);
        }
    }

    fn is_shown(&self) -> bool {
        self.shown.borrow().iter().any(|t| t.seen.load(Ordering::Relaxed))
    }
}

impl Talk {
    fn tell(&self, order: Order) {
        *self.next.lock().unwrap_or_else(PoisonError::into_inner) = Some(order);
        self.thread.thread().unpark();
    }
}

/// What one icon says to the program.
#[derive(Clone)]
struct Teller {
    /// Its name on the desktop.
    id: String,
    item: Option<String>,
    events: Events,
    seen: Arc<AtomicBool>,
}

impl Teller {
    fn tell(&self, event: Event) {
        // A program that ends hears nothing more.
        gpui::if_there(self.events.unbounded_send(event));
    }

    fn gone(&self, why: impl std::fmt::Display) {
        log::warn!("there is no tray icon {:?}: {why}", self.id);
        self.seen.store(false, Ordering::Relaxed);
        self.tell(Event::Gone);
    }
}

/// The thread: does one order after the other, until the icon is removed or can't be shown.
fn talk(teller: &Teller, next: &Next) {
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
            (Some(Order::Show(look)), Some(handle)) => {
                if handle.update(|shown| shown.look = look).is_none() {
                    return teller.gone("the connection to the panel has ended");
                }
            }
            (Some(Order::Show(look)), None) => {
                let shown = Shown {
                    teller: teller.clone(),
                    look,
                };
                // A program that starts with the session is often there before the panel. Then `ksni` says that it is offline, and waits.
                match shown.assume_sni_available(true).spawn() {
                    Ok(shown) => handle = Some(shown),
                    Err(e) => return teller.gone(e),
                }
            }
        }
    }
}

struct Shown {
    teller: Teller,
    look: Look,
}

impl ksni::Tray for Shown {
    fn id(&self) -> String {
        self.teller.id.clone()
    }

    fn title(&self) -> String {
        self.look.tooltip.clone()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        self.look.pictures.clone()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: self.look.tooltip.clone(),
            ..Default::default()
        }
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        self.look.menu.iter().map(item).collect()
    }

    fn activate(&mut self, _: i32, _: i32) {
        let teller = &self.teller;
        teller.tell(teller.item.clone().map_or(Event::Click, Event::ClickOn));
    }

    fn watcher_online(&self) {
        self.teller.seen.store(true, Ordering::Relaxed);
        self.teller.tell(Event::Back);
    }

    fn watcher_offline(&self, _: ksni::OfflineReason) -> bool {
        self.teller.seen.store(false, Ordering::Relaxed);
        self.teller.tell(Event::Gone);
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
                activate: Box::new(move |shown: &mut Shown| shown.teller.tell(Event::Menu(id.clone()))),
                ..Default::default()
            }
            .into()
        }
        TrayEntry::Check {
            id,
            text,
            enabled,
            checked,
        } => {
            let id = id.clone();
            CheckmarkItem {
                label: label(text),
                enabled: *enabled,
                checked: *checked,
                activate: Box::new(move |shown: &mut Shown| shown.teller.tell(Event::Menu(id.clone()))),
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

    type Heard = futures::channel::mpsc::UnboundedReceiver<Event>;

    fn icon(item: Option<&str>, menu: Vec<TrayEntry>) -> (Shown, Heard) {
        let (events, heard) = unbounded();
        let teller = Teller {
            id: "test".into(),
            item: item.map(str::to_owned),
            events,
            seen: Arc::new(AtomicBool::new(true)),
        };
        let look = Look {
            tooltip: "Test".into(),
            menu,
            pictures: vec![],
        };
        (Shown { teller, look }, heard)
    }

    #[test]
    fn the_panels_menu_has_every_entry_and_tells_which_was_chosen() {
        let entries = vec![
            TrayEntry::Item {
                id: "open".into(),
                text: "Open my_file".into(),
                enabled: false,
            },
            TrayEntry::Separator,
            TrayEntry::Submenu {
                text: "More".into(),
                items: vec![TrayEntry::Check {
                    id: "cpu".into(),
                    text: "CPU".into(),
                    enabled: true,
                    checked: true,
                }],
            },
        ];
        let (mut shown, mut heard) = icon(None, entries);
        let menu = ksni::Tray::menu(&shown);
        let [MenuItem::Standard(open), MenuItem::Separator, MenuItem::SubMenu(more)] = menu.as_slice() else {
            panic!("other entries");
        };
        // One `_` would mark a key.
        assert_eq!((open.label.as_str(), open.enabled), ("Open my__file", false));
        assert_eq!(more.label, "More");
        let [MenuItem::Checkmark(cpu)] = more.submenu.as_slice() else {
            panic!("other entries");
        };
        assert_eq!((cpu.label.as_str(), cpu.enabled, cpu.checked), ("CPU", true, true));
        (open.activate)(&mut shown);
        (cpu.activate)(&mut shown);
        assert_eq!(heard.try_recv().ok(), Some(Event::Menu("open".into())));
        assert_eq!(heard.try_recv().ok(), Some(Event::Menu("cpu".into())));
    }

    #[test]
    fn a_click_says_which_icon_it_was() {
        for (item, event) in [(None, Event::Click), (Some("cpu"), Event::ClickOn("cpu".into()))] {
            let (mut shown, mut heard) = icon(item, vec![]);
            ksni::Tray::activate(&mut shown, 0, 0);
            assert_eq!(heard.try_recv().ok(), Some(event));
        }
    }

    /// Without a panel nobody sees the icon, and a program without a window has to know that.
    #[test]
    fn a_panel_that_goes_is_told_and_may_come_back() {
        let (shown, mut heard) = icon(None, vec![]);
        let stays = ksni::Tray::watcher_offline(&shown, ksni::OfflineReason::No);
        assert!(stays, "the icon waits for the panel");
        assert_eq!(heard.try_recv().ok(), Some(Event::Gone));
        assert!(!shown.teller.seen.load(Ordering::Relaxed));
        ksni::Tray::watcher_online(&shown);
        assert!(shown.teller.seen.load(Ordering::Relaxed));
        assert_eq!(heard.try_recv().ok(), Some(Event::Back));
    }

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
        let icon = Native::of(Pictures { id: "test", picture }, events);
        for _ in 0..2 {
            icon.show(&TrayView::new("", vec![], ""), &[], false).unwrap();
            assert_eq!(block_on(heard.next()), Some(Event::Gone));
            assert!(!icon.is_shown());
            // It ends after it said so.
            while !icon.shown.borrow()[0].thread.is_finished() {
                std::thread::yield_now();
            }
            // A new picture doesn't try by itself: there can be two of them a second.
            icon.show(&TrayView::new("new", vec![], ""), &[], false).unwrap();
            assert_eq!(icon.shown.borrow().len(), 1);
            assert!(icon.forget_refused());
        }
    }
}
