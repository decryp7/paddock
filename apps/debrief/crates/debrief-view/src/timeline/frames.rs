//! What the last frames cost and what they drew. So a slow one can be explained, and not only counted.

use std::collections::VecDeque;
use std::time::Duration;

/// The frames that are remembered.
pub const FRAMES: usize = 1_000;

/// One frame of the timeline.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Frame {
    /// The time for making and painting the picture, on the window's thread.
    pub drew: Duration,
    /// The time for taking in answers since the frame before, on the same thread.
    pub took_in: Duration,
    /// The lanes.
    pub lanes: usize,
    /// The rectangles of the bars.
    pub blocks: usize,
    /// Those of them that stand for a longer step, or for counts that aren't complete.
    pub rough: usize,
    /// The signs of marks.
    pub signs: usize,
    /// The parts that say "loading".
    pub gaps: usize,
    /// The parts that say that there is no data, because the store could not give any.
    pub unknown: usize,
    /// The parts of the minimap that say "loading", and those that say that there is no data.
    pub map: (usize, usize),
    /// The width of the longest name that was drawn, in points.
    pub names: f32,
    /// The length of a bar, in microseconds.
    pub step: i64,
}

impl Frame {
    /// All that the window's thread did for it.
    pub fn cost(&self) -> Duration {
        self.drew + self.took_in
    }
}

/// The last frames.
#[derive(Debug, Default)]
pub struct Frames(VecDeque<Frame>);

impl Frames {
    /// Adds one; the oldest goes.
    pub fn add(&mut self, frame: Frame) {
        if self.0.len() == FRAMES {
            self.0.pop_front();
        }
        self.0.push_back(frame);
    }

    /// The last one.
    pub fn last(&self) -> Option<&Frame> {
        self.0.back()
    }

    /// The one that cost most.
    pub fn slowest(&self) -> Option<&Frame> {
        self.0.iter().max_by_key(|frame| frame.cost())
    }

    /// The cost that so many percent of the frames stay within.
    pub fn within(&self, percent: usize) -> Option<Duration> {
        let mut all: Vec<_> = self.0.iter().map(Frame::cost).collect();
        all.sort_unstable();
        all.get((all.len() * percent / 100).min(all.len().saturating_sub(1))).copied()
    }

    /// Forgets all.
    pub fn clear(&mut self) {
        self.0.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_keeps_a_thousand_and_names_the_slowest() {
        let mut frames = Frames::default();
        for n in 0..1_500u64 {
            frames.add(Frame {
                drew: Duration::from_micros(n % 1_200),
                took_in: Duration::from_micros(if n == 700 { 9_000 } else { 0 }),
                blocks: n as usize,
                ..Frame::default()
            });
        }
        assert_eq!(frames.0.len(), FRAMES);
        assert_eq!(frames.slowest().map(|f| f.blocks), Some(700), "the answers count too");
        assert_eq!(frames.last().map(|f| f.blocks), Some(1_499));
        assert!(frames.within(50) < frames.within(99));
        frames.clear();
        assert_eq!(frames.within(99), None);
    }
}
