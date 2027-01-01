//! Which part of the time is seen, and where a time stands. Times are whole microseconds since 1970.

use debrief_core::time_span::TimeSpan;

/// The shortest time that the timeline shows, in microseconds: then one of them is a point wide or more.
pub const LEAST: f64 = 500.0;
/// A quarter of what 64 bits hold, about 73,000 years each way: so no sum of two times overflows.
const FAR: i64 = i64::MAX / 4;
/// The least part of the minimap that the window takes, so that a hand finds it.
const WINDOW: f32 = 0.012;

/// A time from its first microsecond up to, but without, its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Span {
    from: i64,
    to: i64,
}

impl Span {
    /// The time between two moments in any order, at least one microsecond long.
    pub fn new(a: i64, b: i64) -> Self {
        let (a, b) = (a.clamp(-FAR, FAR), b.clamp(-FAR, FAR));
        let from = a.min(b);
        Self {
            from,
            to: a.max(b).max(from + 1),
        }
    }

    /// Its first microsecond.
    pub fn from(self) -> i64 {
        self.from
    }

    /// The first microsecond after it.
    pub fn to(self) -> i64 {
        self.to
    }

    /// How long it is.
    pub fn long(self) -> i64 {
        self.to - self.from
    }

    /// A range of the engine, all of its last millisecond too.
    pub fn of(range: TimeSpan) -> Self {
        Self::new(micros(range.from()), range.until().map_or(FAR, micros))
    }

    /// It in milliseconds, for a question to the engine: each millisecond that it touches is in it.
    pub fn millis(self) -> TimeSpan {
        TimeSpan::holding(self.from.div_euclid(1_000), (self.to - 1).div_euclid(1_000))
    }

    /// What both have, when there is something.
    pub fn common(self, other: Self) -> Option<Self> {
        let (from, to) = (self.from.max(other.from), self.to.min(other.to));
        (from < to).then_some(Self { from, to })
    }
}

/// The engine counts milliseconds, the picture microseconds. This is the one place that turns a moment; a range goes through [`Span::of`] and
/// [`Span::millis`], because the engine's old forms count their last millisecond too.
pub fn micros(millis: i64) -> i64 {
    millis.saturating_mul(1_000).clamp(-FAR, FAR)
}

/// Something that takes time, as it stands in a plot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Band {
    /// Its left edge, in points.
    pub from: f32,
    /// Its right edge. A moment has both at one place.
    pub to: f32,
    /// Whether it began before the part that is seen, and whether it goes on after it.
    pub cut: (bool, bool),
}

impl Band {
    /// Whether it is a moment.
    pub fn is_moment(&self) -> bool {
        self.from == self.to
    }

    /// How wide it is.
    pub fn wide(&self) -> f32 {
        self.to - self.from
    }
}

/// Which edge of the minimap's window is held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hold {
    /// The window itself: it moves.
    Whole,
    /// Its beginning.
    From,
    /// Its end.
    To,
}

/// Whether a part of the time goes along with the end when new rows come.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Follow {
    /// It stays where the person put it.
    #[default]
    Off,
    /// It shows the end.
    End,
}

/// The whole time and the part of it that is seen. The part begins at `from` and the `part` of a microsecond, because at a close zoom a
/// microsecond is wider than a point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    whole: Span,
    from: i64,
    part: f64,
    len: f64,
}

impl View {
    /// All of this time is seen.
    pub fn new(whole: Span) -> Self {
        Self {
            whole,
            from: whole.from,
            part: 0.0,
            len: whole.long() as f64,
        }
    }

    /// The whole time.
    pub fn whole(&self) -> Span {
        self.whole
    }

    /// The whole microseconds that are seen, those cut at an edge included.
    pub fn seen(&self) -> Span {
        Span::new(self.from, self.from.saturating_add((self.part + self.len).ceil() as i64))
    }

    /// How long the part is that is seen.
    pub fn long(&self) -> f64 {
        self.len
    }

    /// Whether only a part is seen.
    pub fn is_zoomed(&self) -> bool {
        self.len < self.whole.long() as f64
    }

    /// Where a time stands in a plot of this width. The times are subtracted as whole numbers first: as decimals, a microsecond of the year
    /// 2027 would be lost.
    pub fn x(&self, at: i64, width: f32) -> f32 {
        (((at - self.from) as f64 - self.part) / self.len * f64::from(width)) as f32
    }

