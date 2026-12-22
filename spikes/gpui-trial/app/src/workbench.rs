//! The workbench: the Kit's dock, and beside it what the Kit's saved layout has no place for: floating, auto-hidden and
//! popped-out views. A view is one entity wherever it is, so its state moves with it.

use crate::commands::{AUTO_HIDE, Command, DOCK, FLOAT, POP_OUT};
use crate::panel::{VIEWS, WorkPanel, move_menu, view_spec};
use crate::screen;
use crate::theme::{STATUS_BAR, pd};
use gpui::{
    AnyWindowHandle, App, AppContext, Axis, Context, Entity, EventEmitter, InteractiveElement, IntoElement, MouseButton, MouseMoveEvent,
    MouseUpEvent, ParentElement, Pixels, Point, Render, SharedString, Styled, Subscription, TaskExt, Window, WindowOptions, div,
    prelude::FluentBuilder, px, size,
};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dock::{
    DockArea, DockAreaState, DockEvent, DockLayout, DockPlacement, DockSkin, InsertTarget, NodeId, PaneNode, PaneRef, PanelId, PanelStyle,
    panel_handle,
};
use gpui_kit::component::menu::DropdownMenu;
use gpui_kit::component::{Icon, IconName, Placement, Sizable, TitleBar, h_flex, v_flex};
use paddock_panels::place::place;
use paddock_window::bounds::SavedBounds;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The version of [`Saved`]; another one opens the default layout.
pub const VERSION: u32 = 1;

/// Where a docked view was, so that it can go back there.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Anchor {
    area: Area,
    /// The other views in its tab group, and its place among them.
    tabs: Vec<String>,
    index: usize,
    active: bool,
    /// When it was alone in its group: the views of the part beside it, and on which side of that part it was.
    beside: Vec<String>,
    side: Option<Side>,
    /// The sizes of the split it was in (logical px), itself included, or the size of its dock.
    sizes: Vec<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Area {
    #[default]
    Center,
    Left,
    Right,
    Bottom,
}

const AREAS: [(Area, DockPlacement); 4] = [
    (Area::Center, DockPlacement::Center),
    (Area::Left, DockPlacement::Left),
    (Area::Right, DockPlacement::Right),
    (Area::Bottom, DockPlacement::Bottom),
];

impl Area {
    fn placement(self) -> DockPlacement {
        AREAS.iter().find(|(a, _)| *a == self).map_or(DockPlacement::Center, |(_, p)| *p)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

impl Side {
    fn placement(self) -> Placement {
        match self {
            Side::Left => Placement::Left,
            Side::Right => Placement::Right,
            Side::Top => Placement::Top,
            Side::Bottom => Placement::Bottom,
        }
    }
}

/// A view inside the main window, above the dock (logical px from the dock's corner).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Where a view is when it is not docked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum Away {
    Floating {
        frame: Frame,
    },
    AutoHidden,
    PoppedOut {
        bounds: Option<SavedBounds>,
        display: Option<String>,
    },
}

/// A view out of the dock, as saved: the panel's own part and the way back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedAway {
    pub place: Away,
    pub panel: Value,
    #[serde(default)]
    pub anchor: Anchor,
}

/// The saved workbench: the Kit's layout as it is, and our views around it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Saved {
    pub version: u32,
    pub dock: DockAreaState,
    #[serde(default)]
    pub away: Vec<SavedAway>,
}

struct Out {
    panel: Entity<WorkPanel>,
    place: Away,
    anchor: Anchor,
    window: Option<AnyWindowHandle>,
}

/// The layout changed: save it.
pub struct Changed;

