//! A number of things in the window: events, crashes, lanes, new rows.
//!
//! An answer of the store can hold all of them, only a part, or nothing because nobody asked. A plain number doesn't say which, and a page that shows
//! it says "0" for "not known". So whatever makes a text takes a [`Number`], and only this file turns one into words (`clippy.toml` refuses
//! the region's own function elsewhere).
//!
//! The state of a whole page (on its way, failed, old) is the kit's [`Reading`](crate::desktop::state::Reading); a number stands inside an answer
//! that came. What the engine says about how many there are is a [`Total`], which becomes a number here.

use debrief_core::ports::Total;
use gpui::number::Region;
use std::sync::Arc;

/// How many there are, as far as anybody knows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Number(Is);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Is {
    Exactly(u64),
    /// Never 0: that would say nothing.
    AtLeast(u64),
    NotLooked,
    NotKnown(Arc<str>),
}

impl Number {
    /// All were counted. Who calls it has looked at what the answer left out.
    pub fn exact(n: u64) -> Self {
        Self(Is::Exactly(n))
    }

    /// So many were found, and there can be more. With none found the number isn't known, and `why` says the reason.
    pub fn at_least(n: u64, why: &str) -> Self {
        if n == 0 {
            Self::not_known(why)
        } else {
            Self(Is::AtLeast(n))
        }
    }

    /// Nobody asked the store for it.
    pub fn not_looked() -> Self {
        Self(Is::NotLooked)
    }

    /// The reason, as the core gives it.
    pub fn not_known(why: &str) -> Self {
        Self(Is::NotKnown(why.into()))
    }

    /// The number that was found, whether it is all or not.
    fn found(&self) -> Option<u64> {
        match self.0 {
            Is::Exactly(n) | Is::AtLeast(n) => Some(n),
            Is::NotLooked | Is::NotKnown(_) => None,
        }
    }

    /// Whether there is surely none.
    pub fn is_none(&self) -> bool {
        self.0 == Is::Exactly(0)
    }

    /// Whether there can be more than one.
    pub fn can_be_many(&self) -> bool {
        !matches!(self.0, Is::Exactly(0 | 1))
    }

    /// Both together. It is exact only when both are.
    #[must_use]
    pub fn plus(self, other: Self) -> Self {
        let exact = matches!((&self.0, &other.0), (Is::Exactly(_), Is::Exactly(_)));
        match (self.found(), other.found()) {
            (Some(a), Some(b)) if exact => Self::exact(a.saturating_add(b)),
            // Without a number the answer with a reason says more.
            (None, None) if self.0 != Is::NotLooked => self,
            (Some(0) | None, None) => other,
            (None, Some(0)) => self,
            (a, b) => Self(Is::AtLeast(a.unwrap_or(0).saturating_add(b.unwrap_or(0)))),
        }
    }

    /// In words: "1,204", "at least 100", "not looked yet", "not known: the file is locked".
    pub fn words(&self, region: &Region) -> String {
        self.said(region, None)
    }

    /// With its noun in the singular: "1 event", "at least 100 events", "events: not looked yet".
    pub fn of(&self, region: &Region, one: &str) -> String {
        self.said(region, Some(one))
    }

    /// For a place with room for a few digits: "12", "12+". Where no number is known it is "?".
    pub fn short(&self) -> String {
        match self.0 {
            Is::Exactly(n) => n.to_string(),
            Is::AtLeast(n) => format!("{n}+"),
            Is::NotLooked | Is::NotKnown(_) => "?".into(),
        }
    }

    #[expect(clippy::disallowed_methods, reason = "the one place that writes a number of things")]
    fn said(&self, region: &Region, one: Option<&str>) -> String {
        let counted = |n: u64| {
            let noun = one.map_or_else(String::new, |one| format!(" {one}{}", if n == 1 { "" } else { "s" }));
            format!("{}{noun}", region.number(n as f64, 0))
        };
        let without = |words: &str| one.map_or_else(|| words.to_owned(), |one| format!("{one}s: {words}"));
        match &self.0 {
            Is::Exactly(n) => counted(*n),
            Is::AtLeast(n) => format!("at least {}", counted(*n)),
            Is::NotLooked => without("not looked yet"),
            Is::NotKnown(why) => without(&format!("not known: {why}")),
        }
    }
}

impl From<Total> for Number {
    fn from(total: Total) -> Self {
        match total {
            Total::Exact { n } => Self::exact(n),
            Total::AtLeast { n } => Self::at_least(n, "not all were counted"),
            Total::Unknown => Self::not_known("some can be missing, and nobody knows how many"),
        }
    }
}

/// How far a count is that still goes on: "Counting: 25 %". It is never 100, because then it would be over.
pub fn counting(looked: u64, of: u64) -> String {
    let part = u128::from(looked.min(of)) * 100 / u128::from(of.max(1));
    format!("Counting: {} %", part.min(99))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;

    fn region() -> Region {
        Region::new("en-GB").unwrap()
    }

    #[test]
    fn each_of_the_four_answers_has_its_own_words() {
        let cases = [
            (Number::exact(0), "0", "0 events", "0"),
            (Number::exact(1_204), "1,204", "1,204 events", "1204"),
            (Number::at_least(1, "cut"), "at least 1", "at least 1 event", "1+"),
            (Number::at_least(100, "cut"), "at least 100", "at least 100 events", "100+"),
            (Number::not_looked(), "not looked yet", "events: not looked yet", "?"),
            (
                Number::not_known("the file is locked"),
                "not known: the file is locked",
                "events: not known: the file is locked",
                "?",
            ),
            // None found in a part says nothing about the rest.
            (Number::at_least(0, "cut"), "not known: cut", "events: not known: cut", "?"),
        ];
        for (number, words, with_noun, short) in cases {
            assert_eq!(number.words(&region()), words);
            assert_eq!(number.of(&region(), "event"), with_noun);
            assert_eq!(number.short(), short);
        }
    }

    #[test]
    fn what_the_store_says_about_a_length_keeps_its_meaning() {
        let words = |total: Total| Number::from(total).words(&region());
        assert_eq!(words(Total::Exact { n: 7 }), "7");
        assert_eq!(words(Total::AtLeast { n: 10_001 }), "at least 10,001");
        assert!(words(Total::Unknown).starts_with("not known: "));
    }

    #[test]
    fn a_sum_is_exact_only_when_both_parts_are() {
        let (two, least, none) = (Number::exact(2), Number::at_least(3, "cut"), Number::exact(0));
        let (asleep, lost) = (Number::not_looked(), Number::not_known("lost"));
        let cases = [
            (&two, &two, Number::exact(4)),
            (&two, &least, Number::at_least(5, "")),
            (&least, &none, least.clone()),
            (&two, &lost, Number::at_least(2, "")),
            (&asleep, &two, Number::at_least(2, "")),
            (&none, &lost, lost.clone()),
            (&asleep, &none, asleep.clone()),
            (&asleep, &lost, lost.clone()),
        ];
        for (n, (a, b, want)) in cases.into_iter().enumerate() {
            assert_eq!(a.clone().plus(b.clone()), want, "{n}");
            assert_eq!(b.clone().plus(a.clone()), want, "{n}, the other way round");
        }
    }

    #[test]
    fn a_count_that_goes_on_is_never_at_its_end() {
        for (looked, of, want) in [
            (1, 4, 25),
            (999, 1_000, 99),
            (1_000, 1_000, 99),
            (9, 4, 99),
            (0, 0, 0),
            (u64::MAX / 2, u64::MAX, 49),
        ] {
            assert_eq!(counting(looked, of), format!("Counting: {want} %"));
        }
    }
}
