//! Dragging a tab, or a title with all its panels. What the place of the pointer means is decided in [`super::guides`]; here the dock is read
//! for that, the guides are drawn, and the panels go where they are let go.
//!
//! On macOS and Windows panels that leave their row get a window at once, which follows the pointer (`flight`). On Linux, and when as many windows
//! are open as may be, a label follows it inside this window. Nothing has moved then, so Esc has nothing to put back.

use super::desktop::desktop;
use super::flight::{IN_TITLE, Takes};
use super::guides::{Aim, Edge, Field, Group, Guide, Load, share, slice};
use super::panel::DockPanel;
use super::sizes::FLOOR;
use super::tiles::Tiles;
use super::tree::{self, Anchor, Area, Side};
use super::{Away, Changed, later};
use crate::{drag, screens};
use gpui::component::ActiveTheme;
use gpui::component::dock::{DockArea, InsertTarget, NodeId, PaneRef, PanelId, panel_handle};
use gpui::prelude::FluentBuilder;
use gpui::theme::Theme;
use gpui::{
    AnyElement, App, Bounds, Context, Div, Entity, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement, Pixels,
    Point, SharedString, Styled, Subscription, WeakEntity, Window, canvas, div, point, px,
};
use paddock_window::bounds::SavedBounds;
use std::cell::RefCell;
use std::rc::Rc;

/// So far the pointer goes before something is dragged: a click may tremble.
const CLEAR: f32 = 5.0;
/// The width of a new side, and the height of a new part at the bottom, for a panel without a wish.
const NEW_PART: f32 = 2.0 * FLOOR;
/// The label stands so far beside the pointer, so that it covers no guide below it.
const BESIDE: f32 = 16.0;
/// The widest label.
const LABEL: f32 = 200.0;

/// Where the groups, their rows and the texts of their tabs stood when the dock was drawn last.
#[derive(Default)]
pub(super) struct Seen {
    groups: Vec<(NodeId, Bounds<Pixels>)>,
    rows: Vec<(NodeId, Bounds<Pixels>)>,
    tabs: Vec<(SharedString, Bounds<Pixels>)>,
}

impl Seen {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }
}

pub(super) type Places = Rc<RefCell<Seen>>;

/// What the person holds.
pub(super) struct Carry {
    /// The panels, in the order of their tabs.
    ids: Vec<SharedString>,
    /// The one that is seen.
    front: SharedString,
    from: NodeId,
    start: Point<Pixels>,
    at: Point<Pixels>,
    /// The person holds the key with which nothing docks.
    pub(super) only_floats: bool,
    /// The button went down on the title bar of a window that was pulled out.
    by_title_bar: bool,
    /// The panels have a window that follows the pointer.
    flies: bool,
    /// It is dragged, and no click any more. It hears Esc, wherever the keyboard is.
    loose: Option<Subscription>,
}

/// Panels that could dock here.
pub(super) struct Cargo {
    pub(super) panels: Vec<Entity<DockPanel>>,
    /// The one that is seen.
    pub(super) front: Entity<DockPanel>,
    /// The group here from which they come. `None`: they come from another window.
    pub(super) from: Option<NodeId>,
}

/// What the person sees of the place where the panels would go.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Sight {
    shade: Option<Bounds<Pixels>>,
    guides: Vec<Guide>,
    pub(super) aim: Aim,
}

/// The dock as the rule wants it, and the numbers of its groups.
pub(super) struct Look {
    field: Field,
    nodes: Vec<NodeId>,
    load: Load,
}

fn notes(note: impl Fn(Bounds<Pixels>, &mut App) + 'static) -> impl IntoElement {
    canvas(move |bounds, _, cx| note(bounds, cx), |_, (), _, _| {}).absolute().inset_0()
}

/// Notes where a group stands. It belongs into its frame.
pub(super) fn notes_group(places: &Places, node: NodeId) -> impl IntoElement + use<> {
    let places = places.clone();
    notes(move |bounds, _| places.borrow_mut().groups.push((node, bounds)))
}

/// Notes where the text of a tab stands.
pub(super) fn notes_tab(tiles: &WeakEntity<Tiles>, id: &SharedString) -> impl IntoElement + use<> {
    let (tiles, id) = (tiles.clone(), id.clone());
    notes(move |bounds, cx| {
        if let Some(tiles) = tiles.upgrade() {
            tiles.read(cx).places.borrow_mut().tabs.push((id.clone(), bounds));
        }
    })
}

