//! End dates written in a text: "review date 2026-03-10", or "2026-03-02, a five-day trial". Pure reading, no pattern language.

use crate::time::seconds;
use toml::value::Datetime;

/// The word for a try that has a length instead of an end.
const TRIAL: &str = "trial";
/// The units such a length may have.
const UNITS: [&str; 3] = ["day", "week", "month"];
/// Between a word and its date stand at most this many signs (`: `, `" = "`).
const MOST_SIGNS: usize = 6;

/// An end a text names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct End {
    /// The day, as `YYYY-MM-DD`.
    pub day: String,
    /// What says so: the word before the date, or the length of the trial.
    pub how: String,
}

/// What to look for in files so that every text [`ends`] can read is found: the words in each way they are written.
pub(crate) fn search_words(words: &[String]) -> Vec<String> {
    let trials = UNITS
        .iter()
        .flat_map(|u| [format!("{u} {TRIAL}"), format!("{u}s {TRIAL}")]);
    let mut all: Vec<String> = Vec::new();
    for phrase in words.iter().cloned().chain(trials) {
        for joint in [" ", "_", "-", ""] {
            let written = phrase.replace(' ', joint);
            if !written.trim().is_empty() && !all.contains(&written) {
                all.push(written);
            }
        }
    }
    all
}

/// The ends `text` names: a date right after one of `words`, and a trial with its length and the date nearest before it (else after it)
/// as its first day.
pub(crate) fn ends(text: &str, words: &[String]) -> Vec<End> {
    let dates = dates(text);
    let mut found = Vec::new();
    for (at, day) in &dates {
        let before = &text[..*at];
        let word = before.trim_end_matches(|c: char| !c.is_alphanumeric());
        if before[word.len()..].chars().count() > MOST_SIGNS {
            continue;
        }
        if let Some(how) = words.iter().find(|w| says(word, w)) {
            found.push(End {
                day: day.clone(),
                how: how.clone(),
            });
        }
    }
    for (at, length, unit) in trials(text) {
        let first = dates
            .iter()
            .rfind(|(d, _)| *d < at)
            .or_else(|| dates.iter().find(|(d, _)| *d > at));
        if let Some(day) = first.and_then(|(_, day)| later(day, length, unit)) {
            found.push(End {
                day,
                how: format!("{length}-{unit} {TRIAL}"),
            });
        }
    }
    found
}

/// The dates in `text` that exist, with their places.
fn dates(text: &str) -> Vec<(usize, String)> {
    let bytes = text.as_bytes();
    let digit = |at: usize| bytes.get(at).is_some_and(u8::is_ascii_digit);
    let mut found = Vec::new();
    let mut at = 0;
    while at + 10 <= bytes.len() {
        let shape = (0..10).all(|i| match i {
            4 | 7 => bytes[at + i] == b'-',
            _ => digit(at + i),
        });
        if shape && !(at > 0 && digit(at - 1)) && !digit(at + 10) {
            let day = &text[at..at + 10];
            if day.parse::<jiff::civil::Date>().is_ok() {
                found.push((at, day.to_string()));
            }
            at += 10;
        } else {
            at += 1;
        }
    }
    found
}

/// The first day written in `text`.
pub(crate) fn first_day(text: &str) -> Option<String> {
    dates(text).into_iter().next().map(|(_, day)| day)
}

