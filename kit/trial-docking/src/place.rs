//! The decisions of the trial, without a window: places, scaling, guides and the one end of a drag.
//!
//! "Desk" places count over all displays, y downwards: points on macOS, physical pixels on Windows. "Local" places count from the corner of a
//! window's content, in the units that GPUI draws with.

/// A place.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct P {
    pub x: f64,
    pub y: f64,
}

/// A rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct R {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

pub const fn p(x: f64, y: f64) -> P {
    P { x, y }
}

pub const fn r(x: f64, y: f64, w: f64, h: f64) -> R {
    R { x, y, w, h }
}

impl R {
    pub fn corner(self) -> P {
        p(self.x, self.y)
    }

    pub fn holds(self, at: P) -> bool {
        at.x >= self.x && at.x < self.x + self.w && at.y >= self.y && at.y < self.y + self.h
    }
}

/// macOS counts from the lower left corner of the first display.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn flipped(rect: R, first_display_height: f64) -> R {
    R {
        y: first_display_height - rect.y - rect.h,
        ..rect
    }
}

/// A desk place inside a window's content, in the window's own units.
pub fn local(at: P, content: R, scale: f64) -> P {
    p((at.x - content.x) / scale, (at.y - content.y) / scale)
}

/// Where the content's corner has to be, so that the pointer stays at `grab` (local). `scale` is the moved window's, as it is now.
pub fn corner_for(pointer: P, grab: P, scale: f64) -> P {
    p(pointer.x - grab.x * scale, pointer.y - grab.y * scale)
}

/// The two plain windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plain {
    A,
    B,
}

/// The two panels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    One,
    Two,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
    Middle,
}

/// Where each panel is: in a plain window, or, when it isn't listed, in a window of its own.
#[derive(Debug, Clone, PartialEq)]
pub struct Board(Vec<(Panel, Plain, Side)>);

impl Default for Board {
    fn default() -> Self {
        Self(vec![(Panel::One, Plain::A, Side::Left), (Panel::Two, Plain::A, Side::Middle)])
    }
}

impl Board {
    pub fn dock(&mut self, panel: Panel, plain: Plain, side: Side) {
        self.loosen(panel);
        self.0.push((panel, plain, side));
    }

    pub fn loosen(&mut self, panel: Panel) {
        self.0.retain(|(known, ..)| *known != panel);
    }

    pub fn is_loose(&self, panel: Panel) -> bool {
        self.0.iter().all(|(known, ..)| *known != panel)
    }

    /// The panels of a window with their places, for a content of this size.
    pub fn places(&self, plain: Plain, w: f64, h: f64) -> Vec<(Panel, R)> {
        let mine: Vec<_> = self.0.iter().filter(|(_, at, _)| *at == plain).collect();
        let sides: Vec<_> = mine.iter().map(|(.., side)| *side).collect();
        mine.iter()
            .map(|(panel, ..)| *panel)
            .zip(arrange(&sides, r(0.0, 0.0, w, h)))
            .collect()
    }

    /// The place that one more panel at `side` would take: exactly what docking gives it.
    pub fn preview(&self, plain: Plain, side: Side, w: f64, h: f64) -> R {
        let mut sides: Vec<_> = self.0.iter().filter(|(_, at, _)| *at == plain).map(|(.., side)| *side).collect();
        sides.push(side);
        arrange(&sides, r(0.0, 0.0, w, h)).last().copied().unwrap_or_default()
    }
}

/// Each side takes half of what is left; the middle ones share the rest, one below the other.
fn arrange(sides: &[Side], mut left: R) -> Vec<R> {
    let mut places = vec![R::default(); sides.len()];
    for (place, side) in places.iter_mut().zip(sides) {
        let (w, h) = (left.w / 2.0, left.h / 2.0);
        let (taken, rest) = match side {
            Side::Left => (R { w, ..left }, R { x: left.x + w, w, ..left }),
            Side::Right => (R { x: left.x + w, w, ..left }, R { w, ..left }),
            Side::Top => (R { h, ..left }, R { y: left.y + h, h, ..left }),
            Side::Bottom => (R { y: left.y + h, h, ..left }, R { h, ..left }),
            Side::Middle => continue,
        };
        (*place, left) = (taken, rest);
    }
    let h = left.h / sides.iter().filter(|side| **side == Side::Middle).count().max(1) as f64;
    let middles = places.iter_mut().zip(sides).filter(|(_, side)| **side == Side::Middle);
    for (row, (place, _)) in middles.enumerate() {
        *place = R {
            y: left.y + h * row as f64,
            h,
            ..left
        };
    }
    places
}

