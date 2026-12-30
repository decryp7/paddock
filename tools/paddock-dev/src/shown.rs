//! What may stand on a page of ours, and how it is written there: texts from outside, values that may be unknown, numbers and moments. Every
//! page takes these from here, the overview and the page of a run.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use devkit_roadmap::{Attribute, Html};
use paddock_run::mask::Secrets;
use std::fmt;

/// The longest text from outside in a line of ours, in characters.
const WIDE: usize = 240;
/// The longest line of a log. What an assertion found and expected stands far behind, and so does what a machine's readings come to.
const LOG_WIDE: usize = 4000;

/// A text that may stand on a page: on one line, without colours and characters that nobody sees, masked, and cut. Only [`safe`] and
/// [`log_text`] make one from a text from outside; every other one is words of ours or put together from such texts.
///
/// Hidden are the values that this process knows as secret, and what has the form of a token. A secret that only another job knew is hidden
/// by the runner, or it is in the log for everybody to read already.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Shown(String);

impl Shown {
    /// The text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Shown {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&'static str> for Shown {
    fn from(ours: &'static str) -> Shown {
        Shown(ours.into())
    }
}

impl<const N: usize> From<[Shown; N]> for Shown {
    fn from(parts: [Shown; N]) -> Shown {
        Shown(parts.into_iter().map(|p| p.0).collect())
    }
}

/// A value, or why it is not known.
pub type Known<T> = Result<T, Shown>;

/// A text from outside as it may stand on the page: on one line, without colours and characters that nobody sees, masked, cut. The
/// mask comes after what is taken out, for that can stand in the middle of a secret, and before the cut, which could leave half of one.
pub fn safe(secrets: &Secrets, text: &str) -> Shown {
    masked(secrets, text, WIDE)
}

/// The same for a line of a log, which may be much longer and keeps how far it is set in.
pub fn log_text(secrets: &Secrets, text: &str) -> Shown {
    let plain = crate::log_text::plain(text);
    let before = plain.chars().take_while(|c| *c == ' ').take(LOG_WIDE / 4).count();
    let Shown(line) = masked(secrets, text, LOG_WIDE - before);
    Shown(" ".repeat(if line.is_empty() { 0 } else { before }) + &line)
}

fn masked(secrets: &Secrets, text: &str, wide: usize) -> Shown {
    let seen = |c: char| match c {
        '\n' | '\t' => Some(' '),
        '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}' => None,
        c => (!c.is_control()).then_some(c),
    };
    let line: String = crate::log_text::plain(text).chars().filter_map(seen).collect();
    Shown(secrets.text(line.trim()).cut(wide).as_str().into())
}

/// A text from outside on a page. `bdi` keeps one that is written from right to left from turning the words around it.
pub fn said(text: &Shown) -> Html {
    Html::element("bdi", &[], Html::text(text.as_str()))
}

/// Words of ours with a colour behind them.
pub fn mark(look: &'static str, text: impl AsRef<str>) -> Html {
    Html::element("span", &[(Attribute::Class, &format!("mark {look}"))], Html::text(text.as_ref()))
}

/// How long it took, from microseconds: `42 s`, `10.9 min`, `2 h 05 min`.
pub fn length(took: i64) -> String {
    const SECOND: i64 = 1_000_000;
    const MINUTE: i64 = 60 * SECOND;
    const HOUR: i64 = 60 * MINUTE;
    match took.max(0) {
        t @ ..MINUTE => format!("{} s", t / SECOND),
        t @ ..HOUR => format!("{}.{} min", t / MINUTE, t % MINUTE / (MINUTE / 10)),
        t => format!("{} h {:02} min", t / HOUR, t % HOUR / MINUTE),
    }
}

/// A moment as a program reads it, from microseconds since 1970.
pub fn moment(at: i64) -> String {
    jiff::Timestamp::from_microsecond(at).map_or_else(|_| String::new(), |t| t.to_string())
}

/// `n` with its thousands apart: `8,877`.
pub fn number(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `n` with its word: `1 job`, `8,877 tests`.
pub fn count(n: usize, one: &str, many: &str) -> String {
    format!("{} {}", number(n), if n == 1 { one } else { many })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_one_line_masked_and_then_cut() {
        const KEY: &str = "0123456789abcdef0123456789abcdef01234567";
        let secrets = Secrets::of([("MY_PASSWORD", "correct horse"), ("MY_TOKEN", KEY)]);
        let safe = |text: &str| safe(&secrets, text);
        assert_eq!(safe("a\n\u{1b}[1mb\u{1b}[0m\u{7}\u{202e}c\td").as_str(), "a bc d");
        assert_eq!(safe("with correct horse in it").as_str(), "with *** in it");
        let torn = format!("{}\u{1b}[31m{}\u{200b}{}", &KEY[..10], &KEY[10..20], &KEY[20..]);
        assert_eq!(safe(&torn).as_str(), "***", "what stands in the middle of a secret goes first");
        let cut = safe(&format!("{} {KEY}", "x".repeat(WIDE - 11)));
        assert!(cut.as_str().ends_with(" ***"), "{cut}");
        let cut = safe(&"y".repeat(1000));
        assert!(cut.as_str().ends_with("y…") && cut.as_str().chars().count() == WIDE, "{cut}");
    }

    /// The end of a long line is what a reader came for: what was found, or how often a machine was full.
    #[test]
    fn a_line_of_a_log_keeps_its_end_and_how_far_it_is_set_in() {
        const KEY: &str = "0123456789abcdef0123456789abcdef01234567";
        let secrets = Secrets::of([("MY_TOKEN", KEY)]);
        let log = |text: &str| log_text(&secrets, text).to_string();
        let long = format!("   linux: {}; full (processors) at 6 of 22 readings", "x".repeat(300));
        assert_eq!(log(&long), long);
        assert_eq!(log("\u{1b}[31m  red\u{1b}[0m\n"), "  red", "a colour in front of the line");
        assert_eq!(log("   "), "");
        assert_eq!(log(&format!("  {}\u{1b}[31m{}", &KEY[..10], &KEY[10..])), "  ***");
        for text in ["y".repeat(9000), format!("{}{}", " ".repeat(9000), "y".repeat(9000))] {
            let cut = log(&text);
            assert!(cut.ends_with("y…") && cut.chars().count() == LOG_WIDE, "{}", cut.chars().count());
        }
    }

    #[test]
    fn numbers_and_moments_are_written_one_way() {
        assert_eq!([0, 999, 1_000, 1_234_567].map(number), ["0", "999", "1,000", "1,234,567"]);
        assert_eq!([0, 1, 2].map(|n| count(n, "job", "jobs")), ["0 jobs", "1 job", "2 jobs"]);
        assert_eq!(moment(1_500_000), "1970-01-01T00:00:01.5Z");
    }
}
