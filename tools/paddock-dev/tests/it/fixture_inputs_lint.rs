//! A git fixture template is keyed by its recipe and its inputs (`paddock_testkit::git_fixture::template_with`), so what a builder reads
//! from another crate must be an input: a production constant it names itself changes the repository and not the key, and the tests
//! then run on the old template. That class made a ready-check red in four trains (`append_merge`), and came back in `check_ids` and
//! `check_c173` (2026-12-20; this audit then found a third, `rules_number`). This audit reads every template builder of paddock-dev, with the functions, constants and statics of the
//! same file it uses, and fails on a name of a `paddock_*` crate (in `src`, also of `crate`) that is not in [`PATHS_ONLY`].
//!
//! The fix is always the same: give the value to `template_with` as an input and read it from the builder's third argument.
//!
//! Read as tokens, names only. Not seen: a function of another test file that a builder calls, a production item a macro of another file
//! names, a name of the tool's `src` reached by `super::` or a `*` import, a method, and a file the builder reads by itself at run time. A local variable with the name of a function or import of the
//! file counts as that name: rename it.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use proc_macro2::{Delimiter, TokenStream, TokenTree};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Items that put nothing of their own into a repository: how git is started, how a path is written, and the kit itself.
const PATHS_ONLY: [&str; 5] = [
    "paddock_testkit",
    "paddock_dev::git_env",
    "crate::git_env",
    "paddock_proc::command",
    "paddock_env::winpath::real",
];

/// One file's names: what its imports mean, and the body of each function, constant and static.
#[derive(Default)]
struct Names {
    imports: BTreeMap<String, String>,
    bodies: BTreeMap<String, Vec<TokenTree>>,
    /// The last argument (the builder) of every template call.
    builders: Vec<(usize, Vec<TokenTree>)>,
}

fn ident(t: Option<&TokenTree>) -> Option<String> {
    match t {
        Some(TokenTree::Ident(i)) => Some(i.to_string()),
        _ => None,
    }
}

fn punct(t: Option<&TokenTree>, c: char) -> bool {
    matches!(t, Some(TokenTree::Punct(p)) if p.as_char() == c)
}

/// The `a::b::c` that starts at `i`, and the index after it.
fn path_at(t: &[TokenTree], mut i: usize) -> Option<(Vec<String>, usize)> {
    let mut path = vec![ident(t.get(i))?];
    i += 1;
    while punct(t.get(i), ':') && punct(t.get(i + 1), ':') {
        let Some(next) = ident(t.get(i + 2)) else { break };
        path.push(next);
        i += 3;
    }
    Some((path, i))
}

/// The names a `use` tree brings in, each with its full path.
fn read_use(t: &[TokenTree], prefix: &str, out: &mut BTreeMap<String, String>) {
    for part in t.split(|x| punct(Some(x), ',')) {
        let Some((path, next)) = path_at(part, 0) else { continue };
        let full = format!("{prefix}{}", path.join("::"));
        if let Some(TokenTree::Group(g)) = part.get(next + 2).filter(|_| punct(part.get(next), ':')) {
            let inner: Vec<TokenTree> = g.stream().into_iter().collect();
            read_use(&inner, &format!("{full}::"), out);
        } else if path.last().is_some_and(|l| l == "self") {
            let module = full.trim_end_matches("::self").to_string();
            out.insert(module.rsplit("::").next().unwrap().to_string(), module);
        } else {
            let alias = (ident(part.get(next)).as_deref() == Some("as"))
                .then(|| ident(part.get(next + 1)))
                .flatten();
            out.insert(alias.unwrap_or_else(|| path.last().unwrap().clone()), full);
        }
    }
}