pub struct Workbench {
    dock: Entity<DockArea>,
    out: Vec<Out>,
    /// The auto-hidden view that is shown over the dock right now.
    flyout: Option<&'static str>,
    /// The floating view being moved or resized: its view, the pointer's start, the frame then, and whether it is resized.
    drag: Option<(&'static str, Point<Pixels>, Frame, bool)>,
    host: AnyWindowHandle,
    take_focus: bool,
    _dock_events: Subscription,
}

impl EventEmitter<Changed> for Workbench {}

fn views_of(node: &PaneNode) -> Vec<PanelId> {
    let mut found = Vec::new();
    node.walk(&mut |n| {
        if let PaneRef::Tabs { panels, .. } = n.kind() {
            found.extend_from_slice(panels);
        }
    });
    found
}

impl Workbench {
    /// Opens the saved workbench, or the default one.
    pub fn new(saved: Option<Saved>, take_focus: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (dock, skin) = DockSkin::dock_area("workbench", Some(VERSION as usize), window, cx);
        skin.set_panel_style(PanelStyle::TabBar, cx);
        let events = cx.subscribe(&dock, |_, _, e: &DockEvent, cx| {
            if matches!(e, DockEvent::LayoutChanged) {
                cx.emit(Changed);
                cx.notify();
            }
        });
        let mut this = Self {
            dock,
            out: vec![],
            flyout: None,
            drag: None,
            host: window.window_handle(),
            take_focus,
            _dock_events: events,
        };
        match saved {
            Some(s) if s.version == VERSION => this.load(s, window, cx),
            _ => this.reset(window, cx),
        }
        this
    }

    fn load(&mut self, saved: Saved, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(e) = self.dock.update(cx, |d, cx| d.load(saved.dock, window, cx)) {
            log::warn!("the saved layout was not used: {e}");
            return self.reset(window, cx);
        }
        for away in saved.away {
            let id = away.panel["view"].as_str().unwrap_or_default().to_string();
            // A view this build does not know, or one the dock already shows, is left out.
            if self.panel(&id, cx).is_some() {
                continue;
            }
            if let Some(panel) = WorkPanel::open(&id, &away.panel["state"], window, cx) {
                self.put_away(panel, away.place, away.anchor, window, cx);
            }
        }
    }

    /// The layout of a first start. Views that exist keep their state.
    pub fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut panels = Vec::new();
        for v in VIEWS {
            let known = self.panel(v.id, cx);
            panels.push(known.or_else(|| WorkPanel::open(v.id, &Value::Null, window, cx)));
        }
        for o in std::mem::take(&mut self.out) {
            Self::close_window(o.window, cx);
        }
        let mut take = |id: &str| {
            panels
                .iter_mut()
                .find(|p| p.as_ref().is_some_and(|p| p.read(cx).spec.id == id))
                .and_then(Option::take)
        };
        let (explorer, overview, live) = (take("explorer"), take("overview"), take("live"));
        let (notes, output, inspector) = (take("notes"), take("output"), take("inspector"));
        let tabs = |views: Vec<Option<Entity<WorkPanel>>>, cx: &App| {
            views
                .into_iter()
                .flatten()
                .fold(DockLayout::tabs(), |t, p| t.panel_view(panel_handle(p), cx))
                .active_index(0)
        };
        self.dock.update(cx, |d, cx| {
            // Docks first: a view must leave its old place before it stands in a new one.
            let center = DockLayout::h_split().child(tabs(vec![overview, live], cx), None);
            d.set_center(center, window, cx);
            d.set_dock(DockPlacement::Left, tabs(vec![explorer], cx), window, cx);
            d.set_dock(DockPlacement::Bottom, tabs(vec![output, notes], cx), window, cx);
            d.set_dock_size(DockPlacement::Left, px(240.0), window, cx);
            d.set_dock_size(DockPlacement::Bottom, px(190.0), window, cx);
        });
        if let Some(p) = inspector {
            self.put_away(
                p,
                Away::AutoHidden,
                Anchor {
                    area: Area::Right,
                    sizes: vec![280.0],
                    ..Default::default()
                },
                window,
                cx,
            );
        }
        cx.emit(Changed);
        cx.notify();
    }

    /// The layout and every view's state, to save.
    pub fn save(&self, cx: &App) -> Saved {
        let away = self.out.iter().map(|o| SavedAway {
            place: o.place.clone(),
            panel: o.panel.read(cx).save(cx),
            anchor: o.anchor.clone(),
        });
        Saved {
            version: VERSION,
            dock: self.dock.read(cx).dump(cx),
            away: away.collect(),
        }
    }

