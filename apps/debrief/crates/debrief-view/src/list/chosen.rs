//! Which rows are chosen: with a click, with Ctrl or Cmd, and with Shift. Rows are known by their keys and never by their places. So what is chosen
//! stays the same when rows come above it, and nobody needs to know the places.

use std::collections::BTreeSet;

/// The chosen rows, as parts of the list from one key to another. Rows that come in between belong to them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chosen<K: Ord> {
    /// From the lower key to the higher one, whatever the order on the screen is.
    parts: Vec<(K, K)>,
    /// Rows that were taken out of these parts.
    without: BTreeSet<K>,
    /// Where a choice with Shift begins, and the row with the focus.
    ends: Option<(K, K)>,
    /// The part that Shift made last. The next one takes its place.
    last: Option<(K, K)>,
}

impl<K: Ord> Default for Chosen<K> {
    fn default() -> Self {
        Self {
            parts: Vec::new(),
            without: BTreeSet::new(),
            ends: None,
            last: None,
        }
    }
}

impl<K: Ord + Clone> Chosen<K> {
    /// Only this row.
    pub fn one(key: K) -> Self {
        Self {
            parts: vec![(key.clone(), key.clone())],
            ends: Some((key.clone(), key)),
            ..Self::default()
        }
    }

    /// Whether nothing was ever chosen, or the last one was taken out again. Rows that were taken out of a part one by one don't count here.
    pub fn is_empty(&self) -> bool {
        self.parts.is_empty() && self.last.is_none()
    }

    /// The row with the focus: the one that the person touched last, chosen or not.
    pub fn focus(&self) -> Option<&K> {
        self.ends.as_ref().map(|ends| &ends.1)
    }

    /// Whether a row is chosen.
    pub fn has(&self, key: &K) -> bool {
        let inside = |(from, to): &(K, K)| from <= key && key <= to;
        // What Shift chooses is chosen, whatever was taken out before.
        self.last.iter().any(inside) || self.parts.iter().any(inside) && !self.without.contains(key)
    }

    /// Ctrl or Cmd and a click: takes one row in, or out. Shift begins there next time.
    pub fn turn(&mut self, key: K) {
        let had = self.has(&key);
        if let Some((from, to)) = self.last.take() {
            self.without.retain(|key| *key < from || to < *key);
            self.parts.push((from, to));
        }
        if had {
            self.parts.retain(|(from, to)| *from != key || *to != key);
            if self.parts.iter().any(|(from, to)| *from <= key && key <= *to) {
                self.without.insert(key.clone());
            }
        } else if !self.without.remove(&key) {
            self.parts.push((key.clone(), key.clone()));
        }
        self.ends = Some((key.clone(), key));
    }

    /// Shift: all from where the choice began to this row. What was chosen with Ctrl or Cmd before stays.
    pub fn extend(&mut self, key: K) {
        let Some((from, _)) = self.ends.clone() else {
            *self = Self::one(key);
            return;
        };
        self.last = Some((from.clone().min(key.clone()), from.clone().max(key.clone())));
        self.ends = Some((from, key));
    }

