//! The field for a query: its colours, and what a chosen word does to its text. Places in the text are bytes, as the engine counts them.

use debrief_core::ql::write::{self, NoName, WORDS};
use debrief_core::ql::{lex, QlError, Tok, Token, AGGS, STAGES};
use std::ops::Range;

/// What a part of a query is. Each has a colour of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A word of the language, such as `and`.
    Word,
    /// A function, such as `count(`.
    Function,
    /// A field with `@` or in backticks.
    Field,
    /// A text in quotes.
    Quoted,
    /// A number.
    Number,
    /// A comparison, such as `>=`.
    Compares,
    /// Brackets, commas and `|`.
    Mark,
    /// Anything else, spaces too.
    Plain,
}

/// A part of a query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// Where it stands.
    pub at: Range<usize>,
    /// What it is.
    pub kind: Kind,
    /// Whether the engine found a fault here.
    pub wrong: bool,
}

/// What a word is, and whether a bracket follows at once.
fn word(word: &str, bracket: bool) -> Kind {
    let one_of = |words: &[&str]| words.iter().any(|known| word.eq_ignore_ascii_case(known));
    if bracket && (one_of(&AGGS) || one_of(&["exists", "missing"])) {
        Kind::Function
    } else if one_of(&WORDS) || one_of(&STAGES) {
        Kind::Word
    } else if word.starts_with('@') {
        Kind::Field
    } else if word.trim_start_matches(['-', '+', '.']).starts_with(|c: char| c.is_ascii_digit()) && word.parse::<f64>().is_ok() {
        Kind::Number
    } else {
        Kind::Plain
    }
}

/// What can be read of a text, and where a quote begins that nobody has closed. What can't be read in the middle is left out.
fn tokens(text: &str) -> (Vec<Token>, usize) {
    let (mut all, mut from) = (Vec::new(), 0);
    loop {
        let rest = &text[from..];
        let (found, fault) = match lex(rest) {
            Ok(found) => (found, None),
            Err(e) => {
                let at = rest.floor_char_boundary(e.offset);
                let end = rest.ceil_char_boundary(e.offset.saturating_add(e.len).max(at + 1));
                (lex(&rest[..at]).unwrap_or_default(), Some((from + at, from + end)))
            }
        };
        all.extend(found.into_iter().map(|token| Token {
            start: from + token.start,
            end: from + token.end,
            ..token
        }));
        match fault {
            None => return (all, text.len()),
            // An open quote goes on to the end. Two backticks are closed, but there is no name between them.
            Some((open, end)) if end >= text.len() && &text[open..] != "``" => return (all, open),
            Some((_, end)) => from = end,
        }
    }
}

/// The parts of a query, without a gap, and cut where a fault begins and ends. A quote that nobody has closed yet goes on to the end.
pub fn colour(text: &str, fault: Option<&QlError>) -> Vec<Part> {
    let (tokens, open) = tokens(text);
    let mut parts: Vec<(Range<usize>, Kind)> = Vec::new();
    let mut end = 0;
    for (n, token) in tokens.iter().enumerate() {
        parts.push((end..token.start, Kind::Plain));
        let bracket = tokens
            .get(n + 1)
            .is_some_and(|next| next.tok == Tok::LParen && next.start == token.end);
        let kind = match &token.tok {
            Tok::Word(name) => word(name, bracket),
            Tok::Str(_) => Kind::Quoted,
            Tok::Tick(_) => Kind::Field,
            Tok::Op(_) | Tok::Bang | Tok::Arith(_) => Kind::Compares,
            Tok::LParen | Tok::RParen | Tok::Pipe | Tok::Comma => Kind::Mark,
        };
        parts.push((token.start..token.end, kind));
        end = token.end;
    }
    parts.push((end..open, Kind::Plain));
    parts.push((open..text.len(), Kind::Quoted));
    let fault = fault.map_or(0..0, |e| place(text, e));
    let cut = |(at, kind): (Range<usize>, Kind)| {
        let inside = |n: usize| n.clamp(at.start, at.end);
        let edges = [at.start, inside(fault.start), inside(fault.end), at.end];
        edges
            .windows(2)
            .filter(|pair| pair[0] < pair[1])
            .map(|pair| Part {
                at: pair[0]..pair[1],
                kind,
                wrong: fault.start <= pair[0] && pair[1] <= fault.end,
            })
            .collect::<Vec<_>>()
    };
    parts.into_iter().flat_map(cut).collect()
}

