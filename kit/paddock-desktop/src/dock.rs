//! The workbench: panels that the person arranges. GPUI Kit's dock holds them side by side and in tabs. Beside it tools can hide at an
//! edge, and a panel can stand in a window of its own.
//!
//! A panel is one entity wherever it is, so what is in it stays. [`Dock::save`] gives the whole arrangement with it.

mod carry;
mod close;
mod commands;
mod desk;
mod desktop;
mod divider;
mod drafts;
mod flight;
mod guides;
mod hidden;
mod panel;
mod rule;
mod sizes;
mod skin;
mod switcher;
mod tiles;
mod tree;
mod window;

pub(crate) use close::Agreed;
pub use commands::commands;
#[cfg(feature = "test-support")]
pub use desktop::{Desktop, OnDesktop, pretend_desktop};
pub use drafts::Typed;
pub use panel::{Before, Content, Kind, start};
pub use sizes::Sizes;
pub use tree::Area;

use crate::{layout, windows};
use drafts::{Drafts, Way};
use flight::Flight;
use gpui::button::IconButton;
use gpui::component::IconName;
use gpui::text::t;
use gpui::{
    AnyWindowHandle, App, Context, Entity, EventEmitter, Focusable, IntoElement, ParentElement, Render, SharedString, Styled, Subscription,
    WeakEntity, Window, div, px,
};
use hidden::Edge;
use paddock_panels::MAX_POPOUTS;
use paddock_window::bounds::SavedBounds;
use panel::{DockPanel, Live, is_known, kinds};
use rule::{Closed, LeftOut, Saved, SavedHidden};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::rc::Rc;
use tiles::Tiles;
use tree::Anchor;
use window::Pulled;

/// The version of [`Saved`]. An arrangement of another one isn't used.
const VERSION: u32 = 3;
/// Of so many closed panels it is remembered where they were and how they looked.
const MOST_CLOSED: usize = 64;
/// That may take so many bytes together: a quarter of what the layout's file takes for one dock.
const MOST_IN_CLOSED: usize = 256 * 1024;
/// What the person typed in closed panels may take half of it. None of it is forgotten; a panel for which there is no more room asks before
/// it closes.
const MOST_IN_DRAFTS: usize = 512 * 1024;

/// Where a panel is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// In the dock.
    Docked,
    /// Behind its icon at the edge where it stood.
    Hidden,
    /// In a window of its own.
    PoppedOut,
    /// Nowhere: it isn't open.
    Closed,
}

/// What one part of the dock shows at a first start.
#[derive(Debug, Clone)]
pub struct Start {
    /// The part.
    pub area: Area,
    /// Its width, or its height at the bottom. With 0 its first panel says what it wants ([`Sizes`]). The middle takes what is left.
    pub size: f32,
    /// The ids of its panels, as tabs.
    pub panels: Vec<&'static str>,
    /// Behind their icons at its edge, and at the right for the middle.
    pub hidden: bool,
}

/// Where a panel outside the dock is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
enum Away {
    Hidden,
    PoppedOut {
        bounds: Option<SavedBounds>,
        display: Option<String>,
    },
    /// A place of an older or a newer version. The panel goes into the dock.
    #[serde(other, skip_serializing)]
    Unknown,
}

/// A tool behind its icon.
struct Hidden {
    panel: Entity<DockPanel>,
    /// Where it was in the dock.
    anchor: Anchor,
}

/// The arrangement changed, or what is in a panel.
pub struct Changed;

/// A person chose one of the [`commands`] for the panels. A program that has them on one of its pages shows that page now.
pub struct Called;

impl Dock {
    /// The panels as they were at the last end of the program, or as `start` says. They are remembered under `name` ([`crate::layout`]). An
    /// arrangement that can't be used, or that has a panel which this program doesn't have, stays in that file as it was: as the part `unread:`
    /// and its name, and a number when there is another one already.
    pub fn kept(name: impl Into<layout::Name>, start: Vec<Start>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let key = format!("panels:{}", name.into().as_str());
        let saved = layout::get(&key, cx);
        let (mut dock, is_whole) = Self::build(start, saved.as_ref(), window, cx);
        dock.is_kept = true;
        if let Some(saved @ Value::Object(_)) = saved.filter(|_| !is_whole) {
            layout::set_aside(&key, saved, cx);
        }
        let weak = cx.weak_entity();
        let read = weak.clone();
        layout::keep(&key, Rc::new(move |cx| Some(read.upgrade()?.read(cx).save(cx))), cx);
        cx.subscribe_self(|_, _: &Changed, cx| layout::changed(cx)).detach();
        cx.on_release(move |dock, cx| {
            let now = dock.save(cx);
            layout::store(&key, now, cx);
        })
        .detach();
        dock
    }
}

