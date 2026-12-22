//! Which rows a filter keeps: one bit per row and a sum every 512 rows, so 50 million rows take about 7 MB, and the n-th kept
//! row and the place of a row are found without a walk.

use super::rows::{Level, row};
use std::ops::Range;

const WORDS: usize = 8;
const BLOCK: u64 = WORDS as u64 * 64;

/// All words must be in the row's level, instance or message; upper and lower case are the same.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Filter(Vec<String>);

impl Filter {
    pub fn parse(text: &str) -> Self {
        Self(text.split_whitespace().map(str::to_ascii_lowercase).collect())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn keeps(&self, number: u64, line: &mut String) -> bool {
        let r = row(number);
        line.clear();
        line.push_str(match r.level {
            Level::Debug => "debug ",
            Level::Info => "info ",
            Level::Warning => "warning ",
            Level::Error => "error ",
        });
        line.push_str(r.instance);
        line.push(' ');
        r.write_message(line);
        line.make_ascii_lowercase();
        self.0.iter().all(|w| line.contains(w.as_str()))
    }

    /// The bits of a stretch of rows, 64 to a word. Pure and without a lock: parts can be looked at side by side.
    pub fn scan(&self, rows: Range<u64>) -> Vec<bool> {
        let mut line = String::with_capacity(128);
        rows.map(|n| self.keeps(n, &mut line)).collect()
    }
}

#[derive(Default)]
pub struct Matches {
    words: Vec<u64>,
    /// How many rows are kept before each block.
    before: Vec<u64>,
    /// How many rows were looked at.
    pub seen: u64,
    pub count: u64,
}

impl Matches {
    /// Adds the answer for the next rows.
    pub fn add(&mut self, kept: &[bool]) {
        for keep in kept {
            if self.seen.is_multiple_of(BLOCK) {
                self.before.push(self.count);
                self.words.extend([0; WORDS]);
            }
            if *keep {
                self.words[(self.seen / 64) as usize] |= 1 << (self.seen % 64);
                self.count += 1;
            }
            self.seen += 1;
        }
    }

    /// The number of the row that is shown at `place`.
    pub fn row_at(&self, place: u64) -> Option<u64> {
        if place >= self.count {
            return None;
        }
        let block = self.before.partition_point(|b| *b <= place) - 1;
        let mut left = place - self.before[block];
        let from = block * WORDS;
        for (w, word) in self.words[from..from + WORDS].iter().enumerate() {
            let mut bits = *word;
            let here = u64::from(bits.count_ones());
            if left < here {
                (0..left).for_each(|_| bits &= bits - 1);
                return Some((from + w) as u64 * 64 + u64::from(bits.trailing_zeros()));
            }
            left -= here;
        }
        None
    }

    /// The place of a row, or of the next kept one after it.
    pub fn place_of(&self, number: u64) -> u64 {
        if number >= self.seen {
            return self.count;
        }
        let (block, word) = ((number / BLOCK) as usize, (number / 64) as usize);
        let whole: u64 = self.words[block * WORDS..word].iter().map(|w| u64::from(w.count_ones())).sum();
        let part = self.words[word] & ((1u64 << (number % 64)) - 1);
        self.before[block] + whole + u64::from(part.count_ones())
    }

    pub fn bytes(&self) -> usize {
        (self.words.capacity() + self.before.capacity()) * 8
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_and_rows_answer_each_other() {
        let filter = Filter::parse("ERROR timed");
        let kept = filter.scan(0..20_000);
        let mut m = Matches::default();
        // In uneven parts, as they come.
        kept.chunks(777).for_each(|c| m.add(c));
        let plain: Vec<u64> = (0..20_000).filter(|n| kept[*n as usize]).collect();
        assert!(plain.len() > 100);
        assert_eq!((m.count, m.seen), (plain.len() as u64, 20_000));
        for (place, number) in plain.iter().enumerate() {
            assert_eq!(m.row_at(place as u64), Some(*number));
            assert_eq!(m.place_of(*number), place as u64);
            assert_eq!(row(*number).level, Level::Error);
        }
        assert_eq!(m.row_at(m.count), None);
        assert_eq!(m.place_of(plain[4] + 1), 5, "a row that is not kept has the place of the next");
    }

    #[test]
    fn fifty_million_rows_take_little_memory() {
        let mut m = Matches::default();
        let part = vec![true; 1_000_000];
        (0..50).for_each(|_| m.add(&part));
        assert!(m.bytes() < 16_000_000, "{}", m.bytes());
        assert_eq!(m.row_at(49_999_999), Some(49_999_999));
    }
}