impl Names {
    fn read(&mut self, stream: TokenStream) {
        let t: Vec<TokenTree> = stream.into_iter().collect();
        for i in 0..t.len() {
            let semi = || t[i..].iter().position(|x| punct(Some(x), ';')).map_or(t.len(), |n| i + n);
            match (ident(t.get(i)).as_deref(), ident(t.get(i + 1))) {
                (Some("use"), _) => read_use(&t[i + 1..semi()], "", &mut self.imports),
                (Some("fn"), Some(name)) => {
                    let body = t[i..]
                        .iter()
                        .find(|x| matches!(x, TokenTree::Group(g) if g.delimiter() == Delimiter::Brace));
                    self.bodies.entry(name).or_default().extend(body.cloned());
                }
                (Some("const" | "static"), Some(name)) if punct(t.get(i + 2), ':') => {
                    self.bodies.entry(name).or_default().extend_from_slice(&t[i + 3..semi()]);
                }
                (Some("template" | "template_with"), _) => {
                    if let Some(TokenTree::Group(g)) = t
                        .get(i + 1)
                        .filter(|_| ident(i.checked_sub(1).and_then(|p| t.get(p))).as_deref() != Some("fn"))
                    {
                        let args: Vec<TokenTree> = g.stream().into_iter().collect();
                        let bar = args.iter().position(|x| punct(Some(x), '|'));
                        let args: Vec<&[TokenTree]> = match bar {
                            // A closure: everything from its first `|`.
                            Some(b) => vec![&args[b..]],
                            None => args.split(|x| punct(Some(x), ',')).filter(|a| !a.is_empty()).collect(),
                        };
                        if let Some(last) = args.last() {
                            self.builders.push((t[i].span().start().line, last.to_vec()));
                        }
                    }
                }
                _ => {}
            }
            if let TokenTree::Group(g) = &t[i] {
                self.read(g.stream());
            }
        }
    }

    /// The names `t` uses: each path as it is written, and each `{NAME}` in a string.
    fn used(t: &[TokenTree], out: &mut BTreeSet<String>) {
        let mut i = 0;
        while i < t.len() {
            match &t[i] {
                TokenTree::Group(g) => Self::used(&g.stream().into_iter().collect::<Vec<_>>(), out),
                TokenTree::Literal(l) => {
                    for part in l.to_string().split('{').skip(1) {
                        let name: String = part.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
                        out.insert(name);
                    }
                }
                // A field or a method is no name of the file.
                TokenTree::Ident(_) if i > 0 && punct(t.get(i - 1), '.') && !(i > 1 && punct(t.get(i - 2), '.')) => {}
                TokenTree::Ident(_) => {
                    let (path, next) = path_at(t, i).unwrap();
                    out.insert(path.join("::"));
                    i = next;
                    continue;
                }
                TokenTree::Punct(_) => {}
            }
            i += 1;
        }
    }

    /// The production names each builder reaches, as (line of the call, full path).
    fn found(&self, in_src: bool) -> Vec<(usize, String)> {
        let mut out = Vec::new();
        for (line, builder) in &self.builders {
            let (mut todo, mut seen, mut bad) = (vec![builder.clone()], BTreeSet::new(), BTreeSet::new());
            while let Some(body) = todo.pop() {
                let mut names = BTreeSet::new();
                Self::used(&body, &mut names);
                for name in names {
                    let first = name.split("::").next().unwrap().to_string();
                    let full = self
                        .imports
                        .get(&first)
                        .map_or(name.clone(), |f| format!("{f}{}", &name[first.len()..]));
                    let production = full.starts_with("paddock_") && full.contains("::") || in_src && full.starts_with("crate::");
                    let paths_only = PATHS_ONLY.iter().any(|p| full == *p || full.starts_with(&format!("{p}::")));
                    if production && !paths_only {
                        bad.insert(full);
                    } else if let Some(b) = self.bodies.get(&name).filter(|_| seen.insert(name.clone())) {
                        todo.push(b.clone());
                    }
                }
            }
            out.extend(bad.into_iter().map(|b| (*line, b)));
        }
        out
    }
}

/// The builders of `text` and the production names they use without an input for them.
fn scan(text: &str, in_src: bool) -> (usize, Vec<(usize, String)>) {
    let mut names = Names::default();
    names.read(text.parse().unwrap());
    (names.builders.len(), names.found(in_src))
}

fn rust_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