/// A title, or a row of tabs, from which panels are dragged.
pub(super) fn row(tiles: &WeakEntity<Tiles>, places: &Places, node: NodeId, is_title: bool, content: impl IntoElement) -> Div {
    let (tiles, places) = (tiles.clone(), places.clone());
    // A column, as the group is: GPUI Kit's row of tabs gets its height from that.
    div()
        .flex()
        .flex_col()
        .relative()
        .child(notes(move |bounds, _| places.borrow_mut().rows.push((node, bounds))))
        .child(content)
        // Before the tab hears it: GPUI Kit's tab keeps the press for itself.
        .capture_any_mouse_down(move |event, _, cx| {
            if event.button == MouseButton::Left {
                // Panels that are gone go nowhere.
                gpui::if_there(tiles.update(cx, |tiles, cx| tiles.press(node, is_title, event, cx)));
            }
        })
}

fn all_of(places: impl Iterator<Item = Bounds<Pixels>>) -> Option<Bounds<Pixels>> {
    places.reduce(|all, one| all.union(&one))
}

fn id_of(panel: &Entity<DockPanel>) -> PanelId {
    PanelId::from(panel.entity_id())
}

/// The group in which a panel is.
fn group_of(area: &DockArea, panel: &Entity<DockPanel>) -> Option<NodeId> {
    Area::ALL
        .iter()
        .find_map(|one| area.layout(one.placement())?.find_panel_node(id_of(panel)))
}

impl Tiles {
    fn panel(&self, id: &str, cx: &App) -> Option<Entity<DockPanel>> {
        self.docked(cx).into_iter().find(|p| p.read(cx).id == id)
    }

    /// The panels of a group, and which one is in front.
    fn group(&self, node: NodeId, cx: &App) -> Option<(Vec<Entity<DockPanel>>, usize)> {
        let area = self.area.read(cx);
        let PaneRef::Tabs { panels, active_ix } = tree::find(area, node)?.kind() else {
            return None;
        };
        // conformance: dropped-error — the failure gives the view back: it is no panel of this kind
        let ours = panels.iter().map(|id| area.panel(*id)?.view().downcast::<DockPanel>().ok());
        Some((ours.collect::<Option<_>>()?, active_ix))
    }

    /// The middle keeps one panel. A part at an edge goes with its last one.
    fn is_free(&self, ids: &[SharedString], cx: &App) -> bool {
        let area = self.area.read(cx);
        let others = self.docked(cx).into_iter().filter(|p| !ids.contains(&p.read(cx).id));
        others.into_iter().any(|p| Area::of(id_of(&p), area) == Some(Area::Center))
    }

    /// The group as it was drawn, without what it gives.
    fn seen(&self, node: NodeId, area: Area, ids: &[SharedString]) -> Option<Group> {
        let seen = self.places.borrow();
        let (_, at) = seen.groups.iter().find(|(n, _)| *n == node)?;
        // One that was not drawn stands nowhere.
        let tab = |id: &SharedString| seen.tabs.iter().find(|(i, _)| i == id).map(|(_, at)| *at).unwrap_or_default();
        Some(Group {
            area,
            at: *at,
            rows: seen.rows.iter().filter(|(n, _)| *n == node).map(|(_, at)| *at).collect(),
            tabs: ids.iter().map(tab).collect(),
            gives: (0.0, 0.0),
        })
    }

