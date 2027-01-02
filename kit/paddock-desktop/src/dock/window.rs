//! The windows with panels that the person pulled out of the dock: one panel, or several groups of them.

use super::desktop::desktop;
use super::flight::Taken;
use super::panel::{DockPanel, Live};
use super::rule::{self, SavedWindow};
use super::tiles::Tiles;
use super::tree::Anchor;
use super::{Away, Changed, Dock, Place, desk, has_keyboard, in_host, later};
use crate::frame::{Frame, window_options};
use crate::{screens, windows};
use gpui::button::IconButton;
use gpui::component::IconName;
use gpui::component::dock::{BasePanel, DockAreaState};
use gpui::prelude::FluentBuilder;
use gpui::text::t;
use gpui::{
    AnyWindowHandle, App, AppContext, AsyncApp, Context, Entity, IntoElement, ParentElement, Render, SharedString, Subscription, Task,
    WeakEntity, Window,
};
use gpui::{WindowBounds, WindowOptions, px, size};
use paddock_dialogs::placement::{Monitor, Rect, TITLE_BAR};
use paddock_panels::place::{MIN_SIZE, place};
use paddock_window::bounds::SavedBounds;
use std::collections::BTreeMap;

/// A window with panels of the dock.
pub(super) struct Pulled {
    /// Another one never has the same.
    number: u64,
    at: Away,
    /// Where its panels were in the dock, by their ids.
    was: BTreeMap<String, Anchor>,
    /// Listed here too, because the dock must not ask the other window for them while it draws: GPUI gives an entity to the window that read it
    /// last while drawing, and the events of the tabs would come to the wrong one.
    panels: Vec<Entity<DockPanel>>,
    /// The system has done what makes it go along with the main window.
    goes_along: bool,
    /// The system refused the last change of that. It is asked again when the dock changes, and the log hears of the first time only.
    is_refused: bool,
    inside: Inside,
}

enum Inside {
    /// The window isn't there yet. This is how it will look.
    Opens(Box<DockAreaState>),
    Open {
        tiles: Entity<Tiles>,
        window: AnyWindowHandle,
        _changes: Subscription,
    },
}

impl Pulled {
    pub(super) fn panels(&self) -> &[Entity<DockPanel>] {
        &self.panels
    }

    pub(super) fn number(&self) -> u64 {
        self.number
    }

    /// `None`: it isn't open yet.
    pub(super) fn tiles(&self) -> Option<&Entity<Tiles>> {
        self.open().map(|(tiles, _)| tiles)
    }

    /// These panels stand in it now.
    pub(super) fn get(&mut self, taken: Vec<Taken>, cx: &App) {
        for (panel, was, _) in taken {
            self.was.insert(panel.read(cx).id.to_string(), was);
            self.panels.push(panel);
        }
    }

    fn has(&self, id: &str, cx: &App) -> bool {
        self.panels.iter().any(|panel| panel.read(cx).id == id)
    }

    pub(super) fn window(&self) -> Option<AnyWindowHandle> {
        self.open().map(|(_, window)| window)
    }

    fn open(&self) -> Option<(&Entity<Tiles>, AnyWindowHandle)> {
        match &self.inside {
            Inside::Opens(_) => None,
            Inside::Open { tiles, window, .. } => Some((tiles, *window)),
        }
    }

    pub(super) fn was(&self, id: &str) -> Option<&Anchor> {
        self.was.get(id)
    }

    /// One that opens just now sees that nobody wants it any more.
    pub(super) fn close(self, cx: &mut App) {
        if let Some(window) = self.window() {
            windows::close_window(window, cx);
        }
    }

    /// Its layout without the panels that went while it opened.
    fn layout(&self, cx: &App) -> DockAreaState {
        match &self.inside {
            Inside::Opens(layout) => {
                let (ids, mut layout) = (self.panels.iter().map(|p| p.read(cx).id.to_string()).collect(), (**layout).clone());
                rule::only(&mut layout, &ids);
                layout
            }
            Inside::Open { tiles, .. } => tiles.read(cx).arranged(cx).into_state(),
        }
    }