#[test]
fn every_template_builder_gets_production_values_as_inputs() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let (mut builders, mut bad) = (0, Vec::new());
    for top in ["src", "tests/it"] {
        let mut files = Vec::new();
        rust_files(&root.join(top), &mut files);
        files.sort();
        for f in files {
            let text = std::fs::read_to_string(&f).unwrap();
            if !text.contains("git_fixture") {
                continue;
            }
            let (n, found) = scan(&text, top == "src");
            builders += n;
            bad.extend(
                found
                    .into_iter()
                    .map(|(line, name)| format!("{}:{line}: {name}", f.strip_prefix(root).unwrap().display())),
            );
        }
    }
    assert!(builders >= 25, "the audit sees the template calls ({builders})");
    assert!(
        bad.is_empty(),
        "a template builder names a production item, so a change to it leaves the old template in use. Give the value to \
         `git_fixture::template_with` as an input and read it from the builder's third argument:\n{}",
        bad.join("\n")
    );
}

/// The control (ER-33): each way a builder reaches a production item goes red, and the same value given as an input does not.
#[test]
fn a_production_name_in_a_builder_is_found_however_it_is_reached() {
    let head = "use paddock_dev::check_ids::{RESERVED_DIR, slug as short};\nuse paddock_dev::check::{self, c173};\nuse paddock_testkit::git_fixture::{template, template_with};\n";
    let found = |body: &str| -> Vec<String> {
        let (builders, found) = scan(&format!("{head}{body}"), false);
        assert_eq!(builders, 1, "{body}");
        found.into_iter().map(|(_, name)| name).collect()
    };
    let dir = "paddock_dev::check_ids::RESERVED_DIR";
    // The old `check_c173` (named in the closure) and the old `check_ids` (in a function the closure calls, the slug inside a macro).
    assert_eq!(
        found(r#"fn t() { template("n", "r", |b, _| { write(b.join(RESERVED_DIR)); }); }"#),
        [dir]
    );
    assert_eq!(
        found(
            r#"fn put(d: &Path) { d.join(RESERVED_DIR); w(format!("{}", short(x))); }
               fn t() { template("n", "r", |b, _| { put(b); }); }"#
        ),
        [dir, "paddock_dev::check_ids::slug"]
    );
    // Through a constant of the file, a string's `{NAME}`, a full path, a module, and a builder given by its name.
    assert_eq!(
        found(r#"const D: &str = RESERVED_DIR; fn t() { template("n", "r", |b, _| b.join(D)); }"#),
        [dir]
    );
    assert_eq!(
        found(r#"fn t() { template("n", "r", |b, _| w(format!("{RESERVED_DIR}/x"))); }"#),
        [dir]
    );
    assert_eq!(
        found(r#"fn t() { template("n", "r", |b, _| b.join(paddock_proc::X)); }"#),
        ["paddock_proc::X"]
    );
    assert_eq!(
        found(r#"fn t() { template("n", "r", |b, _| b.join(c173::ALLOW)); }"#),
        ["paddock_dev::check::c173::ALLOW"]
    );
    assert_eq!(
        found(r#"fn build(b: &Path, r: &Path) { b.join(RESERVED_DIR); } fn t() { git_fixture::template("n", "r", build); }"#),
        [dir]
    );
    // Given as an input, used outside the builder, a field of that name, or an item that puts nothing in: no finding.
    assert!(found(r#"fn t() { template_with("n", "r", &[RESERVED_DIR], |b, _, i| b.join(i[0])); d.join(RESERVED_DIR); }"#).is_empty());
    assert!(
        found(
            r#"fn git() { paddock_dev::git_env::git(); }
               fn t() { template("n", "r", |b, _| { git(); b.RESERVED_DIR; }); }"#
        )
        .is_empty()
    );
}

/// In the tool's own source a builder's production items are `crate::` paths.
#[test]
fn a_crate_path_in_a_builder_of_the_tools_source_is_found() {
    let t = "use crate::active_apps::FILE;\nfn t() { git_fixture::template(\"n\", \"r\", |b, _| b.join(FILE)); }";
    assert_eq!(scan(t, true).1, [(2, "crate::active_apps::FILE".to_string())]);
}