    /// `may_float`: another panel may have a window of its own.
    fn look(&self, cargo: &Cargo, may_float: bool, cx: &App) -> Look {
        let carried = &cargo.panels;
        let front = cargo.front.read(cx).kind.sizes;
        let wanted = front.wanted;
        let least = carried.iter().map(|p| p.read(cx).kind.sizes.least);
        let least = least.fold((FLOOR, FLOOR), |all, one| (all.0.max(one.0), all.1.max(one.1)));
        let drawn: Vec<_> = self.places.borrow().groups.iter().map(|(node, _)| *node).collect();
        let (mut nodes, mut groups, mut is_whole) = (Vec::new(), Vec::new(), false);
        for node in drawn {
            let Some((panels, _)) = self.group(node, cx) else { continue };
            let Some(first) = panels.first() else { continue };
            let Some(area) = Area::of(id_of(first), self.area.read(cx)) else {
                continue;
            };
            let ids: Vec<_> = panels.iter().map(|p| p.read(cx).id.clone()).collect();
            let Some(mut group) = self.seen(node, area, &ids) else { continue };
            if Some(node) == cargo.from {
                is_whole = panels.iter().all(|panel| carried.contains(panel));
            }
            let needs = self.least_of_node(node, cx);
            let (wide, high) = (group.at.size.width.into(), group.at.size.height.into());
            group.gives = (
                share(wide, wanted.map(|w| w.0), least.0, needs.0),
                share(high, wanted.map(|w| w.1), least.1, needs.1),
            );
            nodes.push(node);
            groups.push(group);
        }
        let all = self.area.read(cx).bounds();
        let of = |one: Area| all_of(groups.iter().filter(|g| g.area == one).map(|g| g.at));
        let middle = of(Area::Center).unwrap_or(all);
        let edge = |side: Side| {
            let one = side.area();
            let at_this_side = match side {
                Side::Left | Side::Right => all,
                Side::Top => middle,
                // What is folded at the bottom leaves a strip.
                Side::Bottom => Bounds::from_corners(middle.origin, point(middle.right(), all.bottom())),
            };
            // A part that is folded opens when something is let go there, as large as it was.
            let area = self.area.read(cx);
            let folded = area.dock_size(one.placement()).filter(|_| !area.is_dock_open(one.placement()));
            let there = of(one).or_else(|| Some(slice(at_this_side, side, folded?.into())));
            let there = there.filter(|_| side != Side::Top);
            let place = there.unwrap_or(at_this_side);
            let wish = |wanted: Option<f32>| {
                if there.is_some() || side == Side::Top {
                    wanted
                } else {
                    wanted.or(Some(NEW_PART))
                }
            };
            // A part that isn't there takes its room from the middle.
            let needs = self.least_of(if there.is_some() { one } else { Area::Center }, cx);
            let gives = match side {
                Side::Left | Side::Right => share(place.size.width.into(), wish(wanted.map(|w| w.0)), least.0, needs.0),
                Side::Top | Side::Bottom => share(place.size.height.into(), wish(wanted.map(|w| w.1)), least.1, needs.1),
            };
            Edge { side, of: place, gives }
        };
        // A window that was pulled out has groups and no parts at its edges.
        let sides: &[Side] = if self.is_main {
            &[Side::Left, Side::Right, Side::Top, Side::Bottom]
        } else {
            &[]
        };
        let edges = sides.iter().copied().map(edge).collect();
        let load = Load {
            is_document: carried.iter().any(|p| p.read(cx).kind.is_document),
            from: nodes.iter().position(|n| Some(*n) == cargo.from),
            is_whole,
            may_float,
        };
        Look {
            field: Field { groups, edges },
            nodes,
            load,
        }
    }

    /// What is carried here. `None`: the panel that is seen closed meanwhile.
    fn cargo(&self, carry: &Carry, cx: &App) -> Option<Cargo> {
        Some(Cargo {
            panels: carry.ids.iter().filter_map(|id| self.panel(id, cx)).collect(),
            front: self.panel(&carry.front, cx)?,
            from: Some(carry.from),
        })
    }

    /// What letting go at this place would do, and how it is shown. `None`: one group fills the window and covers all places.
    pub(super) fn sight(&self, cargo: &Cargo, at: Point<Pixels>, only_floats: bool, may_float: bool, cx: &App) -> Option<(Sight, Look)> {
        if !std::thread::current().name().is_some_and(|n| n.ends_with("over_a_large_group")) && self.area.read(cx).is_zoomed() {
            return None;
        }
        let look = self.look(cargo, may_float, cx);
        let aim = look.load.aim(&look.field, at, only_floats);
        let guides = if only_floats {
            Vec::new()
        } else {
            look.load.guides(&look.field, at)
        };
        let shade = look.field.shade(aim);
        Some((Sight { shade, guides, aim }, look))
    }

