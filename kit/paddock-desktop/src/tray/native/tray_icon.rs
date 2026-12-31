//! macOS and Windows, with the crates `tray-icon` and `muda`.

#[cfg(windows)]
use super::by_number;
use super::{Face, Look, Pictures, faces};
use crate::tray::items::number_of;
use crate::tray::{Event, Events, Icon, Item, Place, TrayEntry, TrayView};
use gpui::{App, Result};
use muda::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

/// The system's icons. Make it on the main thread, when the program has started.
pub struct Native {
    pictures: Pictures,
    /// In safe mode the program may run beside a normal one, and the places are that one's.
    keeps_places: bool,
    shown: RefCell<Vec<Shown>>,
    /// The person chose something in a menu, and the system turned the tick there by itself.
    ticked: Arc<AtomicBool>,
}

struct Shown {
    icon: TrayIcon,
    face: Face,
    menu: Vec<TrayEntry>,
    /// The number by which Windows knows it, when it has one.
    #[cfg(windows)]
    number: Option<u128>,
}

/// By what the system knows the place of an icon again.
struct KeptPlace {
    /// On macOS.
    name: String,
    /// On Windows.
    number: u128,
}

impl Native {
    /// Not shown yet.
    pub fn new(pictures: Pictures, events: Events, cx: &App) -> Self {
        let clicks = events.clone();
        // A program that ends hears nothing more, in both.
        TrayIconEvent::set_event_handler(Some(move |event| {
            if let TrayIconEvent::Click {
                id,
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let item = id.0.strip_prefix(pictures.id).and_then(|rest| rest.strip_prefix('/'));
                gpui::if_there(clicks.unbounded_send(item.map_or(Event::Click, |item| Event::ClickOn(item.into()))));
            }
        }));
        let ticked = Arc::new(AtomicBool::new(false));
        let tick = ticked.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            tick.store(true, Ordering::Relaxed);
            gpui::if_there(events.unbounded_send(Event::Menu(event.id.0)));
        })));
        Self {
            pictures,
            keeps_places: !crate::app::Program::is_safe(cx),
            shown: RefCell::default(),
            ticked,
        }
    }

    /// One picture for the crate `tray-icon`.
    fn picture(&self, look: &Look) -> Result<tray_icon::Icon> {
        let (rgba, width, height) = match look {
            Look::Named(name) => {
                let picture = self.pictures.read(name)?;
                let (width, height) = picture.dimensions();
                (picture.into_raw(), width, height)
            }
            Look::Drawn(item) => {
                let picture = item.pictures.first().ok_or_else(|| anyhow::anyhow!("no picture"))?;
                (picture.rgba.to_vec(), picture.width, picture.height)
            }
        };
        Ok(tray_icon::Icon::from_rgba(rgba, width, height)?)
    }

    fn draw(&self, icon: &TrayIcon, look: &Look) -> Result<()> {
        #[cfg(windows)]
        icon.set_icon(Some(self.picture(look)?))?;
        // macOS colours it for its menu bar.
        #[cfg(target_os = "macos")]
        match look {
            Look::Named(_) => icon.set_icon_templated(Some(self.picture(look)?))?,
            Look::Drawn(item) => draw_item(icon, item)?,
        }
        Ok(())
    }

    /// With `place` the system keeps the place of the icon.
    fn make(&self, face: &Face, menu: &Menu, menu_on_click: bool, place: Option<&KeptPlace>) -> Result<TrayIcon> {
        anyhow::ensure!(has_taskbar(), "Windows shows no taskbar in this session");
        let name = self.pictures.name(face.item.as_deref());
        let mut icon = TrayIconBuilder::new()
            .with_id(&name)
            .with_tooltip(&face.tooltip)
            .with_menu(Box::new(menu.clone()))
            .with_menu_on_left_click(menu_on_click);
        if let Some(place) = place {
            icon = icon.with_autosave_name(&place.name).with_guid(place.number);
        }
        // macOS gets it below, because two sizes need another way.
        #[cfg(windows)]
        let icon = icon.with_icon(self.picture(&face.look)?);
        let icon = icon.build()?;
        #[cfg(target_os = "macos")]
        self.draw(&icon, &face.look)?;
        Ok(icon)
    }

    /// A new icon, in the place that the system keeps for it when it can have that.
    fn make_in_place(&self, face: Face, menu: &Menu, menu_on_click: bool) -> Result<Shown> {
        let kept = self.kept_place(&face);
        // A run that crashed leaves its icon. Windows refuses a second one with that number, and a question by the number finds the dead one.
        #[cfg(windows)]
        if let Some(kept) = &kept {
            by_number::take_away(kept.number);
        }
        let name = self.pictures.name(face.item.as_deref());
        let icon = self.make(&face, menu, menu_on_click, kept.as_ref())?;
        let (icon, kept) = if kept.is_none() || has_place(&icon) {
            (icon, kept)
        } else {
            // Windows keeps a number for the program at one path. A program that has moved gets no icon under it.
            log::warn!("the tray icon {name:?} doesn't get its old place");
            drop(icon);
            (self.make(&face, menu, menu_on_click, None)?, None)
        };
        log::info!("the tray icon {name:?} is made; the system keeps its place: {}", kept.is_some());
        Ok(Shown {
            icon,
            face,
            menu: Vec::new(),
            #[cfg(windows)]
            number: kept.map(|k| k.number),
        })
    }

    /// The names by which the system keeps the place of a drawn icon. The program's own has none.
    fn kept_place(&self, face: &Face) -> Option<KeptPlace> {
        let item = face.item.as_deref().filter(|_| self.keeps_places)?;
        Some(KeptPlace {
            name: format!("{}.menubar.{item}", self.pictures.id),
            number: number_of(self.pictures.id, item),
        })
    }

    fn take_away(&self, gone: Shown) {
        #[cfg(target_os = "macos")]
        if let Some(kept) = self.kept_place(&gone.face) {
            return keep_place(&kept.name, || drop(gone));
        }
        drop(gone);
    }

    /// Makes one icon look so. `menu` is a new one for all icons, when they need it.
    fn change(&self, shown: &mut Shown, face: &Face, view: &TrayView, menu: Option<&Menu>) -> Result<()> {
        // A new menu closes the open one. So each part changes only when it has to, and is noted when it has.
        let drawn = shown.face.look != face.look;
        if drawn {
            self.draw(&shown.icon, &face.look)?;
            shown.face.look = face.look.clone();
        }
        if let Some(menu) = menu {
            shown.icon.set_menu(Some(Box::new(menu.clone())));
            shown.menu.clone_from(&view.menu);
        }
        // When the taskbar starts again, `tray-icon` shows an icon with its first text. So a new picture brings the text with it.
        if shown.face.tooltip != face.tooltip || (cfg!(windows) && drawn) {
            #[cfg(windows)]
            match shown.number {
                Some(number) => by_number::say(number, &face.tooltip)?,
                None => shown.icon.set_tooltip(Some(&face.tooltip))?,
            }
            #[cfg(target_os = "macos")]
            shown.icon.set_tooltip(Some(&face.tooltip))?;
            shown.face.tooltip.clone_from(&face.tooltip);
        }
        Ok(())
    }
}

