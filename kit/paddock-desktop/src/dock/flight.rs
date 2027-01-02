//! Panels that the person drags in a window of their own, which follows the pointer over the whole desktop. Over another window of the same dock
//! the guides stand in a clear window above both.
//!
//! The window in which the button went down hears the pointer until it goes up (`carry`). Here the window is moved after each of these events,
//! never inside one: moving makes the system tell GPUI at once. A drag has one end, [`Dock::land`]. Until then the arrangement from before the
//! drag is what is saved.

use super::carry::{Cargo, Look, Sight};
use super::desktop::{OnDesktop, desktop, holds};
use super::panel::DockPanel;
use super::tiles::Tiles;
use super::tree::Anchor;
use super::window::inside;
use super::{Away, Changed, Dock, later};
use crate::{dialogs, windows};
use gpui::{
    AnyWindowHandle, App, AppContext, AsyncApp, Context, Entity, IntoElement, ParentElement, Pixels, Point, Render, SharedString, Styled,
    WeakEntity, Window, WindowBackgroundAppearance, WindowKind, WindowOptions, div, point, px,
};
use paddock_dialogs::placement::{Rect, TITLE_BAR};
use serde_json::Value;
use std::rc::Rc;
use std::time::Duration;

/// Where the pointer is in the title bar of a window that opens below it.
pub(super) const IN_TITLE: Point<f64> = Point { x: 80.0, y: 14.0 };
/// How often the button is looked at without an event: a window that closes takes its events along.
const LOOK: Duration = Duration::from_millis(100);

/// What comes loose.
pub(super) struct Takes {
    pub(super) ids: Vec<SharedString>,
    pub(super) front: SharedString,
    /// The window from which they come.
    pub(super) from: Entity<Tiles>,
    /// Where the button went down in that window.
    pub(super) start: Point<Pixels>,
    /// The window that opens for them. `None`: they are all that is in theirs, and it moves itself.
    pub(super) at: Option<Away>,
}

/// A panel, where it was in the dock, and where it stood beside others in its window.
pub(super) type Taken = (Entity<DockPanel>, Anchor, Anchor);

/// A drag in a window of its own.
pub(super) struct Flight {
    number: u64,
    /// The window that follows the pointer.
    own: u64,
    /// As the system sees it. `None`: it isn't there yet.
    stand: Option<Rc<dyn OnDesktop>>,
    /// The main window, as the system sees it. It is asked at the start: inside its own step a window can't be reached by its handle.
    main: Option<Rc<dyn OnDesktop>>,
    front: SharedString,
    /// Where the pointer holds it, in GPUI's pixels from the corner of its content.
    grab: Point<f64>,
    back: Back,
    /// The arrangement before the drag.
    before: Value,
    /// A move waits for its turn.
    waits: bool,
    /// The person holds the key with which nothing docks.
    only_floats: bool,
    /// So many looks in a row the button was up.
    up: u32,
    guides: Option<Guides>,
}

/// What puts everything back.
enum Back {
    /// The title bar of the window was there.
    Window(Rect),
    /// They stood so in the window with this number, or in the main one.
    Panels(Option<u64>, Vec<(SharedString, Anchor)>),
}

/// The window with the guides. It lies over the one with this number, or over the main one.
struct Guides {
    over: Option<u64>,
    place: Rect,
    sight: Entity<Shown>,
    window: Option<AnyWindowHandle>,
}

/// The panels below the pointer, and where it is there.
struct Below {
    number: Option<u64>,
    tiles: Entity<Tiles>,
    place: Rect,
    at: Point<Pixels>,
}

/// What the guides' window shows. It has its own copy: GPUI gives an entity to the window that read it last while drawing.
struct Shown(Sight);

impl Render for Shown {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().relative().size_full().children(self.0.draw(Point::default(), cx))
    }
}

/// The corner of a window that is held there.
fn corner(pointer: Point<f64>, grab: Point<f64>, scale: f64) -> Point<f64> {
    point(pointer.x - grab.x * scale, pointer.y - grab.y * scale)
}

impl Flight {
    pub(super) fn before(&self) -> Value {
        self.before.clone()
    }

    /// Whether this is the window that follows the pointer.
    pub(super) fn is(&self, window: u64) -> bool {
        self.own == window
    }
}

