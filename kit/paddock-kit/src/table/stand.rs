//! Where the view stands while rows come and go: at the rows that the person sees, known by their keys.

use super::*;

/// How many rows on each side of the view are remembered.
const NEAR: u64 = 200;

/// The rows before a change, with their places.
pub(super) struct Stood<K> {
    /// Those in view, from the top.
    seen: Vec<(u64, K)>,
    /// Those above it, the nearest first; `None` when the view begins at the first row.
    above: Option<Vec<(u64, K)>>,
    /// Those below it, the nearest first; `None` when the view ends at the last row.
    below: Option<Vec<(u64, K)>>,
    /// Whether all rows are here, so that one without a place is gone.
    whole: bool,
    /// The row that takes the others away, and stays itself.
    folds: Option<K>,
}

/// Where the view goes.
#[derive(Debug, PartialEq, Eq)]
enum Goes {
    /// As far as this row went, from its old place to its new one.
    With(u64, u64),
    /// To this place.
    To(u64),
    /// Nowhere.
    Stays,
}

impl<K> Stood<K> {
    fn goes(&self, place: impl Fn(&K) -> Option<u64>) -> Goes {
        let now = |(was, key): &(u64, K)| Some((*was, place(key)?));
        let left: Vec<_> = self.seen.iter().filter_map(now).collect();
        // The nearest one that is left, on each side.
        let [above, below] = [&self.above, &self.below].map(|side| side.as_ref().map(|rows| rows.iter().find_map(now)));
        let Some(&(was, goes_to)) = left.first() else {
            let Some(&(first, _)) = self.seen.first().filter(|_| self.whole || planted("red_filter_whole")) else {
                return Goes::Stays;
            };
            let near = [above, below]
                .into_iter()
                .flatten()
                .flatten()
                .min_by_key(|(was, _)| was.abs_diff(first));
            let folds = || self.folds.as_ref().and_then(&place);
            return near
                .map(|(_, now)| now)
                .or_else(folds)
                .filter(|_| !planted("when_no_row_in_view_is_left_the_nearest_one_is_shown"))
                .map_or(Goes::Stays, Goes::To);
        };
        // A row that is sorted out of the view has to pass its neighbour. So these rows tell whether the list has another order, in which who
        // follows a row would be led through the whole list. A neighbour
        // without a place is gone in a whole list; in another one it may have gone anywhere, and nobody knows.
        if (!self.whole || planted("red_gone_neighbour"))
            && !planted("red_unknown_neighbour")
            && (above == Some(None) || below == Some(None))
        {
            return Goes::Stays;
        }
        let sees = !planted("a_row_that_climbs_takes_nobody_along");
        let (above, below) = (above.filter(|_| sees), below.filter(|_| sees));
        let places = above.flatten().into_iter().chain(left).chain(below.flatten()).map(|(_, now)| now);
        if planted("rows_that_come_and_go_above_leave_the_view_where_it_is") {
            Goes::Stays
        } else if places.is_sorted() || planted("another_order_moves_the_rows_and_not_the_view") {
            Goes::With(was, goes_to)
        } else {
            Goes::Stays
        }
    }
}

impl<R: Rows> Table<R> {
    /// To be asked before the rows change, for [`Self::stand`]. `folds`: this row takes those below it away.
    pub(super) fn stood(&self, folds: Option<R::Key>) -> Stood<R::Key> {
        let (view, count) = (self.scroll.visible(), self.scroll.count);
        let key = |place| Some((place, self.rows.key(place)?));
        // At the top it stays at the top, where a list with the newest row first shows what is new.
        let goes = !self.following && (self.scroll.top > 0.0 || planted("a_view_at_the_top_shows_what_comes_first"));
        let above = view.start.saturating_sub(NEAR)..view.start;
        let below = view.end..count.min(view.end.saturating_add(NEAR));
        Stood {
            above: (goes && !above.is_empty()).then(|| above.rev().filter_map(key).collect()),
            below: (goes && !below.is_empty()).then(|| below.filter_map(key).collect()),
            seen: if goes { view.filter_map(key).collect() } else { Vec::new() },
            whole: self.rows.whole(),
            folds,
        }
    }

