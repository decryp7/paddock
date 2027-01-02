//! The icon in the menu bar or the taskbar, its menu and its popover. With it the program goes on when its last window closes; without one it
//! ends then.
//!
//! What the icon shows and what a click does are `paddock-window`'s decisions. [`Icon`] is the way to the system: [`Native`] in a program,
//! `Memory` in a test, so that no test shows an icon.
//!
//! On Linux nobody says where the icon is. So a click shows the main window there, and never the popover.

mod items;
mod native;
mod popover;

pub use items::{Drawn, Item, MAX_ITEMS, heights, set_items, shows};
pub use native::{Native, Pictures};
pub use paddock_window::popover::Rect;
pub use paddock_window::tray::{QUIT_ID, SHOW_ID, TrayEntry, TrayView, check, disabled, item, submenu};
#[cfg(feature = "test-support")]
pub use popover::like;
pub use popover::{Popover, close_popover};

use crate::last_window;
use crate::windows::{self, By};
use futures::StreamExt;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use gpui::{App, DisplayId, Global, QuitMode, Result, Task};
use paddock_window::tray::{Click, TrayAction, action_of, left_click, validate};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// An icon that is gone may come back this soon: at login the program is often there before the desktop's panel.
const COMES_BACK: Duration = Duration::from_secs(10);

/// The first look whether the system took the icons. Each later one waits twice as long, up to [`LOOKS_LAST`].
const LOOKS_FIRST: Duration = Duration::from_secs(2);
const LOOKS_LAST: Duration = Duration::from_secs(600);

/// What the person or the system did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A left click on the program's own icon.
    Click,
    /// A left click on the [`Item`] with this id.
    ClickOn(String),
    /// The menu entry with this id was chosen.
    Menu(String),
    /// The system doesn't show the icon any more.
    Gone,
    /// The system shows the icon again.
    Back,
}

impl Event {
    /// The item that was clicked, when it was one.
    fn item(&self) -> Option<&str> {
        match self {
            Self::ClickOn(id) => Some(id),
            _ => None,
        }
    }
}

/// Where an [`Icon`] says what happened. It may be called from any thread.
pub type Events = UnboundedSender<Event>;

/// The place of the icon.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    /// In logical pixels, as [`crate::screens`] counts them on this display.
    pub rect: Rect,
    /// The display it is on.
    pub display: DisplayId,
}

/// The icon in the system.
///
/// It is made, changed and dropped on the main thread only. `tray-icon` counts its handles without atomics, and the last one dropped on another
/// thread takes the icon out of the menu bar there, which ends a program on macOS (SIGTRAP; one of our programs crashed so twice). So nobody has to think of
/// it: [`start`] holds the icon in GPUI's `App`, which never leaves the main thread, [`Native::new`] asks for that `App`, and a handle can't be
/// sent to another thread. What another thread knows, it sends as an [`Event`].
pub trait Icon {
    /// Shows it, or changes what it shows: these items, or without any the program's own icon. `menu_on_click`: a left click opens the menu,
    /// where the system leaves that to the program.
    fn show(&self, view: &TrayView, items: &[Item], menu_on_click: bool) -> Result<()>;
    /// Where it is, or the item with this id; `None` when the system doesn't say.
    fn place(&self, item: Option<&str>) -> Option<Place>;
    /// Whether the system shows the item with this id, as far as is known.
    fn shows(&self, item: &str) -> bool;
    /// Forgets the icons that the system didn't take, so that the next [`Icon::show`] makes them again. Says whether there were any.
    fn forget_refused(&self) -> bool;
    /// Takes it away.
    fn remove(&self);
    /// Whether the person can see it, as far as is known. An icon that isn't there after all says so with [`Event::Gone`].
    fn is_shown(&self) -> bool;
}

type Step = Box<dyn Fn(&mut App)>;
type Act = Box<dyn Fn(&str, &mut App)>;
type Seen = Box<dyn Fn(bool, &mut App)>;

/// What the program does when somebody uses the icon.
pub struct Program {
    /// Shows the main window, also when it is closed.
    pub show: Step,
    /// Ends the program: the menu asked for it, or the last window closed and there is no icon.
    pub quit: Step,
    /// The program's own menu entries, by their id.
    pub act: Act,
    /// What a click on the icon shows. Without it a click opens the menu on macOS and the main window elsewhere.
    pub popover: Option<Popover>,
    /// Whether the person can see an icon, as far as is known: once soon after the start, and whenever it changes. An icon that is gone has
    /// a moment to come back before this says no.
    pub seen: Seen,
}

struct Tray {
    icon: Rc<dyn Icon>,
    program: Rc<Program>,
    popover: popover::State,
    /// What it shows.
    view: RefCell<TrayView>,
    items: RefCell<Vec<Item>>,
    /// What the program was told last.
    told: Cell<Option<bool>>,
    /// Looks whether the system took the icons.
    looks: RefCell<Option<Task<()>>>,
}

impl Global for Tray {}