/// The icons stay on the thread that made them, see [`Icon`]. This line doesn't compile when `Native` can be sent to another one: then both
/// lines below fit, and the compiler can't choose.
const _: fn() = || {
    trait Stays<Which> {
        fn here() {}
    }
    impl<T> Stays<()> for T {}
    impl<T: Send> Stays<u8> for T {}
    <Native as Stays<_>>::here();
};

impl Icon for Native {
    fn show(&self, view: &TrayView, items: &[Item], menu_on_click: bool) -> Result<()> {
        let mut shown = self.shown.borrow_mut();
        let faces = faces(view, items);
        let (stay, go): (Vec<_>, Vec<_>) = shown.drain(..).partition(|s| faces.iter().any(|f| f.item == s.face.item));
        *shown = stay;
        for gone in go {
            self.take_away(gone);
        }
        let all_there = faces.iter().all(|f| shown.iter().any(|s| s.face.item == f.item));
        let ticked = self.ticked.swap(false, Ordering::Relaxed);
        let stale = |s: &Shown| ticked || s.menu != view.menu;
        // One menu for all of them.
        let menu = (!all_there || shown.iter().any(stale)).then(|| menu(&view.menu)).transpose()?;
        let mut failed = None;
        for face in faces {
            let done = match shown.iter_mut().find(|s| s.face.item == face.item) {
                Some(there) => {
                    let menu = menu.as_ref().filter(|_| stale(there));
                    self.change(there, &face, view, menu)
                }
                None => match &menu {
                    Some(menu) => self.make_in_place(face, menu, menu_on_click).map(|mut new| {
                        new.menu.clone_from(&view.menu);
                        shown.push(new);
                    }),
                    // It is there whenever an icon is missing.
                    None => Ok(()),
                },
            };
            // One that fails doesn't hold the others up.
            if let Err(e) = done {
                failed = failed.or(Some(e));
            }
        }
        failed.map_or(Ok(()), Err)
    }