    fn docked(&self, cx: &App) -> Vec<Entity<WorkPanel>> {
        let dock = self.dock.read(cx);
        let trees = AREAS.iter().filter_map(|(_, p)| dock.layout(*p));
        let ids = trees.flat_map(|t| t.panels().collect::<Vec<_>>());
        ids.filter_map(|id| dock.panel(id)?.view().downcast::<WorkPanel>().ok()).collect()
    }

    /// The open view `id`, wherever it is.
    pub fn panel(&self, id: &str, cx: &App) -> Option<Entity<WorkPanel>> {
        let out = self.out.iter().map(|o| o.panel.clone());
        out.chain(self.docked(cx)).find(|p| p.read(cx).spec.id == id)
    }

    /// Where a view is, in words (`dock`, `floating`, `auto-hidden`, `popped-out`, or `closed`).
    pub fn where_is(&self, id: &str, cx: &App) -> &'static str {
        match self.out.iter().find(|o| o.panel.read(cx).spec.id == id).map(|o| &o.place) {
            Some(Away::Floating { .. }) => "floating",
            Some(Away::AutoHidden) => "auto-hidden",
            Some(Away::PoppedOut { .. }) => "popped-out",
            None if self.panel(id, cx).is_some() => "dock",
            None => "closed",
        }
    }

    pub fn dock(&self) -> &Entity<DockArea> {
        &self.dock
    }

    /// The windows of the popped-out views.
    pub fn windows(&self) -> Vec<AnyWindowHandle> {
        self.out.iter().filter_map(|o| o.window).collect()
    }

    pub fn window_of(&self, id: &str, cx: &App) -> Option<AnyWindowHandle> {
        self.out.iter().find(|o| o.panel.read(cx).spec.id == id)?.window
    }

    /// Runs a view command (`view.pop-out:live`); false when it is not one of ours.
    pub fn run(&mut self, command: &str, view: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let floating = Away::Floating {
            frame: Frame {
                x: 160.0,
                y: 80.0,
                w: 420.0,
                h: 260.0,
            },
        };
        match command {
            crate::commands::SHOW_VIEW => self.show(view, window, cx),
            DOCK => self.dock_back(view, window, cx),
            POP_OUT => self.move_out(
                view,
                Away::PoppedOut {
                    bounds: None,
                    display: None,
                },
                window,
                cx,
            ),
            FLOAT => self.move_out(view, floating, window, cx),
            AUTO_HIDE => self.move_out(view, Away::AutoHidden, window, cx),
            crate::commands::SPLIT => self.split(view, window, cx),
            _ => return false,
        }
        true
    }

    /// Brings a view to the front where it is; a closed one opens in the centre.
    fn show(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(spec) = view_spec(id) else { return };
        match self.where_is(id, cx) {
            "closed" => {
                if let Some(p) = WorkPanel::open(id, &Value::Null, window, cx) {
                    self.dock.update(cx, |d, cx| {
                        d.add_panel_view(panel_handle(p), DockPlacement::Center, None, window, cx)
                    });
                }
            }
            "dock" => {
                if let Some(p) = self.panel(id, cx) {
                    let area = self.area_of(p.entity_id().into(), cx);
                    self.dock.update(cx, |d, cx| {
                        if !d.is_dock_open(area.placement()) && area != Area::Center {
                            d.toggle_dock(area.placement(), window, cx);
                        }
                        d.select_panel(p.entity_id().into(), window, cx);
                    });
                }
            }
            "auto-hidden" => self.flyout = if self.flyout == Some(spec.id) { None } else { Some(spec.id) },
            _ => {
                if let Some(w) = self.window_of(id, cx).filter(|_| self.take_focus) {
                    let _ = w.update(cx, |_, w, _| w.activate_window());
                }
            }
        }
        cx.notify();
    }

    fn area_of(&self, panel: PanelId, cx: &App) -> Area {
        let dock = self.dock.read(cx);
        let holds = |p: DockPlacement| dock.layout(p).is_some_and(|t| t.find_panel_node(panel).is_some());
        AREAS.iter().find(|(_, p)| holds(*p)).map_or(Area::Center, |(a, _)| *a)
    }

    /// Splits the group a docked view is in and puts the view on its right.
    fn split(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.panel(id, cx).filter(|_| self.where_is(id, cx) == "dock") else {
            return;
        };
        let panel = PanelId::from(p.entity_id());
        let placement = self.area_of(panel, cx).placement();
        self.dock.update(cx, |d, cx| {
            let node = d.layout(placement).and_then(|t| t.find_panel_node(panel));
            if let Some(node) = node {
                d.split_at(node, panel, Placement::Right, window, cx);
            }
        });
    }

    fn names(&self, ids: &[PanelId], cx: &App) -> Vec<String> {
        let dock = self.dock.read(cx);
        let name = |id: &PanelId| Some(dock.panel(*id)?.view().downcast::<WorkPanel>().ok()?.read(cx).spec.id.to_string());
        ids.iter().filter_map(name).collect()
    }

    /// Notes where a docked view is.
    fn anchor(&self, panel: PanelId, cx: &App) -> Anchor {
        let dock = self.dock.read(cx);
        let area = self.area_of(panel, cx);
        let mut anchor = Anchor {
            area,
            ..Default::default()
        };
        let Some(tree) = dock.layout(area.placement()) else { return anchor };
        let Some(node) = tree.find_panel_node(panel) else { return anchor };
        if let Some(PaneRef::Tabs { panels, active_ix }) = tree.find_node(node).map(PaneNode::kind) {
            anchor.index = panels.iter().position(|p| *p == panel).unwrap_or(0);
            anchor.active = active_ix == anchor.index;
            let others: Vec<_> = panels.iter().copied().filter(|p| *p != panel).collect();
            anchor.tabs = self.names(&others, cx);
        }
        if !anchor.tabs.is_empty() {
            return anchor;
        }
        if let Some(size) = dock.dock_size(area.placement()) {
            anchor.sizes = vec![size.into()];
        }
        // Alone in its group: remember the neighbour in the split around it.
        let saved = dock.dump(cx);
        let mut found = None;
        let root = match area {
            Area::Center => Some(&saved.center),
            Area::Left => saved.left_dock.as_ref().map(|d| d.panel()),
            Area::Right => saved.right_dock.as_ref().map(|d| d.panel()),
            Area::Bottom => saved.bottom_dock.as_ref().map(|d| d.panel()),
        };
        tree.root().walk(&mut |n| {
            if let PaneRef::Split { axis, children, .. } = n.kind()
                && let Some(ix) = children.iter().position(|c| c.id() == node)
                && children.len() > 1
            {
                let (neighbour, before) = if ix == 0 { (1, true) } else { (ix - 1, false) };
                let side = match (axis, before) {
                    (Axis::Horizontal, true) => Side::Left,
                    (Axis::Horizontal, false) => Side::Right,
                    (Axis::Vertical, true) => Side::Top,
                    (Axis::Vertical, false) => Side::Bottom,
                };
                found = Some((views_of(&children[neighbour]), side));
            }
        });
        if let Some((beside, side)) = found {
            anchor.beside = self.names(&beside, cx);
            anchor.side = Some(side);
            // The dump has the sizes on the screen; the tree only those of the last drag.
            anchor.sizes = root
                .and_then(|r| sizes_around(r, self.names(&[panel], cx).first()?))
                .unwrap_or_default();
        }
        anchor
    }

    /// Takes a view out of the dock, or from where it is, and puts it at `place`.
    fn move_out(&mut self, id: &str, place: Away, window: &mut Window, cx: &mut Context<Self>) {
        let Some((panel, anchor)) = self.take(id, window, cx) else { return };
        self.put_away(panel, place, anchor, window, cx);
        cx.emit(Changed);
        cx.notify();
    }

    fn take(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> Option<(Entity<WorkPanel>, Anchor)> {
        if self.flyout.is_some_and(|f| f == id) {
            self.flyout = None;
        }
        if let Some(ix) = self.out.iter().position(|o| o.panel.read(cx).spec.id == id) {
            let o = self.out.remove(ix);
            Self::close_window(o.window, cx);
            return Some((o.panel, o.anchor));
        }
        let panel = self.panel(id, cx)?;
        let anchor = self.anchor(panel.entity_id().into(), cx);
        self.dock.update(cx, |d, cx| d.remove_panel(panel.clone(), window, cx));
        Some((panel, anchor))
    }

    fn close_window(window: Option<AnyWindowHandle>, cx: &mut App) {
        if let Some(w) = window {
            // Later, because the command may come from that very window.
            cx.defer(move |cx| {
                let _ = w.update(cx, |_, w, _| w.remove_window());
            });
        }
    }

    fn put_away(&mut self, panel: Entity<WorkPanel>, place: Away, anchor: Anchor, window: &mut Window, cx: &mut Context<Self>) {
        self.out.push(Out {
            panel: panel.clone(),
            place: place.clone(),
            anchor,
            window: None,
        });
        if let Away::PoppedOut { bounds, display } = place {
            let host = screen::rect(window.bounds());
            let screen = if bounds.is_some() {
                screen::saved(display.as_deref(), cx)
            } else {
                screen::of_window(window, cx)
            };
            let monitors: Vec<_> = screen.iter().map(|s| s.monitor).collect();
            let at = place_out(bounds, host, &monitors);
            let options = WindowOptions {
                window_bounds: Some(at),
                display_id: screen.map(|s| s.id),
                focus: self.take_focus,
                window_min_size: Some(size(px(240.0), px(160.0))),
                ..TitleBar::window_options()
            };
            let (bench, id) = (cx.entity(), panel.read(cx).spec.id);
            // Later: this workbench is being changed, and the new window asks it.
            cx.defer(move |cx| {
                crate::screen::open_window(options, cx, move |window, cx| {
                    let handle = window.window_handle();
                    window.set_window_title(&panel.read(cx).title_text());
                    let still_out = bench.update(cx, |b, cx| {
                        let out = b.out.iter_mut().find(|o| o.panel.read(cx).spec.id == id);
                        out.map(|o| o.window = Some(handle)).is_some()
                    });
                    if !still_out {
                        window.remove_window();
                    }
                    let back = bench.clone();
                    window.on_window_should_close(cx, move |window, cx| {
                        // Closing the window docks its view again.
                        if crate::dialogs::focus_blocking(window.window_handle().window_id(), cx) {
                            return false;
                        }
                        // The system closes the window; from here on it is no longer the view's.
                        let host = back.update(cx, |b, cx| {
                            b.out
                                .iter_mut()
                                .filter(|o| o.panel.read(cx).spec.id == id)
                                .for_each(|o| o.window = None);
                            b.host
                        });
                        let back = back.clone();
                        cx.defer(move |cx| {
                            // Without a main window there is no dock: the view was saved as popped out.
                            let _ = host.update(cx, |_, w, cx| back.update(cx, |b, cx| b.dock_back(id, w, cx)));
                        });
                        true
                    });
                    cx.new(|cx| {
                        note_place(&bench, id, window, cx);
                        let bench = bench.clone();
                        let moved = cx.observe_window_bounds(window, move |_, window, cx| note_place(&bench, id, window, cx));
                        PopOutView { panel, _moved: moved }
                    })
                })
                .detach_and_log_err(cx);
            });
        }
    }

    /// Puts a view back where it was in the dock, as far as that place still exists.
    fn dock_back(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.where_is(id, cx) == "dock" {
            return;
        }
        let Some((panel, a)) = self.take(id, window, cx) else { return };
        let pid = PanelId::from(panel.entity_id());
        let size = a.sizes.first().copied().map(px);
        let docked: Vec<(PanelId, &str)> = self.docked(cx).iter().map(|p| (p.entity_id().into(), p.read(cx).spec.id)).collect();
        let ids = |names: &[String]| -> Vec<PanelId> {
            docked
                .iter()
                .filter(|(_, n)| names.iter().any(|x| x == n))
                .map(|(i, _)| *i)
                .collect()
        };
        let (tabs, beside) = (ids(&a.tabs), ids(&a.beside));
        self.dock.update(cx, |d, cx| {
            let find = |d: &DockArea, views: &[PanelId]| AREAS.iter().find_map(|(_, p)| smallest(d.layout(*p)?.root(), views));
            let target = if let Some(node) = find(d, &tabs) {
                Some((
                    InsertTarget::Tabs {
                        node,
                        ix: Some(a.index),
                        activate: a.active,
                    },
                    false,
                ))
            } else if let (Some(node), Some(side)) = (find(d, &beside), a.side) {
                Some((
                    InsertTarget::Split {
                        node,
                        placement: side.placement(),
                        size: None,
                    },
                    true,
                ))
            } else {
                None
            };
            let area = if target.is_some() {
                DockPlacement::Center
            } else {
                a.area.placement()
            };
            d.add_panel_view(panel_handle(panel), area, size, window, cx);
            if let Some((target, split)) = target {
                d.move_panel(pid, target, window, cx);
                if split
                    && let Some(node) = AREAS
                        .iter()
                        .find_map(|(_, p)| split_around(d.layout(*p)?.root(), pid, a.sizes.len()))
                {
                    d.set_split_sizes(node, a.sizes.iter().copied().map(px).collect(), window, cx);
                }
            }
        });
        cx.emit(Changed);
        cx.notify();
    }

    fn drag_to(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some((id, from, start, resize)) = self.drag else { return };
        let (dx, dy) = (f32::from(at.x - from.x), f32::from(at.y - from.y));
        let area = self.dock.read(cx).bounds().size;
        let (aw, ah) = (f32::from(area.width), f32::from(area.height));
        let Some(o) = self.out.iter_mut().find(|o| o.panel.read(cx).spec.id == id) else {
            return;
        };
        if let Away::Floating { frame } = &mut o.place {
            *frame = if resize {
                Frame {
                    w: (start.w + dx).max(200.0),
                    h: (start.h + dy).max(120.0),
                    ..start
                }
            } else {
                // The title stays in reach.
                Frame {
                    x: (start.x + dx).clamp(0.0, (aw - 80.0).max(0.0)),
                    y: (start.y + dy).clamp(0.0, (ah - 28.0).max(0.0)),
                    ..start
                }
            };
            cx.notify();
        }
    }

    fn header(&self, panel: &Entity<WorkPanel>, cx: &Context<Self>) -> gpui::Stateful<gpui::Div> {
        let t = pd(cx);
        let id = panel.read(cx).spec.id;
        h_flex()
            .id(SharedString::from(format!("header-{id}")))
            .debug_selector(move || format!("header-{id}"))
            .h(px(28.0))
            .flex_shrink_0()
            .px_2()
            .gap_1()
            .justify_between()
            .bg(t.surface_2)
            .child(div().flex_1().child(panel.read(cx).title_text()))
            .child(
                Button::new("panel-menu")
                    .icon(IconName::Ellipsis)
                    .ghost()
                    .xsmall()
                    .dropdown_menu(move |menu, _, _| move_menu(menu, id, false)),
            )
            .child(command_button("panel-dock", IconName::PanelLeft, format!("{DOCK}:{id}"), "Dock"))
    }

    fn overlay(&self, o: &Out, frame: Frame, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = pd(cx);
        let id = o.panel.read(cx).spec.id;
        let grab = move |resize: bool| {
            cx.listener(move |b: &mut Self, e: &gpui::MouseDownEvent, _, cx| {
                b.drag = Some((id, e.position, frame, resize));
                cx.stop_propagation();
                // The workbench follows the pointer from the next frame on.
                cx.notify();
            })
        };
        v_flex()
            .id(SharedString::from(format!("floating-{id}")))
            .debug_selector(move || format!("floating-{id}"))
            .absolute()
            .left(px(frame.x))
            .top(px(frame.y))
            .w(px(frame.w))
            .h(px(frame.h))
            .occlude()
            .rounded(px(10.0))
            .overflow_hidden()
            .border_1()
            .border_color(t.border_strong)
            .shadow_lg()
            .child(
                self.header(&o.panel, cx)
                    .cursor_move()
                    .on_mouse_down(MouseButton::Left, grab(false)),
            )
            .child(div().flex_1().min_h_0().child(o.panel.clone()))
            .child(
                div()
                    .id("resize")
                    .debug_selector(move || format!("resize-{id}"))
                    .absolute()
                    .right_0()
                    .bottom_0()
                    .size(px(14.0))
                    .cursor_nwse_resize()
                    .on_mouse_down(MouseButton::Left, grab(true)),
            )
    }
}

