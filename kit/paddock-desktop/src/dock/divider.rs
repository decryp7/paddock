//! The dividers between the parts of a dock. They are dragged here and not by GPUI Kit, which knows no least size of a panel: for it every part
//! may shrink to 100. How the room is shared out stands in [`super::sizes`].

use super::panel::DockPanel;
use super::sizes::{self, Part};
use super::tree::{self, Area};
use super::{Changed, Dock};
use crate::drag;
use gpui::component::dock::{DockArea, DockAreaState, DockContext, DockPlacement, DockState, NodeId, PaneNode, PaneRef};
use gpui::theme::Theme;
use gpui::{
    AnyElement, App, Axis, Bounds, Context, Div, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement, Pixels,
    Point, Size, Styled, WeakEntity, Window, canvas, div, px,
};
use std::cell::RefCell;
use std::rc::Rc;

/// The text of the ordinary size, for which the least sizes are meant: `body` in the kit's tokens.
const ORDINARY: f32 = 13.0;
/// So far beside a divider it can still be taken.
const REACH: f32 = 4.0;
/// Two sizes that differ by less are the same.
const SAME: f32 = 0.5;

/// Where each split stood when the dock was drawn last.
pub(super) type Splits = Rc<RefCell<Vec<(NodeId, Axis, Bounds<Pixels>)>>>;

/// The divider that the person drags.
pub(super) enum Grabbed {
    /// The edge of an outer part, and how far beside it the pointer took it.
    Edge(DockContext, Point<Pixels>),
    /// The one behind part `at` of a split, with the sizes at the start and where it was taken.
    Between {
        node: NodeId,
        axis: Axis,
        at: usize,
        sizes: Vec<f32>,
        from: Point<Pixels>,
    },
}

/// The size of an outer part.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Outer {
    /// What the person or the arrangement gave it. It is saved.
    wanted: f32,
    /// What it has now: less in a window that is too small for all.
    has: f32,
}

/// The sizes of the parts of a split, in the same way.
pub(super) struct Inner {
    wanted: Vec<f32>,
    has: Vec<f32>,
}

/// The same proportion in another room.
fn scaled(sizes: &[f32], room: f32) -> Vec<f32> {
    let all: f32 = sizes.iter().sum();
    sizes.iter().map(|s| s * room / all.max(1.0)).collect()
}

fn along(axis: Axis, width: f32, height: f32) -> f32 {
    if axis == Axis::Horizontal { width } else { height }
}

fn is_same(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < SAME)
}

/// What takes the pointer at a divider, over GPUI Kit's own handle. That one still shows that the pointer is there.
fn band(dock: &WeakEntity<Dock>, axis: Axis, grabs: impl Fn(&mut Dock, Point<Pixels>, &mut Context<Dock>) + 'static) -> Div {
    let dock = dock.clone();
    let band = div()
        .absolute()
        .on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, _, cx| {
            // GPUI Kit's handle would begin a drag of its own.
            cx.stop_propagation();
            // A dock that is gone has no dividers.
            gpui::if_there(dock.update(cx, |dock, cx| grabs(dock, event.position, cx)));
        });
    match axis {
        Axis::Horizontal => band.top_0().bottom_0(),
        Axis::Vertical => band.left_0().right_0(),
    }
}

/// The handle between two parts of a split, with GPUI Kit's look.
pub(super) fn between(dock: &WeakEntity<Dock>, axis: Axis, look: Option<AnyElement>) -> AnyElement {
    let band = band(dock, axis, move |dock, at, cx| dock.grab_between(axis, at, cx));
    let band = match axis {
        Axis::Horizontal => band.left(px(-REACH)).right(px(-REACH)).debug_selector(|| "divider-beside".into()),
        Axis::Vertical => band.top(px(-REACH)).bottom(px(-REACH)).debug_selector(|| "divider-below".into()),
    };
    div().relative().size_full().children(look).child(band).into_any_element()
}

