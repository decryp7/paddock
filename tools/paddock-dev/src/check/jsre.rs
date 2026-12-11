//! JavaScript-compatible regular expressions and string helpers, so a port of a JS check matches exactly what the original did
//! (the oracle test compares the two). The `regex` crate is Unicode-aware where JavaScript's non-`u` regexes are not:
//! `\s` here is JavaScript's `WhiteSpace` and `LineTerminator` set, `\w` and `\b` are ASCII, and `.` is anything but a line
//! terminator. [`rx`] rewrites a pattern written in JavaScript's terms.

use regex::Regex;

#[cfg(test)]
thread_local! {
    /// How many patterns [`rx`] compiled on this thread: a test asserts a hot path compiles each pattern once, not its time (ER-12).
    pub(crate) static COMPILED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The characters JavaScript's `\s` matches, as the inside of a character class.
pub const WS: &str = "\\t\\n\\x0B\\x0C\\r \\u{a0}\\u{1680}\\u{2000}-\\u{200a}\\u{2028}\\u{2029}\\u{202f}\\u{205f}\\u{3000}\\u{feff}";

/// Compiles `pattern` with `\s`, `\S`, `\w`, `\d`, `\D` and `\b` meaning JavaScript's (`\W` and `\B` are refused), and `\.`-free `.` written as [`DOT`] by the caller.
/// Use them outside character classes only. A pattern that does not compile is a bug of the caller: it panics on first use.
#[allow(clippy::expect_used)]
pub fn rx(pattern: &str) -> Regex {
    #[cfg(test)]
    COMPILED.with(|c| c.set(c.get() + 1));
    let mut out = String::with_capacity(pattern.len() * 2);
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push_str(&format!("[{WS}]")),
            Some('S') => out.push_str(&format!("[^{WS}]")),
            Some('w') => out.push_str("[0-9A-Za-z_]"),
            Some('b') => out.push_str("(?-u:\\b)"),
            Some('d') => out.push_str("[0-9]"),
            Some('D') => out.push_str("[^0-9]"),
            Some(n @ ('W' | 'B')) => {
                panic!("the pattern {pattern:?} uses \\{n}, which has no JavaScript-exact form here; write the class out")
            }
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    Regex::new(&out).unwrap_or_else(|e| panic!("the pattern {pattern:?} (as {out:?}) does not compile: {e}"))
}

/// JavaScript's `.`: any character but a line terminator (inside a pattern given to [`rx`]).
pub const DOT: &str = "[^\\n\\r\\u{2028}\\u{2029}]";

/// Whether `text` holds the marker `marker` (a regex whose group 1 is the run of dashes after the name) followed by a reason: what the
/// JavaScript `/marker\s*[—–-]+\s*(\S.{2,})/` accepts, where `.{2,}` counts UTF-16 units and the pattern may backtrack a dash into the
/// reason (`-- a` has a reason, `- ab` has not).
pub fn has_reason(text: &str, marker: &Regex) -> bool {
    reason_after(text, marker).is_some()
}

/// [`has_reason`], giving the reason: the text the JavaScript pattern's `(\S.{2,})` captures (up to the end of the line).
pub fn reason_after(text: &str, marker: &Regex) -> Option<String> {
    for caps in marker.captures_iter(text) {
        let Some(run) = caps.get(1) else { continue };
        let dashes: Vec<(usize, char)> = run.as_str().char_indices().map(|(i, c)| (run.start() + i, c)).collect();
        for j in 1..=dashes.len() {
            // `j` dashes belong to `[—–-]+`; the next character starts the reason (after white space only when all of them do).
            let start = if j < dashes.len() {
                dashes[j].0
            } else {
                let rest = &text[run.end()..];
                let skipped = rest.len() - rest.trim_start_matches(is_js_space).len();
                run.end() + skipped
            };
            let rest = &text[start..];
            let Some(first) = rest.chars().next() else { continue };
            let group: String = rest
                .chars()
                .take_while(|c| !matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}'))
                .collect();
            if !is_js_space(first) && units(&group) >= 3 {
                return Some(group);
            }
        }
    }
    None
}

/// Whether `c` is JavaScript white space or a line terminator.
pub fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}'
    )
}

/// The first `n` UTF-16 units of `s`: JavaScript's `s.slice(0, n)` (a surrogate pair cut in half reads as U+FFFD).
pub fn head_units(s: &str, n: usize) -> String {
    let units: Vec<u16> = s.encode_utf16().take(n).collect();
    String::from_utf16_lossy(&units)
}

