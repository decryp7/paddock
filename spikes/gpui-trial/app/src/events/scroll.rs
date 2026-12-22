//! The place in a list that is far taller than a scroll area can be. GPUI counts px in 32 bits: from 16.7 million px on a step of
//! one px is lost. So the place is kept here in 64 bits, and only the distance of the visible rows from it reaches GPUI
//! (Debrief's `scroll-map.ts` does the same for the browser).

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scroll {
    /// The px of the whole list above the top of the view.
    pub top: f64,
    pub count: u64,
    pub row: f64,
    pub view: f64,
}

/// The least height of the thumb, px.
const THUMB: f64 = 28.0;

impl Scroll {
    pub fn new(row: f64) -> Self {
        Self {
            top: 0.0,
            count: 0,
            row,
            view: 0.0,
        }
    }

    pub fn most(&self) -> f64 {
        (self.count as f64 * self.row - self.view).max(0.0)
    }

    pub fn to(&mut self, top: f64) {
        self.top = if top.is_finite() { top.clamp(0.0, self.most()) } else { self.top };
    }

    pub fn by(&mut self, px: f64) {
        self.to(self.top + px);
    }

    pub fn at_end(&self) -> bool {
        self.top >= self.most() - 0.5
    }

    /// The places that are in the view, a part of a row included.
    pub fn visible(&self) -> std::ops::Range<u64> {
        let first = (self.top / self.row) as u64;
        let last = ((self.top + self.view) / self.row).ceil() as u64;
        first.min(self.count)..last.min(self.count)
    }

    /// Where a row's top is in the view.
    pub fn y(&self, place: u64) -> f32 {
        (place as f64 * self.row - self.top) as f32
    }

    /// Moves as little as needed to show a row whole.
    pub fn reveal(&mut self, place: u64) {
        let y = place as f64 * self.row;
        if y < self.top {
            self.to(y);
        } else if y + self.row > self.top + self.view {
            self.to(y + self.row - self.view);
        }
    }

    pub fn centre(&mut self, place: u64) {
        self.to((place as f64 + 0.5) * self.row - self.view / 2.0);
    }

    /// The thumb's top and height in a track of the view's height, when there is something to scroll.
    pub fn thumb(&self) -> Option<(f64, f64)> {
        let most = self.most();
        let high = (self.view * self.view / (self.view + most)).max(THUMB).min(self.view);
        (most > 0.0).then(|| (self.top / most * (self.view - high), high))
    }

    /// Scrolls so that the thumb's top is at `y`.
    pub fn thumb_to(&mut self, y: f64) {
        if let Some((_, high)) = self.thumb() {
            let room = self.view - high;
            self.to(if y >= room { self.most() } else { y / room * self.most() });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fifty_million() -> Scroll {
        Scroll {
            count: 50_000_000,
            view: 600.0,
            ..Scroll::new(24.0)
        }
    }

    #[test]
    fn one_px_is_one_px_everywhere() {
        let mut s = fifty_million();
        // Row 524,288 is where 32 bits begin to lose steps, row 900,000 is in the brief, and the last is the end.
        for place in [0, 524_288, 900_000, 25_000_000, 49_999_900] {
            s.to(place as f64 * s.row);
            for step in 1..=48 {
                let before = s.y(place);
                s.by(1.0);
                assert_eq!(before - s.y(place), 1.0, "row {place}, step {step}");
            }
            // The same with 32 bits, the way GPUI's own list counts it.
            let there = (place as f64 * s.row) as f32;
            assert_eq!(there + 1.0 == there, place > 699_050, "row {place}");
        }
    }

    #[test]
    fn the_thumb_reaches_both_ends_and_every_part() {
        let mut s = fifty_million();
        assert_eq!(s.thumb().unwrap().0, 0.0);
        s.thumb_to(1e9);
        assert!(s.at_end());
        assert_eq!(s.visible().end, 50_000_000);
        s.thumb_to(-5.0);
        assert_eq!(s.top, 0.0);
        s.thumb_to((s.view - THUMB) / 2.0);
        assert_eq!(s.visible().start, 24_999_987);
        s.to(f64::NAN);
        assert_eq!(s.visible().start, 24_999_987);
    }

    #[test]
    fn a_row_is_revealed_with_the_least_movement() {
        let mut s = fifty_million();
        s.reveal(10);
        assert_eq!(s.top, 0.0);
        s.reveal(25);
        assert_eq!(s.top, 24.0);
        s.reveal(1);
        assert_eq!(s.top, 24.0);
        s.reveal(0);
        assert_eq!(s.top, 0.0);
        s.centre(1000);
        assert_eq!(s.y(1000), 288.0);
    }
}
