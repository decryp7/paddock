//! From a line or a query to a marker rule.

use debrief_core::condition::{CondValue, Condition, ConditionCfg};
use debrief_core::ql::{parse, CmpOp, Expr};
use regex::Regex;
use std::sync::LazyLock;

const GUID: &str = "[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}";
/// The longest label.
const LABEL: usize = 40;

/// What another line of the same kind has different: a GUID, a number in hex, a long run of hex digits, a number.
#[expect(clippy::unwrap_used, reason = "the pattern is a constant, and a test uses it")]
static VALUE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"({GUID})|(0x[0-9a-fA-F]+)|(\b[0-9a-fA-F]{{12,}}\b)|([0-9]+)")).unwrap());

/// A pattern that finds this text, and the same text with other numbers.
pub fn pattern(text: &str) -> String {
    let mut out = String::new();
    let mut last = 0;
    for found in VALUE.captures_iter(text) {
        let Some(whole) = found.get(0) else { continue };
        out += &regex::escape(&text[last..whole.start()]);
        out += match (found.get(1), found.get(2), found.get(3)) {
            (Some(_), ..) => GUID,
            (_, Some(_), _) => "0x[0-9a-fA-F]+",
            (_, _, Some(_)) => "[0-9a-fA-F]{12,}",
            _ => r"\d+",
        };
        last = whole.end();
    }
    out += &regex::escape(&text[last..]);
    out
}

/// What the proposal was made from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum From {
    /// The text that somebody marked.
    Selection,
    /// The template of the message.
    Template,
    /// The message.
    Message,
}

/// A rule for lines like this one.
#[derive(Debug, Clone, PartialEq)]
pub struct Proposal {
    /// Its condition.
    pub when: ConditionCfg,
    /// What it is called.
    pub label: String,
    /// What it was made from.
    pub from: From,
}

/// Proposes a rule for an event: for the marked text, else for its template, else for its message.
pub fn propose(message: &str, template: Option<&str>, marked: Option<&str>) -> Proposal {
    let marked = marked.map(str::trim).filter(|text| !text.is_empty());
    let template = template.filter(|text| !text.is_empty());
    let (field, op, value, text, from) = match (marked, template) {
        (Some(text), _) => ("@message", "matches", pattern(text), text, From::Selection),
        (None, Some(text)) => ("@template", "eq", text.to_owned(), text, From::Template),
        (None, None) => ("@message", "matches", format!("^{}$", pattern(message)), message, From::Message),
    };
    let mut label: String = text.chars().take(LABEL).collect();
    if label.len() < text.len() {
        label = format!("{}…", label.trim_end());
    }
    Proposal {
        when: ConditionCfg::new(field, op, CondValue::Text(value)),
        label,
        from,
    }
}

/// A query as the conditions of a rule, when a rule can say the same: comparisons with a text, all of them joined by `and`. None for the rest,
/// for example an `or`, a search for a word anywhere, or a number without quotes, which a query compares as a number and a rule as a text.
pub fn conditions(query: &str) -> Option<Vec<ConditionCfg>> {
    let program = parse(query).ok()?;
    if !program.stages.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    add(program.filter.expr.as_ref()?, &mut out)?;
    // A rule without a condition would mark every event.
    (!out.is_empty() && out.iter().all(|one| Condition::compile(one).is_ok())).then_some(out)
}

