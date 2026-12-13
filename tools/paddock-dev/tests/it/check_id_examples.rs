//! A test that needs "a check the JavaScript host runs" or "a check only the Rust host runs" picks one from `conformance.only` or
//! `conformance.rust` at run time, never a typed id (user decision 396, 2026-12-13).
//!
//! The class (ER-21): the lists move with every port. `check_lists` named C06 as "a check with a JavaScript module" and `ci_run`'s
//! contract test looked for `"C06,"`; when C06 was ported both went red and were moved to C23, which the next port moves again. A typed
//! example breaks on a correct change and says nothing about the rule the test holds.
//!
//! What this guard reads: every `#[test]` function under `tests/it` and `src` that reads the real conformance lists (it calls
//! `conformance_args_at`, `conformance_rust_args_at`, `js_module_ids` or `lists::generate`, or `load`s the `conformance` contract), and in
//! it every string literal that holds the id of a real check (one of the registry or one with a JavaScript module). An invented id
//! (`C999`, a fixture's own) names no real check and is not flagged. Its blind spot: a test that reads the lists through a helper of its
//! own is not seen; a finding is a place to read.
//!
//! First green run on the real tree (ER-41): the day it was written, 2026-12-13, branch feat/conformance-c23-c85-c99 (the two instances it
//! found were fixed in the same change). It blocks from then; the positive control below goes red when the detector goes blind (ER-33).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use paddock_dev::check::{self, lists};
use proc_macro2::{Delimiter, TokenStream, TokenTree};
use regex::Regex;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// The calls that read the real lists.
const READERS: [&str; 3] = ["conformance_args_at", "conformance_rust_args_at", "js_module_ids"];

/// What one test function holds: whether it reads the lists, and its string literals with their lines.
#[derive(Default)]
struct Body {
    reads: bool,
    literals: Vec<(String, usize)>,
}

/// Reads `tokens`; `callee` is the name just before the group they are in (`load` for the arguments of `load(..)`).
fn walk(tokens: TokenStream, body: &mut Body, callee: &str) {
    let mut last = String::new();
    for t in tokens {
        match t {
            TokenTree::Group(g) => walk(g.stream(), body, &last),
            TokenTree::Ident(i) => {
                let name = i.to_string();
                if READERS.contains(&name.as_str()) || (name == "generate" && last == "lists") {
                    body.reads = true;
                }
                last = name;
            }
            TokenTree::Literal(l) => {
                if let syn::Lit::Str(s) = syn::Lit::new(l.clone()) {
                    if s.value() == "conformance" && callee == "load" {
                        body.reads = true;
                    }
                    body.literals.push((s.value(), l.span().start().line));
                }
            }
            TokenTree::Punct(_) => {}
        }
    }
}

/// The bodies of the test functions in `tokens`, at any depth (a `mod tests` inside a source file too): the brace group after a
/// `#[test]` attribute and its `fn`.
fn test_bodies(tokens: TokenStream, out: &mut Vec<TokenStream>) {
    let (mut attr, mut in_fn) = (false, false);
    let mut prev_hash = false;
    for t in tokens {
        match &t {
            TokenTree::Punct(p) => prev_hash = p.as_char() == '#',
            TokenTree::Group(g) if prev_hash && g.delimiter() == Delimiter::Bracket => {
                attr |= g.stream().to_string() == "test";
                prev_hash = false;
            }
            TokenTree::Ident(i) => {
                prev_hash = false;
                if attr && i == "fn" {
                    in_fn = true;
                }
            }
            TokenTree::Group(g) if g.delimiter() == Delimiter::Brace => {
                prev_hash = false;
                if in_fn {
                    out.push(g.stream());
                    (attr, in_fn) = (false, false);
                } else {
                    test_bodies(g.stream(), out);
                }
            }
            TokenTree::Group(_) | TokenTree::Literal(_) => prev_hash = false,
        }
    }
}

