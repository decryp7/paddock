//! Where the view stands while rows come and go: at the rows that the person sees, known by their keys.

use super::*;

/// How many rows around the view are remembered, for when none of those in it is left.
const NEAR: u64 = 200;

/// The rows before a change, with their places.
pub(super) struct Stood<K> {
    /// Those in view, from the top.
    seen: Vec<(u64, K)>,
    /// Those around it, the nearest to the first one in view first.
    near: Vec<(u64, K)>,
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
        let left: Vec<_> = self.seen.iter().filter_map(|(was, key)| Some((*was, place(key)?))).collect();
        // Rows that changed their order were sorted, such as by a number that rises and falls. Who follows one of them would be led through the
        // whole list.
        if !left.is_sorted_by_key(|(_, now)| *now) {
            return Goes::Stays;
        }
        match left.first() {
            Some(&(was, now)) => Goes::With(was, now),
            None => self.near.iter().find_map(|(_, key)| place(key)).map_or(Goes::Stays, Goes::To),
        }
    }
}

impl<R: Rows> Table<R> {
    /// To be asked before the rows change, for [`Self::stand`].
    pub(super) fn stood(&self) -> Stood<R::Key> {
        let view = self.scroll.visible();
        let with_keys = |places: &mut dyn Iterator<Item = u64>| places.filter_map(|place| Some((place, self.rows.key(place)?))).collect();
        // At the top it stays at the top, where a list with the newest row first shows what is new.
        if self.following || self.scroll.top <= 0.0 || view.is_empty() {
            return Stood {
                seen: Vec::new(),
                near: Vec::new(),
            };
        }
        let seen: Vec<_> = with_keys(&mut view.clone());
        // In a list that isn't whole, a row without a place may only be one that isn't loaded.
        let near = if self.rows.whole() {
            let around =
                (view.start.saturating_sub(NEAR)..view.start).chain(view.end..self.scroll.count.min(view.end.saturating_add(NEAR)));
            let mut near: Vec<_> = with_keys(&mut around.into_iter());
            near.sort_by_key(|(place, _)| place.abs_diff(view.start));
            near
        } else {
            Vec::new()
        };
        Stood { seen, near }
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

    #[test]
    fn the_view_goes_with_the_first_row_that_is_left() {
        let stood = Stood {
            seen: vec![(10, 'a'), (11, 'b'), (12, 'c')],
            near: vec![(9, 'z'), (13, 'd'), (8, 'y')],
        };
        for (now, want) in [
            ("abc", Goes::With(10, 0)),
            ("zzabc", Goes::With(10, 2)),
            ("bc", Goes::With(11, 0)),
            ("yc", Goes::With(12, 1)),
            // Sorted anew.
            ("bac", Goes::Stays),
            ("cab", Goes::Stays),
            // None of those in view is left: the nearest one.
            ("yzd", Goes::To(1)),
            ("yd", Goes::To(1)),
            ("y", Goes::To(0)),
            ("q", Goes::Stays),
            ("", Goes::Stays),
        ] {
            let place = |key: &char| now.chars().position(|c| c == *key).map(|p| p as u64);
            assert_eq!(stood.goes(place), want, "{now:?}");
        }
    }
}
