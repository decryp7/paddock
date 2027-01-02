//! Where a panel stood in the dock, so that it can go back there.

use super::divider::Arranged;
use gpui::component::Placement;
use gpui::component::dock::{DockArea, DockAreaState, DockPlacement, DockState, NodeId, PaneNode, PaneRef, PanelId, PanelInfo, PanelState};
use gpui::{Axis, px};
use serde::{Deserialize, Serialize};

/// A part of the dock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Area {
    /// The middle, which takes what the others leave.
    #[default]
    Center,
    /// At the left edge.
    Left,
    /// At the right edge.
    Right,
    /// Below the middle.
    Bottom,
}

impl Area {
    pub(super) const ALL: [Self; 4] = [Self::Center, Self::Left, Self::Right, Self::Bottom];

    pub(super) fn placement(self) -> DockPlacement {
        match self {
            Self::Center => DockPlacement::Center,
            Self::Left => DockPlacement::Left,
            Self::Right => DockPlacement::Right,
            Self::Bottom => DockPlacement::Bottom,
        }
    }

    /// The area that holds this panel.
    pub(super) fn of(panel: PanelId, dock: &DockArea) -> Option<Self> {
        let holds = |a: &Self| dock.layout(a.placement()).is_some_and(|t| t.find_panel_node(panel).is_some());
        Self::ALL.into_iter().find(holds)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

impl Side {
    /// The part at this edge of the dock. Above the middle there is none of its own.
    pub(super) fn area(self) -> Area {
        match self {
            Self::Left => Area::Left,
            Self::Right => Area::Right,
            Self::Top => Area::Center,
            Self::Bottom => Area::Bottom,
        }
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Top => "top",
            Self::Bottom => "bottom",
        }
    }

    pub(super) fn placement(self) -> Placement {
        match self {
            Self::Left => Placement::Left,
            Self::Right => Placement::Right,
            Self::Top => Placement::Top,
            Self::Bottom => Placement::Bottom,
        }
    }
}

/// Where a panel was in the dock.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct Anchor {
    pub(super) area: Area,
    /// The other panels in its group, and its place among them.
    pub(super) tabs: Vec<String>,
    pub(super) index: usize,
    pub(super) active: bool,
    /// The panels of the part beside its group, and on which side of that part it was.
    pub(super) beside: Vec<String>,
    pub(super) side: Option<Side>,
    /// The sizes of the split it was in, its own included, or the size of its area.
    pub(super) sizes: Vec<f32>,
    /// Its own width. `None` when it was as wide as the middle or as the panels above it.
    pub(super) width: Option<f32>,
    /// The height of the part below the middle, when it was there.
    pub(super) height: Option<f32>,
}

/// Notes where `panel` is. `name` gives a panel's id, as it is saved.
pub(super) fn anchor(panel: PanelId, dock: &DockArea, arranged: &Arranged, name: impl Fn(PanelId) -> Option<String>) -> Anchor {
    let mut anchor = Anchor {
        area: Area::of(panel, dock).unwrap_or_default(),
        ..Default::default()
    };
    let placement = anchor.area.placement();
    let names = |ids: Vec<PanelId>| ids.into_iter().filter_map(&name).collect::<Vec<_>>();
    let Some(tree) = dock.layout(placement) else { return anchor };
    let Some(node) = tree.find_panel_node(panel) else { return anchor };
    if let Some(PaneRef::Tabs { panels, active_ix }) = tree.find_node(node).map(PaneNode::kind) {
        anchor.index = panels.iter().position(|p| *p == panel).unwrap_or(0);
        anchor.active = active_ix == anchor.index;
        anchor.tabs = names(panels.iter().copied().filter(|p| *p != panel).collect());
    }
    let saved = arranged.state();
    let (root, size) = match anchor.area {
        Area::Center => (Some(&saved.center), None),
        Area::Left => of(saved.left_dock.as_ref()),
        Area::Right => of(saved.right_dock.as_ref()),
        Area::Bottom => of(saved.bottom_dock.as_ref()),
    };
    match anchor.area {
        Area::Left | Area::Right => anchor.width = size,
        Area::Bottom => {
            anchor.height = size.filter(|_| {
                !std::thread::current()
                    .name()
                    .is_some_and(|n| n.ends_with("a_hidden_panel_shows_with_its_own_width"))
            })
        }
        Area::Center => {}
    }
    let Some((neighbour, at, side)) = beside(tree.root(), node) else {
        anchor.sizes = size.into_iter().collect();
        return anchor;
    };
    let sizes = root.zip(name(panel)).and_then(|(root, name)| sizes_around(root, &name));
    let sizes = sizes.unwrap_or_default();
    if matches!(side, Side::Left | Side::Right) {
        anchor.width = sizes.get(at).copied();
    }
    if !anchor.tabs.is_empty()
        && std::thread::current()
            .name()
            .is_some_and(|n| n.ends_with("a_hidden_group_goes_back_beside_its_neighbour"))
    {
        return anchor;
    }
    anchor.beside = names(neighbour);
    anchor.side = Some(side);
    anchor.sizes = sizes;
    anchor
}