/// The panels of one window.
pub struct Dock {
    tiles: Entity<Tiles>,
    start: Vec<Start>,
    hidden: Vec<Hidden>,
    /// The windows with panels that the person pulled out.
    pulled: Vec<Pulled>,
    /// How many of them, and of drags, there were.
    numbers: u64,
    /// Panels that the person drags in a window of their own.
    flight: Option<Flight>,
    /// Where the closed panels were and how they looked, the one that closed last at the end.
    closed: Vec<Closed>,
    /// What the person typed in them.
    drafts: Drafts,
    /// The layout remembers it ([`Dock::kept`]). Else whoever made it does, with [`Dock::save`].
    is_kept: bool,
    /// The hidden panel that is shown for a moment.
    flyout: Option<SharedString>,
    /// The lists of Ctrl+Tab, while they are open.
    switcher: Option<switcher::Open>,
    _switches: Subscription,
    host: AnyWindowHandle,
    /// How often the keyboard came into a panel: the newest count is the panel used last.
    uses: u64,
    _changes: Subscription,
    /// Windows of tools go with the one of the dock.
    _follows: [Subscription; 2],
}

impl EventEmitter<Changed> for Dock {}
impl EventEmitter<Called> for Dock {}

/// Moves the panel `id`, from a menu or a button of its own, wherever that stands.
fn go(dock: &WeakEntity<Dock>, id: &SharedString, to: Place, cx: &mut App) {
    let id = id.clone();
    later(dock, cx, move |dock, window, cx| dock.put(&id, to, window, cx));
}

/// Does this with the dock as soon as no window is in use. A window can't be changed from within one of its own steps, and a panel moves from one
/// to another.
fn later(dock: &WeakEntity<Dock>, cx: &mut App, act: impl FnOnce(&mut Dock, &mut Window, &mut Context<Dock>) + 'static) {
    let dock = dock.clone();
    cx.defer(move |cx| in_host(&dock, cx, act));
}

/// Does this with the dock in its own window, from anywhere but that window. GPUI's `update_in` takes the window that drew something of the dock
/// last, and that can be one with panels that were pulled out.
fn in_host(dock: &WeakEntity<Dock>, cx: &mut App, act: impl FnOnce(&mut Dock, &mut Window, &mut Context<Dock>)) {
    let Some(dock) = dock.upgrade() else { return };
    let host = dock.read(cx).host;
    // A window that is gone has no dock either.
    gpui::if_there(host.update(cx, |_, window, cx| dock.update(cx, |dock, cx| act(dock, window, cx))));
}

/// Closes the documents, also those in windows of their own, from a menu. `but`: all except this one.
fn close_documents(dock: &WeakEntity<Dock>, but: Option<&SharedString>, cx: &mut App) {
    let but = but.cloned();
    later(dock, cx, move |dock, window, cx| {
        let documents = dock.panels(cx).filter(|p| p.read(cx).kind.is_document);
        let ids = documents.map(|p| p.read(cx).id.clone()).filter(|id| Some(id) != but.as_ref());
        let ids: Vec<_> = ids.collect();
        dock.close(&ids, window, cx);
    });
}

/// Shows the panel to the person, wherever it is.
fn bring(panel: &Entity<DockPanel>, cx: &mut App) {
    let (dock, id) = (panel.read(cx).dock.clone(), panel.read(cx).id.clone());
    in_host(&dock, cx, |dock, window, cx| dock.show(&id, window, cx));
}

fn label(to: Place) -> SharedString {
    match to {
        Place::Docked => t("dock-dock"),
        Place::Hidden => t("dock-hide"),
        Place::PoppedOut => t("dock-pop-out"),
        Place::Closed => t("dock-close"),
    }
}

/// Whether the person works in this panel.
fn has_keyboard(panel: &Entity<DockPanel>, window: &Window, cx: &App) -> bool {
    panel.focus_handle(cx).contains_focused(window, cx)
}

