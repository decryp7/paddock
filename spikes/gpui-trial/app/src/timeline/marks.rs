//! Which markers a lane shows: near ones of one kind become one with a count. The drawing and the pointer use this one answer.

use super::data::{Event, Mark};
use crate::axis::TimeAxis;
use std::collections::HashSet;

/// Markers of one kind closer than this become one.
const MERGE: f32 = 12.0;
/// Half of the width of a sign.
pub const SIGN: f32 = 6.0;
/// Half of the area that takes the pointer.
pub const REACH: f32 = 12.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Marker {
    pub x: f32,
    pub mark: Mark,
    /// The first of its events, by its place in the lane.
    pub first: usize,
    pub count: usize,
}

/// The markers of a lane in the order they are drawn: the most important ones last, on top.
pub fn layout(events: &[Event], axis: &TimeAxis, width: f32, hidden: &HashSet<Mark>) -> Vec<Marker> {
    let mut out: Vec<Marker> = Vec::new();
    let mut last: [Option<usize>; 4] = [None; 4];
    // From the lane's first event on, not from the edge of the window: then markers do not regroup while the axis is moved.
    for (i, e) in events.iter().enumerate().filter(|(_, e)| !hidden.contains(&e.mark)) {
        let x = axis.px(e.at, width);
        match last[e.mark as usize].map(|l| &mut out[l]) {
            Some(m) if x - m.x < MERGE => m.count += 1,
            _ => {
                last[e.mark as usize] = Some(out.len());
                out.push(Marker {
                    x,
                    mark: e.mark,
                    first: i,
                    count: 1,
                });
            }
        }
    }
    out.retain(|m| (-REACH..=width + REACH).contains(&m.x));
    out.sort_by_key(|m| m.mark);
    out
}

/// The marker the pointer means at `x`: of those whose sign it is on, the one drawn on top; beside all signs the nearest one.
pub fn hit(markers: &[Marker], x: f32) -> Option<&Marker> {
    let far = |m: &Marker| (m.x - x).abs();
    let on = markers.iter().rev().find(|m| far(m) <= SIGN);
    on.or_else(|| markers.iter().filter(|m| far(m) <= REACH).min_by(|a, b| far(a).total_cmp(&far(b))))
}

#[cfg(test)]
mod tests {
    use super::super::data::{Data, FROM, TO};
    use super::*;

    #[test]
    fn no_event_is_lost_and_moving_the_axis_regroups_nothing() {
        let data = Data::new();
        for lane in data.lanes.iter().take(50) {
            let mut axis = TimeAxis::new(FROM, TO, 1000.0);
            let all = layout(&lane.events, &axis, 900.0, &HashSet::new());
            assert_eq!(all.iter().map(|m| m.count).sum::<usize>(), lane.events.len());
            axis.zoom(FROM + 0.6 * (TO - FROM), 0.1);
            let counts = |a: &TimeAxis| {
                layout(&lane.events, a, 900.0, &HashSet::new())
                    .into_iter()
                    .map(|m| (m.first, m.count))
                    .collect::<Vec<_>>()
            };
            let before = counts(&axis);
            axis.pan(axis.span() / 7.0);
            let after = counts(&axis);
            assert!(after.iter().all(|a| before.iter().find(|b| b.0 == a.0).is_none_or(|b| b == a)));
        }
    }

    #[test]
    fn the_pointer_never_gets_a_wrong_marker() {
        let data = Data::new();
        let mut checked = 0;
        for lane in data.lanes.iter().take(100) {
            for step in 0..12 {
                let mut axis = TimeAxis::new(FROM, TO, 1000.0);
                axis.zoom(FROM + 0.6 * (TO - FROM), 0.6f64.powi(step));
                let markers = layout(&lane.events, &axis, 900.0, &HashSet::new());
                for (i, m) in markers.iter().enumerate() {
                    let got = hit(&markers, m.x).unwrap();
                    let covers = |o: &Marker| (o.x - m.x).abs() <= SIGN;
                    let top = markers.iter().skip(i).rfind(|o| covers(o)).unwrap();
                    assert_eq!(got, top, "at {m:?}");
                    assert_eq!(lane.events[got.first].mark, got.mark);
                    checked += 1;
                }
                assert_eq!(hit(&markers, -500.0), None);
            }
        }
        assert!(checked > 10_000, "{checked}");
    }
}