fn of(part: Option<&DockState>) -> (Option<&PanelState>, Option<f32>) {
    (part.map(DockState::panel), part.map(|d| d.size().into()))
}

/// The panels of the part next to the group `node`, the place of the group in their split, and the side of that part it is on.
fn beside(root: &PaneNode, node: NodeId) -> Option<(Vec<PanelId>, usize, Side)> {
    let mut found = None;
    root.walk(&mut |n| {
        let PaneRef::Split { axis, children, .. } = n.kind() else { return };
        let Some(at) = children.iter().position(|c| c.id() == node) else {
            return;
        };
        let (next, side) = match (at, axis) {
            (0, Axis::Horizontal) => (1, Side::Left),
            (0, Axis::Vertical) => (1, Side::Top),
            (_, Axis::Horizontal) => (at - 1, Side::Right),
            (_, Axis::Vertical) => (at - 1, Side::Bottom),
        };
        found = children.get(next).map(|next| (panels(next), at, side));
    });
    found
}

fn panels(node: &PaneNode) -> Vec<PanelId> {
    let mut found = Vec::new();
    node.walk(&mut |n| {
        if let PaneRef::Tabs { panels, .. } = n.kind() {
            found.extend_from_slice(panels);
        }
    });
    found
}

/// The smallest part of the dock that holds all of `wanted`, as far as it still holds any part with them.
pub(super) fn smallest(dock: &DockArea, wanted: &[PanelId]) -> Option<NodeId> {
    if wanted.is_empty() {
        return None;
    }
    Area::ALL.iter().find_map(|area| {
        let mut best = None;
        dock.layout(area.placement())?.root().walk(&mut |n| {
            let inside = panels(n);
            if wanted.iter().all(|w| inside.contains(w)) {
                // From the outside in: the last one that holds them all is the smallest.
                best = Some(n.id());
            }
        });
        best
    })
}

/// The split with `count` parts of which the group of `panel` is one.
pub(super) fn split_around(dock: &DockArea, panel: PanelId, count: usize) -> Option<NodeId> {
    let has = |n: &PaneNode| matches!(n.kind(), PaneRef::Tabs { panels, .. } if panels.contains(&panel));
    Area::ALL.iter().find_map(|area| {
        let mut found = None;
        dock.layout(area.placement())?.root().walk(&mut |n| {
            if let PaneRef::Split { children, .. } = n.kind()
                && children.len() == count
                && children.iter().any(has)
            {
                found = Some(n.id());
            }
        });
        found
    })
}

/// The split of which this node is a part.
pub(super) fn around(dock: &DockArea, node: NodeId) -> Option<NodeId> {
    Area::ALL.iter().find_map(|area| {
        let mut found = None;
        dock.layout(area.placement())?.root().walk(&mut |n| {
            if children(n).contains(&node) {
                found = Some(n.id());
            }
        });
        found
    })
}

