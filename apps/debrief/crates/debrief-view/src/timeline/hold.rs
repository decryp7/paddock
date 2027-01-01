//! Lanes don't change places under somebody's hand. New rows change the order of the lanes each second; here stands what moves then, and when.

/// What the hand does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Hand {
    /// The pointer is over the lanes.
    pub over: bool,
    /// A button is held that was pressed there.
    pub held: bool,
}

/// Why there is another order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// New rows came.
    Rows,
    /// The person chose another search or another order.
    Chosen,
    /// The lanes are made by another rule, so the old counts belong to nobody.
    Rule,
    /// The person scrolled to lanes that aren't there yet. Pages of two orders never stand below each other.
    Missing,
}

/// Whether a new order waits until the hand is gone. The bars go on growing meanwhile.
pub fn waits(hand: Hand, why: Why) -> bool {
    (hand.over || hand.held) && why == Why::Rows
}

/// Where the view begins in the new order, in points: the first whole lane that was seen stays where it is, or else the next one that is there.
/// `seen` holds the lanes in view with their old places, from top to bottom, and `now` gives the new place. Is none of them there, the view stays
/// at its number. A view at its very beginning stays there: so the lanes with the most events are seen.
pub fn top<K>(top: f64, row: f64, seen: &[(u64, K)], now: impl Fn(&K) -> Option<u64>) -> f64 {
    if top <= 0.0 {
        return 0.0;
    }
    let whole = seen.iter().filter(|(place, _)| *place as f64 * row >= top);
    let kept = whole.filter_map(|(place, lane)| Some((*place, now(lane)?))).next();
    let moved = |(old, new): (u64, u64)| top + (new as f64 - old as f64) * row;
    kept.map_or(top, moved).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_whole_lane_stays_at_its_pixel() {
        // Rows of 10 points, three and a half in view.
        let new_top = |from: f64, now: &str| {
            let old = "abcdefgh";
            let seen: Vec<(u64, char)> = (0..)
                .zip(old.chars())
                .filter(|(n, _)| (*n as f64 + 1.0) * 10.0 > from && *n as f64 * 10.0 < from + 35.0)
                .collect();
            top(from, 10.0, &seen, |lane| now.chars().position(|c| c == *lane).map(|n| n as u64))
        };
        let cases = [
            ("nothing changed", 20.0, "abcdefgh", 20.0),
            ("the third becomes the first", 20.0, "cabdefgh", 0.0),
            ("one comes in above it", 20.0, "xabcdefgh", 30.0),
            ("half a row above is no reason", 25.0, "cabxdefgh", 35.0),
            ("it is gone: the next one counts", 20.0, "abxdefgh", 20.0),
            ("and that one moved", 20.0, "dabefgh", -10.0),
            ("all are gone", 20.0, "xyz", 20.0),
            ("nobody has scrolled: the top stays the top", 0.0, "habcdefg", 0.0),
        ];
        for (name, from, now, want) in cases {
            assert_eq!(new_top(from, now), f64::max(want, 0.0), "{name}");
        }
    }

    #[test]
    fn a_new_order_waits_only_for_the_hand() {
        let hands = [(false, false), (true, false), (false, true), (true, true)].map(|(over, held)| Hand { over, held });
        let waiting = |why| hands.map(|hand| waits(hand, why));
        assert_eq!(waiting(Why::Rows), [false, true, true, true]);
        for why in [Why::Chosen, Why::Rule, Why::Missing] {
            assert_eq!(waiting(why), [false; 4], "{why:?}");
        }
    }
}