/// The part of the text that the engine means. A fault of an older text may lie outside this one.
fn place(text: &str, fault: &QlError) -> Range<usize> {
    let start = text.floor_char_boundary(fault.offset);
    start..text.floor_char_boundary(fault.offset.saturating_add(fault.len)).max(start)
}

/// A text, and where the cursor stands in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Typed {
    /// The text.
    pub text: String,
    /// The cursor.
    pub cursor: usize,
}

fn put(text: &str, at: Range<usize>, insert: &str, cursor: usize) -> Typed {
    Typed {
        text: format!("{}{insert}{}", &text[..at.start], &text[at.end..]),
        cursor: at.start + cursor,
    }
}

/// Puts the chosen word in the place of the one before the cursor. Behind `count()` the cursor stands between the brackets.
pub fn put_completion(text: &str, cursor: usize, insert: &str) -> Typed {
    let cursor = text.floor_char_boundary(cursor);
    // The engine finds its offers for the word that ends at the cursor, so that one is replaced.
    let start = match lex(&text[..cursor]).ok().and_then(|mut tokens| tokens.pop()) {
        Some(token) if token.end == cursor && matches!(token.tok, Tok::Word(_)) => token.start,
        _ => cursor,
    };
    let inside = usize::from(insert.ends_with("()"));
    put(text, start..cursor, insert, insert.len() - inside)
}

/// Puts the name of a field that the engine suggests in the place of the unknown one.
pub fn put_suggestion(text: &str, fault: &QlError, name: &str) -> Result<Typed, NoName> {
    let name = write::field(name)?;
    Ok(put(text, place(text, fault), &name, name.len()))
}

/// Why a table no longer answers the text above it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stale {
    /// The text has a fault, or the last run failed.
    Fault,
    /// The text was changed since.
    Changed,
}

