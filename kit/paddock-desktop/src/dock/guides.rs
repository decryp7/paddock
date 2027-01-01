//! Where a dragged panel goes: the guides that are shown, and what the place of the pointer means. Here it is only decided; `carry` draws
//! and moves.
//!
//! As in Visual Studio: a diamond of guides over the group below the pointer, and for a tool one at each edge. A group's title and its tabs
//! are a place of their own: there the panel joins the group.

use super::tree::{Area, Side};
use gpui::{Bounds, Pixels, Point, point, px, size};

/// The side of a guide, and the room between two of them.
const GUIDE: f32 = 30.0;
const GAP: f32 = 4.0;
/// So far from the edge its guide stands.
const MARGIN: f32 = 8.0;
/// A tab is loose so far above or below its row. A hand that reorders tabs doesn't hold the line.
const LOOSE: f32 = 12.0;
/// The room that a tab has beside its text.
const BESIDE_TEXT: f32 = 12.0;

/// A group of tabs, as it stands on the screen.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Group {
    pub(super) area: Area,
    pub(super) at: Bounds<Pixels>,
    /// Its title and its row of tabs.
    pub(super) rows: Vec<Bounds<Pixels>>,
    /// The texts of its tabs, in their order, also those that are scrolled out of the row.
    pub(super) tabs: Vec<Bounds<Pixels>>,
    /// The width of what goes beside it, and the height of what goes above or below it.
    pub(super) gives: (f32, f32),
}

/// An edge of the dock.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Edge {
    pub(super) side: Side,
    /// The part whose edge it is.
    pub(super) of: Bounds<Pixels>,
    /// The width, or the height, of what goes there.
    pub(super) gives: f32,
}

/// What the dock looks like while something is dragged.
#[derive(Debug, Clone, PartialEq, Default)]
pub(super) struct Field {
    pub(super) groups: Vec<Group>,
    pub(super) edges: Vec<Edge>,
}

/// What is dragged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Load {
    /// A document stays in the middle.
    pub(super) is_document: bool,
    /// The group that it comes from. `None`: that isn't on the screen any more.
    pub(super) from: Option<usize>,
    /// It is all of that group.
    pub(super) is_whole: bool,
    /// It can have a window of its own.
    pub(super) may_float: bool,
}

/// Where it goes. The numbers are those of [`Field::groups`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Aim {
    /// Into a group, before this tab, or behind the last one.
    Join(usize, Option<usize>),
    /// To one side of a group.
    Beside(usize, Side),
    /// To an edge of the dock.
    Edge(Side),
    /// Into a window of its own.
    Floats,
    /// Where it was.
    Stays,
}

/// A guide, and what it means.
pub(super) type Guide = (Bounds<Pixels>, Aim);

const SIDES: [Side; 4] = [Side::Left, Side::Right, Side::Top, Side::Bottom];

/// The part of `at` with this width, or this height, at one of its sides.
fn slice(at: Bounds<Pixels>, side: Side, gives: f32) -> Bounds<Pixels> {
    let (wide, high) = (px(gives).min(at.size.width), px(gives).min(at.size.height));
    let origin = match side {
        Side::Left | Side::Top => at.origin,
        Side::Right => point(at.right() - wide, at.top()),
        Side::Bottom => point(at.left(), at.bottom() - high),
    };
    let size = match side {
        Side::Left | Side::Right => size(wide, at.size.height),
        Side::Top | Side::Bottom => size(at.size.width, high),
    };
    Bounds::new(origin, size)
}

/// How much of `room` a panel gets that comes into it: what it wants, else half. Both keep their least size, as far as there is room for that.
pub(super) fn share(room: f32, wanted: Option<f32>, least: f32, least_of_other: f32) -> f32 {
    let half = room / 2.0;
    if least + least_of_other > room {
        return half;
    }
    wanted.unwrap_or(half).max(least).min(room - least_of_other)
}

fn guide(middle: Point<Pixels>) -> Bounds<Pixels> {
    let half = px(GUIDE / 2.0);
    Bounds::new(point(middle.x - half, middle.y - half), size(px(GUIDE), px(GUIDE)))
}