/// Whether `text` ends with `phrase`, whole words, however they are joined: `Review by`, `review_by`, `reviewBy`.
fn says(text: &str, phrase: &str) -> bool {
    let plain = |t: &str| -> String {
        t.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    let want = plain(phrase);
    if want.is_empty() {
        return false;
    }
    let words: Vec<&str> = text
        .rsplit(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .take(phrase.split(' ').count())
        .collect();
    (1..=words.len()).any(|n| {
        let last: Vec<&str> = words[..n].iter().rev().copied().collect();
        plain(&last.concat()) == want
    })
}

/// The trials in `text`: where the word stands, how long it is and in what unit.
fn trials(text: &str) -> Vec<(usize, i32, &'static str)> {
    let mut words: Vec<(usize, String)> = Vec::new();
    let mut start = None;
    for (at, c) in text.char_indices().chain([(text.len(), ' ')]) {
        match (start, c.is_alphanumeric()) {
            (None, true) => start = Some(at),
            (Some(from), false) => {
                words.push((from, text[from..at].to_lowercase()));
                start = None;
            }
            _ => {}
        }
    }
    words
        .windows(3)
        .filter(|w| w[2].1 == TRIAL)
        .filter_map(|w| {
            let unit = UNITS
                .iter()
                .find(|u| w[1].1.strip_suffix('s').unwrap_or(&w[1].1) == **u)?;
            Some((w[2].0, number(&w[0].1)?, *unit))
        })
        .collect()
}

fn number(word: &str) -> Option<i32> {
    const WORDS: [&str; 12] = [
        "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven",
        "twelve",
    ];
    let spelled = WORDS.iter().position(|w| *w == word);
    spelled
        .and_then(|at| i32::try_from(at + 1).ok())
        .or_else(|| word.parse().ok())
        .filter(|n| (1..=999).contains(n))
}

fn later(day: &str, length: i32, unit: &str) -> Option<String> {
    use jiff::ToSpan;
    let span = match unit {
        "week" => length.weeks(),
        "month" => length.months(),
        _ => length.days(),
    };
    let day: jiff::civil::Date = day.parse().ok()?;
    // conformance: dropped-error — a day after the last year of the calendar is no day that an entry can name.
    Some(day.checked_add(span).ok()?.to_string())
}

/// The start of `day` in seconds, in the zone `offset` ahead of UTC.
pub(crate) fn start_of(day: &str, offset: i64) -> Option<i64> {
    seconds(&day.parse::<Datetime>().ok()?, offset)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Settings;

    fn read(text: &str) -> Vec<String> {
        let words = Settings::default().dates.words;
        ends(text, &words)
            .into_iter()
            .map(|e| format!("{} {}", e.day, e.how))
            .collect()
    }

    #[test]
    fn a_date_after_an_end_word_is_an_end_however_it_is_written() {
        for (text, want) in [
            ("//! Review date: 2026-03-10.", "2026-03-10 review date"),
            ("review_by = 2026-03-10", "2026-03-10 review by"),
            ("  \"reviewBy\": \"2026-03-10\",", "2026-03-10 review by"),
            ("the exception **expires** 2026-03-10", "2026-03-10 expires"),
            ("DELETE-BY 2026-03-10", "2026-03-10 delete by"),
        ] {
            assert_eq!(read(text), [want], "{text}");
        }
    }

    #[test]
    fn a_trial_ends_its_length_after_its_first_day() {
        for (text, want) in [
            // The one that ended without anybody noticing.
            (
                "**Heavy steps start at once (decision 12, 2026-02-25; a five-day trial).** The tool",
                "2026-03-02 5-day trial",
            ),
            (
                "a two weeks trial from 2026-03-02",
                "2026-03-16 2-week trial",
            ),
            ("2026-01-31: 1 month trial", "2026-02-28 1-month trial"),
        ] {
            assert_eq!(read(text), [want], "{text}");
        }
    }

    #[test]
    fn what_is_no_end_is_none() {
        for text in [
            "reviewed 2026-03-10",
            "a preview date 2026-03-10",
            "review date moved; 2026-03-10",
            "review date 2026-13-40",
            "review date ........... 2026-03-10",
            "review date 12026-03-10",
            "a five-day trial",
            "after the trial of 2026-03-02",
            "a long day trial 2026-03-02",
            "",
            "review date",
            "é2026-03-0é",
        ] {
            assert_eq!(read(text), Vec::<String>::new(), "{text}");
        }
    }

    /// The search in the files must see whatever the reader can read.
    #[test]
    fn every_way_to_write_a_word_is_searched_for() {
        let words = search_words(&["review by".into(), "expires".into()]);
        for text in [
            "review by",
            "review_by",
            "review-by",
            "reviewby",
            "expires",
            "five-day trial",
            "2 weeks trial",
        ] {
            assert!(
                words.iter().any(|w| text.contains(w.as_str())),
                "{text}: {words:?}"
            );
        }
        assert_eq!(words.iter().filter(|w| *w == "expires").count(), 1);
    }
}
