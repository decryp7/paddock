//! The place in a list that is far taller than a scroll area can be. GPUI counts pixels in 32 bits, and from 16.7 million of them on a step
//! of one is lost. So the place is kept here in 64 bits, and only the distance of the visible rows from it reaches GPUI.

/// The least height of the thumb, in pixels.
pub const THUMB: f64 = 28.0;

/// Where a list of rows of one height is scrolled to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scroll {
    /// The pixels of the list above the top of the view.
    pub top: f64,
    /// The number of rows.
    pub count: u64,
    /// The height of a row.
    pub row: f64,
    /// The height of the view.
    pub view: f64,
}

impl Scroll {
    /// An empty list with rows of this height.
    pub fn new(row: f64) -> Self {
        Self {
            top: 0.0,
            count: 0,
            row,
            view: 0.0,
        }
    }

    /// The farthest that it scrolls.
    pub fn most(&self) -> f64 {
        (self.count as f64 * self.row - self.view).max(0.0)
    }

    /// Scrolls to a distance from the top, as far as there is something. Not a number: it stays.
    pub fn to(&mut self, top: f64) {
        if !top.is_nan() {
            self.top = top.clamp(0.0, self.most());
        }
    }

    /// Scrolls by this many pixels.
    pub fn by(&mut self, pixels: f64) {
        self.to(self.top + pixels);
    }

    /// Whether the last row is in view.
    pub fn at_end(&self) -> bool {
        self.top >= self.most() - 0.5
    }

    /// The places in view, those that are cut included.
    pub fn visible(&self) -> std::ops::Range<u64> {
        let first = (self.top / self.row) as u64;
        let last = ((self.top + self.view) / self.row).ceil() as u64;
        first.min(self.count)..last.min(self.count)
    }

    /// The top of a row in the view.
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

    /// Shows a row in the middle.
    pub fn centre(&mut self, place: u64) {
        self.to((place as f64 + 0.5) * self.row - self.view / 2.0);
    }

    /// The top and the height of the thumb, when there is something to scroll.
    pub fn thumb(&self) -> Option<(f64, f64)> {
        let most = self.most();
        let high = (self.view * self.view / (self.view + most)).max(THUMB).min(self.view);
        (most > 0.0 && self.view > 0.0).then(|| (self.top / most * (self.view - high), high))
    }

    /// Scrolls so that the top of the thumb is at `y`.
    pub fn thumb_to(&mut self, y: f64) {
        if let Some((_, high)) = self.thumb() {
            let room = self.view - high;
            self.to(if y >= room { self.most() } else { y / room * self.most() });
        }
    }
}
