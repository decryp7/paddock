//! Which rows are chosen: with a click, with Ctrl or Cmd, with Shift, or all. Rows are known by their keys and never by their places. So what is
//! chosen stays the same when rows come above it, and it covers rows that nobody has loaded.

use std::cmp::Ordering;

/// A part of what is chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part<K> {
    /// This row.
    Row(K),
    /// All from one row to another, both included. Rows that come in between belong to it. Either one can be the upper one.
    Between(K, K),
    /// Every row, those that come later included.
    All,
}

/// What is chosen. It names rows and never counts them: most of them may be somewhere else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice<K> {
    /// A row is chosen when it is in one of these parts.
    pub parts: Vec<Part<K>>,
    /// These rows are not: the person took them out again.
    pub without: Vec<K>,
}

impl<K> Default for Choice<K> {
    fn default() -> Self {
        Self {
            parts: Vec::new(),
            without: Vec::new(),
        }
    }
}

/// Which of two rows stands first in the list. `None`: not known, because one of them is gone.
pub(super) type InOrder<'a, K> = &'a dyn Fn(&K, &K) -> Option<Ordering>;

impl<K: PartialEq> Part<K> {
    fn has(&self, key: &K, order: InOrder<K>) -> bool {
        match self {
            Part::All => true,
            Part::Row(one) => one == key,
            Part::Between(a, b) if a == key || b == key => true,
            Part::Between(a, b) => {
                let sides = (order(a, key), order(key, b));
                matches!(
                    sides,
                    (Some(Ordering::Less), Some(Ordering::Less)) | (Some(Ordering::Greater), Some(Ordering::Greater))
                )
            }
        }
    }
}

impl<K: PartialEq> Choice<K> {
    /// Whether no part is left. Rows that were taken out of a part one by one don't count here.
    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    /// Whether a row is chosen. `order` says which of two rows stands first.
    pub fn has(&self, key: &K, order: impl Fn(&K, &K) -> Option<Ordering>) -> bool {
        !self.without.contains(key) && self.parts.iter().any(|part| part.has(key, &order))
    }

    /// The chosen ones among these rows, and no more than `most`.
    pub fn of<'a, R>(
        &self,
        rows: impl IntoIterator<Item = &'a R>,
        key: impl Fn(&R) -> K,
        order: impl Fn(&K, &K) -> Option<Ordering>,
        most: usize,
    ) -> Vec<&'a R> {
        rows.into_iter().filter(|row| self.has(&key(row), &order)).take(most).collect()
    }

    /// Whether all that is chosen lies between these two rows. Else an action on the rows that are there would leave some out.
    pub fn within(&self, from: &K, to: &K, order: impl Fn(&K, &K) -> Option<Ordering>) -> bool {
        let all = Part::Between(from, to);
        let inside = |key: &K| all.has(&key, &|a, b| order(a, b));
        self.parts.iter().all(|part| match part {
            Part::All => false,
            Part::Row(key) => inside(key),
            Part::Between(a, b) => inside(a) && inside(b),
        })
    }
}

/// The choice while the person works on it.
#[derive(Debug, Clone)]
pub(super) struct Hand<K> {
    all: Choice<K>,
    /// Where a choice with Shift begins, and the row with the focus.
    ends: Option<(K, K)>,
    /// The part that Shift made last. The next one takes its place.
    last: Option<Part<K>>,
}

impl<K> Default for Hand<K> {
    fn default() -> Self {
        Self {
            all: Choice::default(),
            ends: None,
            last: None,
        }
    }
}

impl<K: Clone + PartialEq> Hand<K> {
    /// Only this row.
    pub fn one(key: K) -> Self {
        Self {
            all: Choice {
                parts: vec![Part::Row(key.clone())],
                without: Vec::new(),
            },
            ends: Some((key.clone(), key)),
            last: None,
        }
    }

    /// The row with the focus: the one that the person touched last, chosen or not.
    pub fn focus(&self) -> Option<&K> {
        self.ends.as_ref().map(|ends| &ends.1)
    }

    pub fn has(&self, key: &K, order: InOrder<K>) -> bool {
        // What Shift chooses is chosen, whatever was taken out before.
        self.last.iter().any(|part| part.has(key, order)) || self.all.has(key, order)
    }

    /// What is chosen now.
    pub fn choice(&self, order: InOrder<K>) -> Choice<K> {
        let mut all = self.all.clone();
        if let Some(last) = &self.last {
            all.without.retain(|key| !last.has(key, order));
            all.parts.push(last.clone());
        }
        all
    }

    /// Ctrl or Cmd and a click: takes one row in, or out. Shift begins there next time.
    pub fn turn(&mut self, key: K, order: InOrder<K>) {
        let had = self.has(&key, order);
        self.all = self.choice(order);
        self.last = None;
        let all = &mut self.all;
        if had {
            all.parts
                .retain(|part| !matches!(part, Part::Row(one) if *one == key) && *part != Part::Between(key.clone(), key.clone()));
            if all.parts.iter().any(|part| part.has(&key, order)) {
                all.without.push(key.clone());
            }
        } else {
            all.without.retain(|one| *one != key);
            if !all.parts.iter().any(|part| part.has(&key, order)) {
                all.parts.push(Part::Row(key.clone()));
            }
        }
        self.ends = Some((key.clone(), key));
    }