impl Group {
    /// The row below the pointer. `more` is added above and below it.
    fn row(&self, at: Point<Pixels>, more: f32) -> Option<Bounds<Pixels>> {
        let more = px(more);
        let has = |row: &&Bounds<Pixels>| {
            let (beside, over) = (
                at.x >= row.left() && at.x < row.right(),
                at.y >= row.top() - more && at.y < row.bottom() + more,
            );
            beside && over
        };
        self.rows.iter().find(has).copied()
    }

    /// The tab below the pointer.
    pub(super) fn tab(&self, at: Point<Pixels>) -> Option<usize> {
        let row = self.row(at, 0.0).or_else(|| self.row(at, LOOSE))?;
        let beside = px(BESIDE_TEXT);
        // The title has none, though the tabs of the same group stand in another row.
        let is_it = |tab: &Bounds<Pixels>| row.contains(&tab.center()) && at.x >= tab.left() - beside && at.x < tab.right() + beside;
        self.tabs.iter().position(is_it)
    }

    /// The width, or the height, of what goes to this side.
    pub(super) fn gives_at(&self, side: Side) -> f32 {
        match side {
            Side::Left | Side::Right => self.gives.0,
            Side::Top | Side::Bottom => self.gives.1,
        }
    }
}

impl Load {
    fn may_go_to(self, field: &Field, group: usize) -> bool {
        let is_own = self.from == Some(group) && self.is_whole;
        !is_own && (!self.is_document || super::planted("a_document_joins_no_tool") || field.groups[group].area == Area::Center)
    }

    /// Nothing else stands at this edge, so there it is already.
    fn is_all_at(self, field: &Field, side: Side) -> bool {
        let mut there = field.groups.iter().enumerate().filter(|(_, g)| g.area == side.area());
        self.is_whole && there.next().is_some_and(|(n, _)| self.from == Some(n)) && there.next().is_none()
    }

    /// The pointer is still in the title or in the row of tabs from which this was taken.
    fn is_at_home(self, field: &Field, at: Point<Pixels>) -> bool {
        self.from
            .and_then(|from| field.groups.get(from))
            .is_some_and(|g| g.row(at, LOOSE).is_some() && !super::planted("in_its_own_title_it_stays"))
    }

    /// The guides, for this place of the pointer. The last one lies on top.
    pub(super) fn guides(self, field: &Field, at: Point<Pixels>) -> Vec<Guide> {
        if self.is_at_home(field, at) {
            return Vec::new();
        }
        let mut guides = Vec::new();
        if !self.is_document {
            let others = field
                .edges
                .iter()
                .filter(|edge| !self.is_all_at(field, edge.side) || super::planted("its_own_edge_is_not_offered"));
            guides.extend(others.map(|edge| {
                let (of, away) = (
                    if super::planted("a_guide_leaves_the_rows_free") {
                        edge.of
                    } else {
                        field.free(edge)
                    },
                    px(MARGIN + GUIDE / 2.0),
                );
                let middle = match edge.side {
                    Side::Left => point(of.left() + away, of.center().y),
                    Side::Right => point(of.right() - away, of.center().y),
                    Side::Top => point(of.center().x, of.top() + away),
                    Side::Bottom => point(of.center().x, of.bottom() - away),
                };
                (guide(middle), Aim::Edge(edge.side))
            }));
        }
        let below = field.groups.iter().position(|g| g.at.contains(&at));
        if let Some(group) = below.filter(|g| self.may_go_to(field, *g)) {
            let (middle, step) = (field.groups[group].at.center(), px(GUIDE + GAP));
            guides.extend(SIDES.map(|side| {
                let middle = match side {
                    Side::Left => point(middle.x - step, middle.y),
                    Side::Right => point(middle.x + step, middle.y),
                    Side::Top => point(middle.x, middle.y - step),
                    Side::Bottom => point(middle.x, middle.y + step),
                };
                (guide(middle), Aim::Beside(group, side))
            }));
            // It is in its own group already.
            if self.from != Some(group) {
                guides.push((guide(middle), Aim::Join(group, None)));
            }
        }
        guides
    }