    pub(super) fn save(&self, cx: &App) -> SavedWindow {
        SavedWindow {
            at: self.at.clone(),
            dock: self.layout(cx),
            was: self.was.clone(),
        }
    }
}

/// Which of these panels are documents.
fn documents(panels: &[Entity<DockPanel>], cx: &App) -> Vec<bool> {
    panels.iter().map(|panel| panel.read(cx).kind.is_document).collect()
}

/// Does this with the panels of a window, in that window. `None`: it can't be reached. Then nothing is done, and its panels stay with it until
/// the system has closed it, which puts them back into the dock.
pub(super) fn inside<T>(pulled: &Pulled, cx: &mut App, act: impl FnOnce(&mut Tiles, &mut Window, &mut Context<Tiles>) -> T) -> Option<T> {
    let (tiles, window) = pulled.open()?;
    let tiles = tiles.clone();
    window
        .update(cx, |_, window, cx| tiles.update(cx, |tiles, cx| act(tiles, window, cx)))
        .inspect_err(|e| {
            log::warn!(
                "window {} of the dock can't be reached, and its panels stay as they are: {e:#}",
                pulled.number
            )
        })
        // conformance: dropped-error — the log says it, and who calls goes on without this window
        .ok()
}

/// The place of a window that isn't maximised, to open it there again.
fn bounds_of(window: &Window) -> Option<SavedBounds> {
    let at = screens::rect(window.window_bounds().get_bounds());
    SavedBounds {
        x: at.x,
        y: at.y,
        width: at.width,
        height: at.height,
        scale: 1.0,
        maximized: false,
        fullscreen: false,
    }
    .sanitized()
}

/// Where the window opens: where it was, or beside the main one. Paddock's `place` adds the system's title bar to a height; ours is inside.
fn place_out(bounds: Option<SavedBounds>, host: Rect, monitors: &[Monitor]) -> WindowBounds {
    let remembered = bounds.map(|b| SavedBounds {
        height: b.height - TITLE_BAR,
        ..b
    });
    let at = place(None, remembered, Some(host), monitors).placement;
    screens::window_bounds(Rect {
        x: at.x,
        y: at.y,
        width: at.width,
        height: at.height + TITLE_BAR,
    })
}

impl Dock {
    pub(super) fn pulled(&self, id: &str, cx: &App) -> Option<&Pulled> {
        self.pulled.iter().find(|one| one.has(id, cx))
    }

    /// The place of an open panel outside the dock.
    pub(super) fn away(&self, id: &str, cx: &App) -> Option<Away> {
        let hidden = self.hidden(id, cx).map(|_| Away::Hidden);
        hidden.or_else(|| Some(self.pulled(id, cx)?.at.clone()))
    }

    /// Where a panel stands in the window that was pulled out.
    pub(super) fn near(&self, panel: &Entity<DockPanel>, cx: &App) -> Option<Anchor> {
        let (tiles, _) = self.pulled(&panel.read(cx).id, cx)?.open()?;
        Some(tiles.read(cx).anchor(panel, cx))
    }

    /// The windows that hold only tools.
    pub(super) fn tool_windows(&self, cx: &App) -> Vec<AnyWindowHandle> {
        let tools = self.pulled.iter().filter(|one| desk::goes_along(&documents(&one.panels, cx)));
        tools.filter_map(Pulled::window).collect()
    }

    /// Gives these panels one window together, as the tabs of a group with `front` before the others. Nothing happens when there are as many
    /// windows as may be.
    pub(super) fn pull(&mut self, ids: &[SharedString], front: &str, at: Away, window: &mut Window, cx: &mut Context<Self>) {
        // One that goes takes its window along when it was alone there.
        let frees = self
            .pulled
            .iter()
            .any(|one| one.panels.iter().all(|p| ids.contains(&p.read(cx).id)));
        if self.is_full() && !frees {
            return;
        }
        let panels: Vec<_> = ids.iter().filter_map(|id| self.panel(id, cx)).collect();
        // Where all of them were, before the first one goes.
        let was = panels.iter().map(|p| (p.read(cx).id.to_string(), self.anchor(p, cx))).collect();
        let panels: Vec<_> = ids.iter().filter_map(|id| Some(self.take(id, window, cx)?.0)).collect();
        let front = panels.iter().position(|p| p.read(cx).id == front).unwrap_or(0);
        let layout = rule::tabs(panels.iter().map(|p| p.read(cx).dump(cx)).collect(), front);
        self.open_window(panels, layout, at, was, window, cx);
        cx.emit(Changed);
        cx.notify();
    }