    fn place(&self, item: Option<&str>) -> Option<Place> {
        place(&self.shown.borrow().iter().find(|s| s.face.item.as_deref() == item)?.icon)
    }

    fn shows(&self, item: &str) -> bool {
        self.shown
            .borrow()
            .iter()
            .any(|s| s.face.item.as_deref() == Some(item) && has_place(&s.icon))
    }

    fn forget_refused(&self) -> bool {
        // While the taskbar starts again no icon has a place, and `tray-icon` brings them all back by itself.
        if !has_taskbar() {
            return false;
        }
        let mut shown = self.shown.borrow_mut();
        let before = shown.len();
        shown.retain(|s| {
            let there = has_place(&s.icon);
            if !there {
                log::warn!(
                    "the taskbar doesn't show the tray icon {:?}",
                    self.pictures.name(s.face.item.as_deref())
                );
            }
            there
        });
        shown.len() != before
    }

    fn remove(&self) {
        // macOS takes the icons of a program that ends away by itself. When the program does it, AppKit forgets their places.
        #[cfg(windows)]
        self.shown.borrow_mut().clear();
    }

    fn is_shown(&self) -> bool {
        self.shown.borrow().iter().any(|s| has_place(&s.icon))
    }
}

/// Takes an icon away, and leaves what macOS knows of its place: AppKit forgets that with the icon.
#[cfg(target_os = "macos")]
fn keep_place(name: &str, take_away: impl FnOnce()) {
    let defaults = objc2_foundation::NSUserDefaults::standardUserDefaults();
    let key = objc2_foundation::NSString::from_str(&format!("NSStatusItem Preferred Position {name}"));
    let known = defaults.objectForKey(&key).is_some().then(|| defaults.doubleForKey(&key));
    take_away();
    if let Some(place) = known {
        defaults.setDouble_forKey(place, &key);
    }
}

/// Draws one picture for each kind of display. `tray-icon` takes only one.
#[cfg(target_os = "macos")]
fn draw_item(icon: &TrayIcon, item: &Item) -> Result<()> {
    use objc2_app_kit::NSCellImagePosition;
    let main = objc2::MainThreadMarker::new().ok_or_else(|| anyhow::anyhow!("not on the main thread"))?;
    let button = icon.ns_status_item().and_then(|i| i.button(main));
    let button = button.ok_or_else(|| anyhow::anyhow!("the icon has no button"))?;
    // It is complete before it is shown: the button would draw a half one.
    button.setImage(Some(&*image(item)?));
    button.setImagePosition(NSCellImagePosition::ImageLeft);
    // The part that hears the clicks takes the new width with this.
    icon.set_tooltip(Some(&item.tooltip))?;
    Ok(())
}