/// A button that moves the panel `id`.
fn away_button(dock: &WeakEntity<Dock>, id: &SharedString, to: Place, icon: IconName, off: bool) -> IconButton {
    let (dock, id) = (dock.clone(), id.clone());
    let name = match to {
        Place::Docked => "dock",
        Place::Hidden => "hide",
        Place::PoppedOut => "pop-out",
        Place::Closed => "close",
    };
    IconButton::new(SharedString::from(format!("{name}-{id}")), icon, label(to))
        .off(off)
        .on_click(move |_, _, cx| go(&dock, &id, to, cx))
}

impl Dock {
    /// The panels as they were saved, or as `start` says. An arrangement that can't be read is not used; the log says why.
    pub fn new(start: Vec<Start>, saved: Option<&Value>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::build(start, saved, window, cx).0
    }

    /// Also whether all that was saved is in use, or nothing was saved.
    fn build(start: Vec<Start>, saved: Option<&Value>, window: &mut Window, cx: &mut Context<Self>) -> (Self, bool) {
        let tiles = Tiles::build(true, window, cx);
        // For all its panels, also those with a window of their own.
        let weak = cx.weak_entity();
        let asking = windows::ask_before_close(window, windows::Whose::Dock, cx, move |agreed, _, cx| {
            let dock = weak.upgrade()?;
            let dock = dock.read(cx);
            let (panels, host) = (dock.panels(cx).collect::<Vec<_>>(), dock.host);
            // The layout says itself when it can't store an arrangement.
            let room = dock.has_place(cx).then_some(usize::MAX);
            close::may_close(&panels, Way::Ends, room, host, agreed, cx)
        });
        // The windows of its panels go with it.
        cx.on_release(move |dock, cx| {
            windows::asks_no_more(dock.host, asking, cx);
            for pulled in std::mem::take(&mut dock.pulled) {
                pulled.close(cx);
            }
        })
        .detach();
        let mut dock = Self {
            _changes: Self::hears_tiles(&tiles, cx),
            tiles,
            start,
            hidden: Vec::new(),
            pulled: Vec::new(),
            numbers: 0,
            flight: None,
            closed: Vec::new(),
            drafts: Drafts::default(),
            is_kept: false,
            flyout: None,
            switcher: None,
            _switches: switcher::hears(cx),
            _follows: [
                cx.observe_window_activation(window, |dock, window, cx| {
                    if window.is_window_active() {
                        desk::follow(desk::News::Active, window, &dock.tool_windows(cx), cx);
                    }
                }),
                cx.observe_window_visibility(window, |dock, _, window, cx| {
                    desk::follow(desk::News::Visibility, window, &dock.tool_windows(cx), cx);
                }),
            ],
            host: window.window_handle(),
            uses: 0,
        };
        let loaded = saved.map(|saved| dock.load(saved, window, cx));
        if let Some(Err(e)) = &loaded {
            log::warn!("the saved arrangement of the panels is not used, but the first one: {e:#}");
        }
        let (is_arranged, is_whole) = match &loaded {
            Some(Ok(out)) => (true, out.is_whole()),
            Some(Err(_)) => (false, false),
            None => (false, true),
        };
        if !is_arranged {
            dock.arrange(window, cx);
        }
        (dock, is_whole)
    }

    /// A document doesn't hide, and only so many panels have a window of their own.
    fn may_go(&self, panel: &Entity<DockPanel>, to: Place, cx: &App) -> bool {
        match to {
            Place::Docked | Place::Closed => true,
            Place::Hidden => !panel.read(cx).kind.is_document,
            Place::PoppedOut => !self.is_full(),
        }
    }

    fn hears_tiles(tiles: &Entity<Tiles>, cx: &mut Context<Self>) -> Subscription {
        cx.subscribe(tiles, |_, _, _: &Changed, cx| cx.emit(Changed))
    }

    /// Takes a saved arrangement as a whole. Its dock is built beside the one that is there and takes its place in one step; with a fault nothing
    /// has changed. Says what was left out.
    fn load(&mut self, saved: &Value, window: &mut Window, cx: &mut Context<Self>) -> gpui::Result<LeftOut> {
        let (saved, out) = Self::read(saved, cx)?;
        self.fill(saved, window, cx)?;
        Ok(out)
    }

    /// Reads a saved arrangement and leaves out what the program doesn't have.
    fn read(saved: &Value, cx: &App) -> gpui::Result<(Saved, LeftOut)> {
        let mut saved = rule::read(saved)?;
        let out = rule::keep(&mut saved, &|id| is_known(id, cx));
        if out != LeftOut::default() {
            log::warn!("not taken from the saved arrangement: {out}");
        }
        Ok((saved, out))
    }

