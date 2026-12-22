//! The tray behind our own trait: what it shows is Paddock's model (`paddock_window::tray`), what happens on it arrives as
//! [`TrayEvent`]. The native icon is `tray-icon` with a `muda` menu; tests use [`FakeTray`].

use paddock_window::popover::Rect;
use paddock_window::tray::{TrayEntry, TrayView};
use std::cell::RefCell;

/// What the user did on the icon or in its menu.
#[derive(Debug, Clone, PartialEq)]
pub enum TrayEvent {
    /// A left click on the icon.
    Click,
    /// A menu item, by its id.
    Menu(String),
}

/// The tray icon. All calls are made on the main thread.
pub trait Tray {
    /// Draws `view`; only what changed is redrawn (a new menu closes an open one).
    fn show(&self, view: &TrayView) -> anyhow::Result<()>;
    /// Where the icon is (logical px, top-left origin of the primary display), or `None` while the system does not show it.
    fn rect(&self) -> Option<Rect>;
    /// Takes the icon away (quit).
    fn remove(&self);
    /// Whether there is an icon to come back from: without one, closing the last window quits.
    fn available(&self) -> bool;
}

/// A tray in memory.
#[derive(Default)]
pub struct FakeTray {
    pub shown: RefCell<Option<TrayView>>,
    /// Play a system without a tray.
    pub missing: bool,
}

impl FakeTray {
    /// The menu id behind a visible, enabled menu text, as a user would find it.
    pub fn id_of(&self, text: &str) -> Option<String> {
        fn find(items: &[TrayEntry], text: &str) -> Option<String> {
            items.iter().find_map(|e| match e {
                TrayEntry::Item {
                    id,
                    text: t,
                    enabled: true,
                } if t == text => Some(id.clone()),
                TrayEntry::Submenu { items, .. } => find(items, text),
                _ => None,
            })
        }
        find(&self.shown.borrow().as_ref()?.menu, text)
    }
}

impl Tray for FakeTray {
    fn show(&self, view: &TrayView) -> anyhow::Result<()> {
        anyhow::ensure!(!self.missing, "no tray here");
        *self.shown.borrow_mut() = Some(view.clone());
        Ok(())
    }
    fn rect(&self) -> Option<Rect> {
        self.shown.borrow().as_ref().map(|_| Rect {
            x: 1500.0,
            y: 0.0,
            w: 32.0,
            h: 24.0,
        })
    }
    fn remove(&self) {
        *self.shown.borrow_mut() = None;
    }
    fn available(&self) -> bool {
        self.shown.borrow().is_some()
    }
}

pub use native::NativeTray;

mod native {
    use super::*;
    use futures::channel::mpsc::UnboundedSender;
    use muda::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
    use std::sync::Arc;
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

    /// The system's tray icon. Create it on the main thread after the app has started.
    pub struct NativeTray {
        icon: RefCell<Option<TrayIcon>>,
        shown: RefCell<Option<TrayView>>,
    }