    /// After the rows changed: the view goes with those that the person saw.
    pub(super) fn stand(&mut self, stood: &Stood<R::Key>) {
        let row = self.scroll.row;
        match stood.goes(|key| self.rows.place(key)) {
            Goes::With(was, now) => self.scroll.top += (now as f64 - was as f64) * row,
            Goes::To(place) => self.scroll.top = place as f64 * row,
            Goes::Stays => {}
        }
        self.settle();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `c`, `d` and `e` are in view, at the places 12 to 14.
    fn stood(above: Option<&[(u64, char)]>, below: Option<&[(u64, char)]>) -> Stood<char> {
        Stood {
            seen: vec![(12, 'c'), (13, 'd'), (14, 'e')],
            above: above.map(Vec::from),
            below: below.map(Vec::from),
            whole: true,
            folds: None,
        }
    }

    #[test]
    fn the_view_goes_with_the_first_row_that_is_left() {
        cases();
    }
    #[test]
    fn red_filter_whole() {
        cases();
    }
    #[test]
    fn red_gone_neighbour() {
        cases();
    }
    #[test]
    fn red_unknown_neighbour() {
        cases();
    }
    fn cases() {
        let (above, below) = ([(11, 'b'), (10, 'a')], [(15, 'f'), (16, 'g')]);
        let between = stood(Some(&above), Some(&below));
        let at_the_end = stood(Some(&above), None);
        let at_the_start = stood(None, Some(&below));
        let place = |now: &'static str| move |key: &char| now.chars().position(|c| c == *key).map(|p| p as u64);
        for (what, stood, now, want) in [
            ("nothing changed", &between, "----------abcdef", Goes::With(12, 12)),
            ("some came above", &between, "xxabcdefg", Goes::With(12, 4)),
            ("some went above", &between, "bcdefg", Goes::With(12, 1)),
            ("one came above, one went at the end", &between, "xabcdef", Goes::With(12, 3)),
            ("the first row went", &between, "abdefg", Goes::With(13, 2)),
            ("its neighbours went", &between, "acdeg", Goes::With(12, 1)),
            ("the order changed", &between, "abdcefg", Goes::Stays),
            ("the first row climbs", &between, "cabdefg", Goes::Stays),
            ("the first row climbs, and another one comes", &between, "cxabdefg", Goes::Stays),
            ("the last row falls", &between, "abcdfge", Goes::Stays),
            ("one came above, and the order changed", &between, "xabdcefg", Goes::Stays),
            ("no neighbour is left above", &between, "xcdefg", Goes::With(12, 1)),
            ("no neighbour is left below", &between, "xabcde", Goes::With(12, 3)),
            ("at the end, one came above", &at_the_end, "xabcde", Goes::With(12, 3)),
            ("at the end, one came below", &at_the_end, "abcdex", Goes::With(12, 2)),
            ("in the first rows, one came above", &at_the_start, "xcdefg", Goes::With(12, 1)),
            ("none in view is left, and one above is the nearest", &between, "abg", Goes::To(1)),
            ("none in view is left, and only one below", &between, "xf", Goes::To(1)),
            ("none is left at all", &between, "x", Goes::Stays),
        ] {
            assert_eq!(stood.goes(place(now)), want, "{what}");
        }
        let folded = Stood {
            folds: Some('z'),
            ..stood(Some(&above), Some(&below))
        };
        assert_eq!(folded.goes(place("xz")), Goes::To(1), "what was folded");
        let not_whole = Stood {
            whole: false,
            ..stood(Some(&above), Some(&below))
        };
        assert_eq!(not_whole.goes(place("ab")), Goes::Stays, "those in view may only not be loaded");
        assert_eq!(
            not_whole.goes(place("xabcde")),
            Goes::Stays,
            "nor is it known where those below it went"
        );
        assert_eq!(not_whole.goes(place("xcdefg")), Goes::Stays, "nor where those above it went");
    }
}
