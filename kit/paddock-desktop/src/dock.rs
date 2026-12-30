//! The workbench: panels that the person arranges. GPUI Kit's dock holds them side by side and in tabs. Beside it a panel can float over the
//! dock, hide at the side, or stand in a window of its own.
//!
//! A panel is one entity wherever it is, so what is in it stays. [`Dock::save`] gives the whole arrangement with it.

mod panel;
mod tree;
mod window;

pub use panel::{Content, Kind, start};
pub use tree::Area;

use crate::{layout, windows};
use gpui::button::IconButton;
use gpui::component::IconName;
use gpui::component::dock::{
    DockArea, DockAreaState, DockEvent, DockLayout, DockPlacement, DockSkin, InsertTarget, PanelId, PanelStyle, panel_handle,
};
use gpui::prelude::FluentBuilder;
use gpui::text::t;
use gpui::theme::{Contrast, Theme};
use gpui::{
    AnyWindowHandle, App, Context, DispatchPhase, Entity, EventEmitter, Focusable, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render, SharedString, Size, Styled,
    Subscription, WeakEntity, Window, canvas, div, px,
};
use paddock_panels::MAX_POPOUTS;
use paddock_window::bounds::SavedBounds;
use panel::DockPanel;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::rc::Rc;
use tree::Anchor;

/// The version of [`Saved`]. An arrangement of another one isn't used.
const VERSION: u32 = 1;
/// Where a panel floats at first, and how big it is.
const FLOATS: Spot = Spot {
    x: 160.0,
    y: 80.0,
    w: 420.0,
    h: 260.0,
};
/// A floating panel is never smaller.
const LEAST: (f32, f32) = (200.0, 120.0);
/// The height of the title of a panel outside the dock. So much of it, and this much of its width, stays in reach.
const TITLE: f32 = 30.0;
const IN_REACH: f32 = 80.0;
/// The width of a hidden panel that is shown for a moment, when it had none of its own.
const FLYOUT: f32 = 300.0;

/// Where a panel is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// In the dock.
    Docked,
    /// Over the dock.
    Floating,
    /// Behind its icon at the side.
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
    /// Its width, or its height at the bottom. The middle takes what is left.
    pub size: f32,
    /// The ids of its panels, as tabs.
    pub panels: Vec<&'static str>,
    /// Behind their icons at the side.
    pub hidden: bool,
}

/// A place over the dock, from its corner.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Spot {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Spot {
    /// The place for a dock of this size: the title stays in reach, whatever was dragged, saved or made smaller.
    fn within(self, dock: Size<Pixels>) -> Self {
        let (width, height) = (f32::from(dock.width), f32::from(dock.height));
        let known = |v: f32| if v.is_finite() { v } else { 0.0 };
        Self {
            x: known(self.x).clamp(0.0, (width - IN_REACH).max(0.0)),
            y: known(self.y).clamp(0.0, (height - TITLE).max(0.0)),
            w: known(self.w).max(LEAST.0).min(width.max(LEAST.0)),
            h: known(self.h).max(LEAST.1).min(height.max(LEAST.1)),
        }
    }
}

/// Where a panel outside the dock is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
enum Away {
    Floating {
        spot: Spot,
    },
    Hidden,
    PoppedOut {
        bounds: Option<SavedBounds>,
        display: Option<String>,
    },
}

