//! Pure axes: time to pixels and back, zoom and pan inside limits, ticks at round places. Shared by every chart.

/// A visible part of time (ms) inside the whole.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimeAxis {
    pub from: f64,
    pub to: f64,
    pub whole: (f64, f64),
    /// The shortest part that can be shown, ms.
    pub least: f64,
}

const SEC: i64 = 1000;
const MIN: i64 = 60 * SEC;
const HOUR: i64 = 60 * MIN;
const DAY: i64 = 24 * HOUR;
const STEPS: [i64; 31] = [
    1,
    2,
    5,
    10,
    20,
    50,
    100,
    200,
    500,
    SEC,
    2 * SEC,
    5 * SEC,
    10 * SEC,
    15 * SEC,
    30 * SEC,
    MIN,
    2 * MIN,
    5 * MIN,
    10 * MIN,
    15 * MIN,
    30 * MIN,
    HOUR,
    2 * HOUR,
    4 * HOUR,
    6 * HOUR,
    12 * HOUR,
    DAY,
    2 * DAY,
    4 * DAY,
    7 * DAY,
    14 * DAY,
];

impl TimeAxis {
    pub fn new(from: f64, to: f64, least: f64) -> Self {
        let to = to.max(from + 1.0);
        Self {
            from,
            to,
            whole: (from, to),
            least: least.min(to - from),
        }
    }

    pub fn span(&self) -> f64 {
        self.to - self.from
    }

    pub fn px(&self, at: f64, width: f32) -> f32 {
        ((at - self.from) / self.span() * f64::from(width)) as f32
    }

    pub fn at(&self, px: f32, width: f32) -> f64 {
        self.from + f64::from(px) / f64::from(width.max(1.0)) * self.span()
    }

    pub fn zoomed(&self) -> bool {
        (self.from, self.to) != self.whole
    }

    /// Shows `from..to`, moved and shortened into the limits.
    pub fn show(&mut self, from: f64, to: f64) {
        let whole = self.whole.1 - self.whole.0;
        let span = (to - from).clamp(self.least, whole);
        let middle = (from + to) / 2.0;
        self.from = (middle - span / 2.0).clamp(self.whole.0, self.whole.1 - span);
        self.to = self.from + span;
        if span >= whole {
            (self.from, self.to) = self.whole;
        }
    }

    /// Zooms by `factor` (below 1: closer) and keeps the time under `at` where it is.
    pub fn zoom(&mut self, at: f64, factor: f64) {
        let span = (self.span() * factor).clamp(self.least, self.whole.1 - self.whole.0);
        let part = (at - self.from) / self.span();
        let from = at - part * span;
        self.show(from, from + span);
    }

    pub fn pan(&mut self, by: f64) {
        self.show(self.from + by, self.to + by);
    }

    /// Round times at least `apart` px from each other, and their step.
    pub fn ticks(&self, width: f32, apart: f32) -> (Vec<i64>, i64) {
        let least = self.span() * f64::from(apart) / f64::from(width.max(1.0));
        let step = STEPS.into_iter().find(|s| *s as f64 >= least).unwrap_or(STEPS[STEPS.len() - 1] * 4);
        let first = (self.from / step as f64).ceil() as i64 * step;
        // A window without a size asks for ticks too; a few dozen are always enough.
        (
            (0..64).map(|i| first + i * step).take_while(|t| *t as f64 <= self.to).collect(),
            step,
        )
    }
}

/// The top of an axis from zero in `unit`s, and its step: about four round steps.
pub fn nice(top: f64, unit: f64) -> (f64, f64) {
    let top = if top.is_finite() && top > 0.0 { top } else { unit };
    let raw = top / unit / 4.0;
    let pow = 10f64.powf(raw.log10().floor());
    let step = [1.0, 2.0, 2.5, 5.0, 10.0].into_iter().find(|m| m * pow >= raw).unwrap_or(10.0) * pow * unit;
    ((top / step).ceil() * step, step)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_time_under_the_pointer_stays_while_zooming_and_the_limits_hold() {
        let mut a = TimeAxis::new(0.0, 86_400_000.0, 1000.0);
        let at = a.at(300.0, 1000.0);
        for _ in 0..5 {
            a.zoom(at, 0.8);
            assert!((a.px(at, 1000.0) - 300.0).abs() < 0.01);
        }
        assert!(a.zoomed());
        a.zoom(at, 1e-12);
        assert!((a.span() - 1000.0).abs() < 1e-3);
        a.pan(-1e12);
        assert_eq!(a.from, 0.0);
        a.zoom(at, 1e12);
        assert!(!a.zoomed());
    }

    #[test]
    fn ticks_are_round_and_apart() {
        let a = TimeAxis::new(1_792_593_000_000.0, 1_792_679_400_000.0, 1000.0);
        let (ticks, step) = a.ticks(1096.0, 140.0);
        assert_eq!(step, 4 * HOUR);
        assert_eq!(
            ticks.iter().map(|t| crate::dyno::format::clock(*t)).collect::<Vec<_>>(),
            ["16:00", "20:00", "00:00", "04:00", "08:00", "12:00"]
        );
        assert!(a.ticks(0.0, 140.0).0.len() <= 64);
        assert_eq!(nice(357.0e9, 1e9), (400e9, 100e9));
    }
}