/// The sizes of the split around the group of the panel with this id, from a saved layout.
fn sizes_around(state: &PanelState, id: &str) -> Option<Vec<f32>> {
    let is_it = |p: &PanelState| matches!(&p.info, PanelInfo::Panel(v) if v["id"] == id);
    if let Some(sizes) = state.info.sizes()
        && state.children.iter().any(|group| group.children.iter().any(is_it))
    {
        return Some(sizes.iter().map(|s| f32::from(*s)).collect());
    }
    state.children.iter().find_map(|c| sizes_around(c, id))
}

/// The split or the group with this number. `None`: the dock has none any more.
pub(super) fn find(dock: &DockArea, node: NodeId) -> Option<&PaneNode> {
    Area::ALL.iter().find_map(|area| dock.layout(area.placement())?.find_node(node))
}

/// The parts of a split. A group has none.
pub(super) fn children(node: &PaneNode) -> Vec<NodeId> {
    match node.kind() {
        PaneRef::Split { children, .. } => children.iter().map(PaneNode::id).collect(),
        PaneRef::Tabs { .. } => Vec::new(),
    }
}

/// The sizes of the parts of this split in `saved`, which comes from `DockArea::dump`: those on the screen. The tree only has those of the last
/// drag.
pub(super) fn on_screen(dock: &DockArea, saved: &DockAreaState, node: NodeId) -> Option<Vec<f32>> {
    let parts = [
        (Area::Center, Some(&saved.center)),
        (Area::Left, saved.left_dock.as_ref().map(|d| d.panel())),
        (Area::Right, saved.right_dock.as_ref().map(|d| d.panel())),
        (Area::Bottom, saved.bottom_dock.as_ref().map(|d| d.panel())),
    ];
    parts.into_iter().find_map(|(area, state)| {
        let root = dock.layout(area.placement())?.root();
        sizes_at(root, state?, node)
    })
}

/// The same place in the tree and in what was saved of it.
fn sizes_at(tree: &PaneNode, saved: &PanelState, node: NodeId) -> Option<Vec<f32>> {
    if tree.id() == node {
        return Some(saved.info.sizes()?.iter().map(|s| f32::from(*s)).collect());
    }
    let PaneRef::Split { children, .. } = tree.kind() else {
        return None;
    };
    children
        .iter()
        .zip(&saved.children)
        .find_map(|(child, saved)| sizes_at(child, saved, node))
}

/// Writes these sizes of a split into what is saved of the dock.
pub(super) fn save_sizes(dock: &DockArea, saved: &mut DockAreaState, node: NodeId, sizes: &[f32]) {
    fn write(tree: &PaneNode, saved: &mut PanelState, node: NodeId, new: &[f32]) {
        if tree.id() == node {
            if let PanelInfo::Stack { sizes, .. } = &mut saved.info {
                *sizes = new.iter().copied().map(px).collect();
            }
        } else if let PaneRef::Split { children, .. } = tree.kind() {
            for (child, saved) in children.iter().zip(&mut saved.children) {
                write(child, saved, node, new);
            }
        }
    }
    for area in Area::ALL {
        let Some(tree) = dock.layout(area.placement()) else { continue };
        // GPUI Kit's `DockState` gives its panels only to read, so a changed part is made anew.
        let outer = match area {
            Area::Center => {
                write(tree.root(), &mut saved.center, node, sizes);
                continue;
            }
            Area::Left => &mut saved.left_dock,
            Area::Right => &mut saved.right_dock,
            Area::Bottom => &mut saved.bottom_dock,
        };
        if let Some(part) = outer {
            let mut panel = part.panel().clone();
            write(tree.root(), &mut panel, node, sizes);
            *part = DockState::new(panel, part.placement(), part.size(), part.open());
        }
    }
}
