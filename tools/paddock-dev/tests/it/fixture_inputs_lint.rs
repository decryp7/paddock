//! A git fixture template is keyed by its recipe and its inputs (`paddock_testkit::git_fixture::template_with`), so what a builder reads
//! from another crate must be an input: a production constant it names itself changes the repository and not the key, and the tests
//! then run on the old template. That class made a ready-check red in four trains (`append_merge`), and came back in `check_ids` and
//! `check_c173` (2026-12-20; this audit then found a third, `rules_number`). This audit reads every template builder of paddock-dev, with the functions, constants and statics of the
//! same file it uses, and fails on a name of a `paddock_*` crate (in `src`, also of `crate`) that is not in [`PATHS_ONLY`].
//!
//! The fix is always the same: give the value to `template_with` as an input and read it from the builder's third argument.
//!
//! A builder it cannot read is a finding too, never a pass: one held in a variable or handed in as a parameter, one of another file, a
//! function of another file that a builder calls, and a recipe that is not the text of the builder's own file. Put the builder in the
//! call, or in a function of the file.
//!
//! Read as tokens, names only. Not seen: what a macro of another file names, a name a `*` import brings in, `template` imported under another
//! name, a method, and a file the
//! builder reads by itself at run time. A local variable with the name of a function or import of the file counts as that name: rename it.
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
    /// The types and modules the file itself defines.
    types: BTreeSet<String>,
    /// Every variable and parameter: a builder given by such a name is not the file's function of that name.
    locals: BTreeSet<String>,
    builders: Vec<Builder>,
}

/// One template call: its line, the recipe argument and the last argument, the builder.
struct Builder {
    line: usize,
    recipe: Vec<TokenTree>,
    body: Vec<TokenTree>,
}