fn add(expr: &Expr, out: &mut Vec<ConditionCfg>) -> Option<()> {
    let (field, op, value) = match expr {
        Expr::And(parts) => return parts.iter().try_for_each(|part| add(part, out)),
        Expr::Cmp { field, op, rhs } => {
            let op = match op {
                CmpOp::Eq => "eq",
                CmpOp::Ne => "ne",
                _ => return None,
            };
            // `warn` means the level Warning in a query, and nothing in a rule.
            let value = match (rhs.level, rhs.lit.number) {
                (Some(level), _) => level.as_str(),
                (None, None) => &rhs.lit.text,
                (None, Some(_)) => return None,
            };
            (field, op, value)
        }
        Expr::Contains { field, needle, negate } => (field, if *negate { "notContains" } else { "contains" }, needle.as_str()),
        Expr::Regex { field, re, negate: false } => (field, "matches", re.as_str()),
        _ => return None,
    };
    out.push(ConditionCfg::new(field.name(), op, CondValue::Text(value.into())));
    Some(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;
    use debrief_core::model::{Level, Record};
    use debrief_core::row::RecordRow;

    #[test]
    fn a_pattern_finds_the_same_line_with_other_numbers() {
        let cases = [
            ("took 1500 ms (a+b)", r"took \d+ ms \(a\+b\)".to_owned(), "took 7 ms (a+b)"),
            (
                "id 3f2504e0-4f89-11d3-9a0c-0305e82c3301 ok",
                format!("id {GUID} ok"),
                "id 00000000-0000-0000-0000-00000000000f ok",
            ),
            ("ptr 0xDEADbeef", "ptr 0x[0-9a-fA-F]+".into(), "ptr 0x1"),
            ("hash deadbeefcafe1234", "hash [0-9a-fA-F]{12,}".into(), "hash 0123456789ab"),
            ("plain", "plain".into(), "plain"),
        ];
        for (text, want, other) in cases {
            let got = pattern(text);
            assert_eq!(got, want);
            let re = Regex::new(&format!("^{got}$")).unwrap();
            assert!(re.is_match(text) && re.is_match(other), "{text}");
        }
    }

    #[test]
    fn the_marked_text_comes_first_then_the_template_then_the_message() {
        let message = "Slow request /api took 1500 ms";
        let told = |proposal: Proposal| {
            let when = proposal.when;
            let value = when.value.map(|value| value.text()).unwrap_or_default();
            (proposal.from, format!("{} {} {value}", when.field, when.op), proposal.label)
        };
        let marked = propose(message, Some("Slow {Path}"), Some(" took 1500 ms "));
        assert_eq!(
            told(marked),
            (From::Selection, r"@message matches took \d+ ms".into(), "took 1500 ms".into())
        );
        let template = propose(message, Some("Slow {Path}"), Some("  "));
        assert_eq!(
            told(template),
            (From::Template, "@template eq Slow {Path}".into(), "Slow {Path}".into())
        );
        let whole = propose(message, None, None);
        assert_eq!(
            told(whole),
            (
                From::Message,
                r"@message matches ^Slow request /api took \d+ ms$".into(),
                message.into()
            )
        );
        assert_eq!(propose(&"ä".repeat(80), None, None).label, format!("{}…", "ä".repeat(40)));
    }

    #[test]
    fn a_simple_query_becomes_conditions_that_mean_the_same() {
        let told = |query: &str| {
            conditions(query).map(|all| {
                all.iter()
                    .map(|one| {
                        format!(
                            "{} {} {}",
                            one.field,
                            one.op,
                            one.value.as_ref().map(CondValue::text).unwrap_or_default()
                        )
                    })
                    .collect::<Vec<_>>()
            })
        };
        let good = [
            (
                r#"level = "err" and message ~ "time\\d+out" and Foo contains 'a and b' and x !contains "q" and y != "1""#,
                vec![
                    "@level eq Error",
                    r"@message matches time\d+out",
                    "Foo contains a and b",
                    "x notContains q",
                    "y ne 1",
                ],
            ),
            (r#"m = "say \"hi\"""#, vec![r#"m eq say "hi""#]),
            (r#"(a = "1") and (b = "2" and c = "3")"#, vec!["a eq 1", "b eq 2", "c eq 3"]),
        ];
        for (query, want) in good {
            assert_eq!(told(query).unwrap_or_default(), want, "{query}");
        }
        for query in [
            "",
            r#"a = "1" or b = "2""#,
            r#"not a = "1""#,
            r#"a = "1" | head 3"#,
            "timeout",
            "a > 3",
            "a = 3",
            r#"z !~ "w""#,
            r#"a contains """#,
        ] {
            assert_eq!(told(query), None, "{query}");
        }
    }

    #[test]
    fn the_conditions_choose_the_events_that_the_query_chooses() {
        let record = |message: &str, level, foo: Option<&str>| {
            let mut record = Record::new(1);
            record.message = message.into();
            record.level = level;
            if let Some(foo) = foo {
                record.fields.insert("Foo".into(), foo.into());
            }
            record
        };
        let records = [
            record("Timeout after 5 s", Level::Error, Some("Bar")),
            record("timeout", Level::Warning, Some("bar")),
            record("fine", Level::Error, None),
            record("", Level::Information, Some("")),
        ];
        let queries = [
            r#"message contains "TIMEOUT""#,
            r#"message !contains "timeout""#,
            r#"message ~ "^T.*\\d""#,
            r#"Foo = "bar""#,
            r#"Foo != "bar""#,
            "level = error",
            r#"level != "warn" and Foo = "Bar""#,
        ];
        for query in queries {
            let filter = parse(query).unwrap().filter;
            let rule: Vec<Condition> = conditions(query)
                .unwrap()
                .iter()
                .map(|one| Condition::compile(one).unwrap())
                .collect();
            for record in &records {
                let row = RecordRow {
                    rec: record,
                    source: "s.log",
                };
                let marked = rule.iter().all(|one| one.eval_row(&row));
                assert_eq!(marked, filter.matches_event(&row), "{query} on {:?}", record.message);
            }
        }
    }
}