impl Away {
    fn place(&self) -> Place {
        match self {
            Self::Floating { .. } => Place::Floating,
            Self::Hidden => Place::Hidden,
            Self::PoppedOut { .. } => Place::PoppedOut,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct SavedAway {
    place: Away,
    panel: Value,
    #[serde(default)]
    anchor: Anchor,
}

/// The saved arrangement: GPUI Kit's own, and what is outside its dock.
#[derive(Serialize, Deserialize)]
struct Saved {
    version: u32,
    dock: DockAreaState,
    #[serde(default)]
    away: Vec<SavedAway>,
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

/// A floating panel that is moved or resized.
struct Drag {
    id: SharedString,
    from: Point<Pixels>,
    spot: Spot,
    resize: bool,
}

/// The arrangement changed, or what is in a panel.
pub struct Changed;

impl Dock {
    /// The panels as they were at the last end of the program, or as `start` says. They are remembered under `name` ([`crate::layout`]).
    pub fn kept(name: &'static str, start: Vec<Start>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let key = format!("panels:{name}");
        let dock = Self::new(start, layout::get(&key, cx).as_ref(), window, cx);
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
    /// The hidden panel that is shown for a moment.
    flyout: Option<SharedString>,
    drag: Option<Drag>,
    host: AnyWindowHandle,
    _changes: Subscription,
}

impl EventEmitter<Changed> for Dock {}

/// Moves the panel `id`, from a menu or a button of its own, wherever that stands.
fn go(dock: &WeakEntity<Dock>, id: &SharedString, to: Place, window: &mut Window, cx: &mut App) {
    let (dock, id) = (dock.clone(), id.clone());
    window.defer(cx, move |window, cx| {
        let Some(open) = dock.upgrade() else { return };
        let host = open.read(cx).host;
        if host == window.window_handle() {
            open.update(cx, |dock, cx| dock.put(&id, to, window, cx));
        } else {
            // A window that is gone has no dock either.
            let _ = host.update(cx, |_, window, cx| open.update(cx, |dock, cx| dock.put(&id, to, window, cx)));
        }
    });
}

fn label(to: Place) -> SharedString {
    match to {
        Place::Docked => t("dock-dock"),
        Place::Floating => t("dock-float"),
        Place::Hidden => t("dock-hide"),
        Place::PoppedOut => t("dock-pop-out"),
        Place::Closed => t("dock-close"),
    }
}

/// A button that moves the panel `id`.
fn away_button(dock: &WeakEntity<Dock>, id: &SharedString, to: Place, icon: IconName, off: bool) -> IconButton {
    let (dock, id) = (dock.clone(), id.clone());
    let name = match to {
        Place::Docked => "dock",
        Place::Floating => "float",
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
        let (area, skin) = DockSkin::dock_area("dock", Some(VERSION as usize), window, cx);
        skin.set_panel_style(PanelStyle::TabBar, cx);
        let changes = cx.subscribe_in(&area, window, |_, area, event: &DockEvent, window, cx| {
            if matches!(event, DockEvent::LayoutChanged) {
                area.update(cx, |area, cx| give_room(area, window, cx));
                cx.emit(Changed);
                cx.notify();
            }
        });
        // The windows of its panels go with it.
        cx.on_release(|dock, cx| {
            for window in dock.out.iter_mut().filter_map(|o| o.window.take()) {
                windows::close_window(window, cx);
            }
        })
        .detach();
        let mut dock = Self {
            area,
            start,
            out: Vec::new(),
            flyout: None,
            drag: None,
            host: window.window_handle(),
            _changes: changes,
        };
        match saved.map(Saved::deserialize) {
            Some(Ok(saved)) if saved.version == VERSION => dock.load(saved, window, cx),
            Some(Ok(saved)) => {
                log::warn!(
                    "the arrangement of the panels is of version {}, not {VERSION}: the first one is used",
                    saved.version
                );
                dock.reset(window, cx);
            }
            Some(Err(e)) => {
                log::warn!("the arrangement of the panels can't be read, the first one is used: {e}");
                dock.reset(window, cx);
            }
            None => dock.reset(window, cx),
        }
        dock
    }

    fn load(&mut self, saved: Saved, window: &mut Window, cx: &mut Context<Self>) {
        let loaded = self.area.update(cx, |area, cx| area.load(saved.dock, window, cx));
        if let Err(e) = loaded {
            log::warn!("the arrangement of the panels was refused, the first one is used: {e:#}");
            return self.reset(window, cx);
        }
        // An id stands for one panel. A second one could only come from a file that is damaged.
        let mut known: Vec<SharedString> = Vec::new();
        for panel in self.docked(cx) {
            let id = panel.read(cx).id.clone();
            if known.contains(&id) {
                self.area.update(cx, |area, cx| area.remove_panel(panel, window, cx));
                continue;
            }
            known.push(id);
            self.adopt(&panel, cx);
        }
        for away in saved.away {
            let id = away.panel["id"].as_str().unwrap_or_default();
            if self.panel(id, cx).is_none() {
                let panel = DockPanel::open(id, &away.panel["state"], window, cx);
                if away.place.place() == Place::PoppedOut && self.is_full() {
                    self.adopt(&panel, cx);
                    self.dock(&panel, &away.anchor, window, cx);
                } else {
                    self.put_out(panel, away.place, away.anchor, window, cx);
                }
            }
        }
    }

    /// The arrangement of a first start. What is in the panels stays; one that isn't part of it closes.
    pub fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let known: Vec<_> = self.panels(cx).collect();
        for mut out in std::mem::take(&mut self.out) {
            self.close_window(&mut out, cx);
        }
        self.flyout = None;
        let take = |id: &str, window: &mut Window, cx: &mut Context<Self>| {
            let open = known.iter().find(|p| p.read(cx).id == id).cloned();
            let panel = open.unwrap_or_else(|| DockPanel::open(id, &Value::Null, window, cx));
            self.adopt(&panel, cx);
            panel
        };
        let mut parts = Vec::new();
        let mut hidden = Vec::new();
        for part in &self.start.clone() {
            let panels: Vec<_> = part.panels.iter().map(|id| take(id, window, cx)).collect();
            if part.hidden {
                hidden.extend(panels.into_iter().map(|p| (p, part.area, part.size)));
            } else {
                parts.push((part.area, part.size, panels));
            }
        }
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
                    (_, Some((_, size, _))) => {
                        let tabs = tabs(cx);
                        area.set_dock(one.placement(), tabs, window, cx);
                        area.set_dock_size(one.placement(), px(*size), window, cx);
                    }
                    (_, None) => area.remove_dock(one.placement(), window, cx),
                }
            }
        });
        for (panel, area, size) in hidden {
            let anchor = Anchor {
                area,
                sizes: vec![size],
                width: matches!(area, Area::Left | Area::Right).then_some(size),
                active: true,
                ..Default::default()
            };
            self.put_out(panel, Away::Hidden, anchor, window, cx);
        }
        cx.emit(Changed);
        cx.notify();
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
            dock: self.area.read(cx).dump(cx),
            away: away.collect(),
        };
        serde_json::to_value(saved).unwrap_or_else(|e| {
            // Maps with text for keys always become JSON. Without a value the next start shows the first arrangement.
            log::error!("the arrangement of the panels can't be written: {e}");
            Value::Null
        })
    }

    fn adopt(&self, panel: &Entity<DockPanel>, cx: &mut Context<Self>) {
        let dock = cx.entity().downgrade();
        panel.update(cx, |panel, _| panel.dock = dock);
    }

    fn docked(&self, cx: &App) -> Vec<Entity<DockPanel>> {
        let area = self.area.read(cx);
        let trees = Area::ALL.iter().filter_map(|a| area.layout(a.placement()));
        let ids = trees.flat_map(|tree| tree.panels().collect::<Vec<_>>());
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

    /// Shows a panel where it is, and opens it in the middle when it is closed.
    pub fn show(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        match self.place(id, cx) {
            Place::Closed => {
                let panel = DockPanel::open(id, &Value::Null, window, cx);
                self.adopt(&panel, cx);
                self.area.update(cx, |area, cx| {
                    area.add_panel_view(panel_handle(panel), DockPlacement::Center, None, window, cx);
                });
                self.show(id, window, cx);
            }
            Place::Docked => {
                let Some(panel) = self.panel(id, cx) else { return };
                let pid = PanelId::from(panel.entity_id());
                self.area.update(cx, |area, cx| {
                    let part = Area::of(pid, area).unwrap_or_default().placement();
                    if part != DockPlacement::Center && !area.is_dock_open(part) {
                        area.toggle_dock(part, window, cx);
                    }
                    area.select_panel(pid, window, cx);
                });
                window.focus(&panel.focus_handle(cx), cx);
            }
            Place::Hidden => {
                self.flyout = Some(id.to_owned().into());
                self.focus(id, window, cx);
            }
            Place::Floating => {
                // The last one stands over the others.
                if let Some(at) = self.out.iter().position(|o| o.panel.read(cx).id == id) {
                    let out = self.out.remove(at);
                    self.out.push(out);
                }
                self.focus(id, window, cx);
            }
            Place::PoppedOut => {
                if let Some(window) = self.window(id, cx) {
                    // One that closes just now docks its panel.
                    let _ = window.update(cx, |_, window, _| window.activate_window());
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

    /// Puts an open panel at another place. Nothing happens to one that isn't open, or when as many panels have a window as may.
    pub fn put(&mut self, id: &str, to: Place, window: &mut Window, cx: &mut Context<Self>) {
        let from = self.place(id, cx);
        if from == to || from == Place::Closed || (to == Place::PoppedOut && self.is_full()) {
            return;
        }
        let Some((panel, anchor)) = self.take(id, window, cx) else { return };
        match to {
            Place::Docked => self.dock(&panel, &anchor, window, cx),
            Place::Floating => self.put_out(panel, Away::Floating { spot: FLOATS }, anchor, window, cx),
            Place::Hidden => self.put_out(panel, Away::Hidden, anchor, window, cx),
            Place::PoppedOut => {
                let place = Away::PoppedOut {
                    bounds: None,
                    display: None,
                };
                self.put_out(panel, place, anchor, window, cx);
            }
            Place::Closed => {}
        }
        if matches!(to, Place::Docked | Place::Floating) {
            self.focus(id, window, cx);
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
        let names: Vec<_> = self
            .docked(cx)
            .iter()
            .map(|p| (PanelId::from(p.entity_id()), p.read(cx).id.to_string()))
            .collect();
        let name = |wanted: PanelId| names.iter().find(|(id, _)| *id == wanted).map(|(_, name)| name.clone());
        let anchor = tree::anchor(panel.entity_id().into(), self.area.read(cx), cx, name);
        self.area.update(cx, |area, cx| area.remove_panel(panel.clone(), window, cx));
        Some((panel, anchor))
    }

    fn close_window(&self, out: &mut Out, cx: &mut Context<Self>) {
        if let Some(window) = out.window.take() {
            windows::close_window(window, cx);
        }
    }

    fn put_out(&mut self, panel: Entity<DockPanel>, place: Away, anchor: Anchor, window: &Window, cx: &mut Context<Self>) {
        self.adopt(&panel, cx);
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
            let size = was.sizes.first().copied().map(px);
            area.add_panel_view(panel_handle(panel.clone()), part.placement(), size, window, cx);
            let Some(target) = target else { return };
            area.move_panel(pid, target, window, cx);
            if alone && let Some(node) = tree::split_around(area, pid, was.sizes.len()) {
                area.set_split_sizes(node, was.sizes.iter().copied().map(px).collect(), window, cx);
            }
        });
    }

    fn drag_to(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = &self.drag else { return };
        let (dx, dy) = (f32::from(at.x - drag.from.x), f32::from(at.y - drag.from.y));
        let spot = if drag.resize {
            Spot {
                w: drag.spot.w + dx,
                h: drag.spot.h + dy,
                ..drag.spot
            }
        } else {
            Spot {
                x: drag.spot.x + dx,
                y: drag.spot.y + dy,
                ..drag.spot
            }
        };
        let spot = spot.within(self.area.read(cx).bounds().size);
        let id = drag.id.clone();
        if let Some(out) = self.out.iter_mut().find(|o| o.panel.read(cx).id == id) {
            out.place = Away::Floating { spot };
            cx.notify();
        }
    }

    fn drop(&mut self, cx: &mut Context<Self>) {
        if self.drag.take().is_none() {
            return;
        }
        cx.emit(Changed);
        cx.notify();
    }

    /// The title of a panel over the dock.
    fn title(&self, panel: &Entity<DockPanel>, place: Place, cx: &Context<Self>) -> gpui::Div {
        let theme = Theme::get(cx);
        let panel = panel.read(cx);
        let (dock, id) = (cx.entity().downgrade(), panel.id.clone());
        let to = |to, icon, off| away_button(&dock, &id, to, icon, off);
        let other = match place {
            Place::Floating => to(Place::Hidden, IconName::PanelRight, false),
            _ => to(Place::Floating, IconName::WindowRestore, false),
        };
        let selector = format!("title-{id}");
        div()
            .debug_selector(move || selector)
            .flex()
            .flex_none()
            .items_center()
            .gap(theme.space.s1)
            .h(px(TITLE))
            .pl(theme.space.s3)
            .pr(theme.space.s1)
            .bg(theme.colors.surface_2)
            .border_b_1()
            .border_color(theme.colors.hairline)
            .child(div().flex_1().min_w(px(0.0)).truncate().child(panel.name(cx)))
            .child(other)
            .child(to(Place::PoppedOut, IconName::ExternalLink, self.is_full()))
            .child(to(Place::Docked, IconName::PanelLeft, false))
    }

    fn floating(&self, out: &Out, spot: Spot, cx: &Context<Self>) -> impl IntoElement + use<> {
        let theme = Theme::get(cx);
        let id = out.panel.read(cx).id.clone();
        let spot = spot.within(self.area.read(cx).bounds().size);
        let grab = |resize: bool| {
            let id = id.clone();
            cx.listener(move |dock: &mut Self, event: &MouseDownEvent, _, cx| {
                dock.drag = Some(Drag {
                    id: id.clone(),
                    from: event.position,
                    spot,
                    resize,
                });
                cx.stop_propagation();
                cx.notify();
            })
        };
        let to_front = {
            let id = id.clone();
            cx.listener(move |dock: &mut Self, _: &MouseDownEvent, _, cx| {
                if let Some(at) = dock.out.iter().position(|o| o.panel.read(cx).id == id) {
                    let out = dock.out.remove(at);
                    dock.out.push(out);
                    cx.notify();
                }
            })
        };
        let (name, corner) = (format!("floating-{id}"), format!("resize-{id}"));
        div()
            .id(SharedString::from(name.clone()))
            .debug_selector(move || name)
            .absolute()
            .left(px(spot.x))
            .top(px(spot.y))
            .w(px(spot.w))
            .h(px(spot.h))
            .flex()
            .flex_col()
            .occlude()
            .overflow_hidden()
            .border_1()
            .border_color(theme.colors.border_strong)
            .bg(theme.colors.surface_1)
            .when(theme.look.contrast == Contrast::Standard, |d| d.shadow_lg())
            .capture_any_mouse_down(to_front)
            .child(
                self.title(&out.panel, Place::Floating, cx)
                    .cursor_move()
                    .on_mouse_down(MouseButton::Left, grab(false)),
            )
            .child(div().flex_1().min_h(px(0.0)).child(out.panel.clone()))
            .child(
                div()
                    .debug_selector(move || corner)
                    .absolute()
                    .right_0()
                    .bottom_0()
                    .size(px(14.0))
                    .cursor_nwse_resize()
                    .on_mouse_down(MouseButton::Left, grab(true)),
            )
    }

    fn flyout(&self, out: &Out, cx: &Context<Self>) -> impl IntoElement + use<> {
        let theme = Theme::get(cx);
        let width = out.anchor.width.filter(|w| w.is_finite()).unwrap_or(FLYOUT);
        let away = |dock: &mut Self, cx: &mut Context<Self>| {
            dock.flyout = None;
            cx.notify();
        };
        div()
            .id("flyout")
            .debug_selector(|| "flyout".into())
            .absolute()
            .right_0()
            .top_0()
            .bottom_0()
            .w(px(width.max(LEAST.0)))
            .max_w_full()
            .flex()
            .flex_col()
            .occlude()
            .bg(theme.colors.surface_1)
            .border_l_1()
            .border_color(theme.colors.border_strong)
            .when(theme.look.contrast == Contrast::Standard, |d| d.shadow_lg())
            .on_mouse_down_out(cx.listener(move |dock, event: &MouseDownEvent, _, cx| {
                let (at, area) = (event.position, dock.area.read(cx).bounds());
                // A click on its icon hides it by itself.
                if at.x < area.right() || at.y < area.top() || at.y > area.bottom() {
                    away(dock, cx);
                }
            }))
            .on_key_down(cx.listener(move |dock, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    away(dock, cx);
                }
            }))
            .child(self.title(&out.panel, Place::Hidden, cx))
            .child(div().flex_1().min_h(px(0.0)).child(out.panel.clone()))
    }

    /// The icons of the hidden panels.
    fn side(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let theme = Theme::get(cx);
        let hidden = self.out.iter().filter(|o| o.place == Away::Hidden).map(|out| {
            let panel = out.panel.read(cx);
            let id = panel.id.clone();
            IconButton::new(SharedString::from(format!("hidden-{id}")), panel.icon(), panel.name(cx))
                .chosen(self.flyout.as_ref() == Some(&id))
                .on_click(cx.listener(move |dock, _, window, cx| {
                    if dock.flyout.take_if(|f| *f == id).is_none() {
                        dock.show(&id, window, cx);
                    }
                    cx.notify();
                }))
        });
        let hidden: Vec<_> = hidden.collect();
        (!hidden.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .flex_none()
                .items_center()
                .gap(theme.space.s1)
                .py(theme.space.s1)
                .w(px(34.0))
                .h_full()
                .bg(theme.colors.surface_1)
                .border_l_1()
                .border_color(theme.colors.hairline)
                .children(hidden)
        })
    }
}