    /// Where it goes when the button is let go at this place. `only_floats`: the person holds the key for that.
    pub(super) fn aim(self, field: &Field, at: Point<Pixels>, only_floats: bool) -> Aim {
        let free = if self.may_float { Aim::Floats } else { Aim::Stays };
        if only_floats && !super::planted("with_the_key_nothing_docks") {
            return free;
        }
        if let Some((_, aim)) = self.guides(field, at).iter().rev().find(|(place, _)| place.contains(&at)) {
            return *aim;
        }
        if self.is_at_home(field, at) {
            let tab = self.from.and_then(|from| Some((from, field.groups[from].tab(at)?)));
            return match tab.filter(|_| !self.is_whole) {
                Some((from, tab)) => Aim::Join(from, Some(tab)),
                None => Aim::Stays,
            };
        }
        let over = field
            .groups
            .iter()
            .enumerate()
            .find(|(n, g)| self.may_go_to(field, *n) && g.row(at, 0.0).is_some());
        over.map_or(free, |(n, group)| Aim::Join(n, group.tab(at)))
    }
}

impl Field {
    /// The place of this edge without the rows that lie along it: there a panel joins a group, so no guide covers them.
    fn free(&self, edge: &Edge) -> Bounds<Pixels> {
        let of = edge.of;
        let rows = || self.groups.iter().flat_map(|g| &g.rows).filter(|row| row.intersects(&of));
        let top = rows().filter(|_| edge.side == Side::Top).filter(|row| row.top() <= of.top());
        let bottom = rows()
            .filter(|_| edge.side == Side::Bottom)
            .filter(|row| row.bottom() >= of.bottom());
        let top = top.map(Bounds::bottom).fold(of.top(), Pixels::max);
        let bottom = bottom.map(Bounds::top).fold(of.bottom(), Pixels::min);
        Bounds::from_corners(point(of.left(), top), point(of.right(), bottom))
    }

    /// The width, or the height, of what goes to this edge.
    pub(super) fn gives_at_edge(&self, side: Side) -> f32 {
        self.edges.iter().find(|e| e.side == side).map_or(0.0, |e| e.gives)
    }

