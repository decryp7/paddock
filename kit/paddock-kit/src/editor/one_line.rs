//! A text without line breaks.

/// What starts a new line somewhere: the editor counts only two of them, and a text that goes on to another program meets the others.
const BREAKS: [char; 7] = ['\n', '\r', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}'];

/// Each line break as one space, so that two words stay two. `None`: it is one line already.
pub(super) fn flat(text: &str) -> Option<String> {
    text.contains(BREAKS).then(|| text.replace("\r\n", " ").replace(BREAKS, " "))
}

/// The same for what is pasted. A whole line that was copied ends with its line break, and nobody means that one. `None`: paste it as it is.
pub(super) fn pasted(text: &str) -> Option<String> {
    let inner = text.trim_end_matches(BREAKS);
    flat(inner).or_else(|| (inner.len() < text.len()).then(|| inner.to_owned()))
}

/// Where a place in `text` is in [`flat`] of it.
pub(super) fn place(text: &str, at: usize) -> usize {
    let before = text.get(..at).unwrap_or(text);
    // Between the two halves of a line break is behind it.
    flat(before).map_or(before.len(), |flat| flat.len())
}

#[cfg(test)]
mod tests {
    use super::{flat, pasted, place};

    #[test]
    fn each_line_break_is_one_space() {
        for (text, one_line) in [
            ("level = error", None),
            ("", None),
            ("a\nb", Some("a b")),
            ("a\r\nb\rc", Some("a b c")),
            ("a\n\nb\n", Some("a  b ")),
            ("a\u{2028}b\u{85}c", Some("a b c")),
        ] {
            assert_eq!(flat(text).as_deref(), one_line, "{text:?}");
        }
    }

    #[test]
    fn a_copied_line_is_pasted_without_its_end() {
        for (text, one_line) in [
            ("error", None),
            ("error\r\n", Some("error")),
            ("error\nwarn\n", Some("error warn")),
            ("\n", Some("")),
        ] {
            assert_eq!(pasted(text).as_deref(), one_line, "{text:?}");
        }
    }

    #[test]
    fn the_cursor_stays_behind_the_same_character() {
        let text = "ä\r\nb\nc";
        // Behind: ä, the first line break, b, the second line break, c.
        for (at, flat) in [(2, 2), (4, 3), (5, 4), (6, 5), (7, 6)] {
            assert_eq!(place(text, at), flat, "{at}");
        }
    }

    /// Whatever comes: no line break is left, and a cursor between two characters stays between two.
    #[cfg(feature = "test-support")]
    #[test]
    fn no_text_gets_past_it() {
        paddock_testkit::assert_never_panics(&["a\r\nb\u{2028}ä\n".as_bytes()], |bytes| {
            let text = String::from_utf8_lossy(bytes);
            let one_line = flat(&text).unwrap_or_else(|| text.to_string());
            assert!(!one_line.contains(super::BREAKS));
            assert!(!pasted(&text).unwrap_or_default().contains(super::BREAKS));
            for (at, _) in text.char_indices() {
                assert!(one_line.is_char_boundary(place(&text, at)), "{text:?} at {at}");
            }
        });
    }
}