/// Whether the table still answers the text. `asked` is the text that it answers; None: there is no table.
pub fn stale(asked: Option<&str>, text: &str, fault: bool) -> Option<Stale> {
    let asked = asked?;
    if fault {
        Some(Stale::Fault)
    } else {
        (asked.trim() != text.trim()).then_some(Stale::Changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A letter for each part, under the text itself: w word, f function, a field, q quoted, n number, = compares, | mark, . plain.
    fn told(text: &str, fault: Option<&QlError>) -> (String, String) {
        let parts = colour(text, fault);
        let mut end = 0;
        let (mut kinds, mut wrong) = (String::new(), String::new());
        for part in &parts {
            assert_eq!(part.at.start, end, "a gap in {text}");
            end = part.at.end;
            let letter = match part.kind {
                Kind::Word => "w",
                Kind::Function => "f",
                Kind::Field => "a",
                Kind::Quoted => "q",
                Kind::Number => "n",
                Kind::Compares => "=",
                Kind::Mark => "|",
                Kind::Plain => ".",
            };
            kinds += &letter.repeat(text[part.at.clone()].chars().count());
            wrong += if part.wrong { &text[part.at.clone()] } else { "" };
        }
        assert_eq!(end, text.len(), "{text}");
        (kinds, wrong)
    }

    #[test]
    fn every_part_of_a_query_has_its_colour() {
        let cases = [
            (
                r#"level >= warning and msg contains "x y" | stats count(), p95(ms) as p by source"#,
                r#"......==.........www.....wwwwwwww.qqqqq.|.wwwww.fffff|||.fff|..|.ww...ww......."#,
            ),
            (
                "head 10 `odd name` @message 'q' (1.5) -3 ?",
                "wwww.nn.aaaaaaaaaa.aaaaaaaa.qqq.|nnn|.nn..",
            ),
            ("`a``b` !~ .5", "aaaaaa.==.nn"),
            // Nobody has closed these yet.
            (r#"msg = "abc | x"#, r#"....=.qqqqqqqq"#),
            ("`abc | x", "qqqqqqqq"),
            // A field without a name is a fault, and what follows has its colours.
            ("a = `` and b = 'x", "..=....www...=.qq"),
            ("`` ``", "....."),
            ("count", "....."),
            ("exists(x) missing (x)", "ffffff|.|.........|.|"),
            // No numbers, whatever a computer may read in them.
            ("inf nan -inf 1.2.3 3ms", "......................"),
            ("größe = 'ü'", "......=.qqq"),
            ("", ""),
        ];
        for (text, want) in cases {
            assert_eq!(told(text, None).0, want, "{text}");
        }
    }

    #[test]
    fn a_fault_is_marked_where_the_engine_sees_it() {
        let fault = |offset, len| QlError::new("m", offset, len);
        let cases = [
            ("level >= oops and x", fault(9, 4), "oops"),
            ("a b c", fault(0, 3), "a b"),
            ("é = \"ü\" x", fault(5, 4), "\"ü\""),
            ("a = \"bcd\"", fault(5, 2), "bc"),
            // At the end something is missing: there is nothing to mark.
            ("a |", fault(3, 0), ""),
            // The fault belongs to a longer text that stood here before.
            ("a", fault(9, 4), ""),
            ("é", fault(1, 9), "é"),
        ];
        for (text, fault, want) in cases {
            let (kinds, wrong) = told(text, Some(&fault));
            assert_eq!(wrong, want, "{text}");
            assert_eq!(kinds, told(text, None).0, "{text}: a fault changes no colour");
        }
    }

    #[test]
    fn a_chosen_word_takes_the_place_of_the_typed_one() {
        // The sign ^ is the cursor.
        let cases = [
            ("lev^", "level", "level^"),
            ("a = 1 | st^", "stats", "a = 1 | stats^"),
            ("level ^", ">=", "level >=^"),
            ("x | stats co^", "count()", "x | stats count(^)"),
            ("lev^ and", "level", "level^ and"),
            ("a = 1 and @mes^", "@message", "a = 1 and @message^"),
            ("grö^", "größe", "größe^"),
            ("^", "level", "level^"),
            ("a=^", "1", "a=1^"),
        ];
        for (before, insert, want) in cases {
            let cursor = before.find('^').unwrap_or(0);
            let got = put_completion(&before.replace('^', ""), cursor, insert);
            let (head, tail) = got.text.split_at(got.cursor);
            assert_eq!(format!("{head}^{tail}"), want);
        }
    }

    #[test]
    fn a_suggested_name_takes_the_place_of_the_unknown_one() {
        let fault = QlError::new("unknown field", 0, 4);
        let put = |name| put_suggestion("Usre = 1", &fault, name);
        let typed = |text: &str, cursor| Ok(Typed { text: text.into(), cursor });
        assert_eq!(put("User"), typed("User = 1", 4));
        assert_eq!(put("User Name"), typed("`User Name` = 1", 11));
        assert_eq!(put(""), Err(NoName));
    }

    #[test]
    fn a_table_says_when_it_no_longer_fits() {
        let cases = [
            (None, "a", true, None),
            (Some("a"), " a ", false, None),
            (Some("a"), "b", false, Some(Stale::Changed)),
            (Some("a"), "b", true, Some(Stale::Fault)),
            (Some("a"), "a", true, Some(Stale::Fault)),
        ];
        for (asked, text, fault, want) in cases {
            assert_eq!(stale(asked, text, fault), want, "{asked:?} {text}");
        }
    }
}