    impl NativeTray {
        /// Events of the icon and its menu go to `events` (they arrive on the main thread, outside GPUI's updates).
        pub fn new(events: UnboundedSender<TrayEvent>) -> Self {
            let clicks = events.clone();
            TrayIconEvent::set_event_handler(Some(move |e| {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = e
                {
                    // A closed receiver means the app is quitting: nothing left to tell.
                    let _ = clicks.unbounded_send(TrayEvent::Click);
                }
            }));
            MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
                let _ = events.unbounded_send(TrayEvent::Menu(e.id.0));
            })));
            Self {
                icon: RefCell::default(),
                shown: RefCell::default(),
            }
        }

        /// The number of status items of ours that the system holds, and whether the picture is a template (macOS).
        #[cfg(target_os = "macos")]
        pub fn native_state(&self) -> Option<(bool, bool)> {
            let icon = self.icon.borrow();
            let item = icon.as_ref()?.ns_status_item()?;
            Some((item.isVisible(), icon.as_ref()?.icon_is_template()))
        }
    }

    /// The scale of the screen the icon is on: `tray-icon` answers in physical px.
    #[cfg(target_os = "macos")]
    fn scale(icon: &TrayIcon) -> f64 {
        let main = objc2::MainThreadMarker::new();
        main.and_then(|m| icon.ns_status_item()?.button(m)?.window())
            .map_or(1.0, |w| w.backingScaleFactor())
    }
    #[cfg(not(target_os = "macos"))]
    fn scale(_: &TrayIcon) -> f64 {
        1.0
    }

    /// macOS takes the picture and its kind in one step: in two the icon would show in the wrong colour in between.
    #[cfg(target_os = "macos")]
    fn set_picture(icon: &TrayIcon, picture: Icon) -> tray_icon::Result<()> {
        icon.set_icon_templated(Some(picture))
    }
    #[cfg(target_os = "macos")]
    fn with_picture(icon: TrayIconBuilder, picture: Icon) -> TrayIconBuilder {
        icon.with_icon_templated(picture)
    }
    #[cfg(not(target_os = "macos"))]
    fn set_picture(icon: &TrayIcon, picture: Icon) -> tray_icon::Result<()> {
        icon.set_icon(Some(picture))
    }
    #[cfg(not(target_os = "macos"))]
    fn with_picture(icon: TrayIconBuilder, picture: Icon) -> TrayIconBuilder {
        icon.with_icon(picture)
    }

    fn picture(name: &str) -> anyhow::Result<Icon> {
        // macOS colours a template picture for a light or dark menu bar itself. Windows gets the picture for its taskbar.
        let bytes: &[u8] = match (cfg!(target_os = "macos"), name) {
            (true, "busy") => include_bytes!("../assets/dyno-tray-high-18ptTemplate@2x.png"),
            (true, _) => include_bytes!("../assets/dyno-tray-normal-18ptTemplate@2x.png"),
            (false, "busy") => include_bytes!("../assets/dyno-tray-high-dark-32.png"),
            (false, _) => include_bytes!("../assets/dyno-tray-normal-dark-32.png"),
        };
        let rgba = image::load_from_memory(bytes)?.into_rgba8();
        let (w, h) = rgba.dimensions();
        Ok(Icon::from_rgba(rgba.into_raw(), w, h)?)
    }

    fn menu_of(entries: &[TrayEntry]) -> anyhow::Result<Menu> {
        let menu = Menu::new();
        for e in entries {
            menu.append(&*item_of(e)?)?;
        }
        Ok(menu)
    }

    fn item_of(e: &TrayEntry) -> anyhow::Result<Box<dyn muda::IsMenuItem>> {
        Ok(match e {
            TrayEntry::Item { id, text, enabled } => Box::new(MenuItem::with_id(id.as_str(), text, *enabled, None)),
            TrayEntry::Separator => Box::new(PredefinedMenuItem::separator()),
            TrayEntry::Submenu { text, items } => {
                let sub = Submenu::new(text, true);
                for i in items {
                    sub.append(&*item_of(i)?)?;
                }
                Box::new(sub)
            }
        })
    }

    impl Tray for NativeTray {
        fn show(&self, view: &TrayView) -> anyhow::Result<()> {
            paddock_window::tray::validate(&view.menu).map_err(|p| anyhow::anyhow!("{p}"))?;
            let before = self.shown.borrow().clone();
            if before.as_ref() == Some(view) {
                return Ok(());
            }
            let mut icon = self.icon.borrow_mut();
            match icon.as_ref() {
                None => {
                    *icon = Some(
                        with_picture(TrayIconBuilder::new(), picture(&view.icon)?)
                            .with_id("paddock-trial")
                            .with_tooltip(&view.tooltip)
                            .with_menu(Box::new(menu_of(&view.menu)?))
                            .with_menu_on_left_click(false)
                            .build()?,
                    );
                }
                Some(i) => {
                    if before.as_ref().is_none_or(|b| b.icon != view.icon) {
                        set_picture(i, picture(&view.icon)?)?;
                    }
                    if before.as_ref().is_none_or(|b| b.menu != view.menu) {
                        i.set_menu(Some(Box::new(menu_of(&view.menu)?)));
                    }
                    i.set_tooltip(Some(&view.tooltip))?;
                }
            }
            *self.shown.borrow_mut() = Some(view.clone());
            Ok(())
        }

        fn rect(&self) -> Option<Rect> {
            let icon = self.icon.borrow();
            // Without a height the system has not placed the icon: just made, or the screen is off or locked.
            let (icon, r) = (icon.as_ref()?, icon.as_ref()?.rect().filter(|r| r.size.height > 0)?);
            let s = scale(icon);
            Some(Rect {
                x: r.position.x / s,
                y: r.position.y / s,
                w: f64::from(r.size.width) / s,
                h: f64::from(r.size.height) / s,
            })
        }

        fn remove(&self) {
            *self.icon.borrow_mut() = None;
            *self.shown.borrow_mut() = None;
        }

        fn available(&self) -> bool {
            self.icon.borrow().is_some()
        }
    }
}