/// `s[from..]` cut to at most `n` UTF-16 units, on a character boundary: JavaScript's `s.slice(from, from + n)` for text whose units are
/// counted from a byte offset.
pub fn slice_units(s: &str, from: usize, n: usize) -> &str {
    let mut seen = 0;
    for (i, c) in s[from..].char_indices() {
        seen += c.len_utf16();
        if seen > n {
            return &s[from..from + i];
        }
    }
    &s[from..]
}

/// The last `n` UTF-16 units of `s[..to]`, on a character boundary: JavaScript's `s.slice(Math.max(0, to - n), to)`.
pub fn before_units(s: &str, to: usize, n: usize) -> &str {
    let mut seen = 0;
    for (i, c) in s[..to].char_indices().rev() {
        seen += c.len_utf16();
        if seen > n {
            return &s[i + c.len_utf8()..to];
        }
    }
    &s[..to]
}

/// JavaScript's `String.prototype.trim`.
pub fn trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

#[cfg(test)]
thread_local! {
    /// How many bytes [`units`] and [`UnitIndex::new`] walked on this thread: a test asserts a check counts each file once, not
    /// once per match, by this count and not by its time (ER-12).
    pub(crate) static WALKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The number of UTF-16 code units in `s` (JavaScript's `.length`). Once per match over a growing prefix it is quadratic in the
/// text: a check that turns many byte offsets of one text into JavaScript indexes builds a [`UnitIndex`] instead.
pub fn units(s: &str) -> usize {
    #[cfg(test)]
    WALKED.with(|w| w.set(w.get() + s.len()));
    s.encode_utf16().count()
}

/// The 1-based line of any byte offset of one text, from its newlines found once (binary search per lookup).
pub struct LineIndex(Vec<usize>);

impl LineIndex {
    /// Finds the newlines of `s` once.
    pub fn new(s: &str) -> LineIndex {
        #[cfg(test)]
        WALKED.with(|w| w.set(w.get() + s.len()));
        LineIndex(s.bytes().enumerate().filter(|&(_, b)| b == b'\n').map(|(i, _)| i).collect())
    }

    /// [`line_at`]`(s, byte)`.
    pub fn line(&self, byte: usize) -> usize {
        self.0.partition_point(|&n| n < byte) + 1
    }
}

/// The JavaScript index and the line of byte offsets of one text: its [`UnitIndex`] and [`LineIndex`], each built on first use, so a
/// text with no hit costs nothing.
pub struct Positions<'a> {
    text: &'a str,
    units: std::cell::OnceCell<UnitIndex>,
    lines: std::cell::OnceCell<LineIndex>,
}

impl<'a> Positions<'a> {
    /// Nothing is counted yet.
    pub fn new(text: &'a str) -> Positions<'a> {
        Positions {
            text,
            units: std::cell::OnceCell::new(),
            lines: std::cell::OnceCell::new(),
        }
    }

    /// [`UnitIndex::at`].
    pub fn unit(&self, byte: usize) -> usize {
        self.units.get_or_init(|| UnitIndex::new(self.text)).at(byte)
    }

    /// [`LineIndex::line`].
    pub fn line(&self, byte: usize) -> usize {
        self.lines.get_or_init(|| LineIndex::new(self.text)).line(byte)
    }
}

/// The JavaScript index (UTF-16 offset) of every byte offset of one text, counted in one pass. `units(&text[..m.start()])` for
/// each match walked the prefix again every time: C122 spent 17 of its 20 s on that over this tree in a debug build, and its live
/// test passed nextest's 60 s under load (2026-11-18). It holds one `usize` per byte: 8 times the text's size on a 64-bit host (a
/// 100 kB source takes 800 kB while it is checked).
pub struct UnitIndex(Vec<usize>);

impl UnitIndex {
    /// Counts `s` once.
    pub fn new(s: &str) -> UnitIndex {
        #[cfg(test)]
        WALKED.with(|w| w.set(w.get() + s.len()));
        let mut at = Vec::with_capacity(s.len() + 1);
        let mut u = 0;
        // Byte by byte (a plain loop stays cheap in a debug build too): a character's first byte gets the units before it, then
        // counts the character, one unit or two (a four-byte character is a surrogate pair). A continuation byte is no boundary.
        for &b in s.as_bytes() {
            at.push(u);
            if b & 0xC0 != 0x80 {
                u += if b >= 0xF0 { 2 } else { 1 };
            }
        }
        at.push(u);
        UnitIndex(at)
    }

    /// `units(&s[..byte])` for a byte offset on a character boundary; one past the end counts as the end.
    pub fn at(&self, byte: usize) -> usize {
        self.0[byte.min(self.0.len() - 1)]
    }
}

/// The 1-based line of byte offset `at` in `text`: the newlines before it plus one. Once per match it is quadratic like [`units`]:
/// many offsets of one text go through a [`LineIndex`].
pub fn line_at(text: &str, at: usize) -> usize {
    #[cfg(test)]
    WALKED.with(|w| w.set(w.get() + at.min(text.len())));
    text.as_bytes()[..at.min(text.len())].iter().filter(|b| **b == b'\n').count() + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slice_and_before_cut_on_utf16_units_never_inside_a_character() {
        // JavaScript: "a😀b".slice(1, 1 + 2) is the pair, slice(1, 1 + 1) is a lone surrogate (here: nothing), slice(0, 3) is "a" + half.
        let s = "a😀bc";
        assert_eq!(slice_units(s, 1, 2), "😀");
        assert_eq!(slice_units(s, 1, 1), "");
        assert_eq!(slice_units(s, 1, 99), "😀bc");
        assert_eq!(slice_units(s, 0, 2), "a");
        let to = "a😀b".len();
        assert_eq!(before_units(s, to, 1), "b");
        assert_eq!(before_units(s, to, 2), "b");
        assert_eq!(before_units(s, to, 3), "😀b");
        assert_eq!(before_units(s, to, 99), "a😀b");
    }

    #[test]
    fn the_unit_index_equals_units_at_every_character_boundary() {
        for s in ["", "abc", "é😀\nx", "a\u{feff}😀😀b\r\n", "\u{10ffff}z"] {
            let ix = UnitIndex::new(s);
            for (i, _) in s.char_indices().chain([(s.len(), ' ')]) {
                assert_eq!(ix.at(i), units(&s[..i]), "{s:?} at {i}");
            }
            assert_eq!(ix.at(s.len() + 5), units(s), "past the end is the end");
        }
    }

    #[test]
    fn positions_count_nothing_until_asked_and_then_answer_as_the_indexes_do() {
        let s = "a\n😀b\nc";
        WALKED.with(|w| w.set(0));
        let p = Positions::new(s);
        assert_eq!(WALKED.with(|w| w.get()), 0, "nothing is counted before a lookup");
        assert_eq!((p.unit(6), p.line(6)), (units(&s[..6]), line_at(s, 6)));
        assert_eq!((p.unit(s.len()), p.line(s.len())), (units(s), line_at(s, s.len())));
    }

    #[test]
    fn the_line_index_equals_line_at_at_every_byte() {
        for s in ["", "a", "\n", "a\nb\n\nc", "é\n😀\r\nx\n"] {
            let ix = LineIndex::new(s);
            for i in 0..=s.len() + 2 {
                assert_eq!(ix.line(i), line_at(s, i), "{s:?} at {i}");
            }
        }
    }

    #[test]
    fn s_and_w_are_javascripts() {
        assert!(rx(r"^\s+$").is_match("\u{feff}\u{a0}"));
        assert!(
            !rx(r"^\s+$").is_match("\u{85}"),
            "NEL is white space for Unicode but not for JavaScript"
        );
        assert!(!rx(r"^\w+$").is_match("é"));
        assert!(rx(r"\bab\b").is_match("x ab y"));
        assert!(
            rx(r"\bab\b").is_match("éab"),
            "an ASCII word boundary sees é as a non-word character"
        );
    }

    #[test]
    fn d_is_ascii_and_w_b_are_refused() {
        assert!(!rx(r"^\d$").is_match("\u{661}"));
        assert!(rx(r"^\D$").is_match("\u{661}"));
        assert!(std::panic::catch_unwind(|| rx(r"\W")).is_err());
        assert!(std::panic::catch_unwind(|| rx(r"\B")).is_err());
    }

    #[test]
    fn a_reason_counts_utf16_units_and_may_take_a_dash() {
        let m = rx(r"conformance:\s*x\s*([—–-]+)");
        assert!(
            has_reason("conformance: x \u{2014} \u{1F600}a", &m),
            "an emoji is two units: 3 in all"
        );
        assert!(!has_reason("conformance: x \u{2014} ab", &m));
        assert!(has_reason("conformance: x -- a", &m), "the second dash starts the reason");
        assert!(!has_reason("conformance: x - ab", &m));
        assert!(has_reason("conformance: x --\nabc", &m), "white space may include the newline");
        assert!(!has_reason("conformance: x", &m));
    }

    #[test]
    fn trim_matches_javascript() {
        assert_eq!(trim("\u{feff} a \u{2028}"), "a");
        assert_eq!(trim("\u{85}a"), "\u{85}a");
    }

    #[test]
    fn units_count_surrogates_twice() {
        assert_eq!(units("a😀"), 3);
    }
}
