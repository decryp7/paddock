//! The order of texts as a person reads them. It is the same for every language: "Ärger" stands beside "Arger", also where a language puts Ä
//! behind Z, as Swedish does.

use icu_normalizer::DecomposingNormalizerBorrowed;
use std::cmp::Ordering;

/// A text without accents and other marks above and below its letters.
pub fn plain(text: &str) -> String {
    if text.is_ascii() {
        return text.into();
    }
    let letters = DecomposingNormalizerBorrowed::new_nfkd().normalize(text);
    letters.chars().filter(|c| !('\u{300}'..='\u{36f}').contains(c)).collect()
}

/// A text to sort by: "web2" stands before "web10", "a" beside "A", and "Ä" beside "A".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsRead {
    plain: String,
    /// Texts that read the same still have one order, always the same.
    text: String,
}

impl AsRead {
    /// The text as it is sorted.
    pub fn new(text: &str) -> Self {
        Self {
            plain: plain(text).to_lowercase(),
            text: text.into(),
        }
    }
}

impl Ord for AsRead {
    fn cmp(&self, other: &Self) -> Ordering {
        fn number(text: &str) -> (&str, &str) {
            let end = text.find(|c: char| !c.is_ascii_digit()).unwrap_or(text.len());
            let (number, rest) = text.split_at(end);
            (number.trim_start_matches('0'), rest)
        }
        let (mut x, mut y) = (self.plain.as_str(), other.plain.as_str());
        loop {
            let (Some(p), Some(q)) = (x.chars().next(), y.chars().next()) else {
                return x.len().cmp(&y.len()).then_with(|| self.text.cmp(&other.text));
            };
            let order = if p.is_ascii_digit() && q.is_ascii_digit() {
                let ((n, rest), (m, other)) = (number(x), number(y));
                (x, y) = (rest, other);
                n.len().cmp(&m.len()).then_with(|| n.cmp(m))
            } else {
                (x, y) = (&x[p.len_utf8()..], &y[q.len_utf8()..]);
                p.cmp(&q)
            };
            if order.is_ne() {
                return order;
            }
        }
    }
}

impl PartialOrd for AsRead {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_stand_as_a_person_reads_them() {
        let want = [
            "", "a07a", "a007b", "a7c", "Arger", "Ärger", "Ärger", "arm", "É", "e2", "E10", "Zebra", "本",
        ];
        let mut all = want;
        all.reverse();
        all.sort_by_cached_key(|text| AsRead::new(text));
        assert_eq!(all, want);
        assert_eq!(plain("Ünïcode ﬁ x"), "Unicode fi x");
    }
}