    /// Opens a window for these panels. When there are as many as may be, they go into the dock.
    pub(super) fn open_window(
        &mut self,
        panels: Vec<Entity<DockPanel>>,
        layout: DockAreaState,
        at: Away,
        was: BTreeMap<String, Anchor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_full() {
            for panel in panels {
                let was = was.get(panel.read(cx).id.as_ref()).cloned().unwrap_or_default();
                self.dock(&panel, &was, window, cx);
            }
            return;
        }
        if panels.is_empty() {
            return;
        }
        self.numbers += 1;
        let number = self.numbers;
        let flies = self.flight.as_ref().is_some_and(|flight| flight.is(number));
        open(number, &at, desk::goes_along(&documents(&panels, cx)), flies, window, cx);
        self.pulled.push(Pulled {
            number,
            at,
            was,
            panels,
            goes_along: false,
            is_refused: false,
            inside: Inside::Opens(Box::new(layout)),
        });
    }

    /// A panel that closed in such a window opens beside those with which it stood there, else in one of its own.
    pub(super) fn pull_back(
        &mut self,
        panel: Entity<DockPanel>,
        at: Away,
        was: Anchor,
        near: Option<&Anchor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = panel.read(cx).id.to_string();
        let others: Vec<_> = near.iter().flat_map(|near| near.tabs.iter().chain(&near.beside)).collect();
        let is_near = |one: &&mut Pulled| one.window().is_some() && others.iter().any(|other| one.has(other, cx));
        if let (Some(near), Some(there)) = (near, self.pulled.iter_mut().find(is_near))
            && inside(there, cx, |tiles, window, cx| tiles.put(&panel, near, window, cx)).is_some()
        {
            there.was.insert(id, was);
            there.panels.push(panel);
            return;
        }
        let layout = rule::tabs(vec![panel.read(cx).dump(cx)], 0);
        self.open_window(vec![panel], layout, at, [(id, was)].into(), window, cx);
    }

    /// Takes a panel out of its window, which closes with its last one.
    pub(super) fn take_pulled(&mut self, panel: Entity<DockPanel>, cx: &mut Context<Self>) -> Option<(Entity<DockPanel>, Anchor)> {
        let id = panel.read(cx).id.clone();
        let at = self.pulled.iter().position(|one| one.has(&id, cx))?;
        let there = &mut self.pulled[at];
        if there.window().is_some() {
            inside(there, cx, |tiles, window, cx| tiles.remove(&panel, window, cx))?;
        }
        there.panels.retain(|one| *one != panel);
        let was = there.was.remove(id.as_ref()).unwrap_or_default();
        if self.pulled[at].panels.is_empty() {
            self.pulled.remove(at).close(cx);
        }
        Some((panel, was))
    }

    /// Puts these panels back into the dock, each where it was.
    pub(super) fn dock_all(&mut self, ids: &[SharedString], front: &str, window: &mut Window, cx: &mut Context<Self>) {
        let front = self.panel(front, cx);
        let taken = ids.iter().filter_map(|id| self.take(id, window, cx)).collect();
        self.dock_these(taken, front.as_ref(), window, cx);
    }

    fn dock_these(
        &mut self,
        mut panels: Vec<(Entity<DockPanel>, Anchor)>,
        front: Option<&Entity<DockPanel>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        panels.sort_by_key(|(_, was)| was.index);
        for (panel, was) in &panels {
            self.dock(panel, was, window, cx);
        }
        if let Some(front) = front {
            self.select(front, window, cx);
        }
        cx.emit(Changed);
        cx.notify();
    }