    /// The place that the panel will take. `None`: none in this dock, or it stays.
    pub(super) fn shade(&self, aim: Aim) -> Option<Bounds<Pixels>> {
        match aim {
            Aim::Join(group, tab) => {
                let group = self.groups.get(group)?;
                let Some(tab) = tab else { return Some(group.at) };
                let text = group.tabs.get(tab)?;
                let row = group.rows.iter().find(|row| row.contains(&text.center()))?;
                let beside = px(BESIDE_TEXT);
                let wide = text.size.width + beside * 2.0;
                Some(Bounds::new(point(text.left() - beside, row.top()), size(wide, row.size.height)))
            }
            Aim::Beside(group, side) => {
                let group = self.groups.get(group)?;
                Some(slice(group.at, side, group.gives_at(side)))
            }
            Aim::Edge(side) => {
                let edge = self.edges.iter().find(|e| e.side == side)?;
                Some(slice(edge.of, side, edge.gives))
            }
            Aim::Floats | Aim::Stays => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32, y: f32, wide: f32, high: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(wide), px(high)))
    }

    /// A tool at the left, two documents in the middle and two tools with tabs below them.
    fn field() -> Field {
        let group = |area, place: Bounds<Pixels>, rows, tabs, gives| Group {
            area,
            at: place,
            rows,
            tabs,
            gives,
        };
        let edge = |side, of, gives| Edge { side, of, gives };
        let middle = at(200.0, 0.0, 600.0, 400.0);
        Field {
            groups: vec![
                group(
                    Area::Left,
                    at(0.0, 0.0, 200.0, 600.0),
                    vec![at(0.0, 0.0, 200.0, 26.0)],
                    vec![],
                    (100.0, 300.0),
                ),
                group(
                    Area::Center,
                    middle,
                    vec![at(200.0, 0.0, 600.0, 26.0)],
                    vec![at(212.0, 5.0, 50.0, 16.0), at(286.0, 5.0, 50.0, 16.0)],
                    (240.0, 200.0),
                ),
                group(
                    Area::Bottom,
                    at(200.0, 400.0, 600.0, 200.0),
                    vec![at(200.0, 400.0, 600.0, 26.0), at(200.0, 574.0, 600.0, 26.0)],
                    vec![at(212.0, 579.0, 50.0, 16.0), at(286.0, 579.0, 50.0, 16.0)],
                    (300.0, 100.0),
                ),
            ],
            edges: vec![
                edge(Side::Left, at(0.0, 0.0, 200.0, 600.0), 90.0),
                edge(Side::Right, at(0.0, 0.0, 800.0, 600.0), 220.0),
                edge(Side::Top, middle, 150.0),
                edge(Side::Bottom, at(200.0, 400.0, 600.0, 200.0), 100.0),
            ],
        }
    }

    const TOOL: Load = Load {
        is_document: false,
        from: Some(0),
        is_whole: true,
        may_float: true,
    };
    const DOCUMENT: Load = Load {
        is_document: true,
        from: Some(1),
        is_whole: false,
        may_float: true,
    };
    /// One of the two tools below.
    const TAB: Load = Load {
        is_document: false,
        from: Some(2),
        is_whole: false,
        may_float: true,
    };

    #[test]
    fn the_place_of_the_pointer_says_where_it_goes() {
        let full = Load { may_float: false, ..TOOL };
        let rows = [
            ("its own title", TOOL, (100.0, 10.0), Aim::Stays),
            ("a little below its title", TOOL, (100.0, 37.0), Aim::Stays),
            ("beside every guide", TOOL, (100.0, 200.0), Aim::Floats),
            ("no more windows", full, (100.0, 200.0), Aim::Stays),
            ("outside the window", TOOL, (-300.0, 2000.0), Aim::Floats),
            ("the middle of the diamond", TOOL, (500.0, 200.0), Aim::Join(1, None)),
            ("left in it", TOOL, (466.0, 200.0), Aim::Beside(1, Side::Left)),
            ("right in it", TOOL, (534.0, 200.0), Aim::Beside(1, Side::Right)),
            ("above in it", TOOL, (500.0, 166.0), Aim::Beside(1, Side::Top)),
            ("below in it", TOOL, (500.0, 234.0), Aim::Beside(1, Side::Bottom)),
            ("between two guides", TOOL, (483.0, 200.0), Aim::Floats),
            ("the left edge", TAB, (23.0, 300.0), Aim::Edge(Side::Left)),
            ("the edge where it is alone", TOOL, (23.0, 300.0), Aim::Floats),
            ("the right edge", TOOL, (777.0, 300.0), Aim::Edge(Side::Right)),
            ("the upper edge, below the tabs", TOOL, (500.0, 49.0), Aim::Edge(Side::Top)),
            ("the lower edge, above the tabs", TOOL, (500.0, 551.0), Aim::Edge(Side::Bottom)),
            ("the title of another group", TOOL, (600.0, 410.0), Aim::Join(2, None)),
            ("the title in the middle of the upper edge", TOOL, (500.0, 13.0), Aim::Join(1, None)),
            ("the second tab of another group", TOOL, (300.0, 585.0), Aim::Join(2, Some(1))),
            ("behind the last tab", TOOL, (700.0, 585.0), Aim::Join(2, None)),
            ("a tab over its neighbour", TAB, (300.0, 585.0), Aim::Join(2, Some(1))),
            ("a tab a little above its neighbour", TAB, (300.0, 565.0), Aim::Join(2, Some(1))),
            ("a tab in its own group", TAB, (466.0, 500.0), Aim::Beside(2, Side::Left)),
            ("a tab in the middle of its own group", TAB, (500.0, 500.0), Aim::Floats),
            ("a document over its neighbour", DOCUMENT, (300.0, 10.0), Aim::Join(1, Some(1))),
            ("a document in the middle", DOCUMENT, (534.0, 200.0), Aim::Beside(1, Side::Right)),
            ("a document at a tool's title", DOCUMENT, (100.0, 10.0), Aim::Floats),
            ("a document at a tool's diamond", DOCUMENT, (100.0, 300.0), Aim::Floats),
            ("a document at an edge", DOCUMENT, (777.0, 300.0), Aim::Floats),
        ];
        for (what, load, (x, y), aim) in rows {
            assert_eq!(load.aim(&field(), point(px(x), px(y)), false), aim, "{what}");
        }
    }

    #[test]
    fn in_its_own_title_it_stays() {
        assert_eq!(TOOL.aim(&field(), point(px(100.0), px(10.0)), false), Aim::Stays);
    }
    #[test]
    fn a_guide_leaves_the_rows_free() {
        assert_eq!(TOOL.aim(&field(), point(px(500.0), px(13.0)), false), Aim::Join(1, None));
    }
    #[test]
    fn its_own_edge_is_not_offered() {
        assert_eq!(TOOL.aim(&field(), point(px(23.0), px(300.0)), false), Aim::Floats);
    }
    #[test]
    fn a_document_joins_no_tool() {
        assert_eq!(DOCUMENT.aim(&field(), point(px(100.0), px(10.0)), false), Aim::Floats);
    }

    #[test]
    fn with_the_key_nothing_docks() {
        let over_a_guide = point(px(500.0), px(200.0));
        assert_eq!(TOOL.aim(&field(), over_a_guide, true), Aim::Floats);
        let full = Load { may_float: false, ..TOOL };
        assert_eq!(full.aim(&field(), over_a_guide, true), Aim::Stays);
    }

    /// Only what can be done is shown.
    #[test]
    fn so_many_guides_are_shown() {
        let rows = [
            ("a tool over documents", TOOL, (500.0, 200.0), 8),
            ("a tool over its own group", TOOL, (100.0, 200.0), 3),
            ("a tool outside", TOOL, (-50.0, 200.0), 3),
            ("a tab over its own group", TAB, (500.0, 500.0), 8),
            ("a tab in its own row", TAB, (300.0, 585.0), 0),
            ("a document over documents", DOCUMENT, (500.0, 200.0), 4),
            ("a document over a tool", DOCUMENT, (100.0, 200.0), 0),
        ];
        for (what, load, (x, y), count) in rows {
            assert_eq!(load.guides(&field(), point(px(x), px(y))).len(), count, "{what}");
        }
    }

    #[test]
    fn the_shade_is_the_place_that_it_takes() {
        let rows = [
            (Aim::Join(0, None), Some(at(0.0, 0.0, 200.0, 600.0))),
            (Aim::Join(2, Some(1)), Some(at(274.0, 574.0, 74.0, 26.0))),
            (Aim::Beside(1, Side::Left), Some(at(200.0, 0.0, 240.0, 400.0))),
            (Aim::Beside(1, Side::Right), Some(at(560.0, 0.0, 240.0, 400.0))),
            (Aim::Beside(1, Side::Top), Some(at(200.0, 0.0, 600.0, 200.0))),
            (Aim::Beside(2, Side::Bottom), Some(at(200.0, 500.0, 600.0, 100.0))),
            (Aim::Edge(Side::Left), Some(at(0.0, 0.0, 90.0, 600.0))),
            (Aim::Edge(Side::Right), Some(at(580.0, 0.0, 220.0, 600.0))),
            (Aim::Edge(Side::Top), Some(at(200.0, 0.0, 600.0, 150.0))),
            (Aim::Floats, None),
            (Aim::Stays, None),
            // A group that is gone meanwhile.
            (Aim::Join(7, None), None),
            (Aim::Beside(7, Side::Left), None),
        ];
        for (aim, shade) in rows {
            assert_eq!(field().shade(aim), shade, "{aim:?}");
        }
    }

    #[test]
    fn a_panel_gets_what_it_wants_and_leaves_the_other_its_least() {
        let rows = [
            ("half", (600.0, None, 100.0, 100.0), 300.0),
            ("what it wants", (600.0, Some(200.0), 100.0, 100.0), 200.0),
            ("its least", (600.0, Some(50.0), 180.0, 100.0), 180.0),
            ("more than is there", (600.0, Some(900.0), 100.0, 250.0), 350.0),
            ("too little for both", (300.0, Some(200.0), 200.0, 200.0), 150.0),
        ];
        for (what, (room, wanted, least, other), gets) in rows {
            assert_eq!(share(room, wanted, least, other), gets, "{what}");
        }
    }
}