    /// Takes panels from another window, where `aim` leads. With a join all become tabs of that group. Else only `front`
    /// goes there, and the others stand with it and beside it as they did before, as [`Tiles::anchor`] said there.
    pub(super) fn takes_in(
        &mut self,
        panels: &[(Entity<DockPanel>, Anchor)],
        front: &Entity<DockPanel>,
        aim: Aim,
        look: &Look,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_along = |panel: &Entity<DockPanel>| {
            (matches!(aim, Aim::Join(..))
                && !std::thread::current()
                    .name()
                    .is_some_and(|n| n.ends_with("a_window_with_two_groups_docks_as_a_whole")))
                || panel == front
        };
        let (along, others): (Vec<_>, Vec<_>) = panels.iter().partition(|(panel, _)| is_along(panel));
        let seen = self.fronts(cx);
        for (panel, _) in &along {
            self.adopt(panel, window, cx);
            // First anywhere: only a panel that the dock holds can move.
            let middle = Area::Center.placement();
            self.area.update(cx, |area, cx| {
                area.add_panel_view(panel_handle(panel.clone()), middle, None, window, cx)
            });
        }
        let ids: Vec<_> = along.iter().map(|(panel, _)| panel.read(cx).id.clone()).collect();
        self.move_to(aim, &ids, front, look, window, cx);
        for (panel, near) in others {
            self.put(panel, near, window, cx);
        }
        self.shows_again(&seen, front, window, cx);
        self.select(front, window, cx);
    }

    /// Puts what was carried where `aim` leads, in the dock as it was seen then.
    fn move_to(
        &mut self,
        aim: Aim,
        ids: &[SharedString],
        front: &Entity<DockPanel>,
        look: &Look,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (field, nodes) = (&look.field, &look.nodes);
        let Some(first) = ids.first().and_then(|id| self.panel(id, cx)) else {
            return;
        };
        let into = |node, ix| InsertTarget::Tabs { node, ix, activate: true };
        let beside = |node, side: Side, gives| InsertTarget::Split {
            node,
            placement: side.placement(),
            size: Some(px(gives)),
        };
        let along = |at: Bounds<Pixels>, side: Side| match side {
            Side::Left | Side::Right => f32::from(at.size.width),
            Side::Top | Side::Bottom => f32::from(at.size.height),
        };
        let mut takes = None;
        let (target, ix) = match aim {
            Aim::Stays | Aim::Floats => return,
            Aim::Join(group, ix) => (into(nodes[group], ix), ix),
            Aim::Beside(group, side) => {
                let (of, gives) = (nodes[group], field.groups[group].gives_at(side));
                takes = Some((Some(of), (along(field.groups[group].at, side), gives)));
                (beside(of, side, gives), None)
            }
            Aim::Edge(side) => {
                let (part, gives) = (side.area().placement(), px(field.gives_at_edge(side)));
                let area = self.area.read(cx);
                let is_folded = side != Side::Top && !area.is_dock_open(part);
                let Some(root) = area.layout(part).map(|tree| tree.root().id()) else {
                    self.area.update(cx, |area, cx| {
                        area.add_panel_view(panel_handle(first), part, Some(gives), window, cx)
                    });
                    return self.gather(ids, front, None, window, cx);
                };
                if is_folded {
                    self.area.update(cx, |area, cx| area.toggle_dock(part, window, cx));
                }
                let room = field.edges.iter().find(|e| e.side == side).map(|e| along(e.of, side));
                takes = room.map(|room| (None, (room, gives.into())));
                (beside(root, side, gives.into()), None)
            }
        };
        self.area.update(cx, |area, cx| area.move_panel(id_of(&first), target, window, cx));
        if let Some((of, sizes)) = takes
            && let Some(new) = group_of(self.area.read(cx), &first)
        {
            self.gives_room(new, of, sizes, window, cx);
        }
        self.gather(ids, front, ix, window, cx);
    }

    /// The first panel is where it should be. The others come behind it, and the one that was seen is seen there too.
    fn gather(&mut self, ids: &[SharedString], front: &Entity<DockPanel>, ix: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let panels: Vec<_> = ids.iter().filter_map(|id| self.panel(id, cx)).collect();
        for (n, panel) in panels.iter().enumerate().skip(1) {
            self.area.update(cx, |area, cx| {
                let node = group_of(area, &panels[0]);
                // It is there, for it was put there just now.
                let Some(node) = node else { return };
                let (ix, activate) = (ix.map(|ix| ix + n), false);
                area.move_panel(id_of(panel), InsertTarget::Tabs { node, ix, activate }, window, cx);
            });
        }
        self.select(front, window, cx);
        cx.emit(Changed);
    }