/// Shows the icon that `make` gives, once per program, or these items from the first moment. When the system can't show it, the program is told
/// in the log only, and [`is_shown`] is false. From now on the program ends with its last window only when there is no icon, unless it says
/// otherwise ([`windows::on_last_close`]).
pub fn start(view: &TrayView, items: Vec<Item>, program: Program, cx: &mut App, make: impl FnOnce(Events, &App) -> Rc<dyn Icon>) {
    let (tell, told) = unbounded();
    let items = items::check(&items).map(|()| items).unwrap_or_else(|e| {
        log::error!("the program's own icon is shown instead of its items: {e:#}");
        Vec::new()
    });
    cx.set_global(Tray {
        icon: make(tell, cx),
        program: Rc::new(program),
        popover: popover::State::default(),
        view: RefCell::new(view.clone()),
        items: RefCell::new(items),
        told: Cell::default(),
        looks: RefCell::default(),
    });
    if let Err(e) = set(view, cx) {
        log::warn!("there is no tray icon: {e:#}");
    }
    look_soon(cx);
    cx.set_quit_mode(QuitMode::Explicit);
    last_window::watch(cx);
    cx.on_app_quit(|cx| {
        // Windows leaves the icon of a program that ended until the pointer touches it.
        cx.global::<Tray>().icon.remove();
        async {}
    })
    .detach();
    cx.spawn(async move |cx| listen(told, cx).await).detach();
}

async fn listen(mut told: UnboundedReceiver<Event>, cx: &mut gpui::AsyncApp) {
    while let Some(event) = told.next().await {
        cx.update(|cx| happened(&event, cx));
    }
}

/// Changes what the icon shows. A wrong menu is refused, and the icon stays as it was. What the system refuses is an error too; the next
/// change tries it again.
pub fn set(view: &TrayView, cx: &App) -> Result<()> {
    validate(&view.menu).map_err(|e| anyhow::anyhow!("{e}"))?;
    cx.global::<Tray>().view.replace(view.clone());
    now_shown(cx)
}

/// Looks from now on whether the system took the icons, and gives it those again that it didn't take. At login the taskbar is often late.
fn look_soon(cx: &App) {
    let looks = cx.spawn(async move |cx| {
        let (mut pause, mut waited) = (LOOKS_FIRST, Duration::ZERO);
        loop {
            // clock: matter — how often the system is asked
            cx.background_executor().timer(pause).await;
            waited += pause;
            pause = (pause * 2).min(LOOKS_LAST);
            cx.update(|cx| {
                give_again(cx);
                if is_shown(cx) || waited >= COMES_BACK {
                    now_known(cx);
                }
            });
        }
    });
    cx.global::<Tray>().looks.replace(Some(looks));
}

fn give_again(cx: &App) {
    let refused = cx.global::<Tray>().icon.forget_refused();
    if !refused && is_shown(cx) {
        return;
    }
    match now_shown(cx) {
        Ok(()) if refused => log::info!("the system didn't take a tray icon; it is made again"),
        Ok(()) => {}
        Err(e) => log::warn!("the system doesn't take a tray icon: {e:#}"),
    }
}

/// Tells the program whether its icon is seen, when that is news. Nothing else leads back to a program without a window and an icon.
fn now_known(cx: &mut App) {
    let shown = is_shown(cx);
    let tray = cx.global::<Tray>();
    let program = tray.program.clone();
    if tray.told.replace(Some(shown)) != Some(shown) {
        (program.seen)(shown, cx);
    }
    if !shown && cx.windows().is_empty() {
        (program.show)(cx);
    }
}

/// Gives the icon what it shows now.
fn now_shown(cx: &App) -> Result<()> {
    let tray = cx.global::<Tray>();
    let click = left_click(tray.program.popover.is_some(), std::env::consts::OS);
    tray.icon.show(&tray.view.borrow(), &tray.items.borrow(), click == Click::Menu)
}

/// The way back to a program without a window whose icon can't be seen: macOS calls it when the person clicks the program in the Dock.
pub fn reopen(cx: &mut App) {
    if let Some(program) = cx.try_global::<Tray>().map(|t| t.program.clone()) {
        windows::for_a_person(By::Dock, cx, |cx| (program.show)(cx));
    }
}

/// Whether the person can see the icon. The program can be without a window then.
pub fn is_shown(cx: &App) -> bool {
    cx.try_global::<Tray>().is_some_and(|t| t.icon.is_shown())
}

/// Whether the program has an icon, shown or not.
pub(crate) fn is_there(cx: &App) -> bool {
    cx.has_global::<Tray>()
}

/// What ends a program that has an icon.
pub(crate) fn quit_step(cx: &App) -> Option<impl FnOnce(&mut App) + use<>> {
    let program = cx.try_global::<Tray>()?.program.clone();
    Some(move |cx: &mut App| (program.quit)(cx))
}

/// The window of the popover, which is none of the program's windows.
pub(crate) fn popover_window(cx: &App) -> Option<gpui::AnyWindowHandle> {
    windows::get(popover::NAME, cx)
}

