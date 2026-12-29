//! What may stand on a page of ours, and how it is written there: texts from outside, values that may be unknown, numbers and moments. Every
//! page takes these from here, the overview and the page of a run.

use paddock_run::mask::Secrets;
use paddock_run::safe::Safe;

/// The longest text from outside, in characters.
const WIDE: usize = 240;

/// A value, or why it is not known.
pub type Known<T> = Result<T, Safe>;

/// A text from outside as it may stand on the page: on one line, without colours and characters that nobody sees, masked, cut. The
/// mask comes after what is taken out, for that can stand in the middle of a secret, and before the cut, which could leave half of one.
pub fn safe(secrets: &Secrets, text: &str) -> Safe {
    let seen = |c: char| match c {
        '\n' | '\t' => Some(' '),
        '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}' => None,
        c => (!c.is_control()).then_some(c),
    };
    let line: String = crate::log_text::plain(text).chars().filter_map(seen).collect();
    secrets.text(line.trim()).cut(WIDE)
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

    #[test]
    fn numbers_and_moments_are_written_one_way() {
        assert_eq!([0, 999, 1_000, 1_234_567].map(number), ["0", "999", "1,000", "1,234,567"]);
        assert_eq!([0, 1, 2].map(|n| count(n, "job", "jobs")), ["0 jobs", "1 job", "2 jobs"]);
        assert_eq!(moment(1_500_000), "1970-01-01T00:00:01.5Z");
    }
}