/// A small icon button that runs a command.
pub fn command_button(id: &'static str, icon: IconName, command: String, tip: &'static str) -> Button {
    Button::new(id)
        .icon(icon)
        .ghost()
        .xsmall()
        .tooltip(tip)
        .on_click(move |_, window, cx| window.dispatch_action(Box::new(Command::new(command.clone())), cx))
}

/// Where a window is now, to open it there again.
pub fn bounds_of(window: &Window) -> Option<SavedBounds> {
    let b = screen::rect(window.bounds());
    SavedBounds {
        x: b.x,
        y: b.y,
        width: b.width,
        height: b.height,
        scale: 1.0,
        maximized: false,
        fullscreen: false,
    }
    .sanitized()
}

/// Where a popped-out view opens: where it was, or beside the main window. Paddock's `place` adds a native title bar to the
/// height it is given; ours is inside the window, so it comes off first and goes on again.
fn place_out(
    bounds: Option<SavedBounds>,
    host: paddock_dialogs::placement::Rect,
    monitors: &[paddock_dialogs::placement::Monitor],
) -> gpui::WindowBounds {
    let bar = paddock_dialogs::placement::TITLE_BAR;
    let remembered = bounds.map(|b| SavedBounds {
        height: b.height - bar,
        ..b
    });
    let p = place(None, remembered, Some(host), monitors).placement;
    screen::window_bounds(p.x, p.y, p.width, p.height + bar)
}

