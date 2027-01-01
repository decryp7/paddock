//! Writing queries. What these functions write, the parser reads back as the same value, the same field and the same meaning.

use super::lexer::{lex, Tok, Token};
use super::parser::canonical;
use crate::patterns::WILDCARD;

/// The words that have a meaning of their own in a query. A field with such a name stands in backticks.
pub const WORDS: [&str; 9] = ["and", "or", "not", "contains", "in", "by", "as", "asc", "desc"];

/// A field without a name can't be asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("This field has no name, so a query can't ask for it.")]
pub struct NoName;

/// A text in quotes.
pub fn quote(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The name of a field: as it is, or in backticks when the parser would read something else.
pub fn field(name: &str) -> Result<String, NoName> {
    if name.is_empty() {
        return Err(NoName);
    }
    let word = |toks: Vec<Token>| matches!(&toks[..], [Token { tok: Tok::Word(word), .. }] if word == name);
    // A field that is called "level" is another one than "@level", which the word alone means.
    let plain = lex(name).is_ok_and(word) && canonical(name) == name && !WORDS.iter().any(|known| name.eq_ignore_ascii_case(known));
    Ok(if plain {
        name.into()
    } else {
        format!("`{}`", name.replace('`', "``"))
    })
}

/// The question for the events where a field has this value.
pub fn equals(name: &str, value: &str) -> Result<String, NoName> {
    Ok(format!("{} = {}", field(name)?, quote(value)))
}

/// The question for the events of a template, or of a pattern found by Debrief, where `<*>` stands for any word.
pub fn template(template: &str, found: bool) -> String {
    if !found {
        return format!("@template = {}", quote(template));
    }
    let parts: Vec<String> = template.split(WILDCARD).map(regex::escape).collect();
    format!("@message ~ {}", quote(&parts.join(".+")))
}

/// The parts of a text that can be read. A person who types has an open quote all the time: what stands before it counts.
fn read(text: &str) -> Vec<Token> {
    lex(text).or_else(|e| lex(text.get(..e.offset).unwrap_or(""))).unwrap_or_default()
}

/// Whether an `or` stands outside all brackets, so that an `and` beside it needs some.
fn has_or(text: &str) -> bool {
    let mut deep = 0_usize;
    read(text).iter().any(|token| {
        match &token.tok {
            Tok::LParen => deep += 1,
            Tok::RParen => deep = deep.saturating_sub(1),
            Tok::Word(word) => return deep == 0 && word.eq_ignore_ascii_case("or"),
            _ => {}
        }
        false
    })
}

/// Adds a condition to a query. It goes into the filter, so the stages behind the first `|` stay. A condition that is the whole filter already
/// isn't added again.
pub fn and(query: &str, condition: &str) -> String {
    let (query, condition) = (query.trim(), condition.trim());
    if condition.is_empty() || query.is_empty() {
        return format!("{query}{condition}");
    }
    let pipe = read(query).iter().find(|token| token.tok == Tok::Pipe).map(|token| token.start);
    let (filter, stages) = query.split_at(pipe.unwrap_or(query.len()));
    let filter = filter.trim();
    if filter == condition {
        return query.into();
    }
    let side = |text: &str| if has_or(text) { format!("({text})") } else { text.into() };
    let filter = if filter.is_empty() {
        condition.into()
    } else {
        format!("{} and {}", side(filter), side(condition))
    };
    if stages.is_empty() {
        filter
    } else {
        format!("{filter} {stages}")
    }
}

#[cfg(test)]
mod tests {
    use super::super::{parse, Expr, Operand, Program};
    use super::*;
    use proptest::prelude::*;

    /// The field and the value that the parser reads in a question for one value.
    fn read_back(text: &str) -> (String, String) {
        let Program { filter, field_refs, .. } = parse(text).unwrap_or_else(|e| panic!("{text}: {e}"));
        match (filter.expr, &field_refs[..]) {
            (
                Some(Expr::Cmp {
                    rhs: Operand { lit, .. }, ..
                }),
                [(0, field)],
            ) => (field.name.clone(), lit.text),
            other => panic!("{text}: {other:?}"),
        }
    }

    #[test]
    fn a_field_is_written_as_the_parser_reads_it() {
        let cases = [
            ("UserName", "UserName"),
            ("@level", "@level"),
            ("user.id", "user.id"),
            ("User Name", "`User Name`"),
            ("a|b", "`a|b`"),
            ("or", "`or`"),
            ("DESC", "`DESC`"),
            ("we`ird x", "`we``ird x`"),
            ("`", "````"),
            // The word alone means the level of the event, not a field that an event brings along.
            ("level", "`level`"),
            ("Message", "`Message`"),
            ("größe", "größe"),
        ];
        for (name, want) in cases {
            assert_eq!(field(name).as_deref(), Ok(want));
        }
        assert_eq!(field(""), Err(NoName));
        assert_eq!(equals("", "x"), Err(NoName));
        assert_eq!(equals("User Name", "ann \"x\"").unwrap(), r#"`User Name` = "ann \"x\"""#);
        assert_eq!(quote(r#"a "b" \c"#), r#""a \"b\" \\c""#);
    }

    proptest! {
        #[test]
        fn any_name_and_any_value_are_read_back(name in "\\PC{1,12}|[`\"'\\\\ |()a]{1,8}", value in "(?s).{0,12}|[`\"'\\\\ |\n]{0,8}") {
            // The level has values of its own, which the parser checks.
            prop_assume!(name != "@level");
            let text = equals(&name, &value).unwrap();
            prop_assert_eq!(read_back(&text), (name, value), "{}", text);
        }

        #[test]
        fn a_condition_that_is_added_keeps_its_meaning(value in "(?s).{0,8}|[`\"'\\\\ |()]{0,8}") {
            let condition = equals("u", &value).unwrap();
            let program = parse(&and("a = 1 or b = 2 | head 5", &condition)).unwrap();
            prop_assert_eq!(program.stages.len(), 1);
            match program.filter.expr {
                Some(Expr::And(parts)) => {
                    prop_assert!(matches!(parts[..], [Expr::Or(_), Expr::Cmp { .. }]), "{:?}", parts);
                }
                other => prop_assert!(false, "{:?}", other),
            }
        }
    }

    #[test]
    fn a_condition_goes_into_the_filter() {
        let u = r#"u = "a""#;
        let cases = [
            ("", u, u),
            ("   ", u, u),
            ("level >= error", "", "level >= error"),
            ("level >= error", u, r#"level >= error and u = "a""#),
            ("a = 1 or b = 2", u, r#"(a = 1 or b = 2) and u = "a""#),
            ("a = 1 OR b = 2", u, r#"(a = 1 OR b = 2) and u = "a""#),
            ("a = 1", "x = 1 or y = 2", "a = 1 and (x = 1 or y = 2)"),
            ("(a = 1 or b = 2) and c = 3", "u = 1", "(a = 1 or b = 2) and c = 3 and u = 1"),
            (r#"m = "this or that""#, "u = 1", r#"m = "this or that" and u = 1"#),
            ("`x or y` = 1", "u = 1", "`x or y` = 1 and u = 1"),
            ("a = 1) or (b = 2", "u = 1", "(a = 1) or (b = 2) and u = 1"),
            (u, u, u),
            (
                "level >= error | stats count() by Host",
                u,
                r#"level >= error and u = "a" | stats count() by Host"#,
            ),
            ("| head 5", u, r#"u = "a" | head 5"#),
            (r#"m = "a|b""#, u, r#"m = "a|b" and u = "a""#),
            (r#"m = "say \"|\"" | head 1"#, "u = 1", r#"m = "say \"|\"" and u = 1 | head 1"#),
            ("`a|b` = 1", "u = 1", "`a|b` = 1 and u = 1"),
            // Somebody is still typing: what stands behind the open quote is no stage.
            (r#"a = 1 and m = "x | y"#, "u = 1", r#"a = 1 and m = "x | y and u = 1"#),
        ];
        for (query, condition, want) in cases {
            assert_eq!(and(query, condition), want);
        }
    }

    #[test]
    fn a_template_is_asked_for_as_it_stands() {
        assert_eq!(template("Order {Id} placed", false), r#"@template = "Order {Id} placed""#);
        assert_eq!(template("Took <*> ms (x)", true), r#"@message ~ "Took .+ ms \\(x\\)""#);
        for (text, found) in [("a \"b\" {C}", false), ("50% [x] <*> \\d.", true)] {
            parse(&template(text, found)).unwrap();
        }
    }
}