/// An outer part with the handle at its edge. `content` is the part as GPUI Kit draws it.
pub(super) fn edge(dock: &WeakEntity<Dock>, part: &DockContext, content: AnyElement) -> AnyElement {
    let held = part.clone();
    let placement = part.placement();
    let band = band(dock, placement.axis(), move |dock, at, cx| {
        let (bounds, size) = (dock.area.read(cx).bounds(), held.size());
        let edge = match held.placement() {
            DockPlacement::Left => bounds.left() + size,
            DockPlacement::Right => bounds.right() - size,
            DockPlacement::Bottom | DockPlacement::Center => bounds.bottom() - size,
        };
        // Without this the edge would jump to the pointer.
        let beside = Point::new(at.x - edge, at.y - edge);
        dock.grabbed = Some(Grabbed::Edge(held.clone(), beside));
        cx.notify();
    });
    let band = match placement {
        DockPlacement::Left => band.right_0().w(px(REACH + 1.0)).debug_selector(|| "divider-left".into()),
        DockPlacement::Right => band.left_0().w(px(REACH + 1.0)).debug_selector(|| "divider-right".into()),
        DockPlacement::Bottom | DockPlacement::Center => band.top_0().h(px(REACH + 1.0)).debug_selector(|| "divider-bottom".into()),
    };
    div().relative().size_full().child(content).child(band).into_any_element()
}

/// Notes where a split stands. It belongs into the frame of the split.
pub(super) fn notes(splits: &Splits, node: NodeId, axis: Axis) -> impl IntoElement + use<> {
    let splits = splits.clone();
    canvas(move |bounds, _, _| splits.borrow_mut().push((node, axis, bounds)), |_, (), _, _| {})
        .absolute()
        .inset_0()
}

/// What stands below this node, as far as its size goes.
fn part(node: &PaneNode, area: &DockArea, text: f32, cx: &App) -> Part {
    match node.kind() {
        PaneRef::Tabs { panels, .. } => {
            // conformance: dropped-error — the failure gives the view back: it is no panel of this kind
            let ours = panels.iter().filter_map(|id| area.panel(*id)?.view().downcast::<DockPanel>().ok());
            Part::Tabs(ours.map(|p| p.read(cx).kind.sizes.least_at(text)).collect())
        }
        PaneRef::Split { axis, children, .. } => {
            let children = children.iter().map(|child| part(child, area, text, cx)).collect();
            if axis == Axis::Horizontal {
                Part::Beside(children)
            } else {
                Part::Below(children)
            }
        }
    }
}

/// How large the text is, beside the one for which the least sizes are meant.
fn text(cx: &App) -> f32 {
    f32::from(Theme::get(cx).text.body.size) / ORDINARY
}

impl Dock {
    /// The least width and height of a part of the dock.
    fn least_of(&self, one: Area, cx: &App) -> (f32, f32) {
        let area = self.area.read(cx);
        let root = area.layout(one.placement()).map(|tree| part(tree.root(), area, text(cx), cx));
        root.unwrap_or(Part::Tabs(Vec::new())).least()
    }

    /// The least sizes of the parts of this split, along it, and the sizes that they have on the screen.
    fn split(&self, node: NodeId, cx: &App) -> Option<(Vec<f32>, Vec<f32>)> {
        let area = self.area.read(cx);
        let tree = Area::ALL
            .iter()
            .filter_map(|a| area.layout(a.placement()))
            .find(|t| t.find_node(node).is_some())?;
        let PaneRef::Split { axis, children, .. } = tree.find_node(node)?.kind() else {
            return None;
        };
        let text = text(cx);
        let least = children.iter().map(|child| {
            let (width, height) = part(child, area, text, cx).least();
            along(axis, width, height)
        });
        Some((least.collect(), tree::on_screen(area, node, cx)?))
    }

    /// Takes the divider that stands at this place.
    fn grab_between(&mut self, axis: Axis, from: Point<Pixels>, cx: &mut Context<Self>) {
        let at = along(axis, from.x.into(), from.y.into());
        let mut nearest: Option<(f32, NodeId, usize, Vec<f32>)> = None;
        for (node, _, bounds) in self
            .splits
            .borrow()
            .iter()
            .filter(|(_, a, bounds)| *a == axis && bounds.contains(&from))
        {
            let Some((_, sizes)) = self.split(*node, cx) else { continue };
            let mut edge = along(axis, bounds.left().into(), bounds.top().into());
            for (n, size) in sizes.iter().enumerate().take(sizes.len().saturating_sub(1)) {
                edge += size;
                let far = (edge - at).abs();
                if nearest.as_ref().is_none_or(|(best, ..)| far < *best) {
                    nearest = Some((far, *node, n, sizes.clone()));
                }
            }
        }
        let Some((far, node, at, sizes)) = nearest else { return };
        if far > 2.0 * REACH {
            return log::warn!("a divider was taken at a place where the dock has none");
        }
        self.grabbed = Some(Grabbed::Between {
            node,
            axis,
            at,
            sizes,
            from,
        });
        cx.notify();
    }