/// The smallest part of the layout with one of `views` in it and, as far as they are still together, all of them.
fn smallest(root: &PaneNode, views: &[PanelId]) -> Option<NodeId> {
    if views.is_empty() {
        return None;
    }
    let mut best = None;
    root.walk(&mut |n| {
        let inside = views_of(n);
        if views.iter().all(|v| inside.contains(v)) {
            // Parts are visited from the outside in: the last one that holds them all is the smallest.
            best = Some(n.id());
        }
    });
    best
}

/// The split with `count` parts whose direct part is the group of `panel`.
fn split_around(root: &PaneNode, panel: PanelId, count: usize) -> Option<NodeId> {
    let mut found = None;
    root.walk(&mut |n| {
        if let PaneRef::Split { children, .. } = n.kind()
            && children.len() == count
            && children
                .iter()
                .any(|c| matches!(c.kind(), PaneRef::Tabs { panels, .. } if panels.contains(&panel)))
        {
            found = Some(n.id());
        }
    });
    found
}

/// The sizes of the split around the group of `view`, from a saved layout.
fn sizes_around(state: &gpui_kit::component::dock::PanelState, view: &str) -> Option<Vec<f32>> {
    use gpui_kit::component::dock::PanelInfo;
    let is_view = |p: &gpui_kit::component::dock::PanelState| matches!(&p.info, PanelInfo::Panel(v) if v["view"] == view);
    if let Some(sizes) = state.info.sizes()
        && state.children.iter().any(|group| group.children.iter().any(is_view))
    {
        return Some(sizes.iter().map(|s| f32::from(*s)).collect());
    }
    state.children.iter().find_map(|c| sizes_around(c, view))
}