/// `(line, id)` of every typed example of a real check in `text`; `known` holds the real ids.
fn typed_examples(text: &str, known: &BTreeSet<String>) -> Vec<(usize, String)> {
    let Ok(tokens) = text.parse::<TokenStream>() else {
        return Vec::new();
    };
    let mut bodies = Vec::new();
    test_bodies(tokens, &mut bodies);
    let id = Regex::new(r"\bC[0-9]+\b").unwrap();
    let mut out = Vec::new();
    for b in bodies {
        let mut body = Body::default();
        walk(b, &mut body, "");
        if !body.reads {
            continue;
        }
        for (value, line) in body.literals {
            for m in id.find_iter(&value) {
                if known.contains(m.as_str()) {
                    out.push((line, m.as_str().to_string()));
                }
            }
        }
    }
    out
}

/// The `.rs` files under `dir`, sorted.
fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(read) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = read.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|e| e == "rs") {
            out.push(p);
        }
    }
}

fn known_ids(repo: &Path) -> BTreeSet<String> {
    let mut known: BTreeSet<String> = check::registry().iter().map(|c| c.id().to_string()).collect();
    known.extend(lists::js_module_ids(repo).unwrap());
    known
}

/// Positive control (ER-33): the two forms the class took are flagged; the run-time pick and an invented id are not.
#[test]
fn typed_check_ids_in_a_test_of_the_lists_are_found_and_picks_are_not() {
    let known: BTreeSet<String> = ["C06", "C23", "C36"].iter().map(|s| s.to_string()).collect();
    let flagged = r#"
#[test]
fn a() {
    let args = contract::conformance_args_at(&root).unwrap();
    assert!(args.iter().any(|a| a.starts_with("C23,")));
}
mod tests {
    #[test]
    fn b() {
        let js = lists::js_module_ids(&root).unwrap();
        assert!(!rust.contains(&"C06"), "C06 has a JavaScript module");
    }
}
"#;
    let found = typed_examples(flagged, &known);
    assert_eq!(
        found.iter().map(|(_, id)| id.as_str()).collect::<Vec<_>>(),
        ["C23", "C06", "C06"],
        "{found:?}"
    );
    assert_eq!(found[0].0, 5);
    let fine = r#"
#[test]
fn picked() {
    let args = contract::conformance_args_at(&root).unwrap();
    let only = list("only");
    assert_eq!(value(&args, "--only"), only.join(","));
    assert_eq!(rust.last(), Some(&"C999"));
}
#[test]
fn a_test_of_one_check_names_it() {
    let out = run("C36", &tree);
    assert!(out.findings.is_empty());
}
fn not_a_test() {
    let args = conformance_args_at(&root).unwrap();
    assert!(args.contains(&"C23".to_string()));
}
"#;
    assert!(typed_examples(fine, &known).is_empty(), "{:?}", typed_examples(fine, &known));
}

/// The real tree holds no typed example (a member audit).
#[test]
fn no_test_of_the_conformance_lists_types_a_check_id() {
    let own = Path::new(env!("CARGO_MANIFEST_DIR"));
    let repo = own.join("../..");
    let known = known_ids(&repo);
    assert!(known.len() > 20, "the real ids were not read: {known:?}");
    let mut files = Vec::new();
    rust_files(&own.join("tests/it"), &mut files);
    rust_files(&own.join("src"), &mut files);
    assert!(files.len() > 50, "the sources were not found under {}", own.display());
    let mut found = Vec::new();
    for f in files {
        // This guard's own samples are the text it must flag.
        if f.ends_with("check_id_examples.rs") {
            continue;
        }
        let text = std::fs::read_to_string(&f).unwrap();
        for (line, id) in typed_examples(&text, &known) {
            found.push(format!(
                "{}:{line}: {id}",
                paddock_testkit::path::text(f.strip_prefix(own).unwrap())
            ));
        }
    }
    assert!(
        found.is_empty(),
        "a test of the conformance lists types a check id; pick one from `conformance.only` or `conformance.rust` at run time (user decision 396):\n{}",
        found.join("\n")
    );
}