fn happened(event: &Event, cx: &mut App) {
    let program = cx.global::<Tray>().program.clone();
    match event {
        Event::Click | Event::ClickOn(_) => match left_click(program.popover.is_some(), std::env::consts::OS) {
            Click::Popover => popover::toggle(event.item(), cx),
            Click::Show => windows::for_a_person(By::Icon, cx, |cx| (program.show)(cx)),
            // The icon opens it.
            Click::Menu => {}
        },
        Event::Menu(id) => {
            windows::for_a_person(By::Menu, cx, |cx| match action_of(id) {
                TrayAction::Show => (program.show)(cx),
                TrayAction::ShowWindow(name) => {
                    if !windows::to_front(&name, cx) {
                        (program.show)(cx);
                    }
                }
                TrayAction::Quit => (program.quit)(cx),
                TrayAction::NewWindow | TrayAction::App(_) => (program.act)(id, cx),
            });
            // The system turns the tick of an entry by itself, whatever the program made of the click.
            if let Err(e) = now_shown(cx) {
                log::warn!("the tray's menu could not be renewed: {e:#}");
            }
        }
        Event::Gone => cx
            .spawn(async move |cx| {
                cx.background_executor().timer(COMES_BACK).await;
                cx.update(now_known);
            })
            .detach(),
        Event::Back => now_known(cx),
    }
}

fn now(cx: &App) -> Instant {
    cx.background_executor().now()
}

/// An icon in memory.
#[cfg(feature = "test-support")]
#[derive(Default)]
pub struct Memory {
    /// What it shows.
    pub view: RefCell<Option<TrayView>>,
    /// The drawn icons that it shows.
    pub items: RefCell<Vec<Item>>,
    /// Where it is.
    pub place: Cell<Option<Place>>,
    /// Where the items are, by their ids.
    pub places: RefCell<std::collections::HashMap<String, Place>>,
    /// The system has no place for icons.
    pub refused: Cell<bool>,
    /// The system drops these items without a word when they are made, by their ids.
    pub dropped: RefCell<Vec<String>>,
    lost: RefCell<Vec<String>>,
    events: RefCell<Option<Events>>,
}

#[cfg(feature = "test-support")]
#[expect(clippy::expect_used, reason = "a test ends at its first fault")]
impl Memory {
    /// Gives it to [`start`].
    pub fn give(self: &Rc<Self>) -> impl FnOnce(Events, &App) -> Rc<dyn Icon> + use<> {
        let icon = self.clone();
        move |events, _| {
            *icon.events.borrow_mut() = Some(events);
            icon
        }
    }

    /// The person clicks the icon, or the system says something.
    pub fn send(&self, event: Event) {
        let events = self.events.borrow();
        events
            .as_ref()
            .expect("the program has a tray")
            .unbounded_send(event)
            .expect("the program listens");
    }

    /// The person chooses the entry with this text, which must be there and not be greyed out.
    pub fn choose(&self, text: &str) {
        fn find(entries: &[TrayEntry], wanted: &str) -> Option<String> {
            entries.iter().find_map(|e| match e {
                TrayEntry::Item { id, text, enabled: true }
                | TrayEntry::Check {
                    id, text, enabled: true, ..
                } if text == wanted => Some(id.clone()),
                TrayEntry::Submenu { items, .. } => find(items, wanted),
                _ => None,
            })
        }
        let id = find(&self.view.borrow().as_ref().expect("the icon is shown").menu, text);
        self.send(Event::Menu(id.unwrap_or_else(|| panic!("the menu has no {text:?}"))));
    }
}

#[cfg(feature = "test-support")]
impl Icon for Memory {
    fn show(&self, view: &TrayView, items: &[Item], _: bool) -> Result<()> {
        anyhow::ensure!(!self.refused.get(), "this system shows no icons");
        *self.view.borrow_mut() = Some(view.clone());
        let mut lost = self.lost.borrow_mut();
        lost.retain(|id| items.iter().any(|i| i.id == *id));
        let there = |id: &String| self.items.borrow().iter().any(|i| i.id == *id);
        let new = items.iter().map(|i| &i.id).filter(|id| !there(id) && !lost.contains(id));
        let refused: Vec<_> = new.filter(|id| self.dropped.borrow().contains(id)).cloned().collect();
        lost.extend(refused);
        *self.items.borrow_mut() = items.iter().filter(|i| !lost.contains(&i.id)).cloned().collect();
        Ok(())
    }

    fn place(&self, item: Option<&str>) -> Option<Place> {
        match item {
            None => self.place.get(),
            Some(id) => self.places.borrow().get(id).copied(),
        }
    }

    fn shows(&self, item: &str) -> bool {
        self.items.borrow().iter().any(|i| i.id == item)
    }

    fn forget_refused(&self) -> bool {
        !self.lost.take().is_empty()
    }

    fn remove(&self) {
        *self.view.borrow_mut() = None;
    }

    fn is_shown(&self) -> bool {
        self.view.borrow().is_some()
    }
}