    /// Where something stands that goes from one time to another, when anything of it is seen. It is at least `least` points wide, so that a hand
    /// finds it; only what begins and ends at once is a moment.
    pub fn band(&self, from: i64, to: i64, width: f32, least: f32) -> Option<Band> {
        let seen = self.seen();
        if to < seen.from || from >= seen.to {
            return None;
        }
        let (left, right) = (self.x(from, width), self.x(to, width));
        let cut = (left < 0.0, right > width);
        let (left, right) = (left.clamp(0.0, width), right.clamp(0.0, width));
        let (from, to) = if from == to {
            (left, left)
        } else {
            let left = left.min(width - least).max(0.0);
            (left, right.max(left + least))
        };
        Some(Band { from, to, cut })
    }

    /// The time at a place.
    pub fn at(&self, x: f32, width: f32) -> i64 {
        self.from + (self.part + self.left_of(x, width)).floor() as i64
    }

    /// How much time lies left of a place.
    fn left_of(&self, x: f32, width: f32) -> f64 {
        f64::from(x) / f64::from(width.max(1.0)) * self.len
    }

    /// Makes the part `factor` times as long. What is at `x` stays there, unless an end of the whole time is reached.
    pub fn zoom(&mut self, x: f32, width: f32, factor: f64) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        let share = f64::from(x) / f64::from(width.max(1.0));
        let len = self.fitting(self.len * factor);
        self.put(self.from, self.part + share * (self.len - len), len);
    }

    /// Moves the part by this many points, to later times when they are positive.
    pub fn pan(&mut self, points: f32, width: f32) {
        let by = self.left_of(points, width);
        if by.is_finite() {
            self.put(self.from, self.part + by, self.len);
        }
    }

    /// Shows this time.
    pub fn show(&mut self, span: Span) {
        let len = self.fitting(span.long() as f64);
        // A time that is too short stands in the middle.
        self.put(span.from, (span.long() as f64 - len) / 2.0, len);
    }

    /// Shows what lies between two places.
    pub fn choose(&mut self, a: f32, b: f32, width: f32) {
        let (a, b) = (a.min(b), a.max(b));
        let (first, wanted) = (self.left_of(a, width), self.left_of(b - a, width));
        let len = self.fitting(wanted);
        self.put(self.from, self.part + first + (wanted - len) / 2.0, len);
    }

    /// Shows all.
    pub fn show_whole(&mut self) {
        *self = Self::new(self.whole);
    }

    /// The whole time changed, as when new rows come. Without a zoom all of it is seen. A part stays where the person put it, at the end too,
    /// unless they follow the end.
    pub fn set_whole(&mut self, whole: Span, follow: Follow) {
        let zoomed = self.is_zoomed();
        self.whole = whole;
        let len = self.fitting(self.len);
        match (zoomed, follow) {
            (false, _) => self.show_whole(),
            (true, Follow::End) => self.put(whole.to, -len, len),
            (true, Follow::Off) => self.put(self.from, self.part, len),
        }
    }

    /// Where the part lies in the whole: its left side and its width, both as a share of 1.
    pub fn window(&self) -> (f32, f32) {
        let whole = self.whole.long() as f64;
        let wide = ((self.len / whole) as f32).clamp(WINDOW, 1.0);
        let left = (((self.from - self.whole.from) as f64 + self.part) / whole) as f32;
        (left.clamp(0.0, 1.0 - wide), wide)
    }

    /// The view after the minimap's window or one of its edges was dragged by a share of the map, from this view.
    pub fn dragged(mut self, hold: Hold, by: f64) -> Self {
        let whole = self.whole.long() as f64;
        let by = by.clamp(-1.0, 1.0) * whole;
        match hold {
            Hold::Whole => self.put(self.from, self.part + by, self.len),
            Hold::From => {
                let before = (self.from - self.whole.from) as f64 + self.part;
                let len = (self.len - by.max(-before)).max(LEAST.min(whole));
                self.put(self.from, self.part + self.len - len, len);
            }
            Hold::To => {
                let room = (self.whole.to - self.from) as f64 - self.part;
                let len = (self.len + by).min(room).max(LEAST.min(whole));
                self.put(self.from, self.part, len);
            }
        }
        self
    }

    /// Moves the part so that its middle is at this share of the whole.
    pub fn centre(&mut self, share: f32) {
        let middle = f64::from(share.clamp(0.0, 1.0)) * self.whole.long() as f64;
        self.put(self.whole.from, middle - self.len / 2.0, self.len);
    }

    fn fitting(&self, len: f64) -> f64 {
        let whole = self.whole.long() as f64;
        len.clamp(LEAST.min(whole), whole)
    }

    /// Lets the part begin `into` after `from`, moved until it lies within the whole.
    fn put(&mut self, from: i64, into: f64, len: f64) {
        let whole = into.floor();
        let (mut from, mut part) = (from.saturating_add(whole as i64), into - whole);
        // How much time is left after the part: counted from the end, because the sum of a far time and a short one loses the short one.
        let left = (self.whole.to.saturating_sub(from)) as f64 - part - len;
        if left < 0.0 {
            let back = len.ceil();
            (from, part) = (self.whole.to - back as i64, back - len);
        }
        if from < self.whole.from {
            (from, part) = (self.whole.from, 0.0);
        }
        (self.from, self.part, self.len) = (from, part, len);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1 January 2027, 22:00 UTC.
    const NOW: i64 = 1_798_840_800_000_000;
    const DAY: i64 = 86_400_000_000;
    const WIDE: f32 = 1000.0;

    fn week() -> View {
        View::new(Span::new(NOW, NOW + 7 * DAY))
    }

    #[test]
    fn a_range_comes_from_the_engine_and_goes_back() {
        let log = TimeSpan::holding(1, 4);
        let span = Span::of(log);
        assert_eq!((span.from(), span.to()), (1_000, 5_000), "the last event is in the picture");
        assert_eq!(span.millis(), log);
        assert_eq!(Span::new(1_999, 2_001).millis(), TimeSpan::holding(1, 2));
        assert_eq!(Span::new(-1, 0).millis(), TimeSpan::holding(-1, -1));
        let all = Span::of(TimeSpan::holding(i64::MIN, i64::MAX));
        assert_eq!((all.from(), all.to()), (-FAR, FAR));
        // So a note at the time of the last event is seen.
        assert!(View::new(span).band(micros(4), micros(4), 100.0, 1.0).is_some());
    }

    #[test]
    fn a_time_stands_where_it_is_read_back() {
        let mut view = week();
        view.show(Span::new(NOW + DAY, NOW + 2 * DAY));
        for x in [0.0, 1.0, 333.0, 999.5] {
            assert!((view.x(view.at(x, WIDE), WIDE) - x).abs() < 0.01, "{x}");
        }
    }

    #[test]
    fn a_zoom_keeps_the_time_under_the_pointer() {
        let mut view = week();
        view.show(Span::new(NOW + 3 * DAY, NOW + 4 * DAY));
        let at = view.at(300.0, WIDE);
        for factor in [0.5, 0.9, 0.1, 0.01, 0.02, 3.0, 1.7] {
            view.zoom(300.0, WIDE, factor);
            let point = WIDE / view.long() as f32;
            assert!(
                (view.x(at, WIDE) - 300.0).abs() <= point.max(0.01),
                "{factor}: {}",
                view.x(at, WIDE)
            );
        }
    }

    #[test]
    fn ten_thousand_small_moves_there_and_back_end_at_the_same_time() {
        for len in [500, 1_000_000, DAY] {
            let mut view = week();
            view.show(Span::new(NOW + 3 * DAY, NOW + 3 * DAY + len));
            let before = view;
            for _ in 0..10_000 {
                view.pan(0.3, WIDE);
            }
            assert!((before.x(view.from, WIDE) - 3000.0).abs() < 1.0, "it moved by 3,000 points");
            for _ in 0..10_000 {
                view.pan(-0.3, WIDE);
            }
            assert!((before.x(view.seen().from(), WIDE)).abs() < 2.1, "{len}");
            let off = (view.from - before.from) as f64 + view.part - before.part;
            assert!((off / view.len * f64::from(WIDE)).abs() < 0.01, "{len}: off by {off} µs");
        }
    }

    #[test]
    fn marks_one_microsecond_apart_stand_on_points_of_their_own() {
        let mut view = week();
        view.show(Span::new(NOW + DAY, NOW + DAY));
        assert_eq!(view.long(), LEAST);
        let places: Vec<f32> = (0..10).map(|n| view.x(NOW + DAY + n, WIDE)).collect();
        assert!(places.windows(2).all(|two| two[1] - two[0] >= 1.0), "{places:?}");
    }

    #[test]
    fn it_stays_within_the_whole() {
        let mut view = week();
        view.pan(50.0, WIDE);
        assert_eq!(view, week(), "all is seen");
        view.zoom(0.0, WIDE, 0.5);
        view.pan(-50.0, WIDE);
        assert_eq!(view.seen().from(), NOW);
        view.pan(1e9, WIDE);
        assert_eq!(view.seen().to(), NOW + 7 * DAY);
        view.zoom(500.0, WIDE, 100.0);
        assert_eq!(view, week());
        view.zoom(500.0, WIDE, f64::NAN);
        view.zoom(500.0, WIDE, 0.0);
        view.pan(f32::NAN, WIDE);
        assert_eq!(view, week(), "what is no number changes nothing");
    }

    #[test]
    fn a_part_stays_when_new_rows_come_unless_somebody_follows_the_end() {
        let longer = Span::new(NOW, NOW + 8 * DAY);
        let mut all = week();
        all.set_whole(longer, Follow::Off);
        assert_eq!(all, View::new(longer));
        let mut end = week();
        end.show(Span::new(NOW + 6 * DAY, NOW + 7 * DAY));
        let mut middle = week();
        middle.show(Span::new(NOW + 2 * DAY, NOW + 3 * DAY));
        for part in [end, middle] {
            let (mut stays, mut follows) = (part, part);
            stays.set_whole(longer, Follow::Off);
            follows.set_whole(longer, Follow::End);
            assert_eq!(stays.seen(), part.seen());
            assert_eq!(follows.seen(), Span::new(NOW + 7 * DAY, NOW + 8 * DAY));
        }
    }

    #[test]
    fn the_window_of_the_minimap_moves_and_its_edges_stop() {
        let mut view = week();
        view.show(Span::new(NOW + 2 * DAY, NOW + 3 * DAY));
        let (left, wide) = view.window();
        assert!((left - 2.0 / 7.0).abs() < 1e-4 && (wide - 1.0 / 7.0).abs() < 1e-4);
        let day = 1.0 / 7.0;
        let near = |view: View, from: i64, to: i64| {
            let seen = view.seen();
            assert!((seen.from() - from).abs() <= 2 && (seen.to() - to).abs() <= 2, "{seen:?}");
        };
        near(view.dragged(Hold::Whole, day), NOW + 3 * DAY, NOW + 4 * DAY);
        near(view.dragged(Hold::Whole, -1.0), NOW, NOW + DAY);
        near(view.dragged(Hold::From, -day), NOW + DAY, NOW + 3 * DAY);
        near(view.dragged(Hold::From, -1.0), NOW, NOW + 3 * DAY);
        near(view.dragged(Hold::To, 1.0), NOW + 2 * DAY, NOW + 7 * DAY);
        // An edge that passes the other one stops at the shortest time.
        near(view.dragged(Hold::From, 1.0), NOW + 3 * DAY - 500, NOW + 3 * DAY);
        near(view.dragged(Hold::To, -1.0), NOW + 2 * DAY, NOW + 2 * DAY + 500);
        view.centre(1.0);
        near(view, NOW + 6 * DAY, NOW + 7 * DAY);
        view.show(Span::new(NOW, NOW + 500));
        assert_eq!(view.window().1, WINDOW, "a hand still finds it");
    }

    #[test]
    fn a_part_is_chosen_from_either_side() {
        for (a, b) in [(200.0, 400.0), (400.0, 200.0)] {
            let mut view = View::new(Span::new(0, 1_000_000));
            view.choose(a, b, WIDE);
            assert_eq!(view.seen(), Span::new(200_000, 400_000));
        }
    }

    #[test]
    fn odd_times_stop_nothing() {
        for whole in [Span::new(i64::MIN, i64::MAX), Span::new(5, 5), Span::new(i64::MAX, i64::MAX)] {
            let mut view = View::new(whole);
            view.zoom(500.0, WIDE, 0.001);
            view.pan(10.0, WIDE);
            view.show(Span::new(i64::MIN, 0));
            assert!(view.seen().common(whole).is_some(), "{whole:?}: {view:?}");
            assert!(view.x(whole.from(), WIDE).is_finite());
        }
    }
}