    fn drag_to(&mut self, to: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        match &self.grabbed {
            None => {}
            Some(Grabbed::Edge(held, beside)) => {
                let to = to - *beside;
                let (held, bounds) = (held.clone(), self.area.read(cx).bounds());
                let mut to = to;
                match held.placement() {
                    DockPlacement::Left => to.x = to.x.max(bounds.left() + px(self.least_of(Area::Left, cx).0)),
                    DockPlacement::Right => to.x = to.x.min(bounds.right() - px(self.least_of(Area::Right, cx).0)),
                    DockPlacement::Bottom => {
                        // Far below its least height the part closes, as GPUI Kit does it.
                        let least = px(self.least_of(Area::Bottom, cx).1);
                        to.y = if bounds.bottom() - to.y > least / 2.0 {
                            to.y.min(bounds.bottom() - least)
                        } else {
                            to.y.max(bounds.bottom() - px(sizes::FLOOR - 1.0))
                        };
                    }
                    DockPlacement::Center => return,
                }
                held.resize_to(to, window, cx);
            }
            Some(Grabbed::Between {
                node,
                axis,
                at,
                sizes,
                from,
            }) => {
                let by = along(*axis, (to.x - from.x).into(), (to.y - from.y).into());
                let Some((least, now)) = self.split(*node, cx) else { return };
                let wanted = sizes::drag(sizes, &least, *at, by);
                if is_same(&now, &wanted) {
                    return;
                }
                let node = *node;
                let wanted = wanted.into_iter().map(px).collect();
                self.area.update(cx, |area, cx| area.set_split_sizes(node, wanted, window, cx));
            }
        }
    }