    /// Shift: all from where the choice began to this row. What was chosen with Ctrl or Cmd before stays.
    pub fn extend(&mut self, key: K) {
        let Some((from, _)) = self.ends.clone() else {
            *self = Self::one(key);
            return;
        };
        // The row where it began is in the new part, so it needs none of its own.
        self.all.parts.retain(|part| *part != Part::Row(from.clone()));
        self.last = Some(Part::Between(from.clone(), key.clone()));
        self.ends = Some((from, key));
    }

    /// Every row. The focus stays where it is.
    pub fn all(&mut self) {
        self.all = Choice {
            parts: vec![Part::All],
            without: Vec::new(),
        };
        self.last = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// The chosen ones of the rows 0 to 19, as "2-4 7", after these steps: "3" a click, "+3" with Ctrl, "-3" with Shift, "a" all.
    fn after(steps: &str) -> (Hand<u32>, String) {
        let mut hand = Hand::default();
        let order: InOrder<u32> = &|a, b| Some(a.cmp(b));
        for step in steps.split_whitespace() {
            let key = || step.trim_start_matches(['+', '-']).parse().unwrap_or(0);
            match step.as_bytes()[0] {
                b'a' => hand.all(),
                b'+' => hand.turn(key(), order),
                b'-' => hand.extend(key()),
                _ => hand = Hand::one(key()),
            }
        }
        let choice = hand.choice(order);
        let mut words: Vec<(u32, u32)> = Vec::new();
        for n in 0..20 {
            assert_eq!(hand.has(&n, order), choice.has(&n, order), "{steps}: {n}");
            match words.last_mut() {
                Some((_, to)) if hand.has(&n, order) && *to + 1 == n => *to = n,
                _ if hand.has(&n, order) => words.push((n, n)),
                _ => {}
            }
        }
        let word = |(from, to): &(u32, u32)| if from == to { from.to_string() } else { format!("{from}-{to}") };
        let words = words.iter().map(word).collect::<Vec<_>>().join(" ");
        (hand, words)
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
            ("3 -6 -3", "3"),
            ("3 -6 -3 +3", ""),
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
            ("a", "0-19"),
            ("a +3", "0-2 4-19"),
            ("a +3 +3", "0-19"),
            ("a +3 +9 -11", "0-2 4-19"),
            ("a 3", "3"),
            ("5 a -7", "0-19"),
            ("5 a 2 -4", "2-4"),
        ] {
            let (hand, got) = after(steps);
            assert_eq!(got, want, "{steps}");
            assert_eq!(hand.choice(&|a, b| Some(a.cmp(b))).is_empty(), want.is_empty(), "{steps}");
        }
    }

    #[test]
    fn the_focus_is_where_the_person_was_last() {
        for (steps, want) in [
            ("", None),
            ("3 -6", Some(6)),
            ("3 -6 +5", Some(5)),
            ("3 +3", Some(3)),
            ("3 a", Some(3)),
            ("a", None),
        ] {
            assert_eq!(after(steps).0.focus().copied(), want, "{steps}");
        }
    }

    #[test]
    fn an_action_knows_whether_it_has_all_rows() {
        let order = |a: &u32, b: &u32| Some(a.cmp(b));
        let choice = after("3 -6 +12").0.choice(&order);
        for (from, to, want) in [(3, 12, true), (12, 3, true), (0, 20, true), (4, 12, false), (3, 11, false)] {
            assert_eq!(choice.within(&from, &to, order), want, "{from} to {to}");
        }
        assert!(!after("a").0.choice(&order).within(&0, &20, order));
        assert!(after("").0.choice(&order).within(&5, &5, order));
        let rows: Vec<u32> = (0..1_000_000).collect();
        let many = after("0 -999999").0.choice(&order);
        assert_eq!(many.of(&rows, |n| *n, order, 500).len(), 500);
    }

    #[test]
    fn rows_whose_order_is_not_known_are_not_chosen() {
        let choice = Choice {
            parts: vec![Part::Between(3, 6)],
            without: Vec::new(),
        };
        assert!(!choice.has(&4, |_, _| None));
        assert!(choice.has(&3, |_, _| None) && choice.has(&6, |_, _| None));
    }

    #[test]
    fn it_does_the_same_as_a_plain_set() {
        let mut seed = 7_u32;
        let mut next = |most: u32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 16) % most
        };
        let order: InOrder<u32> = &|a, b| Some(a.cmp(b));
        for _ in 0..500 {
            let (mut hand, mut set, mut base, mut from) = (Hand::default(), BTreeSet::new(), BTreeSet::new(), None);
            for _ in 0..12 {
                let key = next(12);
                match (next(6), from) {
                    (0, _) | (4.., None) => {
                        hand = Hand::one(key);
                        set = BTreeSet::from([key]);
                        (base, from) = (BTreeSet::new(), Some(key));
                    }
                    (1 | 2, _) => {
                        hand.turn(key, order);
                        let had = set.remove(&key);
                        // The one that it begins at next time is in that part anyway.
                        base = set.clone();
                        if !had {
                            set.insert(key);
                        }
                        from = Some(key);
                    }
                    (3, _) => {
                        hand.all();
                        set = (0..12).collect();
                        base = set.clone();
                    }
                    (_, Some(from)) => {
                        hand.extend(key);
                        set = base.iter().copied().chain(from.min(key)..=from.max(key)).collect();
                    }
                }
                let got: BTreeSet<u32> = (0..12).filter(|n| hand.has(n, order)).collect();
                assert_eq!(got, set);
            }
        }
    }
}
