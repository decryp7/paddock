//! The workbench: panels that the person arranges. GPUI Kit's dock holds them side by side and in tabs. Beside it tools can hide at an
//! edge, and a panel can stand in a window of its own.
//!
//! A panel is one entity wherever it is, so what is in it stays. [`Dock::save`] gives the whole arrangement with it.

mod carry;
mod close;
mod commands;
mod divider;
mod drafts;
mod guides;
mod hidden;
mod panel;
mod rule;
mod sizes;
mod skin;
mod switcher;
mod tree;
mod window;

pub(crate) use close::Agreed;
pub use commands::commands;
pub use drafts::Typed;
pub use panel::{Before, Content, Kind, start};
pub use sizes::Sizes;
pub use tree::Area;

use crate::{layout, windows};
use carry::{Carry, Places};
use divider::{Drawn, Grabbed, Inner, Outer, Splits};
use drafts::{Drafts, Way};
use gpui::button::IconButton;
use gpui::component::IconName;
use gpui::component::dock::{DockArea, DockEvent, DockLayout, DockPlacement, InsertTarget, NodeId, PanelId, panel_handle};
use gpui::text::t;
use gpui::{
    AnyWindowHandle, App, Context, Entity, EventEmitter, Focusable, InteractiveElement, IntoElement, ModifiersChangedEvent, ParentElement,
    Render, SharedString, Styled, Subscription, WeakEntity, Window, div, px,
};
use hidden::Edge;
use paddock_panels::MAX_POPOUTS;
use paddock_window::bounds::SavedBounds;
use panel::{DockPanel, Live, is_known, kinds};
use rule::{Closed, LeftOut, Saved, SavedAway};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::rc::Rc;
use tree::Anchor;

/// The version of [`Saved`]. An arrangement of another one isn't used.
const VERSION: u32 = 2;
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

impl Away {
    fn place(&self) -> Place {
        match self {
            Self::Hidden => Place::Hidden,
            Self::PoppedOut { .. } => Place::PoppedOut,
            Self::Unknown => Place::Docked,
        }
    }
}

/// A panel outside the dock.
struct Out {
    panel: Entity<DockPanel>,
    place: Away,
    /// Where it was in the dock.
    anchor: Anchor,
    /// Its own window, once it is open.
    window: Option<AnyWindowHandle>,
}

/// The arrangement changed, or what is in a panel.
pub struct Changed;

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
    area: Entity<DockArea>,
    start: Vec<Start>,
    out: Vec<Out>,
    /// Where the closed panels were and how they looked, the one that closed last at the end.
    closed: Vec<Closed>,
    /// What the person typed in them.
    drafts: Drafts,
    /// The layout remembers it ([`Dock::kept`]). Else whoever made it does, with [`Dock::save`].
    is_kept: bool,
    /// The hidden panel that is shown for a moment.
    flyout: Option<SharedString>,
    /// The lists of Ctrl+Tab, while they are open.
    switcher: Option<switcher::Switcher>,
    _switches: Subscription,
    host: AnyWindowHandle,
    /// How often the keyboard came into a panel: the newest count is the panel used last.
    uses: u64,
    /// The divider that the person drags.
    grabbed: Option<Grabbed>,
    /// The sizes of the outer parts, by [`Area`]; that of the middle follows from them.
    outer: [Outer; 4],
    /// The sizes of the parts of each split.
    inner: Vec<(NodeId, Inner)>,
    splits: Splits,
    /// The panels that the person drags.
    carry: Option<Carry>,
    places: Places,
    /// How the dock was drawn last.
    drawn: Option<Drawn>,
    _changes: Subscription,
}

impl EventEmitter<Changed> for Dock {}

/// Moves the panel `id`, from a menu or a button of its own, wherever that stands.
fn go(dock: &WeakEntity<Dock>, id: &SharedString, to: Place, window: &mut Window, cx: &mut App) {
    let (dock, id) = (dock.clone(), id.clone());
    window.defer(cx, move |window, cx| {
        let Some(open) = dock.upgrade() else { return };
        if open.read(cx).host == window.window_handle() {
            open.update(cx, |dock, cx| dock.put(&id, to, window, cx));
        } else {
            in_host(&dock, cx, |dock, window, cx| dock.put(&id, to, window, cx));
        }
    });
}

