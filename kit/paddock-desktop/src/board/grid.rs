//! Between pixels and cells. What a gesture means is decided by `paddock-widgets`.

use gpui::{Bounds, Pixels, Point, Size, bounds, point, px, size};
use paddock_widgets::Rect;

/// The measures of a board.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Grid {
    /// The width of the whole board.
    pub width: Pixels,
    /// The height of one row.
    pub row: Pixels,
    /// The room between two widgets.
    pub gap: Pixels,
    /// How many columns it has.
    pub columns: u8,
}

impl Grid {
    fn column(&self) -> Pixels {
        let n = f32::from(self.columns.max(1));
        ((self.width - self.gap * (n - 1.0)) / n).max(px(1.0))
    }

    /// Where these cells are, from the board's upper left corner.
    pub fn place(&self, r: Rect) -> Bounds<Pixels> {
        let (column, row) = (self.column(), self.row);
        let side = |cells: u8, one: Pixels| one * f32::from(cells) + self.gap * (f32::from(cells) - 1.0);
        bounds(
            point((column + self.gap) * f32::from(r.x), (row + self.gap) * f32::from(r.y)),
            size(side(r.w, column), side(r.h, row)),
        )
    }

    /// The cells for a widget of the size `from` whose corner is at `at`: the nearest ones inside the board.
    pub fn moved(&self, from: Rect, at: Point<Pixels>) -> Rect {
        let x = nearest(at.x / (self.column() + self.gap), 0, self.columns.saturating_sub(from.w).into());
        let y = nearest(at.y / (self.row + self.gap), 0, u16::MAX);
        // `x` is at most the number of columns.
        Rect { x: x as u8, y, ..from }
    }

    /// The cells for the widget `from` when it has this size: the nearest ones, at least one, inside the board.
    pub fn resized(&self, from: Rect, to: Size<Pixels>) -> Rect {
        let most = self.columns.saturating_sub(from.x).max(1);
        let w = nearest((to.width + self.gap) / (self.column() + self.gap), 1, most.into());
        let h = nearest((to.height + self.gap) / (self.row + self.gap), 1, u8::MAX.into());
        // Both are at most 255.
        Rect {
            w: w as u8,
            h: h as u8,
            ..from
        }
    }
}

/// The nearest whole number from `least` to `most`; a number that is none gives `least`.
fn nearest(value: f32, least: u16, most: u16) -> u16 {
    // `as` stops at the ends of the type and makes 0 of what is no number.
    (value.round() as u16).clamp(least, most)
}

/// How far to scroll so that this part of the board is seen: not at all when it is, else as little as possible. A part that is higher than
/// the view is seen from its top.
pub fn reveal(top: Pixels, bottom: Pixels, scrolled: Pixels, view: Pixels) -> Pixels {
    if top < scrolled || bottom - top > view {
        top
    } else if bottom > scrolled + view {
        bottom - view
    } else {
        scrolled
    }
}

/// How fast the board scrolls while something is dragged near its upper or lower edge, in pixels per second: the nearer, the faster.
pub fn pull(pointer: Pixels, view: Pixels) -> f32 {
    const EDGE: f32 = 48.0;
    const FASTEST: f32 = 960.0;
    let (pointer, view) = (f32::from(pointer), f32::from(view));
    let near = |distance: f32| ((EDGE - distance) / EDGE).clamp(0.0, 1.0) * FASTEST;
    near(view - pointer) - near(pointer)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Twelve columns of 80 pixels.
    const BOARD: Grid = Grid {
        width: px(12.0 * 80.0 + 11.0 * 16.0),
        row: px(24.0),
        gap: px(16.0),
        columns: 12,
    };

    const fn cells(x: u8, y: u16, w: u8, h: u8) -> Rect {
        Rect { x, y, w, h }
    }

    #[test]
    fn cells_have_a_place_in_pixels() {
        assert_eq!(
            BOARD.place(cells(0, 0, 1, 1)),
            bounds(point(px(0.0), px(0.0)), size(px(80.0), px(24.0)))
        );
        assert_eq!(
            BOARD.place(cells(4, 2, 3, 6)),
            bounds(point(px(384.0), px(80.0)), size(px(272.0), px(224.0)))
        );
    }

    #[test]
    fn a_moved_widget_takes_the_nearest_cells_inside_the_board() {
        let from = cells(3, 3, 4, 5);
        for (x, y, to) in [
            (0.0, 0.0, (0, 0)),
            (47.0, 19.0, (0, 0)),
            (49.0, 21.0, (1, 1)),
            (-500.0, -500.0, (0, 0)),
            (5000.0, 400.0, (8, 10)),
            (f32::NAN, f32::NAN, (0, 0)),
        ] {
            assert_eq!(BOARD.moved(from, point(px(x), px(y))), cells(to.0, to.1, 4, 5), "{x}, {y}");
        }
    }

    #[test]
    fn a_resized_widget_takes_the_nearest_size_inside_the_board() {
        let from = cells(8, 3, 4, 5);
        for (w, h, to) in [
            (272.0, 64.0, (3, 2)),
            (319.0, 83.0, (3, 2)),
            (321.0, 85.0, (4, 3)),
            (5000.0, 24.0, (4, 1)),
            (-50.0, -50.0, (1, 1)),
            (80.0, 1_000_000.0, (1, 255)),
        ] {
            assert_eq!(BOARD.resized(from, size(px(w), px(h))), cells(8, 3, to.0, to.1), "{w}, {h}");
        }
    }

    #[test]
    fn as_little_as_possible_is_scrolled() {
        let to = |top: f32, bottom: f32| f32::from(reveal(px(top), px(bottom), px(100.0), px(300.0)));
        assert_eq!(to(100.0, 400.0), 100.0);
        assert_eq!(to(50.0, 120.0), 50.0);
        assert_eq!(to(350.0, 450.0), 150.0);
        // Higher than the view.
        assert_eq!(to(120.0, 900.0), 120.0);
    }

    #[test]
    fn near_an_edge_the_board_is_pulled_along() {
        let speed = |at: f32| pull(px(at), px(400.0));
        assert_eq!((speed(200.0), speed(48.0), speed(352.0)), (0.0, 0.0, 0.0));
        assert_eq!((speed(24.0), speed(376.0)), (-480.0, 480.0));
        assert_eq!((speed(-90.0), speed(900.0)), (-960.0, 960.0));
    }
}
