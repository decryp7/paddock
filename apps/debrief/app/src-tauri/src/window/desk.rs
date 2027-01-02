//! The window's thread's half of [`crate::desk`]: it does the orders, and says how the windows stand.

use super::{menus, Main, SIZES};
use crate::app::App as Debrief;
use crate::desk::{Desk, Ended, Gone, Look, Mirror, Opening, Order};
use crate::window_manager;
use crate::windows::{Windows, MAIN};
use futures::channel::mpsc::{unbounded, UnboundedReceiver};
use futures::{FutureExt, StreamExt};
use gpui::{AnyWindowHandle, App, AppContext, Entity, EntityId, Global, SharedString, WeakEntity};
use paddock_desktop::layout::{self, Name};
use paddock_desktop::windows::{self, Showing};
use std::collections::BTreeMap;

/// The orders that wait for the window's thread, and what it writes into.
pub struct Ordered {
    mirror: Mirror,
    orders: UnboundedReceiver<Order>,
}

/// A main window, drawn or hidden.
struct Kept {
    /// Under this name the window and its panels are remembered.
    place: Name,
    drawn: Option<WeakEntity<Main>>,
    /// It is being hidden: when the drawn window goes, the work stays.
    hides: bool,
}

struct Screens {
    app: Debrief,
    mirror: Mirror,
    windows: BTreeMap<String, Kept>,
    /// The one that the person used last.
    front: String,
}

impl Global for Screens {}

/// The desk for every thread, and the orders for [`start`].
pub fn new() -> (Desk, Ordered) {
    let (tell, orders) = unbounded();
    let (desk, mirror) = Desk::new(move |order| tell.unbounded_send(order).map_err(|_| Ended));
    (desk, Ordered { mirror, orders })
}

/// Does what was ordered up to now in this same step, and the rest as it comes. The answer is the first window that opens: the kit holds its
/// question after a fault open until that one is there.
pub fn start(app: Debrief, ordered: Ordered, cx: &mut App) -> Option<Showing> {
    let Ordered { mirror, mut orders } = ordered;
    cx.set_global(Screens {
        app,
        mirror,
        windows: BTreeMap::new(),
        front: MAIN.to_string(),
    });
    let mut first = None;
    while let Some(Some(order)) = orders.next().now_or_never() {
        let showing = does(order, cx);
        first = first.or(showing);
    }
    let task = cx.spawn(async move |cx| {
        while let Some(order) = orders.next().await {
            cx.update(|cx| does(order, cx));
        }
    });
    super::listens(task, cx);
    first
}

fn does(order: Order, cx: &mut App) -> Option<Showing> {
    match order {
        Order::Open { window, opening } => {
            let kept = Kept {
                place: free_place(cx.global::<Screens>().windows.values().map(|kept| &kept.place)),
                drawn: None,
                hides: false,
            };
            cx.global_mut::<Screens>().windows.insert(window.clone(), kept);
            if opening == Opening::Shown {
                return draw(&window, true, cx);
            }
        }
        Order::Reveal { window } => return draw(&window, false, cx),
        Order::Hide { window } => {
            if let Some(kept) = cx.global_mut::<Screens>().windows.get_mut(&window) {
                kept.hides = true;
                let place = kept.place.clone();
                windows::close(place.as_str(), cx);
            }
        }
        Order::Close { window } => match drawn(&window, cx) {
            Some(handle) => windows::ask_to_close(handle, cx),
            None => ends(&window, Gone::Closed, cx),
        },
        Order::SetTitle { window, title } => {
            let main = cx.global::<Screens>().windows.get(&window).and_then(|kept| kept.drawn.clone());
            if let (Some(main), Some(handle)) = (main, drawn(&window, cx)) {
                let set = handle.update(cx, |_, window, cx| {
                    main.update(cx, |main, cx| main.set_title(title.into(), window, cx))
                });
                // A window that closes just now needs no title; the next one reads it from its work.
                gpui::if_there(set.flatten());
                cx.defer(menus::refresh);
            }
        }
    }
    None
}

/// The lowest free one: what is remembered under a place belongs to that place on the screen, not to the work in it.
fn free_place<'a>(taken: impl Iterator<Item = &'a Name>) -> Name {
    let taken: Vec<&str> = taken.map(Name::as_str).collect();
    let name = |n: usize| if n == 1 { MAIN.to_string() } else { format!("{MAIN}-{n}") };
    let free = (1..).map(name).find(|name| !taken.contains(&name.as_str()));
    #[expect(clippy::expect_used, reason = "a short word with a number is a name, and a test makes one")]
    free.and_then(|name| Name::new(name).ok()).expect("there is always a next number")
}

