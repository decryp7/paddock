//! macOS and Windows, with the crates `tray-icon` and `muda`.

use super::Pictures;
use crate::tray::{Event, Events, Icon, Place, TrayEntry, TrayView};
use gpui::Result;
use muda::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use std::cell::RefCell;
use std::sync::Arc;
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

/// The system's icon. Make it on the main thread, when the program has started.
pub struct Native {
    pictures: Pictures,
    shown: RefCell<Option<(TrayIcon, TrayView)>>,
}

impl Native {
    /// Not shown yet.
    pub fn new(pictures: Pictures, events: Events) -> Self {
        let clicks = events.clone();
        // A program that ends hears nothing more, in both.
        TrayIconEvent::set_event_handler(Some(move |event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let _ = clicks.unbounded_send(Event::Click);
            }
        }));
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            let _ = events.unbounded_send(Event::Menu(event.id.0));
        })));
        Self {
            pictures,
            shown: RefCell::default(),
        }
    }

    fn picture(&self, name: &str) -> Result<tray_icon::Icon> {
        let picture = self.pictures.read(name)?;
        let (width, height) = picture.dimensions();
        Ok(tray_icon::Icon::from_rgba(picture.into_raw(), width, height)?)
    }

    fn make(&self, view: &TrayView, menu_on_click: bool) -> Result<TrayIcon> {
        anyhow::ensure!(has_taskbar(), "Windows shows no taskbar in this session");
        let icon = TrayIconBuilder::new()
            .with_id(self.pictures.id)
            .with_tooltip(&view.tooltip)
            .with_menu(Box::new(menu(&view.menu)?))
            .with_menu_on_left_click(menu_on_click);
        let picture = self.picture(&view.icon)?;
        // macOS colours it for its menu bar.
        #[cfg(target_os = "macos")]
        let icon = icon.with_icon_templated(picture);
        #[cfg(windows)]
        let icon = icon.with_icon(picture);
        Ok(icon.build()?)
    }
}

impl Icon for Native {
    fn show(&self, view: &TrayView, menu_on_click: bool) -> Result<()> {
        let mut shown = self.shown.borrow_mut();
        let Some((icon, before)) = shown.as_mut() else {
            *shown = Some((self.make(view, menu_on_click)?, view.clone()));
            return Ok(());
        };
        // A new menu closes the open one. So each part changes only when it has to, and is noted when it has.
        if before.icon != view.icon {
            let picture = self.picture(&view.icon)?;
            #[cfg(target_os = "macos")]
            icon.set_icon_templated(Some(picture))?;
            #[cfg(windows)]
            icon.set_icon(Some(picture))?;
            before.icon.clone_from(&view.icon);
        }
        if before.menu != view.menu {
            icon.set_menu(Some(Box::new(menu(&view.menu)?)));
            before.menu.clone_from(&view.menu);
        }
        if before.tooltip != view.tooltip {
            icon.set_tooltip(Some(&view.tooltip))?;
            before.tooltip.clone_from(&view.tooltip);
        }
        Ok(())
    }

    fn place(&self) -> Option<Place> {
        place(&self.shown.borrow().as_ref()?.0)
    }

    fn remove(&self) {
        *self.shown.borrow_mut() = None;
    }

    fn is_shown(&self) -> bool {
        self.shown.borrow().as_ref().is_some_and(|(icon, _)| has_place(icon))
    }
}

/// `&` marks a key in these menus; two of them are one that is seen.
fn label(text: &str) -> String {
    text.replace('&', "&&")
}

fn menu(entries: &[TrayEntry]) -> Result<Menu> {
    let menu = Menu::new();
    for entry in entries {
        menu.append(&*item(entry)?)?;
    }
    Ok(menu)
}

fn item(entry: &TrayEntry) -> Result<Box<dyn muda::IsMenuItem>> {
    Ok(match entry {
        TrayEntry::Item { id, text, enabled } => Box::new(MenuItem::with_id(id.as_str(), label(text), *enabled, None)),
        TrayEntry::Separator => Box::new(PredefinedMenuItem::separator()),
        TrayEntry::Submenu { text, items } => {
            let menu = Submenu::new(label(text), true);
            for entry in items {
                menu.append(&*item(entry)?)?;
            }
            Box::new(menu)
        }
    })
}

#[cfg(target_os = "macos")]
fn has_taskbar() -> bool {
    true
}

/// macOS always makes the icon, but the person or the notch may hide it, and nothing says so. A click in the Dock is the way back then.
#[cfg(target_os = "macos")]
fn has_place(_: &TrayIcon) -> bool {
    true
}

/// Windows is asked, because `tray-icon` keeps it to itself when the taskbar refuses the icon.
#[cfg(windows)]
fn has_place(icon: &TrayIcon) -> bool {
    icon.rect().is_some()
}

/// A session without a desktop, as a service has it, has none.
#[cfg(windows)]
#[expect(unsafe_code, reason = "a plain call with a constant name")]
fn has_taskbar() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;
    !unsafe { FindWindowW(windows_sys::w!("Shell_TrayWnd"), std::ptr::null()) }.is_null()
}

#[cfg(target_os = "macos")]
fn place(icon: &TrayIcon) -> Option<Place> {
    use objc2_foundation::{NSNumber, ns_string};
    let main = objc2::MainThreadMarker::new()?;
    let window = icon.ns_status_item()?.button(main)?.window()?;
    // While the screen is off or locked the icon stands on none.
    let screen = window.screen()?;
    let number = screen.deviceDescription().objectForKey(ns_string!("NSScreenNumber"))?;
    let display = number.downcast::<NSNumber>().ok()?.as_u32();
    // AppKit counts from the lower left corner of the main display, GPUI from the upper left one of each.
    let (at, on) = (window.frame(), screen.frame());
    let rect = crate::tray::Rect {
        x: at.origin.x - on.origin.x,
        y: on.origin.y + on.size.height - at.origin.y - at.size.height,
        w: at.size.width,
        h: at.size.height,
    };
    Some(Place {
        rect,
        display: gpui::DisplayId::new(display.into()),
    })
}

#[cfg(windows)]
#[expect(unsafe_code, reason = "plain calls, and the two numbers outlive theirs")]
fn place(icon: &TrayIcon) -> Option<Place> {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromPoint};
    use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    let at = icon.rect()?;
    let corner = POINT {
        x: at.position.x as i32,
        y: at.position.y as i32,
    };
    let monitor = unsafe { MonitorFromPoint(corner, MONITOR_DEFAULTTONEAREST) };
    let (mut dpi, mut same) = (0, 0);
    if unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut same) } != 0 || dpi == 0 {
        return None;
    }
    // GPUI divides the place on the whole desktop by the scale of the one display.
    let scale = f64::from(dpi) / 96.0;
    let rect = crate::tray::Rect {
        x: at.position.x / scale,
        y: at.position.y / scale,
        w: f64::from(at.size.width) / scale,
        h: f64::from(at.size.height) / scale,
    };
    Some(Place {
        rect,
        display: gpui::DisplayId::new(monitor as u64),
    })
}