    /// Brings the window with this panel to the front, and the panel before its tabs.
    pub(super) fn show_pulled(&self, panel: &Entity<DockPanel>, cx: &mut Context<Self>) {
        if let Some(there) = self.pulled(&panel.read(cx).id, cx) {
            let _ = inside(there, cx, |tiles, window, cx| {
                window.activate_window();
                tiles.select(panel, window, cx);
            });
        }
    }

    /// The windows in which one of these panels has the keyboard.
    pub(super) fn with_keyboard(&self, panels: &[Entity<DockPanel>], cx: &mut Context<Self>) -> Vec<u64> {
        let has = |one: &&Pulled, cx: &mut Context<Self>| {
            inside(one, cx, |_, window, cx| panels.iter().any(|panel| has_keyboard(panel, window, cx))) == Some(true)
        };
        let mut found = Vec::new();
        for one in self.pulled.iter().filter(|one| one.window().is_some()) {
            if has(&one, cx) {
                found.push(one.number);
            }
        }
        found
    }

    /// In each of these windows that is still there, the panel used before gets the keyboard.
    pub(super) fn keyboard_back_in(&self, windows: &[u64], cx: &mut Context<Self>) {
        for one in self.pulled.iter().filter(|one| windows.contains(&one.number)) {
            let _ = inside(one, cx, |tiles, window, cx| {
                if let Some(before) = tiles.last_used(cx) {
                    tiles.select(&before, window, cx);
                }
            });
        }
    }

    /// The window is there and gets its panels. `None`: nobody wants it any more.
    fn fill_window(&mut self, number: u64, window: &mut Window, cx: &mut Context<Self>) -> Option<Entity<Tiles>> {
        let there = self.pulled.iter_mut().find(|one| one.number == number)?;
        let layout = there.layout(cx);
        let panels = there.panels.clone();
        let tiles = Tiles::build(false, window, cx);
        let loads = |cx: &mut Context<Self>| tiles.update(cx, |tiles, cx| tiles.load(layout, window, cx));
        if let Err(e) = Live::while_open(panels.clone(), Default::default(), cx, loads) {
            log::error!("the panels of a window stand as tabs, because their layout can't be built: {e:#}");
            tiles.update(cx, |tiles, cx| tiles.arrange(&[(Default::default(), 0.0, panels)], window, cx));
        }
        there.inside = Inside::Open {
            _changes: Self::hears_tiles(&tiles, cx),
            tiles: tiles.clone(),
            window: window.window_handle(),
        };
        Some(tiles)
    }

    /// Whether the system has to hear that this window goes along with the main one now, or no longer.
    fn news(&self, number: u64, cx: &App) -> Option<bool> {
        let one = self.pulled.iter().find(|one| one.number == number)?;
        desk::changes(one.goes_along, &documents(&one.panels, cx))
    }

    /// Tells the system, when there is something new.
    fn tell_system(dock: &WeakEntity<Self>, number: u64, cx: &mut AsyncApp) {
        let found = dock.update(cx, |dock, cx| {
            let goes = dock.news(number, cx)?;
            let (stand, main) = (dock.stand(number, cx)?, dock.main_stand(cx)?);
            Some((stand, goes, main.number()))
        });
        // conformance: dropped-error — without a dock its windows close
        let Ok(Some((stand, goes, main))) = found else { return };
        let done = stand.goes_along_with(goes.then_some(main));
        gpui::if_there(dock.update(cx, |dock, _| {
            let Some(one) = dock.pulled.iter_mut().find(|one| one.number == number) else {
                return;
            };
            let was_refused = std::mem::replace(&mut one.is_refused, done.is_err());
            match done {
                Err(_)
                    if std::thread::current()
                        .name()
                        .is_some_and(|n| n.ends_with("a_window_that_the_system_did_not_change_is_told_again")) =>
                {
                    one.goes_along = goes
                }
                Ok(()) => one.goes_along = goes,
                Err(_) if was_refused => {}
                Err(e) => log::warn!("the system didn't change whether a window of panels goes along with the main one: {e}"),
            }
        }));
    }