fn drawn(window: &str, cx: &App) -> Option<AnyWindowHandle> {
    windows::get(cx.global::<Screens>().windows.get(window)?.place.as_str(), cx)
}

/// Draws the window, or brings the one that is there to the front. `new`: nobody has seen its work yet.
fn draw(window: &str, new: bool, cx: &mut App) -> Option<Showing> {
    let screens = cx.global_mut::<Screens>();
    let kept = screens.windows.get_mut(window)?;
    kept.hides = false;
    let (app, label, place) = (screens.app.clone(), window.to_string(), kept.place.clone());
    let showing = layout::show_window(place.clone(), SIZES, cx, move |window, cx| {
        let title = title_of(&label, cx);
        window.set_window_title(&title);
        let main = cx.new(|cx| Main::new(app, label.clone(), place, window, cx));
        if let Some(kept) = cx.global_mut::<Screens>().windows.get_mut(&label) {
            kept.drawn = Some(main.downgrade());
        }
        main
    });
    let (label, opens) = (window.to_string(), showing.clone());
    cx.spawn(async move |cx| {
        let opened = opens.await;
        cx.update(|cx| match opened {
            Ok(_) => stands(&label, Look::shown(), cx),
            // The kit has said so in the log and to whoever started the program.
            Err(_) if new => ends(&label, Gone::NotMade, cx),
            // What was hidden stays hidden, with its work.
            Err(_) => stands(&label, Look::default(), cx),
        });
    })
    .detach();
    Some(showing)
}

/// This opening of the window with this label, while it is drawn.
pub(super) fn opening(label: &str, cx: &App) -> Option<windows::Opening> {
    windows::opening_of(drawn(label, cx)?, cx)
}

/// The app behind the windows.
pub(super) fn app(cx: &App) -> &Debrief {
    &cx.global::<Screens>().app
}

/// The window that the person used last, drawn or hidden.
pub(super) fn front(cx: &App) -> &str {
    &cx.global::<Screens>().front
}

/// The drawn window with this label.
pub(super) fn main(label: &str, cx: &App) -> Option<Entity<Main>> {
    cx.global::<Screens>().windows.get(label)?.drawn.as_ref()?.upgrade()
}

/// Shows the window with this label, as [`Order::Reveal`] does.
pub(super) fn show(label: &str, cx: &mut App) -> Option<Showing> {
    draw(label, false, cx)
}

/// What the window's title says.
pub(super) fn title_of(label: &str, cx: &App) -> SharedString {
    let work = cx.global::<Screens>().app.state::<Windows>().get(label);
    window_manager::clean_title(&work.map(|work| work.title()).unwrap_or_default()).into()
}

/// A drawn window stands like this now.
pub(super) fn stands(label: &str, look: Look, cx: &mut App) {
    let screens = cx.global_mut::<Screens>();
    if look.focused {
        screens.front = label.to_string();
        window_manager::focused(&screens.app, label);
    }
    window_manager::seen(&screens.app, &screens.mirror, label, look);
    // A window says this while it is being changed, and the menus read the windows.
    cx.defer(menus::refresh);
}

/// The drawn window `main` has gone, whoever closed it. Its work stays when it was hidden, and when it was the last one that is drawn: then
/// the program ends and opens it again at the next start, or it goes on with its icon.
pub(super) fn has_gone(label: &str, main: EntityId, cx: &mut App) {
    let Some(screens) = cx.try_global::<Screens>() else { return };
    let is_it = |kept: &Kept| kept.drawn.as_ref().is_some_and(|drawn| drawn.entity_id() == main);
    let Some(kept) = screens.windows.get(label).filter(|kept| is_it(kept)) else {
        return;
    };
    let is_last = !screens.windows.iter().any(|(other, kept)| other != label && kept.drawn.is_some());
    if kept.hides || is_last {
        if let Some(kept) = cx.global_mut::<Screens>().windows.get_mut(label) {
            kept.drawn = None;
        }
        stands(label, Look::default(), cx);
    } else {
        ends(label, Gone::Closed, cx);
    }
}

/// The window is no more, and its work neither.
fn ends(label: &str, why: Gone, cx: &mut App) {
    let screens = cx.global_mut::<Screens>();
    screens.windows.remove(label);
    if screens.front == label {
        let drawn = screens.windows.iter().find(|(_, kept)| kept.drawn.is_some());
        let next = drawn.or_else(|| screens.windows.iter().next());
        screens.front = next.map_or(MAIN, |(label, _)| label).to_string();
    }
    window_manager::gone(&screens.app, &screens.mirror, label, why);
    cx.defer(menus::refresh);
}