/// The size of a guide and the distance between two of them.
const GUIDE: f64 = 40.0;
const STEP: f64 = 48.0;

/// The five guides of a window, local. None when they don't fit.
pub fn guides(w: f64, h: f64) -> Vec<(Side, R)> {
    let whole = 2.0 * STEP + GUIDE;
    if w < whole || h < whole {
        return Vec::new();
    }
    let at = |side, dx: f64, dy: f64| {
        let (x, y) = ((w - GUIDE) / 2.0 + dx * STEP, (h - GUIDE) / 2.0 + dy * STEP);
        (side, r(x, y, GUIDE, GUIDE))
    };
    vec![
        at(Side::Middle, 0.0, 0.0),
        at(Side::Left, -1.0, 0.0),
        at(Side::Right, 1.0, 0.0),
        at(Side::Top, 0.0, -1.0),
        at(Side::Bottom, 0.0, 1.0),
    ]
}

/// The guide below the pointer. `content` is the window's on the desk.
pub fn guide_at(pointer: P, content: R, scale: f64) -> Option<Side> {
    let at = local(pointer, content, scale);
    guides(content.w / scale, content.h / scale)
        .into_iter()
        .find_map(|(side, place)| place.holds(at).then_some(side))
}

/// A panel comes loose after this distance, local.
const LOOSE_AFTER: f64 = 12.0;

/// One drag, from the press on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drag {
    start: P,
    scale: f64,
    loose: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Too near to the start.
    Wait,
    /// This move brings the panel loose.
    ComeLoose,
    /// The window follows.
    Follow,
}

/// How a drag ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// The button went up.
    Released,
    Esc,
    /// The button went up where nobody heard it.
    LostButton,
    WindowClosed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// It never came loose.
    Click,
    Dock(Plain, Side),
    Float,
    /// Everything as before.
    Back,
}

impl Drag {
    pub fn new(start: P, scale: f64) -> Self {
        Self {
            start,
            scale,
            loose: false,
        }
    }

    pub fn is_loose(self) -> bool {
        self.loose
    }

    pub fn moved(&mut self, pointer: P) -> Step {
        if self.loose {
            return Step::Follow;
        }
        let far = (pointer.x - self.start.x).hypot(pointer.y - self.start.y);
        if far < LOOSE_AFTER * self.scale {
            return Step::Wait;
        }
        self.loose = true;
        Step::ComeLoose
    }