    /// The chosen ones among these rows, and no more than `most`.
    pub fn of<'a, R>(&self, rows: impl IntoIterator<Item = &'a R>, key: impl Fn(&R) -> K, most: usize) -> Vec<&'a R> {
        rows.into_iter().filter(|row| self.has(&key(row))).take(most).collect()
    }

    /// Whether all that is chosen lies between these two keys. Else an action on the rows that are there would leave some out.
    pub fn within(&self, from: &K, to: &K) -> bool {
        let (from, to) = (from.min(to), from.max(to));
        self.parts.iter().chain(&self.last).all(|(a, b)| from <= a && b <= to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The chosen ones of the rows 0 to 19, as "2-4 7", after these steps: "3" a click, "+3" with Ctrl, "-3" with Shift.
    fn after(steps: &str) -> (Chosen<u32>, String) {
        let mut chosen = Chosen::default();
        for step in steps.split_whitespace() {
            let key = step.trim_start_matches(['+', '-']).parse().unwrap_or(0);
            match step.as_bytes()[0] {
                b'+' => chosen.turn(key),
                b'-' => chosen.extend(key),
                _ => chosen = Chosen::one(key),
            }
        }
        let rows: Vec<u32> = (0..20).collect();
        let mut words: Vec<(u32, u32)> = Vec::new();
        for n in chosen.of(&rows, |n| *n, 99) {
            match words.last_mut() {
                Some((_, to)) if *to + 1 == *n => *to = *n,
                _ => words.push((*n, *n)),
            }
        }
        let word = |(from, to): &(u32, u32)| if from == to { from.to_string() } else { format!("{from}-{to}") };
        let words = words.iter().map(word).collect::<Vec<_>>().join(" ");
        (chosen, words)
    }

    #[test]
    fn clicks_choose_rows() {
        for (steps, want) in [
            ("", ""),
            ("3", "3"),
            ("3 5", "5"),
            ("3 +5", "3 5"),
            ("3 +5 +4", "3-5"),
            ("3 +3", ""),
            ("3 -6", "3-6"),
            ("6 -3", "3-6"),
            // The next one with Shift takes the place of the last one.
            ("3 -6 -5", "3-5"),
            ("5 -8 -2", "2-5"),
            ("3 +8 -10", "3 8-10"),
            ("3 +8 -10 -6", "3 6-8"),
            ("3 -6 +5", "3-4 6"),
            ("3 -6 +5 +5", "3-6"),
            ("3 -6 +4 +5", "3 6"),
            ("3 -6 +5 -8", "3-8"),
            ("3 -6 +5 -4", "3-6"),
            ("3 -6 +5 -4 +5", "3-4 6"),
            ("3 -6 +12 -13 +12", "3-6 13"),
            ("-4", "4"),
            ("+4 -6", "4-6"),
            ("3 +3 -5", "3-5"),
        ] {
            let (chosen, got) = after(steps);
            assert_eq!(got, want, "{steps}");
            assert_eq!(chosen.is_empty(), want.is_empty(), "{steps}");
        }
    }

    #[test]
    fn the_focus_is_where_the_person_was_last() {
        for (steps, want) in [("", None), ("3 -6", Some(6)), ("3 -6 +5", Some(5)), ("3 +3", Some(3))] {
            assert_eq!(after(steps).0.focus().copied(), want, "{steps}");
        }
    }

    #[test]
    fn an_action_knows_whether_it_has_all_rows() {
        let chosen = after("3 -6 +12").0;
        for (from, to, want) in [(3, 12, true), (12, 3, true), (0, 20, true), (4, 12, false), (3, 11, false)] {
            assert_eq!(chosen.within(&from, &to), want, "{from} to {to}");
        }
        let rows: Vec<u32> = (0..1_000_000).collect();
        assert_eq!(after("0 -999999").0.of(&rows, |n| *n, 500).len(), 500);
        assert!(after("").0.within(&5, &5));
    }

    #[test]
    fn it_does_the_same_as_a_plain_set() {
        let mut seed = 7_u32;
        let mut next = |most: u32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 16) % most
        };
        let rows: Vec<u32> = (0..12).collect();
        for _ in 0..500 {
            let (mut chosen, mut set, mut base, mut from) = (Chosen::default(), BTreeSet::new(), BTreeSet::new(), None);
            for _ in 0..12 {
                let key = next(12);
                match (next(5), from) {
                    (0, _) | (3.., None) => {
                        chosen = Chosen::one(key);
                        set = BTreeSet::from([key]);
                        // A click is the beginning of a part, so the next one with Shift takes it in again.
                        (base, from) = (set.clone(), Some(key));
                    }
                    (1 | 2, _) => {
                        chosen.turn(key);
                        if !set.remove(&key) {
                            set.insert(key);
                        }
                        (base, from) = (set.clone(), Some(key));
                    }
                    (_, Some(from)) => {
                        chosen.extend(key);
                        set = base.iter().copied().chain(from.min(key)..=from.max(key)).collect();
                    }
                }
                let got: BTreeSet<u32> = chosen.of(&rows, |n| *n, 99).into_iter().copied().collect();
                assert_eq!(got, set);
            }
        }
    }
}