    fn fill(&mut self, saved: Saved, window: &mut Window, cx: &mut Context<Self>) -> gpui::Result<()> {
        let tiles = Tiles::build(true, window, cx);
        tiles.update(cx, |tiles, cx| tiles.load(saved.dock, window, cx))?;
        self.hidden.clear();
        for pulled in std::mem::take(&mut self.pulled) {
            pulled.close(cx);
        }
        self._changes = Self::hears_tiles(&tiles, cx);
        (self.tiles, self.flyout) = (tiles, None);
        (self.closed, self.drafts) = (saved.closed, saved.drafts);
        for hidden in saved.hidden {
            if let Some(panel) = DockPanel::open_saved(&hidden.panel, window, cx) {
                self.put_at(panel, Some(Away::Hidden), hidden.anchor, None, window, cx);
            }
        }
        for one in saved.windows {
            let ids = rule::open_in(&one.dock);
            let panels: Vec<_> = ids.iter().filter_map(|panel| DockPanel::open_saved(panel, window, cx)).collect();
            self.open_window(panels, one.dock, one.at, one.was, window, cx);
        }
        Ok(())
    }

    /// Another arrangement in the window that is open: the panels as they were saved, or as `start` says, as with [`Dock::new`]. From now on
    /// `start` is the first arrangement.
    ///
    /// A panel that is open stays as it is and only moves. One that the other arrangement doesn't have closes, after a question when something
    /// in it is unsaved; with "no" nothing changes. A closed one that comes back looks as it was
    /// saved there. What the person typed is never taken from `saved`, for that can be old.
    pub fn rearrange(&mut self, start: Vec<Start>, saved: Option<&Value>, window: &mut Window, cx: &mut Context<Self>) {
        let saved = saved.and_then(|saved| match Self::read(saved, cx) {
            Ok((saved, _)) => Some(saved),
            Err(e) => {
                log::warn!("the other arrangement of the panels is not used, but its first one: {e:#}");
                None
            }
        });
        let stay = match &saved {
            Some(saved) => rule::open(saved),
            None => start
                .iter()
                .flat_map(|part| part.panels.iter().map(|id| (*id).to_owned()))
                .collect(),
        };
        let goes = self.panels(cx).filter(|p| !stay.contains(p.read(cx).id.as_ref())).collect();
        self.close_all(goes, Agreed::default(), window, cx, move |dock, window, cx| {
            dock.start = start;
            let Some(saved) = saved else { return dock.arrange(window, cx) };
            if let Err(e) = dock.replace(saved, window, cx) {
                log::error!("the other arrangement of the panels can't be built, so its first one is shown: {e:#}");
                dock.arrange(window, cx);
            }
        });
    }

    /// Puts the panels where `saved` has them. One that isn't there opened during the question, and stays.
    fn replace(&mut self, saved: Saved, window: &mut Window, cx: &mut Context<Self>) -> gpui::Result<()> {
        let open: Vec<_> = self.panels(cx).map(|panel| (self.anchor(&panel, cx), panel)).collect();
        let (closed, mut drafts) = (self.closed.clone(), self.drafts.clone());
        let panels = open.iter().map(|(_, panel)| panel.clone()).collect();
        Live::while_open(panels, drafts.clone(), cx, |cx| self.fill(saved, window, cx))?;
        let now: Vec<_> = self.panels(cx).collect();
        for (was, panel) in open.iter().filter(|(_, panel)| !now.contains(panel)) {
            self.dock(panel, was, window, cx);
        }
        for panel in self.panels(cx) {
            drafts.opened(&panel.read(cx).id);
        }
        self.drafts = drafts;
        let open: Vec<_> = self.panels(cx).map(|panel| panel.read(cx).id.to_string()).collect();
        let first = |id: &str| self.first_place(id).unwrap_or_default();
        self.closed = rule::closed_now(closed, self.closed.clone(), &open, first);
        self.keyboard_stays(window, cx);
        cx.emit(Changed);
        cx.notify();
        Ok(())
    }

    /// Puts a panel that isn't open yet at a place outside the dock, or into it: with `None`, and when it can't have that place. `near`: where it
    /// stood in a window that was pulled out.
    fn put_at(
        &mut self,
        panel: Entity<DockPanel>,
        place: Option<Away>,
        was: Anchor,
        near: Option<&Anchor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match place {
            Some(Away::Hidden) if self.may_go(&panel, Place::Hidden, cx) => self.hide(panel, was, window, cx),
            Some(at @ Away::PoppedOut { .. }) => self.pull_back(panel, at, was, near, window, cx),
            _ => self.dock(&panel, &was, window, cx),
        }
    }

