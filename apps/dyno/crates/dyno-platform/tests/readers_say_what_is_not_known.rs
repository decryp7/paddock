#![allow(clippy::unwrap_used, clippy::expect_used)]

//! A function that reads the text of a tool or a file says when it can't: an empty list, `false` or 0 would be told as "there is none".
//!
//! `syn` finds the functions of dyno-core and dyno-platform that take such a text, by the name of the argument (`xml`, `csv`,
//! `output` ...; `text` and `out` only in dyno-platform) or because their own name begins with `parse`. What they give back decides:
//! - a `Result` is right;
//! - a bare list, map, `bool` or number needs a line in its doc comment that begins with "Empty is an answer:" and says why;
//! - an `Option` needs a doc comment that says what `None` means;
//! - a type of our own is only counted: whether it can say "not known" is for a person to read.
//!
//! What it doesn't see: a text under another name, a macro's functions, and a reader in another crate.

use std::path::{Path, PathBuf};

/// Arguments that hold what a tool or a file said, in both crates.
const TEXTS: [&str; 8] = ["xml", "json", "csv", "plist", "output", "stdout", "dump", "listing"];
/// In dyno-platform these do too; in dyno-core they are as often a text to show or to write.
const TEXTS_OF_THE_SYSTEM: [&str; 2] = ["text", "out"];
const BARE: [&str; 21] = [
    "Vec", "HashMap", "HashSet", "BTreeMap", "BTreeSet", "VecDeque", "bool", "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16",
    "i32", "i64", "isize", "f32", "f64", "String",
];

/// What the scan found.
#[derive(Default, Debug)]
struct Found {
    /// Each fault with the function's name.
    faults: Vec<String>,
    readers: usize,
    /// Readers with a type of our own.
    not_judged: usize,
}

fn is_test_only(attrs: &[syn::Attribute]) -> bool {
    attrs
        .iter()
        .any(|a| a.path().is_ident("test") || (a.path().is_ident("cfg") && a.parse_args::<syn::Path>().is_ok_and(|p| p.is_ident("test"))))
}

fn doc(attrs: &[syn::Attribute]) -> String {
    let line = |a: &syn::Attribute| match &a.meta {
        syn::Meta::NameValue(syn::MetaNameValue {
            path,
            value: syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(s), .. }),
            ..
        }) if path.is_ident("doc") => Some(s.value().trim().to_string()),
        _ => None,
    };
    attrs.iter().filter_map(line).collect::<Vec<_>>().join("\n")
}

/// `str`, `[u8]` or `String`, also borrowed.
fn is_text(ty: &syn::Type) -> bool {
    match ty {
        syn::Type::Reference(r) => is_text(&r.elem),
        syn::Type::Slice(s) => last(&s.elem).is_some_and(|name| name == "u8"),
        ty => last(ty).is_some_and(|name| name == "str" || name == "String"),
    }
}

fn last(ty: &syn::Type) -> Option<String> {
    match ty {
        syn::Type::Path(p) => p.path.segments.last().map(|s| s.ident.to_string()),
        syn::Type::Reference(r) => last(&r.elem),
        _ => None,
    }
}

impl Found {
    fn reads(&mut self, place: &str, attrs: &[syn::Attribute], sig: &syn::Signature) {
        let text = sig.inputs.iter().any(|arg| {
            let syn::FnArg::Typed(arg) = arg else { return false };
            let syn::Pat::Ident(name) = &*arg.pat else { return false };
            let system = place.starts_with("dyno-platform") && TEXTS_OF_THE_SYSTEM.iter().any(|t| name.ident == t);
            is_text(&arg.ty) && (system || TEXTS.iter().any(|t| name.ident == t) || sig.ident.to_string().starts_with("parse"))
        });
        let syn::ReturnType::Type(_, gives) = &sig.output else { return };
        if !text {
            return;
        }
        self.readers += 1;
        let parts: Vec<Option<String>> = match &**gives {
            syn::Type::Tuple(all) => all.elems.iter().map(last).collect(),
            one => vec![last(one)],
        };
        let has = |names: &[&str]| parts.iter().flatten().any(|p| names.contains(&p.as_str()));
        let doc = doc(attrs);
        let name = format!("{place}: {}", sig.ident);
        if has(&["Result", "Reading"]) {
        } else if has(&BARE) {
            if !doc
                .lines()
                .any(|l| l.strip_prefix("Empty is an answer:").is_some_and(|why| why.trim().len() > 10))
            {
                self.faults.push(format!(
                    "{name}: a text that it doesn't understand gives an empty answer. Give a Result, or say in the doc comment \"Empty is an answer: <why>\""
                ));
            }
        } else if has(&["Option"]) {
            if !doc.contains("None") {
                self.faults.push(format!("{name}: say in the doc comment what `None` means"));
            }
        } else {
            self.not_judged += 1;
        }
    }