impl Render for Workbench {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = pd(cx);
        let hidden: Vec<_> = self.out.iter().filter(|o| o.place == Away::AutoHidden).collect();
        let strip = (!hidden.is_empty()).then(|| {
            v_flex()
                .h_full()
                .w(px(32.0))
                .py_1()
                .items_center()
                .gap_1()
                .bg(t.surface_1)
                .border_l_1()
                .border_color(t.hairline)
                .children(hidden.iter().map(|o| {
                    let p = o.panel.read(cx);
                    let (id, title) = (p.spec.id, p.title_text());
                    // GPUI turns pictures, not text: the strip shows the icon, and the name as its tooltip.
                    Button::new(SharedString::from(format!("hidden-{id}")))
                        .icon(Icon::new(p.spec.icon.clone()))
                        .ghost()
                        .small()
                        .tooltip(title)
                        .on_click(cx.listener(move |b, _, window, cx| b.show(id, window, cx)))
                }))
        });
        let floating = self.out.iter().filter_map(|o| match o.place {
            Away::Floating { frame } => Some(self.overlay(o, frame, cx)),
            _ => None,
        });
        let flyout = hidden.iter().find(|o| Some(o.panel.read(cx).spec.id) == self.flyout).map(|o| {
            v_flex()
                .id("flyout")
                .debug_selector(|| "flyout".into())
                .absolute()
                .right_0()
                .top_0()
                .bottom_0()
                .w(px(300.0))
                .occlude()
                .bg(t.surface_1)
                .border_l_1()
                .border_color(t.border_strong)
                .shadow_lg()
                .child(self.header(&o.panel, cx))
                .child(div().flex_1().min_h_0().child(o.panel.clone()))
                .on_mouse_down_out(cx.listener(|b, _, _, cx| {
                    b.flyout = None;
                    cx.notify();
                }))
        });
        let area = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(self.dock.clone())
            .children(floating)
            .children(flyout);
        h_flex()
            .size_full()
            .items_start()
            .relative()
            .child(area)
            .children(strip)
            // Over everything while a floating view is moved: the view itself hides the workbench from the pointer.
            .when(self.drag.is_some(), |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .occlude()
                        .on_mouse_move(cx.listener(|b, e: &MouseMoveEvent, _, cx| b.drag_to(e.position, cx)))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|b, _: &MouseUpEvent, _, cx| {
                                b.drag = None;
                                cx.emit(Changed);
                                cx.notify();
                            }),
                        ),
                )
            })
            .max_h(window.viewport_size().height - px(STATUS_BAR))
    }
}

/// A view in a window of its own.
pub struct PopOutView {
    panel: Entity<WorkPanel>,
    _moved: Subscription,
}

/// Notes where the window of a popped-out view is.
fn note_place(bench: &Entity<Workbench>, id: &str, window: &Window, cx: &mut App) {
    let place = Away::PoppedOut {
        bounds: bounds_of(window),
        display: screen::uuid(window, cx),
    };
    bench.update(cx, |b, cx| {
        if let Some(o) = b.out.iter_mut().find(|o| o.panel.read(cx).spec.id == id) {
            o.place = place;
            cx.emit(Changed);
        }
    });
}

impl Render for PopOutView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = pd(cx);
        let (id, title) = (self.panel.read(cx).spec.id, self.panel.read(cx).title_text());
        v_flex()
            .size_full()
            .relative()
            .bg(t.surface_1)
            .text_color(t.text)
            .child(
                TitleBar::new()
                    .child(div().child(title))
                    .child(
                        h_flex()
                            .pr_2()
                            .child(command_button("panel-dock", IconName::PanelLeft, format!("{DOCK}:{id}"), "Dock")),
                    ),
            )
            .child(div().flex_1().min_h_0().child(self.panel.clone()))
            .children(crate::dialogs::shield(window, cx))
    }
}