    /// Notes where the window is.
    fn moved(&mut self, number: u64, at: Away, cx: &mut Context<Self>) {
        if let Some(one) = self.pulled.iter_mut().find(|one| one.number == number && one.at != at) {
            one.at = at;
            cx.emit(Changed);
        }
    }

    /// Closes all panels of this window, or puts them back into the dock. The window itself can be gone already.
    fn empty(&mut self, number: u64, to: Place, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.pulled.iter().position(|one| one.number == number) else {
            return;
        };
        let panels = self.pulled[at].panels.clone();
        if to == Place::Closed {
            let ids: Vec<_> = panels.iter().map(|panel| panel.read(cx).id.clone()).collect();
            return self.close(&ids, window, cx);
        }
        let there = self.pulled.remove(at);
        let fronts = there.open().map(|(tiles, _)| tiles.read(cx).fronts(cx)).unwrap_or_default();
        // The one of them that the person used last.
        let front = fronts.into_iter().max_by_key(|panel| panel.read(cx).used);
        let was = |panel: &Entity<DockPanel>| there.was(&panel.read(cx).id).cloned().unwrap_or_default();
        let all = panels.iter().map(|panel| (panel.clone(), was(panel))).collect();
        there.close(cx);
        self.dock_these(all, front.as_ref().or(panels.first()), window, cx);
    }
}

/// Opens the window with this number at `at`. The dock fills it when it is there, and docks its panels when the system closes it.
/// One that `flies` is hidden until it is below the pointer, and doesn't take the keyboard.
fn open(number: u64, at: &Away, with_main: bool, flies: bool, window: &Window, cx: &mut Context<Dock>) {
    let (bounds, display) = match at {
        Away::PoppedOut { bounds, display } => (*bounds, display.as_deref()),
        Away::Hidden | Away::Unknown => (None, None),
    };
    // A place on a display that is gone means nothing.
    let same = display.and_then(|d| match screens::saved(d, cx) {
        Some(screens::Saved::Same(screen)) => Some(screen),
        _ => None,
    });
    let bounds = bounds.filter(|_| same.is_some());
    let screen = same.or_else(|| screens::of_window(window, cx));
    let monitors: Vec<_> = screen.iter().map(|s| s.monitor).collect();
    let options = WindowOptions {
        window_bounds: Some(place_out(bounds, screens::rect(window.bounds()), &monitors)),
        display_id: screen.map(|s| s.id),
        window_min_size: Some(size(px(MIN_SIZE.0 as f32), px((MIN_SIZE.1 + TITLE_BAR) as f32))),
        ..window_options()
    };
    let options = if with_main { desk::options(options) } else { options };
    let is_hidden = !options.show;
    let options = WindowOptions {
        focus: options.focus && !flies,
        show: options.show && !flies,
        ..options
    };
    let (dock, host) = (cx.entity().downgrade(), window.window_handle());
    // Later: the dock is being changed, and the new window asks it.
    cx.defer(move |cx| {
        let home = dock.clone();
        let opening = windows::open(options, cx, move |window, cx| {
            let handle = window.window_handle();
            windows::belongs_to(host, window, cx);
            // conformance: dropped-error — without its dock nobody wants the window, and it closes
            let tiles = dock.update(cx, |dock, cx| dock.fill_window(number, window, cx)).unwrap_or(None);
            match &tiles {
                Some(tiles) => tiles.update(cx, |tiles, cx| {
                    if let Some(front) = tiles.fronts(cx).first() {
                        tiles.select(front, window, cx);
                    }
                }),
                None => windows::close_window(handle, cx),
            }
            cx.new(|cx| PopOut::new(dock, number, tiles, window, cx))
        });
        cx.spawn(async move |cx| match opening.await {
            Ok(opened) => {
                Dock::tell_system(&home, number, cx);
                if flies {
                    Dock::appears(home, number, opened.window, cx).await;
                } else if is_hidden {
                    // This shows it.
                    gpui::if_there(opened.window.update(cx, |_, window, _| window.activate_window()));
                }
            }
            Err(e) => {
                log::error!("panels got no window of their own and go back into the dock: {e}");
                cx.update(|cx| in_host(&home, cx, |dock, window, cx| dock.empty(number, Place::Docked, window, cx)));
            }
        })
        .detach();
    });
}