    fn items(&mut self, place: &str, items: &[syn::Item]) {
        for item in items {
            match item {
                syn::Item::Fn(f) if !is_test_only(&f.attrs) => self.reads(place, &f.attrs, &f.sig),
                syn::Item::Impl(i) if !is_test_only(&i.attrs) => {
                    for item in &i.items {
                        if let syn::ImplItem::Fn(f) = item {
                            self.reads(place, &f.attrs, &f.sig);
                        }
                    }
                }
                syn::Item::Mod(m) if !is_test_only(&m.attrs) => {
                    if let Some((_, items)) = &m.content {
                        self.items(place, items);
                    }
                }
                _ => {}
            }
        }
    }
}

fn rust_files(folder: &Path, into: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            if name != "tests" {
                rust_files(&path, into);
            }
        } else if name.ends_with(".rs") && !name.ends_with("tests.rs") {
            into.push(path);
        }
    }
}

#[test]
fn every_reader_of_a_text_can_say_that_it_does_not_know() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    for name in ["dyno-core", "dyno-platform"] {
        rust_files(&crates.join(name).join("src"), &mut files);
    }
    let mut found = Found::default();
    for file in &files {
        let text = std::fs::read_to_string(file).unwrap();
        let place = file.strip_prefix(crates).unwrap().to_string_lossy().replace('\\', "/");
        found.items(&place, &syn::parse_file(&text).unwrap().items);
    }
    println!(
        "{} files, {} readers, {} of them with a type of our own, not judged",
        files.len(),
        found.readers,
        found.not_judged
    );
    assert!(
        files.len() > 100 && found.readers > 50,
        "it did not look: {} files, {} readers",
        files.len(),
        found.readers
    );
    assert!(
        found.faults.is_empty(),
        "{} readers:\n{}",
        found.faults.len(),
        found.faults.join("\n")
    );
}

#[test]
fn it_sees_a_reader_that_says_nothing() {
    let faults = |text: &str| {
        let mut found = Found::default();
        found.items("dyno-platform/x.rs", &syn::parse_file(text).unwrap().items);
        (found.readers, found.faults.len(), found.not_judged)
    };
    let table = [
        // As the reader of the programs that keep a computer awake was: what it couldn't read was "nobody asks for it".
        ("pub fn parse_rules(text: &str) -> Vec<Rule> { vec![] }", (1, 1, 0)),
        (
            "/// Empty is an answer: the tool prints nothing without rules.\nfn parse_rules(text: &str) -> Vec<Rule> { vec![] }",
            (1, 0, 0),
        ),
        (
            "/// Empty is an answer:\nfn parse_rules(text: &str) -> Vec<Rule> { vec![] }",
            (1, 1, 0),
        ),
        ("impl X { fn on(out: &[u8]) -> bool { true } }", (1, 1, 0)),
        ("mod a { fn both(xml: &str) -> (Vec<u8>, X) { todo!() } }", (1, 1, 0)),
        ("fn load(csv: &str) -> Option<f32> { None }", (1, 1, 0)),
        (
            "/// `None`: the card doesn't tell it.\nfn load(csv: &str) -> Option<f32> { None }",
            (1, 0, 0),
        ),
        ("fn parse_rules(text: &str) -> Result<Vec<Rule>, String> { Ok(vec![]) }", (1, 0, 0)),
        ("fn parse_rules(text: &str) -> Rules { todo!() }", (1, 0, 1)),
        ("#[cfg(test)] mod tests { fn parse_x(text: &str) -> bool { true } }", (0, 0, 0)),
        ("fn shown(name: &str) -> String { todo!() }", (0, 0, 0)),
    ];
    for (text, want) in table {
        assert_eq!(faults(text), want, "{text}");
    }
}