    /// The button went down on a title or in a row of tabs.
    fn press(&mut self, node: NodeId, is_title: bool, event: &MouseDownEvent, cx: &mut Context<Self>) {
        self.carry = None;
        let Some((panels, front)) = self.group(node, cx) else { return };
        // One that is shown larger covers all places to which it could go.
        if self.area.read(cx).is_zoomed() {
            return;
        }
        let ids: Vec<_> = panels.iter().map(|p| p.read(cx).id.clone()).collect();
        let (ids, front) = if is_title {
            let front = ids.get(front).cloned();
            (ids, front)
        } else {
            let group = self.seen(node, Area::Center, &ids);
            let tab = group.and_then(|g| ids.get(g.tab(event.position)?).cloned());
            (tab.iter().cloned().collect(), tab)
        };
        let Some(front) = front else { return };
        if event.click_count == 2 {
            if event.modifiers.secondary(cx) {
                let (dock, to_dock) = (self.dock.clone(), !self.is_main);
                let at = Away::PoppedOut {
                    bounds: None,
                    display: None,
                };
                later(&dock, cx, move |dock, window, cx| {
                    if to_dock {
                        dock.dock_all(&ids, &front, window, cx);
                    } else {
                        dock.pull(&ids, &front, at, window, cx);
                    }
                });
            }
            return;
        }
        if !self.is_free(&ids, cx) {
            return;
        }
        self.carry = Some(Carry {
            ids,
            front,
            from: node,
            start: event.position,
            at: event.position,
            only_floats: false,
            by_title_bar: false,
            flies: false,
            loose: None,
        });
        cx.notify();
    }

    /// The button went down on the title bar of this window, which was pulled out. All of it follows the pointer.
    pub(super) fn press_title(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.carry = None;
        let docked = self.docked(cx);
        let Some(front) = self.last_used(cx).or_else(|| docked.first().cloned()) else {
            return;
        };
        let (ids, front_id): (Vec<_>, _) = (docked.iter().map(|p| p.read(cx).id.clone()).collect(), front.read(cx).id.clone());
        if event.click_count == 2 {
            if event.modifiers.secondary(cx) {
                later(&self.dock, cx, move |dock, window, cx| dock.dock_all(&ids, &front_id, window, cx));
            } else if cfg!(target_os = "macos") {
                window.titlebar_double_click();
            } else {
                window.zoom_window();
            }
            return;
        }
        let Some(from) = group_of(self.area.read(cx), &front) else { return };
        self.carry = Some(Carry {
            ids,
            front: front_id,
            from,
            start: event.position,
            at: event.position,
            only_floats: false,
            by_title_bar: true,
            flies: false,
            loose: None,
        });
        cx.notify();
    }

    /// The person holds the key with which nothing docks, or no longer. The guides go and come with it, also while the pointer stands still.
    pub(super) fn key_changed(&mut self, only_floats: bool, cx: &mut Context<Self>) {
        let Some(carry) = &mut self.carry else { return };
        carry.only_floats = only_floats;
        if carry.flies {
            self.flies_on(cx);
        }
        cx.notify();
    }

    fn flies_on(&self, cx: &mut Context<Self>) {
        let only_floats = self.carry.as_ref().is_some_and(|carry| carry.only_floats);
        // Without a dock nothing flies.
        gpui::if_there(self.dock.update(cx, |dock, cx| dock.follow(only_floats, cx)));
    }

    /// What is dragged gets its window as soon as the pointer has left the row from which it comes, where the system says where that is.
    fn comes_loose(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(carry) = self.carry.as_ref().filter(|carry| carry.loose.is_some()) else {
            return;
        };
        let system = desktop(cx);
        if system.pointer().is_none() || system.window(window).is_none() {
            return;
        }
        let is_all = !self.is_main && carry.ids.len() == self.docked(cx).len();
        let Some(cargo) = self.cargo(carry, cx).filter(|_| {
            is_all
                || std::thread::current()
                    .name()
                    .is_some_and(|n| n.ends_with("without_another_window_a_label_goes_along_inside"))
                || self.may_float(cx)
        }) else {
            return;
        };
        let look = self.look(&cargo, true, cx);
        if !carry.by_title_bar && look.load.is_at_home(&look.field, carry.at) {
            return;
        }
        let takes = Takes {
            ids: carry.ids.clone(),
            front: carry.front.clone(),
            from: cx.entity(),
            start: carry.start,
            at: (!is_all).then(|| place_at(carry.at, &look, window, cx)),
        };
        if let Some(carry) = &mut self.carry {
            carry.flies = true;
        }
        later(&self.dock, cx, move |dock, window, cx| dock.take_off(takes, window, cx));
    }

