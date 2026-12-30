//! Taking a widget with the pointer: to another place, or at an edge to another size.

use super::grid::{self, Grid};
use super::{Board, Tiles, View};
use gpui::{App, Bounds, Context, Pixels, Point, Window, point, px, size};
use paddock_widgets::{Edit, GridGesture, PlacementId, Rect, Stored, WidgetError};
use std::time::{Duration, Instant};

/// How far the pointer goes before a widget follows it, so that a click stays a click.
const FAR_ENOUGH: f64 = 4.0;

/// Which edges of a widget are dragged to resize it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Side {
    pub(super) right: bool,
    pub(super) bottom: bool,
}

/// A widget that is dragged. Places are the board's own, from its upper left corner.
pub(super) struct Drag {
    pub(super) id: PlacementId,
    /// `None` moves the whole widget.
    pub(super) side: Option<Side>,
    /// Where the button went down, in the window.
    pub(super) from: Point<Pixels>,
    /// Where the pointer is, in the window.
    pub(super) at: Point<Pixels>,
    /// From the corner that follows the pointer to the pointer.
    pub(super) grip: Point<Pixels>,
    pub(super) start: Bounds<Pixels>,
    pub(super) cells: Rect,
    pub(super) target: Rect,
    /// The pointer went far enough.
    pub(super) active: bool,
    /// When the board was last pulled along.
    pub(super) pulled: Instant,
}

impl Drag {
    /// Where the widget is while the pointer is here.
    pub(super) fn shown(&self, pointer: Point<Pixels>, grid: &Grid) -> Bounds<Pixels> {
        let corner = pointer - self.grip;
        let Some(side) = self.side else {
            return Bounds::new(corner, self.start.size);
        };
        let origin = self.start.origin;
        let least = grid.row;
        let width = if side.right {
            (corner.x - origin.x).min(grid.width - origin.x)
        } else {
            self.start.size.width
        };
        let height = if side.bottom { corner.y - origin.y } else { self.start.size.height };
        Bounds::new(origin, size(width.max(least), height.max(least)))
    }
}

impl<T: Tiles> Board<T> {
    pub(super) fn grab(&mut self, id: &PlacementId, side: Option<Side>, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        window.prevent_default();
        cx.stop_propagation();
        if let Some(part) = self.parts.get(id) {
            part.focus.focus(window, cx);
        }
        let placed = self.placed(0);
        let (Some(grid), Some((_, cells))) = (self.grid, placed.iter().find(|(i, _)| i == id)) else {
            return;
        };
        if self.busy {
            return;
        }
        let start = grid.place(*cells);
        let corner = if side.is_some() { start.bottom_right() } else { start.origin };
        self.drag = Some(Drag {
            id: id.clone(),
            side,
            from: at,
            at,
            grip: self.on_board(at) - corner,
            start,
            cells: *cells,
            target: *cells,
            active: false,
            pulled: cx.background_executor().now(),
        });
        self.said = None;
        cx.notify();
    }

    /// From a place in the window to one on the board.
    pub(super) fn on_board(&self, at: Point<Pixels>) -> Point<Pixels> {
        at - self.body.origin - point(px(0.0), self.scroll.offset().y)
    }

    pub(super) fn drag_to(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = &mut self.drag else { return };
        drag.at = at;
        let way = at - drag.from;
        if !drag.active && (drag.side.is_some() || way.magnitude() >= FAR_ENOUGH) {
            drag.active = true;
            drag.pulled = cx.background_executor().now();
        }
        self.aim();
        cx.notify();
    }

    /// What the crate says to this gesture. Nothing is changed.
    pub(super) fn would(&self, gesture: GridGesture) -> Option<Result<View<T::Catalogue>, WidgetError>> {
        let view = self.view.as_ref()?;
        let now = Stored::<T::Catalogue>::at(view.layout.clone(), view.revision);
        Some(now.and_then(|now| now.preview(view.revision, gesture)))
    }

    /// Looks up which cells the dragged widget would take, and what the others would do.
    pub(super) fn aim(&mut self) {
        let (Some(drag), Some(grid)) = (&self.drag, self.grid) else {
            return;
        };
        if !drag.active {
            return;
        }
        let shown = drag.shown(self.on_board(drag.at), &grid);
        let target = match drag.side {
            None => grid.moved(drag.cells, shown.origin),
            Some(_) => grid.resized(drag.cells, shown.size),
        };
        if target == drag.target {
            return;
        }
        let gesture = GridGesture::Place {
            id: drag.id.clone(),
            rect: target,
        };
        // conformance: dropped-error — where it can't go the others stay, and the keeper says why when the person lets go there.
        self.preview = self.would(gesture).and_then(Result::ok);
        if let Some(drag) = &mut self.drag {
            drag.target = target;
        }
    }

    pub(super) fn drop(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else { return };
        if drag.target == drag.cells {
            self.preview = None;
        } else {
            let gesture = GridGesture::Place {
                id: drag.id,
                rect: drag.target,
            };
            self.edit(Edit::Arrange { gesture }, cx);
        }
        cx.notify();
    }

    pub(super) fn cancel(&mut self) {
        if self.drag.take().is_some() {
            self.preview = None;
        }
    }

    /// Scrolls on while something is dragged near the upper or lower edge.
    pub(super) fn pull(&mut self, window: &Window, cx: &App) {
        let Some(drag) = self.drag.as_mut().filter(|d| d.active) else {
            return;
        };
        let speed = grid::pull(drag.at.y - self.body.top(), self.body.size.height);
        let now = cx.background_executor().now();
        // After a pause it goes on slowly, not with a jump.
        let time = now.saturating_duration_since(drag.pulled).min(Duration::from_millis(50));
        drag.pulled = now;
        if speed != 0.0 {
            let mut to = self.scroll.offset();
            to.y -= px(speed * time.as_secs_f32());
            self.scroll.set_offset(to);
            self.aim();
            window.request_animation_frame();
        }
    }
}