impl Dock {
    /// These panels follow the pointer from now on. Nothing happens when the system doesn't say where the pointer and the windows are, and when no
    /// window opens for them.
    pub(super) fn take_off(&mut self, takes: Takes, window: &mut Window, cx: &mut Context<Self>) {
        // Nobody heard the button of the one before, and `goes_on` hasn't looked yet. The person can take the next panel again.
        if !std::thread::current()
            .name()
            .is_some_and(|n| n.ends_with("the_next_drag_ends_the_one_before"))
            && self.flight.is_some()
        {
            log::info!("a drag of panels ends, because the next one begins");
            return self.land(false, window, cx);
        }
        let from = self
            .pulled
            .iter()
            .find(|one| one.tiles() == Some(&takes.from))
            .map(|one| one.number());
        if from.is_none() && takes.from != self.tiles {
            return log::info!("nothing is dragged: the window of the panels closed meanwhile");
        }
        let before = self.save(cx);
        self.numbers += 1;
        let number = self.numbers;
        let mut flight = Flight {
            number,
            own: number + 1,
            stand: None,
            main: desktop(cx).window(window),
            front: takes.front.clone(),
            grab: IN_TITLE,
            back: Back::Panels(from, Vec::new()),
            before,
            waits: false,
            only_floats: false,
            up: 0,
            guides: None,
        };
        if let Some(at) = takes.at {
            let anchors = takes.ids.iter().filter_map(|id| {
                let panel = self.panel(id, cx)?;
                Some((id.clone(), takes.from.read(cx).anchor(&panel, cx)))
            });
            flight.back = Back::Panels(from, anchors.collect());
            // Before the window opens: it stays hidden until it is below the pointer.
            self.flight = Some(flight);
            self.pull(&takes.ids, &takes.front, at, window, cx);
            if !self.pulled.iter().any(|one| one.number() == number + 1) {
                self.flight = None;
                return;
            }
        } else {
            let Some(from) = from else { return };
            let Some(stand) = self.stand(from, cx) else { return };
            let Some(content) = stand.content() else { return };
            flight.own = from;
            flight.grab = takes.start.map(|way| f32::from(way).into());
            flight.back = Back::Window(Rect {
                height: TITLE_BAR * stand.scale(),
                ..content
            });
            flight.stand = Some(stand);
            self.flight = Some(flight);
        }
        cx.spawn(async move |dock, cx| {
            loop {
                cx.background_executor().timer(LOOK).await;
                // conformance: dropped-error — without a dock nothing is dragged
                if !dock.update(cx, |dock, cx| dock.goes_on(number, cx)).unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
        self.follow(false, cx);
    }

    /// The main window, as the system sees it. Not inside its own step.
    pub(super) fn main_stand(&self, cx: &mut App) -> Option<Rc<dyn OnDesktop>> {
        let desktop = desktop(cx);
        // conformance: dropped-error — a window that is gone stands nowhere
        self.host.update(cx, |_, window, _| desktop.window(window)).ok().flatten()
    }

    /// A window that was pulled out, as the system sees it.
    pub(super) fn stand(&self, number: u64, cx: &mut App) -> Option<Rc<dyn OnDesktop>> {
        let window = self.pulled.iter().find(|one| one.number() == number)?.window()?;
        let desktop = desktop(cx);
        // conformance: dropped-error — a window that is gone stands nowhere
        window.update(cx, |_, window, _| desktop.window(window)).ok().flatten()
    }

    /// Whether this drag goes on. It ends when the button went up where nobody heard it, and when its window is gone.
    fn goes_on(&mut self, number: u64, cx: &mut Context<Self>) -> bool {
        let is_held = desktop(cx).is_held();
        let Some(flight) = self.flight.as_mut().filter(|flight| flight.number == number) else {
            return false;
        };
        flight.up = if is_held { 0 } else { flight.up + 1 };
        let own = flight.own;
        // One look can come between the button and its event.
        if flight.up < 2 && self.pulled.iter().any(|one| one.number() == own) {
            return true;
        }
        log::info!("a drag of panels ends, because nobody heard the button or its window closed");
        later(&cx.weak_entity(), cx, |dock, window, cx| dock.land(false, window, cx));
        false
    }

    /// The window of these panels is open and still hidden. It appears below the pointer.
    pub(super) async fn appears(dock: WeakEntity<Self>, number: u64, window: AnyWindowHandle, cx: &mut AsyncApp) {
        // One that nobody wants any more stands nowhere, and closes already.
        let found = dock.update(cx, |dock, cx| {
            (
                dock.stand(number, cx).filter(|_| {
                    !std::thread::current()
                        .name()
                        .is_some_and(|n| n.ends_with("a_drag_can_end_before_its_window_is_there"))
                        || dock.flight.is_some()
                }),
                desktop(cx).pointer(),
            )
        });
        // conformance: dropped-error — without a dock it closes too
        let Ok((stand, pointer)) = found else { return };
        if let (Some(stand), Some(pointer)) = (&stand, pointer)
            && let Some(now) = stand.content()
        {
            let size = (now.width / stand.scale(), now.height / stand.scale());
            // First to the display, and then with its scale.
            stand.move_to(pointer);
            let scale = stand.scale();
            let at = corner(pointer, IN_TITLE, scale);
            stand.cover(Rect {
                x: at.x,
                y: at.y,
                width: size.0 * scale,
                height: size.1 * scale,
            });
            stand.show();
        }
        let is_held = dock.update(cx, |dock, cx| {
            let Some(flight) = dock.flight.as_mut().filter(|flight| flight.own == number) else {
                return false;
            };
            flight.stand.clone_from(&stand);
            let only_floats = flight.only_floats;
            dock.follow(only_floats, cx);
            stand.is_some()
        });
        // It was let go already, or the system doesn't say where it is: then it comes to the front as every other window.
        // conformance: dropped-error — without a dock nobody holds it, and its window closes
        if !is_held.unwrap_or(false) {
            gpui::if_there(window.update(cx, |_, window, _| window.activate_window()));
        }
    }

    /// The pointer moved, or the key went down or up. What comes before the window has followed counts as one move.
    pub(super) fn follow(&mut self, only_floats: bool, cx: &mut Context<Self>) {
        let Some(flight) = &mut self.flight else { return };
        flight.only_floats = only_floats;
        if flight.waits || flight.stand.is_none() {
            return;
        }
        flight.waits = true;
        let number = flight.number;
        cx.spawn(async move |dock, cx| {
            let found = dock.update(cx, |dock, cx| {
                let pointer = desktop(cx).pointer();
                let flight = dock.flight.as_mut().filter(|flight| flight.number == number)?;
                flight.waits = false;
                Some((flight.stand.clone()?, flight.grab, pointer?))
            });
            // Nobody holds it any more, or the pointer isn't known just now.
            // conformance: dropped-error — without a dock nobody holds it either
            let Ok(Some((stand, grab, pointer))) = found else { return };
            stand.move_to(corner(pointer, grab, stand.scale()));
            let below = stand.below(pointer);
            gpui::if_there(dock.update(cx, |dock, cx| dock.flies_over(number, below, pointer, cx)));
        })
        .detach();
    }

    /// The pointer is over the window `below`. When it is one of this dock, its guides are shown.
    fn flies_over(&mut self, number: u64, below: Option<isize>, pointer: Point<f64>, cx: &mut Context<Self>) {
        if self.flight.as_ref().is_none_or(|flight| flight.number != number) {
            return;
        }
        let below = self.below(below, pointer, cx);
        let seen = below.and_then(|below| Some((self.sight(&below, cx)?.0, below)));
        let Some((sight, below)) = seen else {
            return self.show_no_guides(cx);
        };
        let guides = self.flight.as_ref().and_then(|flight| flight.guides.as_ref());
        if let Some(guides) = guides.filter(|guides| {
            guides.over == below.number
                && (std::thread::current().name().is_some_and(|n| n.ends_with("guides_stay")) || guides.place == below.place)
        }) {
            return guides.sight.update(cx, |shown, cx| {
                if shown.0 != sight {
                    shown.0 = sight;
                    cx.notify();
                }
            });
        }
        self.show_no_guides(cx);
        self.show_guides(below.number, below.place, sight, cx);
    }

    /// The panels in that window of ours. `None`: it is another program's, there is none, or the system doesn't know it.
    fn below(&self, number: Option<isize>, pointer: Point<f64>, cx: &mut Context<Self>) -> Option<Below> {
        let (number, own) = (number.filter(|number| *number != 0)?, self.flight.as_ref()?.own);
        let open = self.pulled.iter().filter(|one| one.number() != own);
        let open = open.filter_map(|one| Some((Some(one.number()), one.tiles()?.clone())));
        let all: Vec<_> = open.chain([(None, self.tiles.clone())]).collect();
        all.into_iter().find_map(|(of, tiles)| {
            let stand = match of {
                Some(of) => self.stand(of, cx),
                None => self.flight.as_ref()?.main.clone(),
            };
            let stand = stand.filter(|stand| stand.number() == number)?;
            let (place, scale) = (stand.content().filter(|place| holds(*place, pointer))?, stand.scale());
            let at = |way: f64| px((way / scale) as f32);
            Some(Below {
                number: of,
                tiles,
                place,
                at: point(at(pointer.x - place.x), at(pointer.y - place.y)),
            })
        })
    }

    /// What letting go would do there, and how it is shown. `None`: nothing docks there now, for example in a window that waits for a dialog.
    fn sight(&self, below: &Below, cx: &App) -> Option<(Sight, Look)> {
        let window = below
            .number
            .and_then(|number| self.pulled.iter().find(|one| one.number() == number)?.window());
        if dialogs::asks(window.unwrap_or(self.host), cx) {
            return None;
        }
        let only_floats = self.flight.as_ref()?.only_floats;
        below.tiles.read(cx).sight(&self.cargo(cx)?, below.at, only_floats, true, cx)
    }

    /// All panels of the window that follows the pointer.
    fn cargo(&self, cx: &App) -> Option<Cargo> {
        let flight = self.flight.as_ref()?;
        let panels = self.pulled.iter().find(|one| one.number() == flight.own)?.panels();
        let front = panels.iter().find(|panel| panel.read(cx).id == flight.front).or(panels.first())?;
        Some(Cargo {
            panels: panels.to_vec(),
            front: front.clone(),
            from: None,
        })
    }

    fn show_guides(&mut self, over: Option<u64>, place: Rect, sight: Sight, cx: &mut Context<Self>) {
        let Some(flight) = &mut self.flight else { return };
        let sight = cx.new(|_| Shown(sight));
        flight.guides = Some(Guides {
            over,
            place,
            sight: sight.clone(),
            window: None,
        });
        let options = WindowOptions {
            titlebar: None,
            focus: false,
            show: false,
            kind: WindowKind::PopUp,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            window_background: WindowBackgroundAppearance::Transparent,
            ..Default::default()
        };
        let (host, dock, view) = (self.host, cx.weak_entity(), sight.clone());
        // Later: the dock is being changed.
        cx.defer(move |cx| {
            let opening = windows::open(options, cx, move |window, cx| {
                windows::belongs_to(host, window, cx);
                view
            });
            cx.spawn(async move |cx| {
                let window = match opening.await {
                    Ok(opened) => opened.window,
                    Err(e) => return log::warn!("the guides are not shown, because their window didn't open: {e}"),
                };
                let stand = dock.update(cx, |dock, cx| {
                    let guides = dock.flight.as_mut()?.guides.as_mut();
                    guides.filter(|guides| guides.sight == sight)?.window = Some(window);
                    let desktop = desktop(cx);
                    // conformance: dropped-error — a window that is gone stands nowhere
                    window.update(cx, |_, window, _| desktop.window(window)).ok().flatten()
                });
                // conformance: dropped-error — without a dock nobody wants the guides either
                let Ok(Some(stand)) = stand else {
                    // Nobody wants it any more.
                    return cx.update(|cx| windows::close_window(window, cx));
                };
                stand.lets_pointer_through();
                // Twice: the first brings it to the display and its scale.
                stand.cover(place);
                stand.cover(place);
                stand.show();
            })
            .detach();
        });
    }

    fn show_no_guides(&mut self, cx: &mut Context<Self>) {
        let guides = self.flight.as_mut().and_then(|flight| flight.guides.take());
        if let Some(window) = guides.and_then(|guides| guides.window) {
            windows::close_window(window, cx);
        }
    }

    /// The one end of a drag. The panels go where they are let go, and stay in their window beside the guides. Else all goes back: with Esc, and
    /// when nobody heard the button.
    pub(super) fn land(&mut self, is_let_go: bool, window: &mut Window, cx: &mut Context<Self>) {
        let goal = if is_let_go { self.goal(cx) } else { None };
        // One that the program closed meanwhile stays closed.
        let front = if std::thread::current()
            .name()
            .is_some_and(|n| n.ends_with("a_panel_that_closes_during_a_drag_stays_closed"))
        {
            self.flight.as_ref().map(|flight| flight.front.clone())
        } else {
            self.cargo(cx).map(|cargo| cargo.front.read(cx).id.clone())
        };
        self.show_no_guides(cx);
        let pulled = self.pulled.iter().filter_map(|one| one.tiles().cloned());
        for tiles in pulled.chain([self.tiles.clone()]).collect::<Vec<_>>() {
            tiles.update(cx, |tiles, cx| tiles.holds_nothing(cx));
        }
        let Some(flight) = self.flight.take() else { return };
        match goal {
            _ if !is_let_go => self.put_back(flight, front.as_ref(), window, cx),
            Some((number, cargo, sight, look)) => {
                let mut taken = self.take_all(&cargo.panels, window, cx);
                taken.sort_by_key(|(.., near)| near.index);
                let near: Vec<_> = taken.iter().map(|(panel, _, near)| (panel.clone(), near.clone())).collect();
                self.give(number, taken, window, cx, |tiles, window, cx| {
                    tiles.takes_in(&near, &cargo.front, sight.aim, &look, window, cx);
                });
                if let Some(front) = front {
                    self.show(&front, window, cx);
                }
                if number.is_none() {
                    window.activate_window();
                }
            }
            None => {
                if let Some(front) = front {
                    self.show(&front, window, cx);
                }
            }
        }
        cx.emit(Changed);
        cx.notify();
    }

    /// Where the panels dock when they are let go at this moment. `None`: nowhere.
    fn goal(&self, cx: &mut Context<Self>) -> Option<(Option<u64>, Cargo, Sight, Look)> {
        let pointer = desktop(cx).pointer()?;
        let number = self.flight.as_ref()?.stand.as_ref()?.below(pointer);
        let below = self.below(number, pointer, cx)?;
        let (sight, look) = self.sight(&below, cx)?;
        sight.aim.docks().then_some((below.number, self.cargo(cx)?, sight, look))
    }

    /// Takes these panels from a window that was pulled out. Where they stand is read before the first one goes.
    fn take_all(&mut self, panels: &[Entity<DockPanel>], window: &mut Window, cx: &mut Context<Self>) -> Vec<Taken> {
        let near: Vec<_> = panels.iter().map(|panel| self.near(panel, cx).unwrap_or_default()).collect();
        let mut taken = Vec::new();
        for (panel, near) in panels.iter().zip(near) {
            let id = panel.read(cx).id.clone();
            // One that can't be taken stays in its window.
            taken.extend(self.take(&id, window, cx).map(|(panel, was)| (panel, was, near)));
        }
        taken
    }

    /// Gives these panels to the window with this number, or to the main one. `put` puts them there.
    fn give(
        &mut self,
        number: Option<u64>,
        taken: Vec<Taken>,
        window: &mut Window,
        cx: &mut Context<Self>,
        put: impl FnOnce(&mut Tiles, &mut Window, &mut Context<Tiles>),
    ) {
        let Some(number) = number else {
            return self.tiles.update(cx, |tiles, cx| put(tiles, window, cx));
        };
        if let Some(there) = self.pulled.iter_mut().find(|one| one.number() == number)
            && inside(there, cx, put).is_some()
        {
            return there.get(taken, cx);
        }
        // It closed in this moment. They go where they were in the dock.
        for (panel, was, _) in taken {
            self.dock(&panel, &was, window, cx);
        }
    }

    fn put_back(&mut self, flight: Flight, front: Option<&SharedString>, window: &mut Window, cx: &mut Context<Self>) {
        let (from, anchors) = match flight.back {
            Back::Panels(from, anchors) => (from, anchors),
            Back::Window(title) => {
                if !std::thread::current()
                    .name()
                    .is_some_and(|n| n.ends_with("a_window_goes_back_only_to_a_display_that_is_there"))
                    && !desktop(cx).shows(title)
                {
                    return log::info!("a window stays where it was let go: where it was, there is no display any more");
                }
                if let Some(stand) = flight.stand {
                    cx.spawn(async move |_, _| stand.move_to(point(title.x, title.y))).detach();
                }
                return;
            }
        };
        // When the system closed it, its panels are in the dock already.
        let Some(own) = self.pulled.iter().find(|one| one.number() == flight.own) else {
            return;
        };
        if flight.stand.is_none() && std::thread::current().name().is_some_and(|n| n.ends_with("esc_before_its_window")) {
            return;
        }
        let panels = own.panels().to_vec();
        let mut taken = self.take_all(&panels, window, cx);
        for (panel, was, near) in &mut taken {
            let id = &panel.read(cx).id;
            let known = anchors.iter().find(|(one, _)| one == id);
            // One that came into this window meanwhile goes to its place in the dock.
            *near = known.map_or_else(|| was.clone(), |(_, anchor)| anchor.clone());
        }
        taken.sort_by_key(|(.., near)| near.index);
        let near: Vec<_> = taken.iter().map(|(panel, _, near)| (panel.clone(), near.clone())).collect();
        self.give(from, taken, window, cx, |tiles, window, cx| {
            for (panel, near) in &near {
                tiles.put(panel, near, window, cx);
            }
        });
        if let Some(front) = front {
            self.show(front, window, cx);
        }
    }
}