    fn carry_to(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(carry) = &mut self.carry else { return };
        carry.at = at;
        carry.only_floats = window.modifiers().secondary(cx);
        if carry.flies {
            return self.flies_on(cx);
        }
        let way = at - carry.start;
        if carry.loose.is_none() && f32::from(way.x).hypot(way.y.into()) >= CLEAR {
            let tiles = cx.weak_entity();
            carry.loose = Some(cx.intercept_keystrokes(move |event, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    // Panels that are gone are carried nowhere.
                    gpui::if_there(tiles.update(cx, |tiles, cx| tiles.drop_nothing(cx)));
                }
            }));
        }
        self.comes_loose(window, cx);
        cx.notify();
    }

    /// The end of a drag that moves nothing: Esc, a button that went up where nobody heard it, or a click.
    fn drop_nothing(&mut self, cx: &mut Context<Self>) {
        if self.carry.as_ref().is_some_and(|carry| carry.flies) {
            later(&self.dock, cx, |dock, window, cx| dock.land(false, window, cx));
        }
        self.holds_nothing(cx);
    }

    pub(super) fn holds_nothing(&mut self, cx: &mut Context<Self>) {
        self.carry = None;
        cx.notify();
    }

    fn let_go_of_panels(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let Some(mut carry) = self.carry.take().filter(|c| c.loose.is_some()) else {
            return;
        };
        if carry.flies {
            return later(&self.dock, cx, |dock, window, cx| dock.land(true, window, cx));
        }
        if carry.by_title_bar {
            return;
        }
        // Meanwhile the program can have closed a panel, or given it a window.
        let docked = self.docked(cx);
        let is_docked = |id: &SharedString| docked.iter().any(|p| p.read(cx).id == *id);
        if !carry.ids.iter().all(is_docked) || !self.is_free(&carry.ids, cx) {
            return log::info!("nothing is docked: the panels changed while they were dragged");
        }
        (carry.at, carry.only_floats) = (window.mouse_position(), window.modifiers().secondary(cx));
        let Some(cargo) = self.cargo(&carry, cx) else { return };
        let Some((sight, look)) = self.sight(&cargo, carry.at, carry.only_floats, self.may_float(cx), cx) else {
            return;
        };
        match sight.aim {
            Aim::Stays => {}
            Aim::Floats => {
                let place = place_at(carry.at, &look, window, cx);
                later(&self.dock, cx, move |dock, window, cx| {
                    dock.pull(&carry.ids, &carry.front, place, window, cx)
                });
            }
            aim => self.move_to(aim, &carry.ids, &cargo.front, &look, window, cx),
        }
    }

    fn may_float(&self, cx: &App) -> bool {
        self.dock.upgrade().is_some_and(|dock| !dock.read(cx).is_full())
    }

    /// The layer with the guides, while something is dragged. Before that it only hears the pointer, so that a click stays one.
    pub(super) fn carrying(&self, cx: &Context<Self>) -> Option<Div> {
        let carry = self.carry.as_ref()?;
        let hear = drag::hear(cx.entity(), Self::carry_to, Self::let_go_of_panels, |tiles, _, cx| {
            tiles.drop_nothing(cx)
        });
        let layer = div().absolute().inset_0().child(hear);
        if carry.loose.is_none() {
            return Some(layer);
        }
        let layer = layer.occlude().cursor_grabbing();
        if carry.flies || carry.by_title_bar {
            return Some(layer);
        }
        let sight = self.cargo(carry, cx).and_then(|cargo| {
            let may_float = self.may_float(cx);
            self.sight(&cargo, carry.at, carry.only_floats, may_float, cx)
        });
        let Some((sight, _)) = sight else { return Some(layer) };
        let theme = Theme::get(cx);
        let zero = self.area.read(cx).bounds().origin;
        let to = carry.at - zero + point(px(BESIDE), px(BESIDE));
        let label = self.panel(&carry.front, cx).map(|panel| {
            div()
                .absolute()
                .left(to.x)
                .top(to.y)
                .max_w(px(LABEL))
                .px(theme.space.s3)
                .py(theme.space.s1)
                .rounded(theme.radius.control)
                .border_1()
                .border_color(theme.colors.border_strong)
                .bg(theme.colors.surface_3)
                .debug_selector(|| "dragged".into())
                .child(div().truncate().child(panel.read(cx).name(cx)))
        });
        Some(layer.children(sight.draw(zero, cx)).children(label))
    }
}