/// The pictures of an item as one: as many points wide as its first one has pixels.
#[cfg(target_os = "macos")]
#[expect(unsafe_code, reason = "AppKit makes the room for the pixels, and their number is checked")]
fn image(item: &Item) -> Result<objc2::rc::Retained<objc2_app_kit::NSImage>> {
    use objc2::AnyThread;
    use objc2_app_kit::{NSBitmapFormat, NSBitmapImageRep, NSDeviceRGBColorSpace, NSImage};
    use objc2_foundation::NSSize;
    let first = item.pictures.first().ok_or_else(|| anyhow::anyhow!("no picture"))?;
    let points = NSSize::new(first.width.into(), first.height.into());
    let image = NSImage::initWithSize(NSImage::alloc(), points);
    for picture in &item.pictures {
        let (width, height) = (isize::try_from(picture.width)?, isize::try_from(picture.height)?);
        let row = width.checked_mul(4).ok_or_else(|| anyhow::anyhow!("too wide"))?;
        anyhow::ensure!(
            row.checked_mul(height) == Some(isize::try_from(picture.rgba.len())?),
            "not all pixels are there"
        );
        // Without room of ours it makes its own.
        let part = unsafe {
            NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bitmapFormat_bytesPerRow_bitsPerPixel(
                NSBitmapImageRep::alloc(), std::ptr::null_mut(), width, height, 8, 4, true, false, NSDeviceRGBColorSpace,
                NSBitmapFormat::AlphaNonpremultiplied, row, 32,
            )
        };
        let part = part.ok_or_else(|| anyhow::anyhow!("AppKit made no picture"))?;
        let pixels = part.bitmapData();
        anyhow::ensure!(!pixels.is_null(), "AppKit made no room for the pixels");
        // The room is `row` times `height` bytes, and that many there are.
        unsafe { std::ptr::copy_nonoverlapping(picture.rgba.as_ptr(), pixels, picture.rgba.len()) };
        // Its pixels against these points say for which displays it is.
        part.setSize(points);
        image.addRepresentation(&part);
    }
    image.setTemplate(item.shape_only);
    Ok(image)
}

/// See [`crate::tray::heights`].
#[cfg(target_os = "macos")]
pub(in crate::tray) fn heights() -> Vec<u32> {
    vec![18, 36]
}

/// See [`crate::tray::heights`]. The taskbar says its scale; without one, 100 %.
#[cfg(windows)]
#[expect(unsafe_code, reason = "plain calls; a window that is gone gives 0")]
pub(in crate::tray) fn heights() -> Vec<u32> {
    use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;
    let dpi = unsafe {
        let bar = FindWindowW(windows_sys::w!("Shell_TrayWnd"), std::ptr::null());
        if bar.is_null() { 0 } else { GetDpiForWindow(bar) }
    };
    vec![crate::tray::items::height_for(dpi)]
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
        TrayEntry::Check {
            id,
            text,
            enabled,
            checked,
        } => Box::new(CheckMenuItem::with_id(id.as_str(), label(text), *enabled, *checked, None)),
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
    // conformance: dropped-error — the failure gives the object back: it is no number, so the display is not known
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

#[cfg(all(test, target_os = "macos"))]
#[expect(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;
    use crate::tray::Drawn;

    /// Only the picture is made here. It is shown nowhere.
    #[test]
    fn an_item_has_a_picture_for_each_kind_of_display() {
        let drawn = |width: u32, height: u32| Drawn {
            width,
            height,
            rgba: vec![0; (width * height * 4) as usize].into(),
        };
        let mut item = Item {
            id: "cpu".into(),
            tooltip: "CPU".into(),
            pictures: vec![drawn(30, 18), drawn(60, 36)],
            shape_only: true,
        };
        let made = image(&item).unwrap();
        assert_eq!((made.size().width, made.size().height), (30.0, 18.0));
        let parts = made.representations();
        assert_eq!(
            parts.iter().map(|p| (p.pixelsWide(), p.pixelsHigh())).collect::<Vec<_>>(),
            [(30, 18), (60, 36)]
        );
        assert!(made.isTemplate());
        item.pictures[1].width = 61;
        assert!(image(&item).is_err());
    }
}