struct PopOut {
    dock: WeakEntity<Dock>,
    number: u64,
    /// `None`: it closes again, for nobody wants it.
    tiles: Option<Entity<Tiles>>,
    /// The one that the system shows.
    title: SharedString,
    _moved: Subscription,
    _changed: Option<Subscription>,
}

impl PopOut {
    fn new(dock: WeakEntity<Dock>, number: u64, tiles: Option<Entity<Tiles>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Its button closes the panels too, and that closes the window. The dock speaks for all its panels when the program ends.
        let home = dock.clone();
        windows::ask_before_close(window, windows::Whose::PopOut, cx, move |_, _, cx| {
            home.upgrade()?;
            empty(&home, number, Place::Closed, cx);
            Some(Task::ready(false))
        });
        // The system can take the window without a question. The panels go back into the dock then.
        cx.on_release(move |this, cx| empty(&this.dock, number, Place::Docked, cx)).detach();
        let mut this = Self {
            _moved: cx.observe_window_bounds(window, |this, window, cx| this.note(window, cx)),
            _changed: dock.upgrade().map(|dock| {
                cx.subscribe_in(&dock, window, |this, dock, _: &Changed, window, cx| {
                    this.name(window, cx);
                    let number = this.number;
                    if dock.read(cx).news(number, cx).is_some() {
                        let dock = this.dock.clone();
                        cx.spawn(async move |_, cx| Dock::tell_system(&dock, number, cx)).detach();
                    }
                })
            }),
            title: SharedString::default(),
            dock,
            number,
            tiles,
        };
        this.note(window, cx);
        this.name(window, cx);
        this
    }

    /// Notes where the window is.
    fn note(&self, window: &Window, cx: &mut Context<Self>) {
        let at = Away::PoppedOut {
            bounds: bounds_of(window),
            display: screens::uuid(window, cx),
        };
        // Without a dock nothing remembers it.
        gpui::if_there(self.dock.update(cx, |dock, cx| dock.moved(self.number, at, cx)));
    }

    /// The window is named by what is seen in it.
    fn name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let fronts = self.tiles.as_ref().map(|tiles| tiles.read(cx).fronts(cx)).unwrap_or_default();
        let names: Vec<_> = fronts.iter().map(|panel| panel.read(cx).name(cx)).collect();
        let title = SharedString::from(names.join(", "));
        // The last panel can have left just now.
        if self.title != title && !names.is_empty() {
            window.set_window_title(&title);
            self.title = title;
            cx.notify();
        }
    }
}

/// Docks or closes the panels of a window, from that window. Nothing happens when they have left it.
fn empty(dock: &WeakEntity<Dock>, number: u64, to: Place, cx: &mut App) {
    later(dock, cx, move |dock, window, cx| dock.empty(number, to, window, cx));
}

impl Render for PopOut {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The system moves one that fills the display, and makes it smaller first.
        let is_held = !window.is_maximized() && !window.is_fullscreen() && desktop(cx).window(window).is_some();
        let held = self.tiles.clone().filter(|_| is_held);
        let (dock, number) = (self.dock.clone(), self.number);
        let back = IconButton::new("dock-window", IconName::PanelLeft, t("dock-dock-all"));
        Frame::new(self.title.clone())
            .title_end(back.on_click(move |_, _, cx| empty(&dock, number, Place::Docked, cx)))
            .when_some(held, |frame, tiles| {
                frame.title_press(move |event, window, cx| tiles.update(cx, |tiles, cx| tiles.press_title(event, window, cx)))
            })
            .children(self.tiles.clone())
    }
}