    fn let_go_of_divider(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Grabbed::Edge(held, _)) = self.grabbed.take() {
            held.end_resize(window, cx);
        }
        self.settle(window, cx);
        cx.emit(Changed);
        cx.notify();
    }

    /// The layer that follows the pointer while a divider is dragged.
    pub(super) fn dragging(&self, cx: &Context<Self>) -> Option<Div> {
        let axis = match self.grabbed.as_ref()? {
            Grabbed::Edge(held, _) => held.placement().axis(),
            Grabbed::Between { axis, .. } => *axis,
        };
        let layer = drag::follow(cx.entity(), Self::drag_to, Self::let_go_of_divider);
        Some(if axis == Axis::Horizontal {
            layer.cursor_col_resize()
        } else {
            layer.cursor_row_resize()
        })
    }

    /// Calls [`settle`](Self::settle) when the dock was drawn with another size than before.
    pub(super) fn sees_its_size(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (dock, before) = (cx.weak_entity(), self.drawn);
        canvas(
            move |bounds, window, cx| {
                if before != Some(bounds.size) {
                    let dock = dock.clone();
                    window.defer(cx, move |window, cx| {
                        // One that is gone needs no room.
                        gpui::if_there(dock.update(cx, |dock, cx| {
                            dock.drawn = Some(bounds.size);
                            dock.settle(window, cx);
                        }));
                    });
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .inset_0()
    }

    /// Gives every part the room that it needs, as far as there is enough. It changes nothing when that is so already, and nothing while the
    /// person drags a divider.
    pub(super) fn settle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(room) = self.drawn.filter(|_| self.grabbed.is_none()) else {
            return;
        };
        let (width, height): (f32, f32) = (room.width.into(), room.height.into());
        let center = self.least_of(Area::Center, cx);
        let bottom = self.least_of(Area::Bottom, cx);
        // The part at the bottom stands below the middle.
        let middle = Size::new(
            px(center.0.max(if self.is_open(Area::Bottom, cx) { bottom.0 } else { 0.0 })),
            px(center.1),
        );
        self.area.update(cx, |area, cx| area.set_center_min_size(middle, cx));
        let sides = [Area::Left, Area::Right].map(|a| (a, self.least_of(a, cx).0));
        self.share(&sides, middle.width.into(), width, window, cx);
        self.share(&[(Area::Bottom, bottom.1)], center.1, height, window, cx);
        let drawn: Vec<_> = self.splits.borrow().iter().map(|(node, ..)| *node).collect();
        self.inner.retain(|(node, _)| drawn.contains(node));
        for node in drawn {
            self.share_split(node, window, cx);
        }
    }

    /// Shares the room of a split between its parts.
    fn share_split(&mut self, node: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        let Some((least, now)) = self.split(node, cx) else { return };
        let room = now.iter().sum();
        let known = self.inner.iter().find(|(n, _)| *n == node).map(|(_, known)| known);
        // GPUI Kit keeps the proportion when the window changes its size. Another proportion comes from the person or from an arrangement.
        let wanted = match known.filter(|k| is_same(&scaled(&k.has, room), &now)) {
            Some(known) => known.wanted.clone(),
            None => now.clone(),
        };
        let fits = sizes::fit(room, &wanted, &least);
        if !is_same(&now, &fits) {
            let fits = fits.iter().copied().map(px).collect();
            self.area.update(cx, |area, cx| area.set_split_sizes(node, fits, window, cx));
        }
        self.inner.retain(|(n, _)| *n != node);
        self.inner.push((node, Inner { wanted, has: fits }));
    }

    fn is_open(&self, one: Area, cx: &App) -> bool {
        let area = self.area.read(cx);
        area.has_dock(one.placement()) && area.is_dock_open(one.placement())
    }

    /// Shares `room` between these outer parts and the middle, which needs `middle`.
    fn share(&mut self, outer: &[(Area, f32)], middle: f32, room: f32, window: &mut Window, cx: &mut Context<Self>) {
        for (one, _) in outer {
            if !self.area.read(cx).has_dock(one.placement()) {
                self.outer[*one as usize] = Outer::default();
            }
        }
        let open: Vec<_> = outer.iter().copied().filter(|(one, _)| self.is_open(*one, cx)).collect();
        let mut wanted = Vec::new();
        for (one, least) in &open {
            let now = self.area.read(cx).dock_size(one.placement()).map_or(0.0, f32::from);
            let known = &mut self.outer[*one as usize];
            // Somebody else has changed it: the person, or an arrangement.
            if (now - known.has).abs() >= SAME {
                known.wanted = now;
            }
            wanted.push(known.wanted.max(*least));
        }
        let taken: f32 = wanted.iter().sum();
        let mut least: Vec<_> = open.iter().map(|(_, least)| *least).collect();
        least.push(middle);
        wanted.push((room - taken).max(middle));
        for ((one, _), size) in open.iter().zip(sizes::fit(room, &wanted, &least)) {
            // GPUI Kit makes none smaller than that.
            let size = size.max(sizes::FLOOR);
            self.outer[*one as usize].has = size;
            self.area
                .update(cx, |area, cx| area.set_dock_size(one.placement(), px(size), window, cx));
        }
    }

    /// The arrangement of GPUI Kit's dock, with the sizes that the outer parts had before the window became too small.
    pub(super) fn arranged(&self, cx: &App) -> DockAreaState {
        let mut state = self.area.read(cx).dump(cx);
        let parts = [
            (Area::Left, &mut state.left_dock),
            (Area::Right, &mut state.right_dock),
            (Area::Bottom, &mut state.bottom_dock),
        ];
        for (one, saved) in parts {
            let known = self.outer[one as usize];
            if let Some(dock) = saved.as_mut().filter(|d| (f32::from(d.size()) - known.has).abs() < SAME) {
                *dock = DockState::new(dock.panel().clone(), one.placement(), px(known.wanted), dock.open());
            }
        }
        let area = self.area.read(cx);
        for (node, known) in &self.inner {
            let Some(now) = tree::on_screen(area, *node, cx) else { continue };
            let room = now.iter().sum();
            let wanted = scaled(&known.wanted, room);
            // Only where the window is too small for what was wanted.
            if is_same(&now, &scaled(&known.has, room)) && !is_same(&now, &wanted) {
                tree::save_sizes(area, &mut state, *node, &wanted);
            }
        }
        state
    }
}
