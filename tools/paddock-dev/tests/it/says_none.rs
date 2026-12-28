//! A view says that it found nothing only through `Looked` (`src/looked.rs`), which knows how many things were read (ER-33).
//!
//! The class (ER-21): six views of `./dev runs` and of a push wrote "none", "not asked", "first measured now" or "nothing twice" beside data
//! that had not been read or only in part (review of feat/ci-shim-2, 2026-12-23). This guard reads every string literal of those views. One
//! that says that something is not there must be an argument of `.none(..)`, be a reason why something is not measured (inside `Err(..)`,
//! `ok_or(..)`, `ok_or_else(..)` or `Measured::Not(..)`, or with the words "not measured"), or carry a `// says-none: <why it is known>`
//! comment on its line or one of the two above. Its limit: it reads words, so a new way to say "nothing" needs its word in [`claims`].
#![allow(clippy::unwrap_used, clippy::expect_used)]

use proc_macro2::{Delimiter, TokenStream, TokenTree};
use regex::Regex;
use std::path::Path;

/// The comment that allows a sentence, with the reason after it.
const ALLOW: &str = "says-none:";

/// The calls whose text is a reason, or the one that makes the sentence.
const EXCUSED: [&str; 6] = ["none", "Err", "ok_or", "ok_or_else", "Not", "not"];

/// The files of `src/runs` that show nothing to a reader themselves, or show no answer to "was there any?".
const NO_VIEW: [(&str, &str); 2] = [
    (
        "runs/adapt_ci.rs",
        "each text is the reason why a span of the timeline is not measured",
    ),
    ("runs/trace.rs", "its text explains how to open the file"),
];

/// The words that say that something is not there.
fn claims() -> Regex {
    Regex::new(r"(?i)\b(no|none|nothing|never|empty|quiet|not asked|not seen|first measured|did not)\b|(^|[^\d.,:])0 [a-z]").unwrap()
}

/// The lines of the literals below `tokens` that say so and are not excused.
fn found(tokens: TokenStream, claims: &Regex, out: &mut Vec<usize>) {
    let all: Vec<TokenTree> = tokens.into_iter().collect();
    let word = |i: Option<usize>| match i.and_then(|i| all.get(i)) {
        Some(TokenTree::Ident(name)) => name.to_string(),
        Some(TokenTree::Punct(p)) => p.as_char().to_string(),
        _ => String::new(),
    };
    let placeholder = Regex::new(r"\{[^{}]*\}").unwrap();
    let mut test = false;
    for (i, t) in all.iter().enumerate() {
        match t {
            TokenTree::Literal(l) => {
                let text = l.to_string();
                // The name of a value that is put in is no word of the sentence.
                let said = placeholder.replace_all(&text, "{}");
                if text.contains('"') && claims.is_match(&said) && !text.contains("not measured") {
                    out.push(l.span().start().line);
                }
            }
            // An attribute: a doc comment, a condition or an option of the command line.
            TokenTree::Group(g) if word(i.checked_sub(1)) == "#" || (word(i.checked_sub(1)) == "!" && word(i.checked_sub(2)) == "#") => {
                test |= g.stream().to_string().replace(' ', "") == "cfg(test)"
            }
            TokenTree::Group(g) if g.delimiter() == Delimiter::Brace && test => test = false,
            TokenTree::Group(g) => {
                let called = word(i.checked_sub(1));
                if !(g.delimiter() == Delimiter::Parenthesis && EXCUSED.contains(&called.as_str())) {
                    found(g.stream(), claims, out);
                }
            }
            TokenTree::Punct(p) if p.as_char() == ';' => test = false,
            _ => {}
        }
    }
}

/// The 1-based lines of `text` that say that something is not there, beside `Looked` and with no reason given.
fn beside(text: &str) -> Vec<usize> {
    let mut out = Vec::new();
    found(text.parse().unwrap(), &claims(), &mut out);
    let lines: Vec<&str> = text.lines().collect();
    out.retain(|n| !lines[n.saturating_sub(3)..*n].iter().any(|l| l.contains(ALLOW)));
    out.dedup();
    out
}

#[test]
fn a_view_says_that_nothing_was_found_only_through_looked() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = vec![
        src.join("disk/grown.rs"),
        src.join("cmd/runs.rs"),
        src.join("cmd/overview.rs"),
        src.join("cmd/next.rs"),
    ];
    for dir in ["runs", "cmd/runs", "overview", "next"] {
        let of = std::fs::read_dir(src.join(dir)).unwrap().map(|e| e.unwrap().path());
        files.extend(of.filter(|p| p.extension().is_some_and(|e| e == "rs")));
    }
    files.retain(|p| paddock_testkit::path::is_file(p) && !p.to_string_lossy().contains("tests.rs"));
    files.sort();
    let mut bad = Vec::new();
    let mut through = 0;
    for file in files {
        let name = file.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/");
        let text = std::fs::read_to_string(&file).unwrap();
        through += text.matches(".none(").count();
        if NO_VIEW.iter().any(|(f, _)| *f == name) {
            continue;
        }
        bad.extend(
            beside(&text)
                .into_iter()
                .map(|n| format!("src/{name}:{n}: {}", text.lines().nth(n - 1).unwrap_or("").trim())),
        );
    }
    assert!(through >= 10, "the views were not read: {through} sentences through Looked");
    assert!(
        bad.is_empty(),
        "say it with crate::looked::Looked::none, or give the reason with `// {ALLOW} <why it is known>`:\n{}",
        bad.join("\n")
    );
}

#[test]
fn the_guard_sees_a_sentence_written_beside_looked_and_not_a_reason_or_a_test() {
    let seen = [
        r#"fn f() { out.push("No job printed a warning.".into()) }"#,
        r#"fn f() -> String { format!("{n} jobs, none red") }"#,
        r#"fn f() { match x { None => "first measured now".into(), _ => a } }"#,
        r#"fn f() { say("compile cache: not asked") }"#,
        r#"fn f() { say(r"nothing twice") }"#,
        r#"fn f() { say("CI: all quiet") }"#,
        r#"fn f() { say("CI: 0 runs") }"#,
        r#"fn f() { say("the list is empty") }"#,
    ];
    for s in seen {
        assert_eq!(beside(s), [1], "{s}");
    }
    let right = [
        r#"fn f() { looked.none("warning, or no warning") }"#,
        r#"fn f() { say("{took}{quiet}, 10 runs") }"#,
        r#"fn f() { Err(format!("the server has no log of it")) }"#,
        r#"fn f() { out.push("not measured: no log") }"#,
        "fn f() {\n    // says-none: the whole file was read\n    say(\"nothing yet\")\n}",
        r#"#[cfg(test)] mod tests { fn f() { say("nothing") } }"#,
        "/// There is none.\nfn f() { say(\"notes\") }",
    ];
    for s in right {
        assert_eq!(beside(s), Vec::<usize>::new(), "{s}");
    }
}