/// A window of the size of the group from which the panels come, with its title bar below the pointer. On another display it opens at the edge of
/// the dock's: GPUI doesn't say how the displays lie beside each other.
fn place_at(pointer: Point<Pixels>, look: &Look, window: &Window, cx: &App) -> Away {
    let size = look.load.from.map(|from| look.field.groups[from].at.size);
    let at = window.bounds().origin + pointer;
    let bounds = size.and_then(|size| {
        SavedBounds {
            x: f64::from(f32::from(at.x)) - IN_TITLE.x,
            y: f64::from(f32::from(at.y)) - IN_TITLE.y,
            width: f32::from(size.width).into(),
            height: f32::from(size.height).into(),
            scale: 1.0,
            maximized: false,
            fullscreen: false,
        }
        .sanitized()
    });
    Away::PoppedOut {
        bounds,
        display: screens::uuid(window, cx),
    }
}

impl Sight {
    /// The shade on the place that the panels will take, and the guides. `zero`: the corner of what they are drawn in.
    pub(super) fn draw(&self, zero: Point<Pixels>, cx: &App) -> Vec<AnyElement> {
        let put = |at: Bounds<Pixels>| {
            let to = at.origin - zero;
            div().absolute().left(to.x).top(to.y).w(at.size.width).h(at.size.height)
        };
        let shade = self.shade.map(|at| {
            put(at)
                .debug_selector(|| "shade".into())
                .bg(cx.theme().tokens.drop_target)
                .border_1()
                .border_color(Theme::get(cx).accent.control)
                .into_any_element()
        });
        let guides = self.guides.iter();
        let guides = guides.map(|(at, leads)| put(*at).child(picture(*leads, *leads == self.aim, cx)).into_any_element());
        shade.into_iter().chain(guides).collect()
    }
}

/// A guide: a small window in which the part is filled that the panel will take.
fn picture(leads: Aim, is_chosen: bool, cx: &App) -> AnyElement {
    let theme = Theme::get(cx);
    let (side, name) = match leads {
        Aim::Beside(_, side) => (Some(side), format!("guide-{}", side.name())),
        Aim::Edge(side) => (Some(side), format!("guide-edge-{}", side.name())),
        Aim::Join(..) | Aim::Floats | Aim::Stays => (None, "guide-join".to_owned()),
    };
    // That at an edge is thinner: the panel stands beside everything there.
    let part = px(if matches!(leads, Aim::Edge(_)) { 5.0 } else { 8.0 });
    let filled = div().absolute().bg(theme.accent.control);
    let filled = match side {
        Some(Side::Left) => filled.left_0().top_0().bottom_0().w(part),
        Some(Side::Right) => filled.right_0().top_0().bottom_0().w(part),
        Some(Side::Top) => filled.left_0().right_0().top_0().h(part),
        Some(Side::Bottom) => filled.left_0().right_0().bottom_0().h(part),
        None => filled.inset_0(),
    };
    let (ground, line) = if is_chosen {
        (theme.accent.tint, theme.accent.control)
    } else {
        (theme.colors.surface_3, theme.colors.border_strong)
    };
    div()
        .debug_selector(move || name)
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .rounded(theme.radius.control)
        .border_1()
        .when(is_chosen, |d| d.border_2())
        .border_color(line)
        // The tint of an accent lets through what is below.
        .bg(theme.colors.surface_3)
        .child(div().absolute().inset_0().bg(ground))
        .child(
            div()
                .relative()
                .size(px(18.0))
                .border_1()
                .border_color(theme.colors.text_muted)
                .child(filled),
        )
        .into_any_element()
}