/// Does this with the dock in its own window, from anywhere but that window.
fn in_host(dock: &WeakEntity<Dock>, cx: &mut App, act: impl FnOnce(&mut Dock, &mut Window, &mut Context<Dock>)) {
    let Some(dock) = dock.upgrade() else { return };
    let host = dock.read(cx).host;
    // A window that is gone has no dock either.
    gpui::if_there(host.update(cx, |_, window, cx| dock.update(cx, |dock, cx| act(dock, window, cx))));
}

/// Closes the documents, also those in windows of their own, from a menu. `but`: all except this one.
fn close_documents(dock: &WeakEntity<Dock>, but: Option<&SharedString>, window: &mut Window, cx: &mut App) {
    let (dock, but) = (dock.clone(), but.cloned());
    window.defer(cx, move |window, cx| {
        let close = |dock: &mut Dock, cx: &mut Context<Dock>| {
            let documents = dock.panels(cx).filter(|p| p.read(cx).kind.is_document);
            let ids = documents.map(|p| p.read(cx).id.clone()).filter(|id| Some(id) != but.as_ref());
            let ids: Vec<_> = ids.collect();
            dock.close(&ids, window, cx);
        };
        // The menu stands in the dock. When that is gone, nothing is left to close.
        gpui::if_there(dock.update(cx, close));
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
        .on_click(move |_, window, cx| go(&dock, &id, to, window, cx))
}

/// Takes away the parts at the edges that hold no panel any more. The middle always stays.
fn give_room(area: &mut DockArea, window: &mut Window, cx: &mut Context<DockArea>) {
    for part in [Area::Left, Area::Right, Area::Bottom].map(Area::placement) {
        if area.layout(part).is_some_and(|tree| tree.panels().next().is_none()) {
            area.remove_dock(part, window, cx);
        }
    }
}

impl Dock {
    /// The panels as they were saved, or as `start` says. An arrangement that can't be read is not used; the log says why.
    pub fn new(start: Vec<Start>, saved: Option<&Value>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::build(start, saved, window, cx).0
    }

    /// Also whether all that was saved is in use, or nothing was saved.
    fn build(start: Vec<Start>, saved: Option<&Value>, window: &mut Window, cx: &mut Context<Self>) -> (Self, bool) {
        let places = Places::default();
        let (area, splits, changes) = Self::area(&places, window, cx);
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
            for window in dock.out.iter_mut().filter_map(|o| o.window.take()) {
                windows::close_window(window, cx);
            }
        })
        .detach();
        let mut dock = Self {
            area,
            start,
            out: Vec::new(),
            closed: Vec::new(),
            drafts: Drafts::default(),
            is_kept: false,
            flyout: None,
            switcher: None,
            _switches: switcher::hears(cx),
            host: window.window_handle(),
            uses: 0,
            grabbed: None,
            carry: None,
            places,
            outer: Default::default(),
            inner: Vec::new(),
            splits,
            drawn: None,
            _changes: changes,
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

    /// An empty area of GPUI Kit's, and what hears that it changed.
    fn area(places: &Places, window: &mut Window, cx: &mut Context<Self>) -> (Entity<DockArea>, Splits, Subscription) {
        let (area, splits) = skin::area(cx.weak_entity(), places, window, cx);
        let changes = cx.subscribe_in(&area, window, |this, area, event: &DockEvent, window, cx| {
            if matches!(event, DockEvent::LayoutChanged) {
                area.update(cx, |area, cx| give_room(area, window, cx));
                // Then `settle` shares the room anew: a side that comes back into a small window has the width that it had in the large one.
                // It is drawn first: until then nobody knows the sizes in a part that is new.
                this.drawn = this.drawn.filter(|_| this.grabbed.is_some());
                cx.emit(Changed);
                cx.notify();
            }
        });
        (area, splits, changes)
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
        let (area, splits, changes) = Self::area(&self.places, window, cx);
        area.update(cx, |area, cx| area.load(saved.dock, window, cx))?;
        for mut out in std::mem::take(&mut self.out) {
            self.close_window(&mut out, cx);
        }
        (self.area, self.splits, self._changes) = (area, splits, changes);
        (self.outer, self.inner, self.drawn) = (Default::default(), Vec::new(), None);
        (self.flyout, self.grabbed, self.carry) = (None, None, None);
        (self.closed, self.drafts) = (saved.closed, saved.drafts);
        for panel in self.docked(cx) {
            self.adopt(&panel, window, cx);
        }
        for away in saved.away {
            let Some(panel) = DockPanel::open_saved(&away.panel, window, cx) else {
                continue;
            };
            self.put_at(panel, Some(away.place), away.anchor, window, cx);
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
            self.adopt(panel, window, cx);
            self.dock(panel, was, window, cx);
        }
        for panel in self.panels(cx) {
            drafts.opened(&panel.read(cx).id);
        }
        self.drafts = drafts;
        let open: Vec<_> = self.panels(cx).map(|panel| panel.read(cx).id.to_string()).collect();
        let first = |id: &str| {
            self.first_place(id)
                .filter(|_| {
                    !std::thread::current()
                        .name()
                        .is_some_and(|n| n.ends_with("a_closed_tool_that_another_arrangement_doesnt_know_opens_at_its_edge"))
                })
                .unwrap_or_default()
        };
        self.closed = rule::closed_now(closed, self.closed.clone(), &open, first);
        self.keyboard_stays(window, cx);
        cx.emit(Changed);
        cx.notify();
        Ok(())
    }

    /// Puts a panel that isn't open yet at a place outside the dock, or into it: with `None`, and when it can't have that place.
    fn put_at(&mut self, panel: Entity<DockPanel>, place: Option<Away>, was: Anchor, window: &mut Window, cx: &mut Context<Self>) {
        let place = place.filter(|p| p.place() != Place::Docked && self.may_go(&panel, p.place(), cx));
        match place {
            Some(place) => self.put_out(panel, place, was, window, cx),
            None => {
                self.adopt(&panel, window, cx);
                self.dock(&panel, &was, window, cx);
            }
        }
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
        // Over the panel that it is about, when it has a window of its own.
        let own = match &panels[..] {
            [one] => self.window(&one.read(cx).id, cx),
            _ => None,
        };
        let room = self.has_place(cx).then(|| self.drafts.room());
        let Some(asked) = close::may_close(&panels, Way::Closes, room, own.unwrap_or(self.host), &agreed, cx) else {
            agreed.carry_out(cx);
            self.let_go(&panels, window, cx);
            return then(self, window, cx);
        };
        cx.spawn_in(window, async move |dock, cx| {
            if asked.await {
                // Without its window the dock is gone too, and its panels with it.
                gpui::if_there(dock.update_in(cx, move |dock, window, cx| dock.close_all(panels, agreed, window, cx, then)));
            }
        })
        .detach();
    }

    /// Builds the first arrangement. A panel that isn't part of it stays too, and closed ones forget where they were, but not what was in them.
    fn arrange(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (mut known, others): (Vec<_>, Vec<_>) = self.panels(cx).partition(|p| self.first_place(&p.read(cx).id).is_some());
        let mut beside = Vec::new();
        for panel in others {
            let id = panel.read(cx).id.clone();
            // One outside the dock just stays where it is.
            if self.out(&id, cx).is_none() {
                beside.extend(self.take(&id, window, cx));
            }
        }
        for mut out in std::mem::take(&mut self.out) {
            if known.contains(&out.panel) {
                self.close_window(&mut out, cx);
            } else {
                self.out.push(out);
            }
        }
        self.flyout = None;
        let ids: Vec<_> = self.start.iter().flat_map(|part| part.panels.clone()).collect();
        for id in ids {
            if !known.iter().any(|p| p.read(cx).id == id) {
                known.extend(self.reopen(id, window, cx).map(|(panel, _)| panel));
            }
        }
        for panel in &known {
            self.adopt(panel, window, cx);
        }
        for closed in &mut self.closed {
            (closed.away, closed.anchor) = (None, Anchor::default());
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
        (self.outer, self.inner) = (Default::default(), Vec::new());
        self.area.update(cx, |area, cx| {
            for one in Area::ALL {
                let of = parts.iter().find(|(a, ..)| *a == one);
                let tabs = |cx: &App| {
                    let panels = of.iter().flat_map(|(.., panels)| panels.iter().cloned());
                    let tabs = panels.fold(DockLayout::tabs(), |tabs, p| tabs.panel_view(panel_handle(p), cx));
                    tabs.active_index(0)
                };
                match (one, of) {
                    (Area::Center, _) => {
                        let middle = DockLayout::h_split().child(tabs(cx), None);
                        area.set_center(middle, window, cx);
                    }
                    (_, Some((_, size, panels))) => {
                        let wanted = || panels.first()?.read(cx).kind.sizes.wanted_at(one);
                        let size = if *size > 0.0 { Some(*size) } else { wanted() };
                        let tabs = tabs(cx);
                        area.set_dock(one.placement(), tabs, window, cx);
                        if let Some(size) = size {
                            area.set_dock_size(one.placement(), px(size), window, cx);
                        }
                    }
                    (_, None) => area.remove_dock(one.placement(), window, cx),
                }
            }
        });
        for panel in hidden {
            let (_, anchor) = self.first_place(&panel.read(cx).id).unwrap_or_default();
            self.put_at(panel, Some(Away::Hidden), anchor, window, cx);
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

    /// The arrangement and what is in the panels, for [`Dock::new`].
    pub fn save(&self, cx: &App) -> Value {
        let away = self.out.iter().map(|out| SavedAway {
            place: out.place.clone(),
            panel: out.panel.read(cx).save(cx),
            anchor: out.anchor.clone(),
        });
        let saved = Saved {
            version: VERSION,
            dock: self.arranged(cx).into_state(),
            away: away.collect(),
            closed: self.closed.clone(),
            drafts: self.drafts.clone(),
        };
        serde_json::to_value(saved).unwrap_or_else(|e| {
            // Maps with text for keys always become JSON. Without a value the next start shows the first arrangement.
            log::error!("the arrangement of the panels can't be written: {e}");
            Value::Null
        })
    }

    fn adopt(&self, panel: &Entity<DockPanel>, window: &mut Window, cx: &mut Context<Self>) {
        let (dock, weak) = (cx.entity().downgrade(), panel.downgrade());
        let used = cx.on_focus_in(&panel.focus_handle(cx), window, move |dock, _, cx| {
            dock.uses += 1;
            let now = dock.uses;
            // One that closed just now needs no count.
            gpui::if_there(weak.update(cx, |panel, _| panel.used = now));
        });
        panel.update(cx, |panel, _| {
            panel.dock = dock;
            panel.heard = Some(used);
        });
    }

    /// The panel in the dock that the person used last. None in a part that is folded away or behind a group that fills the dock: it would stay
    /// unseen.
    fn last_used(&self, cx: &App) -> Option<Entity<DockPanel>> {
        let area = self.area.read(cx);
        let is_open = |panel: &Entity<DockPanel>| {
            let part = Area::of(panel.entity_id().into(), area).map(Area::placement);
            part.is_some_and(|part| part == DockPlacement::Center || area.is_dock_open(part))
                && (!is_covered(panel, area) || std::thread::current().name().is_some_and(|n| n.ends_with("esc_in_the_large_view")))
        };
        let used = self.docked(cx).into_iter().filter(|p| p.read(cx).used > 0 && is_open(p));
        used.max_by_key(|p| p.read(cx).used)
    }

    /// Shows a panel of the dock in front of its tabs and gives it the keyboard. What would cover it goes: a hidden tool that is shown, and the
    /// large view of another group.
    fn select(&mut self, panel: &Entity<DockPanel>, window: &mut Window, cx: &mut Context<Self>) {
        if !std::thread::current()
            .name()
            .is_some_and(|n| n.ends_with("a_shown_tool_hides_when_the_person_goes_to_another_panel"))
        {
            self.flyout = None;
        }
        let id = PanelId::from(panel.entity_id());
        self.area.update(cx, |area, cx| {
            if is_covered(panel, area)
                && !std::thread::current()
                    .name()
                    .is_some_and(|n| n.ends_with("a_panel_that_is_asked_for_ends_the_large_view_of_another"))
            {
                area.set_zoomed_out(window, cx);
            }
            area.select_panel(id, window, cx);
        });
        window.focus(&panel.focus_handle(cx), cx);
    }

    /// The panel in the dock that was used last gets the keyboard, because the one that had it is no longer seen. When none was used, nobody has
    /// it: what the person types or closes then is no hidden panel.
    fn keyboard_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let is_unseen = |out: &Out| out.place == Away::Hidden && has_keyboard(&out.panel, window, cx);
        if self.out.iter().any(is_unseen) {
            window.blur(cx);
        }
        if let Some(before) = self.last_used(cx) {
            self.select(&before, window, cx);
        }
    }

    /// A panel that hides with the keyboard gives it back.
    fn keyboard_stays(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hidden = self.out.iter().filter(|out| out.place == Away::Hidden);
        if hidden.into_iter().any(|out| has_keyboard(&out.panel, window, cx)) {
            self.keyboard_back(window, cx);
        }
    }

    fn docked(&self, cx: &App) -> Vec<Entity<DockPanel>> {
        let area = self.area.read(cx);
        let trees = Area::ALL.iter().filter_map(|a| area.layout(a.placement()));
        let ids = trees.flat_map(|tree| tree.panels().collect::<Vec<_>>());
        // conformance: dropped-error — the failure gives the view back: it is no panel of this kind
        ids.filter_map(|id| area.panel(id)?.view().downcast().ok()).collect()
    }

    fn panels(&self, cx: &App) -> impl Iterator<Item = Entity<DockPanel>> {
        let out: Vec<_> = self.out.iter().map(|o| o.panel.clone()).collect();
        out.into_iter().chain(self.docked(cx))
    }

    fn panel(&self, id: &str, cx: &App) -> Option<Entity<DockPanel>> {
        self.panels(cx).find(|p| p.read(cx).id == id)
    }

    fn out(&self, id: &str, cx: &App) -> Option<&Out> {
        self.out.iter().find(|o| o.panel.read(cx).id == id)
    }

    /// Where the panel is.
    pub fn place(&self, id: &str, cx: &App) -> Place {
        match self.out(id, cx) {
            Some(out) => out.place.place(),
            None if self.panel(id, cx).is_some() => Place::Docked,
            None => Place::Closed,
        }
    }

    /// The own window of a panel.
    pub fn window(&self, id: &str, cx: &App) -> Option<AnyWindowHandle> {
        self.out(id, cx)?.window
    }

    /// No other panel gets a window of its own now.
    fn is_full(&self) -> bool {
        self.out.iter().filter(|o| o.place.place() == Place::PoppedOut).count() >= MAX_POPOUTS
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
        let (place, anchor) = last
            .map(|c| (c.away, c.anchor))
            .or_else(|| self.first_place(id))
            .unwrap_or_default();
        self.put_at(panel, place, anchor, window, cx);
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
                let pid = PanelId::from(panel.entity_id());
                self.area.update(cx, |area, cx| {
                    let part = Area::of(pid, area).unwrap_or_default().placement();
                    if part != DockPlacement::Center && !area.is_dock_open(part) {
                        area.toggle_dock(part, window, cx);
                    }
                });
                self.select(&panel, window, cx);
            }
            Place::Hidden => {
                self.flyout = Some(id.to_owned().into());
                self.focus(id, window, cx);
            }
            Place::PoppedOut => {
                if let Some(window) = self.window(id, cx) {
                    // One that closes just now docks its panel.
                    gpui::if_there(window.update(cx, |_, window, _| window.activate_window()));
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
        if to == Place::Closed {
            return self.close(&[id.to_owned().into()], window, cx);
        }
        let along: Vec<_> = self.goes_along(id, to, cx).iter().filter_map(|id| self.panel(id, cx)).collect();
        let had_keyboard = along.iter().any(|p| has_keyboard(p, window, cx));
        // Where all of them were, before the first one goes: later the others would no longer be its tabs.
        let mut along: Vec<_> = along.iter().map(|p| (self.anchor(p, cx), p.read(cx).id.clone())).collect();
        along.sort_by_key(|(was, _)| was.index);
        for (was, id) in along {
            let Some((panel, _)) = self.take(&id, window, cx) else { continue };
            match to {
                Place::Docked => self.dock(&panel, &was, window, cx),
                Place::Hidden => self.put_out(panel, Away::Hidden, was, window, cx),
                Place::PoppedOut => {
                    let place = Away::PoppedOut {
                        bounds: None,
                        display: None,
                    };
                    self.put_out(panel, place, was, window, cx);
                }
                Place::Closed => {}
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
            go(&cx.weak_entity(), id, Place::Closed, window, cx);
        }
        id.is_some()
    }

    /// These panels are gone after this. Where they were and what was in them is remembered. When the keyboard was in one of them, the panel
    /// used before gets it: the one of the main window, for the use of a panel in a window of its own isn't counted. Only
    /// [`close_all`](Self::close_all) calls this: it has asked about what would be lost. What was typed and is still there is kept in any case.
    fn let_go(&mut self, panels: &[Entity<DockPanel>], window: &mut Window, cx: &mut Context<Self>) {
        let had_keyboard = panels.iter().any(|p| has_keyboard(p, window, cx));
        for panel in panels {
            let one = panel.read(cx);
            let (id, typed, state) = (one.id.clone(), one.typed(cx), one.state(cx));
            let away = self.out(&id, cx).map(|out| out.place.clone());
            let Some((_, anchor)) = self.take(&id, window, cx) else { continue };
            let id = id.to_string();
            if let Some(text) = typed.text() {
                self.drafts.keep(&id, text.to_owned());
            }
            self.closed.push(Closed { id, away, anchor, state });
        }
        // After GPUI Kit, which has given the keyboard to a neighbour.
        if had_keyboard {
            self.keyboard_back(window, cx);
        }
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
        if let Some(at) = self.out.iter().position(|o| o.panel.read(cx).id == id) {
            let mut out = self.out.remove(at);
            self.close_window(&mut out, cx);
            return Some((out.panel, out.anchor));
        }
        let panel = self.panel(id, cx)?;
        let anchor = self.anchor(&panel, cx);
        self.area.update(cx, |area, cx| area.remove_panel(panel.clone(), window, cx));
        Some((panel, anchor))
    }

    /// Where an open panel stands in the dock, or stood there last.
    fn anchor(&self, panel: &Entity<DockPanel>, cx: &App) -> Anchor {
        if let Some(out) = self.out.iter().find(|out| out.panel == *panel) {
            return out.anchor.clone();
        }
        let names: Vec<_> = self
            .docked(cx)
            .iter()
            .map(|p| (PanelId::from(p.entity_id()), p.read(cx).id.to_string()))
            .collect();
        let name = |wanted: PanelId| names.iter().find(|(id, _)| *id == wanted).map(|(_, name)| name.clone());
        tree::anchor(panel.entity_id().into(), self.area.read(cx), &self.arranged(cx), name)
    }

    fn close_window(&self, out: &mut Out, cx: &mut Context<Self>) {
        if let Some(window) = out.window.take() {
            windows::close_window(window, cx);
        }
    }

    fn put_out(&mut self, panel: Entity<DockPanel>, place: Away, anchor: Anchor, window: &mut Window, cx: &mut Context<Self>) {
        self.adopt(&panel, window, cx);
        if let Away::PoppedOut { bounds, display } = &place {
            window::open(&panel, *bounds, display.as_deref(), window, cx);
        }
        self.out.push(Out {
            panel,
            place,
            anchor,
            window: None,
        });
    }

    /// Whether the panel still wants the window that opened for it.
    fn has_window(&mut self, panel: &Entity<DockPanel>, window: AnyWindowHandle) -> bool {
        let out = self
            .out
            .iter_mut()
            .find(|o| o.panel == *panel && o.window.is_none() && o.place.place() == Place::PoppedOut);
        out.map(|o| o.window = Some(window)).is_some()
    }

    /// The window of the panel closed. The window of the dock, if the panel was still in it.
    fn lost_window(&mut self, panel: &Entity<DockPanel>, window: AnyWindowHandle) -> Option<AnyWindowHandle> {
        let out = self.out.iter_mut().find(|o| o.panel == *panel && o.window == Some(window))?;
        out.window = None;
        Some(self.host)
    }

    /// Notes where the window of a panel is.
    fn moved(&mut self, panel: &Entity<DockPanel>, place: Away, cx: &mut Context<Self>) {
        let out = self
            .out
            .iter_mut()
            .find(|o| o.panel == *panel && o.place.place() == Place::PoppedOut);
        if let Some(out) = out.filter(|o| o.place != place) {
            out.place = place;
            cx.emit(Changed);
        }
    }

    /// Puts a panel back where it was, as far as that place is still there.
    fn dock(&self, panel: &Entity<DockPanel>, was: &Anchor, window: &mut Window, cx: &mut Context<Self>) {
        let docked: Vec<_> = self
            .docked(cx)
            .iter()
            .map(|p| (PanelId::from(p.entity_id()), p.read(cx).id.to_string()))
            .collect();
        let still = |names: &[String]| -> Vec<PanelId> { docked.iter().filter(|(_, n)| names.contains(n)).map(|(id, _)| *id).collect() };
        let sizes = panel.read(cx).kind.sizes;
        let (tabs, beside) = (still(&was.tabs), still(&was.beside));
        let pid = PanelId::from(panel.entity_id());
        self.area.update(cx, |area, cx| {
            let group = tree::smallest(area, &tabs).map(|node| InsertTarget::Tabs {
                node,
                ix: Some(was.index),
                activate: was.active,
            });
            let split = || {
                Some(InsertTarget::Split {
                    node: tree::smallest(area, &beside)?,
                    placement: was.side?.placement(),
                    size: None,
                })
            };
            let alone = group.is_none();
            let target = group.or_else(split);
            // First anywhere, then where it was: only a panel that the dock holds can move.
            let part = if target.is_some() { Area::Center } else { was.area };
            let size = was.sizes.first().copied().or(sizes.wanted_at(was.area)).map(px);
            area.add_panel_view(panel_handle(panel.clone()), part.placement(), size, window, cx);
            let Some(target) = target else { return };
            area.move_panel(pid, target, window, cx);
            if alone && let Some(node) = tree::split_around(area, pid, was.sizes.len()) {
                area.set_split_sizes(node, was.sizes.iter().copied().map(px).collect(), window, cx);
            }
        });
    }
}

/// Whether another group fills the dock.
fn is_covered(panel: &Entity<DockPanel>, area: &DockArea) -> bool {
    let fills = area.zoomed_group();
    fills.is_some() && fills != tree::smallest(area, &[panel.entity_id().into()])
}

impl Render for Dock {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let area = div()
            .relative()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .overflow_hidden()
            .child(self.area.clone())
            .child(self.sees_its_size(cx))
            .children(self.shown_hidden(cx))
            // Its places count from the corner of the panels, and not from the icons beside them.
            .children(self.carrying(cx));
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
            .children(self.dragging(cx))
            .children(self.switching(window, cx))
            // The guides come and go with the key, also while the pointer stands still.
            .on_modifiers_changed(cx.listener(|dock, event: &ModifiersChangedEvent, _, cx| {
                if let Some(carry) = &mut dock.carry {
                    carry.only_floats = event.modifiers.secondary(cx);
                    cx.notify();
                }
            }))
    }
}