    /// The one end. `over` is the guide below the pointer.
    pub fn end(self, why: End, over: Option<(Plain, Side)>) -> Outcome {
        match (self.loose, why, over) {
            (false, ..) => Outcome::Click,
            (true, End::Released, Some((plain, side))) => Outcome::Dock(plain, side),
            (true, End::Released, None) => Outcome::Float,
            (true, End::Esc | End::LostButton | End::WindowClosed, _) => Outcome::Back,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mac_place_is_turned_around_at_the_first_display() {
        let table = [
            ("on the first display", r(100.0, 200.0, 300.0, 400.0), r(100.0, 400.0, 300.0, 400.0)),
            ("on a display above it", r(0.0, 1100.0, 10.0, 10.0), r(0.0, -110.0, 10.0, 10.0)),
            (
                "on a display left of it and lower",
                r(-500.0, -200.0, 10.0, 50.0),
                r(-500.0, 1150.0, 10.0, 50.0),
            ),
        ];
        for (name, mac, desk) in table {
            assert_eq!(flipped(mac, 1000.0), desk, "{name}");
            assert_eq!(flipped(desk, 1000.0), mac, "{name}, back");
        }
    }

    #[test]
    fn the_pointer_stays_at_its_place_in_the_title_at_every_scaling() {
        let table = [
            ("no scaling", p(500.0, 300.0), 1.0, p(470.0, 290.0)),
            ("150 percent", p(500.0, 300.0), 1.5, p(455.0, 285.0)),
            ("200 percent, display at the left", p(-500.0, 300.0), 2.0, p(-560.0, 280.0)),
        ];
        let grab = p(30.0, 10.0);
        for (name, pointer, scale, corner) in table {
            assert_eq!(corner_for(pointer, grab, scale), corner, "{name}");
            assert_eq!(local(pointer, r(corner.x, corner.y, 9.0, 9.0), scale), grab, "{name}, back");
        }
    }

    #[test]
    fn a_guide_is_found_below_the_pointer() {
        // 400 x 300 local: the middle guide is at 180..220, 130..170.
        let table = [
            ("middle", p(200.0, 150.0), Some(Side::Middle)),
            ("its first point", p(180.0, 130.0), Some(Side::Middle)),
            ("just past it", p(220.0, 150.0), None),
            ("left", p(152.0, 150.0), Some(Side::Left)),
            ("right", p(248.0, 150.0), Some(Side::Right)),
            ("top", p(200.0, 102.0), Some(Side::Top)),
            ("bottom", p(200.0, 198.0), Some(Side::Bottom)),
            ("between two arms", p(152.0, 102.0), None),
            ("outside the window", p(-5.0, 150.0), None),
        ];
        for (name, at, side) in table {
            for (scale, corner) in [(1.0, p(0.0, 0.0)), (1.5, p(-900.0, 40.0)), (2.0, p(70.0, -300.0))] {
                let content = r(corner.x, corner.y, 400.0 * scale, 300.0 * scale);
                let pointer = p(corner.x + at.x * scale, corner.y + at.y * scale);
                assert_eq!(guide_at(pointer, content, scale), side, "{name} at scaling {scale}");
            }
        }
        assert_eq!(
            guide_at(p(50.0, 50.0), r(0.0, 0.0, 100.0, 100.0), 1.0),
            None,
            "a small window has no guides"
        );
    }

    #[test]
    fn every_end_of_a_drag_has_its_outcome() {
        let over = Some((Plain::B, Side::Left));
        let table = [
            (false, End::Released, over, Outcome::Click),
            (false, End::Esc, None, Outcome::Click),
            (true, End::Released, over, Outcome::Dock(Plain::B, Side::Left)),
            (true, End::Released, None, Outcome::Float),
            (true, End::Esc, over, Outcome::Back),
            (true, End::Esc, None, Outcome::Back),
            (true, End::LostButton, over, Outcome::Back),
            (true, End::WindowClosed, over, Outcome::Back),
        ];
        for (loose, why, over, outcome) in table {
            let mut drag = Drag::new(p(10.0, 10.0), 1.0);
            if loose {
                assert_eq!(drag.moved(p(50.0, 10.0)), Step::ComeLoose);
            }
            assert_eq!(drag.end(why, over), outcome, "loose {loose}, {why:?}, {over:?}");
        }
    }

    #[test]
    fn a_panel_comes_loose_once_and_only_after_the_distance() {
        for scale in [1.0, 2.0] {
            let mut drag = Drag::new(p(0.0, 0.0), scale);
            let steps = [
                (11.0, Step::Wait),
                (12.0, Step::ComeLoose),
                (0.0, Step::Follow),
                (90.0, Step::Follow),
            ];
            for (x, step) in steps {
                assert_eq!(drag.moved(p(x * scale, 0.0)), step, "{x} at scaling {scale}");
            }
        }
    }

    #[test]
    fn docking_takes_exactly_the_place_that_was_shown_and_keeps_each_panel_once() {
        for plain in [Plain::A, Plain::B] {
            for side in [Side::Left, Side::Right, Side::Top, Side::Bottom, Side::Middle] {
                let mut board = Board::default();
                board.loosen(Panel::One);
                assert!(board.is_loose(Panel::One));
                let shown = board.preview(plain, side, 400.0, 300.0);
                board.dock(Panel::One, plain, side);
                board.dock(Panel::One, plain, side);
                let places = board.places(plain, 400.0, 300.0);
                let mine: Vec<_> = places.iter().filter(|(panel, _)| *panel == Panel::One).collect();
                assert_eq!(mine, [&(Panel::One, shown)], "{plain:?} {side:?}");
                let area: f64 = places.iter().map(|(_, at)| at.w * at.h).sum();
                assert!(area <= 400.0 * 300.0, "the panels don't cover each other: {places:?}");
            }
        }
    }

    #[test]
    fn the_first_places_are_as_written() {
        let places = Board::default().places(Plain::A, 400.0, 300.0);
        let wanted = [(Panel::One, r(0.0, 0.0, 200.0, 300.0)), (Panel::Two, r(200.0, 0.0, 200.0, 300.0))];
        assert_eq!(places, wanted);
        assert_eq!(
            Board::default().preview(Plain::B, Side::Bottom, 400.0, 300.0),
            r(0.0, 150.0, 400.0, 150.0)
        );
    }
}