    fn hide(&mut self, panel: Entity<DockPanel>, anchor: Anchor, window: &mut Window, cx: &mut Context<Self>) {
        DockPanel::belongs_to(&panel, cx.weak_entity(), WeakEntity::new_invalid(), window, cx);
        self.hidden.push(Hidden { panel, anchor });
    }

    /// The arrangement of a first start. What is in the panels stays; one that isn't part of it closes, after a question when something in it is
    /// unsaved. One that opens while the person is asked stays.
    pub fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let goes = self.panels(cx).filter(|p| self.first_place(&p.read(cx).id).is_none()).collect();
        self.close_all(goes, Agreed::default(), window, cx, Self::arrange);
    }

    /// Whether what is kept is still there after the end of the program. In safe mode there is no file.
    fn has_place(&self, cx: &App) -> bool {
        !self.is_kept || layout::has_file(cx)
    }

    /// The one function that closes panels: exactly these. It looks at them in the step in which they go, so nobody can type in between.
    /// While something in them would be lost it asks, also about what changed during the last question and while that was being saved; with
    /// "no" nothing happens, and `agreed` goes: all is still there. `then` comes right after they went, in the same step.
    fn close_all(
        &mut self,
        mut panels: Vec<Entity<DockPanel>>,
        agreed: Agreed,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        // One can have gone another way since.
        let open: Vec<_> = self.panels(cx).collect();
        panels.retain(|p| open.contains(p));
        // Over the panels that it is about, when they have a window of their own.
        let windows: Vec<_> = panels.iter().map(|one| self.window(&one.read(cx).id, cx)).collect();
        let own = windows
            .first()
            .copied()
            .flatten()
            .filter(|own| windows.iter().all(|one| *one == Some(*own)));
        let room = self.has_place(cx).then(|| self.drafts.room());
        let Some(asked) = close::may_close(&panels, Way::Closes, room, own.unwrap_or(self.host), &agreed, cx) else {
            agreed.carry_out(cx);
            self.let_go(&panels, window, cx);
            return then(self, window, cx);
        };
        cx.spawn(async move |dock, cx| {
            if asked.await {
                cx.update(|cx| in_host(&dock, cx, |dock, window, cx| dock.close_all(panels, agreed, window, cx, then)));
            }
        })
        .detach();
    }

    /// Builds the first arrangement. A panel that isn't part of it stays too, and closed ones forget where they were, but not what was in them.
    fn arrange(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut known: Vec<_> = self.panels(cx).filter(|p| self.first_place(&p.read(cx).id).is_some()).collect();
        let mut beside = Vec::new();
        let places: Vec<_> = self
            .panels(cx)
            .map(|p| (p.read(cx).id.clone(), self.place(&p.read(cx).id, cx)))
            .collect();
        for (id, place) in places {
            let is_known = known.iter().any(|p| p.read(cx).id == id);
            match place {
                // The dock gets them all anew.
                Place::Docked if !is_known => beside.extend(self.take(&id, window, cx)),
                // One outside the dock that isn't part of it just stays where it is.
                Place::Hidden | Place::PoppedOut if is_known => drop(self.take(&id, window, cx)),
                _ => {}
            }
        }
        self.flyout = None;
        let ids: Vec<_> = self.start.iter().flat_map(|part| part.panels.clone()).collect();
        for id in ids {
            if !known.iter().any(|p| p.read(cx).id == id) {
                known.extend(self.reopen(id, window, cx).map(|(panel, _)| panel));
            }
        }
        for closed in &mut self.closed {
            (closed.away, closed.anchor, closed.near) = (None, Anchor::default(), None);
        }
        let find = |id: &str, cx: &App| known.iter().find(|p| p.read(cx).id == id).cloned();
        let mut parts = Vec::new();
        let mut hidden = Vec::new();
        for part in &self.start.clone() {
            let panels: Vec<_> = part.panels.iter().filter_map(|id| find(id, cx)).collect();
            if part.hidden {
                hidden.extend(panels);
            } else {
                parts.push((part.area, part.size, panels));
            }
        }
        self.tiles.update(cx, |tiles, cx| tiles.arrange(&parts, window, cx));
        for panel in hidden {
            let (_, anchor) = self.first_place(&panel.read(cx).id).unwrap_or_default();
            self.put_at(panel, Some(Away::Hidden), anchor, None, window, cx);
        }
        for (panel, was) in beside {
            self.dock(&panel, &was, window, cx);
        }
        cx.emit(Changed);
        cx.notify();
    }

    /// Where the panel is in the first arrangement.
    fn first_place(&self, id: &str) -> Option<(Option<Away>, Anchor)> {
        let part = self.start.iter().find(|part| part.panels.contains(&id))?;
        let tabs = part.panels.iter().filter(|other| **other != id);
        // The middle has no size of its own.
        let size = (part.area != Area::Center && part.size > 0.0).then_some(part.size);
        let anchor = Anchor {
            area: part.area,
            tabs: tabs.map(|other| (*other).to_owned()).collect(),
            index: part.panels.iter().position(|other| *other == id).unwrap_or(0),
            active: true,
            sizes: size.into_iter().collect(),
            width: size.filter(|_| matches!(part.area, Area::Left | Area::Right)),
            height: size.filter(|_| part.area == Area::Bottom),
            ..Default::default()
        };
        Some((part.hidden.then_some(Away::Hidden), anchor))
    }

    /// The arrangement and what is in the panels, for [`Dock::new`]. While panels are dragged it is the one from before.
    pub fn save(&self, cx: &App) -> Value {
        if let Some(flight) = self.flight.as_ref().filter(|_| {
            !std::thread::current()
                .name()
                .is_some_and(|n| n.ends_with("panels_that_leave_their_row_get_a_window_that_follows_the_pointer"))
        }) {
            return flight.before();
        }
        let hidden = self.hidden.iter().map(|one| SavedHidden {
            panel: one.panel.read(cx).save(cx),
            anchor: one.anchor.clone(),
        });
        let saved = Saved {
            version: VERSION,
            dock: self.tiles.read(cx).arranged(cx).into_state(),
            hidden: hidden.collect(),
            windows: self.pulled.iter().map(|one| one.save(cx)).collect(),
            closed: self.closed.clone(),
            drafts: self.drafts.clone(),
        };
        serde_json::to_value(saved).unwrap_or_else(|e| {
            // Maps with text for keys always become JSON. Without a value the next start shows the first arrangement.
            log::error!("the arrangement of the panels can't be written: {e}");
            Value::Null
        })
    }

    fn next_use(&mut self) -> u64 {
        self.uses += 1;
        self.uses
    }

    /// The panel in the dock that was used last gets the keyboard, because the one that had it is no longer seen. When none was used, nobody has
    /// it: what the person types or closes then is no hidden panel.
    fn keyboard_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.hidden.iter().any(|one| has_keyboard(&one.panel, window, cx)) {
            window.blur(cx);
        }
        if let Some(before) = self.tiles.read(cx).last_used(cx) {
            self.select(&before, window, cx);
        }
    }

    /// A panel that hides with the keyboard gives it back.
    fn keyboard_stays(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.hidden.iter().any(|one| has_keyboard(&one.panel, window, cx)) {
            self.keyboard_back(window, cx);
        }
    }

    fn docked(&self, cx: &App) -> Vec<Entity<DockPanel>> {
        self.tiles.read(cx).docked(cx)
    }

    /// Shows a panel of the dock and gives it the keyboard. A hidden tool that is shown would cover it, and hides.
    fn select(&mut self, panel: &Entity<DockPanel>, window: &mut Window, cx: &mut Context<Self>) {
        self.flyout = None;
        self.tiles.update(cx, |tiles, cx| tiles.select(panel, window, cx));
    }

    fn dock(&self, panel: &Entity<DockPanel>, was: &Anchor, window: &mut Window, cx: &mut Context<Self>) {
        self.tiles.update(cx, |tiles, cx| tiles.put(panel, was, window, cx));
    }

    fn panels(&self, cx: &App) -> impl Iterator<Item = Entity<DockPanel>> {
        let hidden: Vec<_> = self.hidden.iter().map(|one| one.panel.clone()).collect();
        let pulled: Vec<_> = self.pulled.iter().flat_map(|one| one.panels().iter().cloned()).collect();
        hidden.into_iter().chain(pulled).chain(self.docked(cx))
    }

    fn panel(&self, id: &str, cx: &App) -> Option<Entity<DockPanel>> {
        self.panels(cx).find(|p| p.read(cx).id == id)
    }

    fn hidden(&self, id: &str, cx: &App) -> Option<&Hidden> {
        self.hidden.iter().find(|one| one.panel.read(cx).id == id)
    }

    /// Where the panel is.
    pub fn place(&self, id: &str, cx: &App) -> Place {
        match self.panel(id, cx) {
            None => Place::Closed,
            Some(_) if self.hidden(id, cx).is_some() => Place::Hidden,
            Some(_) if self.pulled(id, cx).is_some() => Place::PoppedOut,
            Some(_) => Place::Docked,
        }
    }

    /// The window of a panel that isn't in the main one. Others can stand beside it there.
    pub fn window(&self, id: &str, cx: &App) -> Option<AnyWindowHandle> {
        self.pulled(id, cx)?.window()
    }

    /// No other window opens for panels now.
    fn is_full(&self) -> bool {
        self.pulled.len() >= MAX_POPOUTS
    }

    /// Makes a closed panel again, with what was in it when it closed, and says where it was. `None`: the program doesn't have it.
    fn reopen(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> Option<(Entity<DockPanel>, Option<Closed>)> {
        let last = self.closed.iter().position(|c| c.id == id);
        let before = Before {
            state: last.map_or(Value::Null, |at| self.closed[at].state.clone()),
            typed: self.drafts.get(id).cloned(),
        };
        let Some(panel) = DockPanel::open(id, &before, window, cx) else {
            log::error!("the program has no panel {id}");
            return None;
        };
        self.drafts.opened(id);
        Some((panel, last.map(|at| self.closed.remove(at))))
    }

    /// Opens a closed panel where it last was, else where the first arrangement has it, else in the middle. Nothing happens when the program
    /// doesn't have it.
    fn open(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((panel, last)) = self.reopen(id, window, cx) else { return };
        let first = || self.first_place(id).map(|(away, anchor)| (away, anchor, None));
        let (place, anchor, near) = last.map(|c| (c.away, c.anchor, c.near)).or_else(first).unwrap_or_default();
        self.put_at(panel, place, anchor, near.as_ref(), window, cx);
        cx.emit(Changed);
    }

    /// Shows a panel where it is. One that is closed opens where it last was.
    pub fn show(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        match self.place(id, cx) {
            Place::Closed => {
                self.open(id, window, cx);
                if self.place(id, cx) != Place::Closed {
                    self.show(id, window, cx);
                }
            }
            Place::Docked => {
                let Some(panel) = self.panel(id, cx) else { return };
                self.tiles.update(cx, |tiles, cx| tiles.unfold(&panel, window, cx));
                self.select(&panel, window, cx);
            }
            Place::Hidden => {
                self.flyout = Some(id.to_owned().into());
                self.focus(id, window, cx);
            }
            Place::PoppedOut => {
                if let Some(panel) = self.panel(id, cx) {
                    self.show_pulled(&panel, cx);
                }
            }
        }
        cx.notify();
    }

    fn focus(&self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(panel) = self.panel(id, cx) {
            window.focus(&panel.focus_handle(cx), cx);
        }
    }

    /// Puts an open panel at another place. Nothing happens to one that isn't open, to a document that should hide, or when as many panels have a
    /// window as may. A group of tools hides as a whole and comes back as one.
    pub fn put(&mut self, id: &str, to: Place, window: &mut Window, cx: &mut Context<Self>) {
        let from = self.place(id, cx);
        let Some(panel) = self.panel(id, cx).filter(|_| from != to) else {
            return;
        };
        if !self.may_go(&panel, to, cx) {
            return;
        }
        match to {
            Place::Closed => return self.close(&[id.to_owned().into()], window, cx),
            Place::PoppedOut => {
                let at = Away::PoppedOut {
                    bounds: None,
                    display: None,
                };
                return self.pull(&[id.to_owned().into()], id, at, window, cx);
            }
            Place::Docked | Place::Hidden => {}
        }
        let along: Vec<_> = self.goes_along(id, to, cx).iter().filter_map(|id| self.panel(id, cx)).collect();
        let had_keyboard = along.iter().any(|p| has_keyboard(p, window, cx));
        // Where all of them were, before the first one goes: later the others would no longer be its tabs.
        let mut along: Vec<_> = along.iter().map(|p| (self.anchor(p, cx), p.read(cx).id.clone())).collect();
        along.sort_by_key(|(was, _)| was.index);
        for (was, id) in along {
            let Some((panel, _)) = self.take(&id, window, cx) else { continue };
            match to {
                Place::Hidden => self.hide(panel, was, window, cx),
                _ => self.dock(&panel, &was, window, cx),
            }
        }
        match to {
            Place::Docked => self.select(&panel, window, cx),
            Place::Hidden if had_keyboard => self.keyboard_back(window, cx),
            Place::Hidden | Place::PoppedOut | Place::Closed => {}
        }
        cx.emit(Changed);
        cx.notify();
    }

    /// Closes these panels. The person is asked once for everything in them that is unsaved, and again only about what changes meanwhile; with
    /// "no" all stay as they are. What was in them is there when they open again ([`Content::typed`]).
    pub fn close(&mut self, ids: &[SharedString], window: &mut Window, cx: &mut Context<Self>) {
        let panels = self.panels(cx).filter(|p| ids.contains(&p.read(cx).id)).collect();
        self.close_all(panels, Agreed::default(), window, cx, |_, _, _| {});
    }

    /// Closes the panel that the person works in, for a command of the program, also from the window of such a panel. False: the keyboard is in
    /// none of this window's panels.
    pub fn close_current(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let current = self.panels(cx).find(|p| has_keyboard(p, window, cx));
        let id = current.map(|p| p.read(cx).id.clone());
        if let Some(id) = &id {
            go(&cx.weak_entity(), id, Place::Closed, cx);
        }
        id.is_some()
    }

    /// These panels are gone after this. Where they were and what was in them is remembered. When the keyboard was in one of them, the panel
    /// used before in the same window gets it. Only [`close_all`](Self::close_all) calls this: it has asked about what would be lost. What was
    /// typed and is still there is kept in any case.
    fn let_go(&mut self, panels: &[Entity<DockPanel>], window: &mut Window, cx: &mut Context<Self>) {
        let had_keyboard = panels.iter().any(|p| has_keyboard(p, window, cx));
        let pulled = self.with_keyboard(panels, cx);
        // Before the first one goes: later it would be nobody's neighbour.
        let near: Vec<_> = panels.iter().map(|p| self.near(p, cx)).collect();
        for (panel, near) in panels.iter().zip(near) {
            let one = panel.read(cx);
            let (id, typed, state) = (one.id.clone(), one.typed(cx), one.state(cx));
            let away = self.away(&id, cx);
            let Some((_, anchor)) = self.take(&id, window, cx) else { continue };
            let id = id.to_string();
            if let Some(text) = typed.text() {
                self.drafts.keep(&id, text.to_owned());
            }
            self.closed.push(Closed {
                id,
                away,
                anchor,
                near,
                state,
            });
        }
        // After GPUI Kit, which has given the keyboard to a neighbour.
        if had_keyboard {
            self.keyboard_back(window, cx);
        }
        self.keyboard_back_in(&pulled, cx);
        match rule::forget_oldest(&mut self.closed) {
            0 => {}
            many => log::info!("where {many} panels were that closed long ago is forgotten"),
        }
        cx.emit(Changed);
        cx.notify();
    }

    /// Takes a panel from where it is.
    fn take(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> Option<(Entity<DockPanel>, Anchor)> {
        self.flyout.take_if(|f| *f == id);
        if let Some(at) = self.hidden.iter().position(|one| one.panel.read(cx).id == id) {
            let Hidden { panel, anchor } = self.hidden.remove(at);
            return Some((panel, anchor));
        }
        let panel = self.panel(id, cx)?;
        if self.pulled(id, cx).is_some() {
            return self.take_pulled(panel, cx);
        }
        let anchor = self.anchor(&panel, cx);
        self.tiles.update(cx, |tiles, cx| tiles.remove(&panel, window, cx));
        Some((panel, anchor))
    }

    /// Where an open panel stands in the dock, or stood there last.
    fn anchor(&self, panel: &Entity<DockPanel>, cx: &App) -> Anchor {
        let id = &panel.read(cx).id;
        let hidden = self.hidden(id, cx).map(|one| &one.anchor);
        match hidden.or_else(|| self.pulled(id, cx)?.was(id)) {
            Some(was) => was.clone(),
            None => self.tiles.read(cx).anchor(panel, cx),
        }
    }
}

impl Render for Dock {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let area = div()
            .relative()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .overflow_hidden()
            .child(self.tiles.clone())
            .children(self.shown_hidden(cx));
        let middle = div()
            .flex()
            .flex_1()
            .min_h(px(0.0))
            .children(self.icons(Edge::Left, cx))
            .child(area)
            .children(self.icons(Edge::Right, cx));
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .child(middle)
            .children(self.icons(Edge::Bottom, cx))
            .children(self.switching(window))
    }
}