/// What a name in a builder is.
enum Use {
    /// A production item: it has to be an input.
    Production,
    /// A function, constant or static of this file, to read too.
    Here(String),
    /// Code of another file of the test crate or the tool: it is not in the recipe and not read here.
    Elsewhere,
    /// Nothing that can change the repository behind the key's back.
    Harmless,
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
                (Some("let"), Some(name)) => {
                    let name = if name == "mut" { ident(t.get(i + 2)) } else { Some(name) };
                    self.locals.extend(name);
                }
                (Some("struct" | "enum" | "trait" | "type" | "mod"), Some(name)) => {
                    self.types.insert(name);
                }
                (Some("fn"), Some(name)) => {
                    let args = t[i..].iter().find_map(|x| match x {
                        TokenTree::Group(g) if g.delimiter() == Delimiter::Parenthesis => Some(g.stream().into_iter().collect::<Vec<_>>()),
                        _ => None,
                    });
                    let args = args.unwrap_or_default();
                    self.locals.extend(
                        (0..args.len())
                            .filter(|a| punct(args.get(a + 1), ':'))
                            .filter_map(|a| ident(args.get(a))),
                    );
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
                        let split = |a: &[TokenTree]| -> Vec<Vec<TokenTree>> {
                            a.split(|x| punct(Some(x), ','))
                                .filter(|a| !a.is_empty())
                                .map(<[_]>::to_vec)
                                .collect()
                        };
                        // A closure: everything from its first `|`.
                        let mut parts = match args.iter().position(|x| punct(Some(x), '|')) {
                            Some(bar) => {
                                let mut before = split(&args[..bar]);
                                // `move` before the `|`.
                                before.truncate(if before.last().is_some_and(|l| ident(l.first()).as_deref() == Some("move")) {
                                    before.len() - 1
                                } else {
                                    before.len()
                                });
                                before.push(args[bar..].to_vec());
                                before
                            }
                            None => split(&args),
                        };
                        if parts.len() >= 3 {
                            self.builders.push(Builder {
                                line: t[i].span().start().line,
                                body: parts.pop().unwrap(),
                                recipe: parts.swap_remove(1),
                            });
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

    /// What `name`, as it is written in this file, stands for.
    fn kind(&self, name: &str, in_src: bool) -> Use {
        let (first, last) = (name.split("::").next().unwrap(), name.rsplit("::").next().unwrap());
        let full = self
            .imports
            .get(first)
            .map_or(name.to_string(), |f| format!("{f}{}", &name[first.len()..]));
        let here = || {
            if self.bodies.contains_key(last) {
                Use::Here(last.to_string())
            } else {
                Use::Harmless
            }
        };
        if PATHS_ONLY.iter().any(|p| full == *p || full.starts_with(&format!("{p}::"))) {
            return Use::Harmless;
        }
        match full.split("::").next().unwrap() {
            root if root.starts_with("paddock_") && full.contains("::") => Use::Production,
            "crate" if in_src => Use::Production,
            // `super` of a test module in a source file is that file.
            "super" if self.bodies.contains_key(last) => here(),
            "crate" | "super" => Use::Elsewhere,
            "Self" | "self" => here(),
            root if !full.contains("::") || self.types.contains(root) => here(),
            _ => Use::Harmless,
        }
    }

    /// What is wrong with each builder of the file `file`, as (line of the call, what).
    fn found(&self, file: &str, in_src: bool) -> Vec<(usize, String)> {
        let mut out = Vec::new();
        let own = |t: &[TokenTree]| included(t).iter().any(|f| f == file);
        for b in &self.builders {
            let foreign: Vec<String> = included(&b.recipe).into_iter().filter(|f| f != file).collect();
            if !foreign.is_empty() && !own(&b.recipe) {
                out.push((
                    b.line,
                    format!(
                        "the recipe is {}, not this file, so a changed builder keeps the old template",
                        foreign.join(", ")
                    ),
                ));
            } else if foreign.is_empty() && !own(&b.recipe) && !self.bodies.values().any(|body| own(body)) {
                out.push((
                    b.line,
                    "the recipe is not `include_str!` of this file, so a changed builder keeps the old template".into(),
                ));
            }
            let mut todo = vec![b.body.clone()];
            if !punct(b.body.first(), '|') {
                let name = path_at(&b.body, 0)
                    .filter(|(_, next)| *next == b.body.len())
                    .map(|(path, _)| path.join("::"));
                let read = name.as_ref().filter(|n| !self.locals.contains(*n)).map(|n| self.kind(n, in_src));
                if !matches!(read, Some(Use::Here(_))) {
                    let what = name.unwrap_or_else(|| "an expression".into());
                    out.push((
                        b.line,
                        format!("the builder is `{what}`, which is no function of this file, so it cannot be read"),
                    ));
                    todo.clear();
                }
            }
            let (mut seen, mut bad) = (BTreeSet::new(), BTreeSet::new());
            while let Some(body) = todo.pop() {
                let mut names = BTreeSet::new();
                Self::used(&body, &mut names);
                for name in names {
                    match self.kind(&name, in_src) {
                        Use::Production => {
                            let first = name.split("::").next().unwrap();
                            bad.insert(
                                self.imports
                                    .get(first)
                                    .map_or(name.clone(), |f| format!("{f}{}", &name[first.len()..])),
                            );
                        }
                        Use::Here(item) => {
                            if seen.insert(item.clone()) {
                                todo.push(self.bodies[&item].clone());
                            }
                        }
                        Use::Elsewhere => {
                            bad.insert(format!("{name} (of another file, so it is neither in the recipe nor read here)"));
                        }
                        Use::Harmless => {}
                    }
                }
            }
            out.extend(bad.into_iter().map(|what| (b.line, what)));
        }
        out
    }
}

/// The files `include_str!` names in `t`.
fn included(t: &[TokenTree]) -> Vec<String> {
    let mut out = Vec::new();
    for (i, x) in t.iter().enumerate() {
        if let TokenTree::Group(g) = x {
            let inner: Vec<TokenTree> = g.stream().into_iter().collect();
            if i >= 2 && ident(t.get(i - 2)).as_deref() == Some("include_str") {
                out.push(g.stream().to_string().trim_matches('"').to_string());
            }
            out.extend(included(&inner));
        }
    }
    out
}

/// The number of template builders in `text`, the file `file`, and what is wrong with them.
fn scan(file: &str, text: &str, in_src: bool) -> (usize, Vec<(usize, String)>) {
    let mut names = Names::default();
    names.read(text.parse().unwrap());
    (names.builders.len(), names.found(file, in_src))
}

fn rust_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if paddock_testkit::path::is_dir(&p) {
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
            let (n, found) = scan(f.file_name().unwrap().to_str().unwrap(), &text, top == "src");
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
        "a template builder names an item its key does not hold, so a change to it leaves the old template in use, or it cannot be read. \
         Give a value to `git_fixture::template_with` as an input and read it from the builder's third argument; write the builder in the \
         call or as a function of the file:\n{}",
        bad.join("\n")
    );
}

/// The control (ER-33): each way a builder reaches a production item goes red, and the same value given as an input does not.
#[test]
fn a_production_name_in_a_builder_is_found_however_it_is_reached() {
    let head = "use paddock_dev::check_ids::{RESERVED_DIR, slug as short};\nuse paddock_dev::check::{self, c173};\nuse paddock_testkit::git_fixture::{template, template_with};\n";
    let found = |body: &str| -> Vec<String> {
        let (builders, found) = scan("t.rs", &format!("{head}{body}"), false);
        assert_eq!(builders, 1, "{body}");
        found.into_iter().map(|(_, name)| name).collect()
    };
    let dir = "paddock_dev::check_ids::RESERVED_DIR";
    // The old `check_c173` (named in the closure) and the old `check_ids` (in a function the closure calls, the slug inside a macro).
    assert_eq!(
        found(r#"fn t() { template("n", include_str!("t.rs"), |b, _| { write(b.join(RESERVED_DIR)); }); }"#),
        [dir]
    );
    assert_eq!(
        found(
            r#"fn put(d: &Path) { d.join(RESERVED_DIR); w(format!("{}", short(x))); }
               fn t() { template("n", include_str!("t.rs"), |b, _| { put(b); }); }"#
        ),
        [dir, "paddock_dev::check_ids::slug"]
    );
    // Through a constant of the file, a string's `{NAME}`, a full path, a module, and a builder given by its name.
    assert_eq!(
        found(r#"const D: &str = RESERVED_DIR; fn t() { template("n", include_str!("t.rs"), |b, _| b.join(D)); }"#),
        [dir]
    );
    assert_eq!(
        found(r#"fn t() { template("n", include_str!("t.rs"), |b, _| w(format!("{RESERVED_DIR}/x"))); }"#),
        [dir]
    );
    assert_eq!(
        found(r#"fn t() { template("n", include_str!("t.rs"), |b, _| b.join(paddock_proc::X)); }"#),
        ["paddock_proc::X"]
    );
    assert_eq!(
        found(r#"fn t() { template("n", include_str!("t.rs"), |b, _| b.join(c173::ALLOW)); }"#),
        ["paddock_dev::check::c173::ALLOW"]
    );
    assert_eq!(
        found(
            r#"fn build(b: &Path, r: &Path) { b.join(RESERVED_DIR); } fn t() { git_fixture::template("n", include_str!("t.rs"), build); }"#
        ),
        [dir]
    );
    // Given as an input, used outside the builder, a field of that name, or an item that puts nothing in: no finding.
    assert!(
        found(r#"fn t() { template_with("n", include_str!("t.rs"), &[RESERVED_DIR], |b, _, i| b.join(i[0])); d.join(RESERVED_DIR); }"#)
            .is_empty()
    );
    assert!(
        found(
            r#"fn git() { paddock_dev::git_env::git(); }
               fn t() { template("n", include_str!("t.rs"), |b, _| { git(); b.RESERVED_DIR; }); }"#
        )
        .is_empty()
    );
}

/// In the tool's own source a builder's production items are `crate::` paths.
#[test]
fn a_crate_path_in_a_builder_of_the_tools_source_is_found() {
    let t = "use crate::active_apps::FILE;\nfn t() { git_fixture::template(\"n\", include_str!(\"t.rs\"), |b, _| b.join(FILE)); }";
    assert_eq!(scan("t.rs", t, true).1, [(2, "crate::active_apps::FILE".to_string())]);
}

/// A builder the audit cannot read is a finding, not a pass (ER-33), and one it can read by its name is read.
#[test]
fn a_builder_that_cannot_be_followed_is_a_finding() {
    let found = |text: &str| -> Vec<String> {
        let (builders, found) = scan("t.rs", text, false);
        assert_eq!(builders, 1, "{text}");
        found.into_iter().map(|(_, what)| what).collect()
    };
    for (text, what) in [
        // Held in a variable; also when a function of the file has the variable's name.
        (
            r#"fn t() { let make = |b, _| b.join(X); template("n", include_str!("t.rs"), make); }"#,
            "`make`",
        ),
        (
            r#"fn make() {} fn t() { let make = other; template("n", include_str!("t.rs"), make); }"#,
            "`make`",
        ),
        // Handed through a helper.
        (
            r#"fn make() {} fn helper(make: fn(&Path, &Path)) { template("n", include_str!("t.rs"), make); } fn t() { helper(|b, _| b.join(X)); }"#,
            "`make`",
        ),
        // An associated function of a type of another file, and the same called from the builder.
        (
            r#"use crate::kit::K; fn t() { template("n", include_str!("t.rs"), K::make); }"#,
            "`K::make`",
        ),
        (
            r#"use crate::kit::K; fn t() { template("n", include_str!("t.rs"), |b, _| K::make(b)); }"#,
            "K::make (of another file",
        ),
        (
            r#"fn t() { template("n", include_str!("t.rs"), |b, _| super::other::make(b)); }"#,
            "super::other::make (of another file",
        ),
        (r#"fn t() { template("n", include_str!("t.rs"), pick(1)); }"#, "`an expression`"),
        // The recipe is another file's text, or no file's.
        (
            r#"fn t() { template("n", include_str!("other.rs"), |b, _| b.join(1)); }"#,
            "other.rs, not this file",
        ),
        (
            r#"fn t() { template("n", "r", |b, _| b.join(1)); }"#,
            "not `include_str!` of this file",
        ),
    ] {
        let got = found(text);
        assert!(got.len() == 1 && got[0].contains(what), "{text}\n{got:?}");
    }
    // Read: a function of the file, an associated function of a type of the file, and a recipe put together from this file and others.
    let bad = ["paddock_dev::check_ids::X"];
    let k = r#"struct K; impl K { fn make(b: &Path, _: &Path) { b.join(paddock_dev::check_ids::X); } }"#;
    assert_eq!(
        found(&format!(r#"{k} fn t() {{ template("n", include_str!("t.rs"), K::make); }}"#)),
        bad
    );
    assert_eq!(
        found(&format!(
            r#"{k} fn t() {{ template("n", include_str!("t.rs"), |b, _| K::make(b, b)); }}"#
        )),
        bad
    );
    assert!(found(r#"fn t() { let recipe = String::from(include_str!("t.rs")); template("n", &recipe, |b, _| b.join(1)); }"#).is_empty());
}