impl Render for Dock {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let floating: Vec<_> = self
            .out
            .iter()
            .filter_map(|out| match out.place {
                Away::Floating { spot } => Some(self.floating(out, spot, cx)),
                _ => None,
            })
            .collect();
        let flyout = self.flyout.as_ref().and_then(|id| self.out(id, cx)).map(|out| self.flyout(out, cx));
        // Over everything while a panel is dragged: other panels would take the pointer. The window hears the pointer also outside itself.
        let drag = self.drag.is_some().then(|| {
            let dock = cx.entity();
            let hear = canvas(
                |_, _, _| (),
                move |_, (), window, _| {
                    let moved = dock.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture {
                            moved.update(cx, |dock, cx| match event.pressed_button {
                                Some(_) => dock.drag_to(event.position, cx),
                                // The button went up where nobody heard it.
                                None => dock.drop(cx),
                            });
                        }
                    });
                    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture {
                            dock.update(cx, Self::drop);
                        }
                    });
                },
            );
            div().absolute().inset_0().occlude().child(hear)
        });
        div()
            .relative()
            .flex()
            .size_full()
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .overflow_hidden()
                    .child(self.area.clone())
                    .children(floating)
                    .children(flyout),
            )
            .children(self.side(cx))
            .children(drag)
    }
}
