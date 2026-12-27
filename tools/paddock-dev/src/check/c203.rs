//! C203: a test lets a program appear whole, with `paddock_testkit::exe::write_program` (roadmap 1821; ER-12). ER-21 class: **a program that
//! is written where it is started, and gets its right to run afterwards, is there for a moment half made**. Whoever looks for programs in
//! that moment finds an empty one or one that may not run, and on Linux a start beside another process that still holds the file open for
//! writing fails with "Text file busy".
//!
//! Read: every `.rs` file below `crates/` and `tools/`, parsed with `syn`. Only test code: a file below a `tests` folder or named `tests.rs` or
//! `*_tests.rs`, and an item marked `#[test]` or `#[cfg(test)]`. A finding is a function that does both to one path, written the same way:
//!
//! 1. it writes the file there (`fs::write`, `fs::copy`, `File::create`, `File::create_new`), and
//! 2. it gives it the right to run (`fs::set_permissions` with a number that holds an execute bit, or a name such a number was bound to), also
//!    in a loop over a list of paths.
//!
//! A folder gets such a right too, and nobody writes a folder as a file, so it is no finding.
//!
//! **Not seen, by design:** a write in one function and the right in another; a mode that is an argument of the function, stands in a `const`
//! or is set with `permissions.set_mode(..)`; a bare `write(..)` or `copy(..)` after a `use` of it; a write through an
//! open file (`OpenOptions`, `file.set_permissions`); what stands in the arguments of a macro; a module in a file of its own that only a
//! `#[cfg(test)] mod x;` elsewhere makes test code. `apps/` is not read: the apps move to GPUI (roadmap 1706).
//!
//! One in, one out (PRINCIPLES): no check goes. On the tree before, it finds 42 places, each of which could go red by itself.
//! **Errors, blocking from day one** (ER-41), with no list of exceptions. Rust host only.

use super::finding::Finding;
use super::outcome::Outcome;
use super::record::Precondition;
use super::util::test_code::tests_hold;
use super::{Check, CheckOutput, CheckScope, Control, Ctx};
use paddock_repo_graph::model::os::is_test_file;
use proc_macro2::{TokenStream, TokenTree};
use quote::ToTokens;
use std::collections::{BTreeMap, BTreeSet};
use syn::visit::Visit;

/// The rule field: no numbered rule of docs/rules.md.
const RULE: u32 = 0;

const FIX: &str = "Write it with `paddock_testkit::exe::write_program(path, bytes)`: it makes the program beside its place and renames it. A stand-in that answers calls is `paddock_testkit::stand_in::StandIn`.";

/// What one function does, by the path as it is written there.
#[derive(Default)]
struct Frame {
    in_test: bool,
    written: BTreeSet<String>,
    /// The path and the line of each call that gives the right to run.
    may_run: Vec<(String, usize)>,
    /// The names that a mode with an execute bit was bound to.
    modes: BTreeSet<String>,
    /// The paths that the name of a loop stands for.
    each: BTreeMap<String, Vec<String>>,
}

#[derive(Default)]
struct Walk {
    test_depth: usize,
    frames: Vec<Frame>,
    lines: Vec<usize>,
}

/// A path expression as text, without the borrow around it.
fn path_text(e: &syn::Expr) -> String {
    match e {
        syn::Expr::Reference(r) => path_text(&r.expr),
        syn::Expr::Paren(p) => path_text(&p.expr),
        other => other.to_token_stream().to_string(),
    }
}

/// Whether `ts` holds a number with an execute bit, written as a mode (`0o755`), or one of `names`.
fn lets_run(ts: TokenStream, names: &BTreeSet<String>) -> bool {
    ts.into_iter().any(|t| match t {
        TokenTree::Group(g) => lets_run(g.stream(), names),
        TokenTree::Ident(i) => names.contains(&i.to_string()),
        TokenTree::Literal(l) => {
            let text = l.to_string();
            text.starts_with("0o")
                && syn::parse_str::<syn::LitInt>(&text).is_ok_and(|n| n.base10_parse::<u32>().is_ok_and(|n| n & 0o111 != 0))
        }
        TokenTree::Punct(_) => false,
    })
}

impl Walk {
    fn below(&mut self, attrs: &[syn::Attribute], run: impl FnOnce(&mut Self)) {
        let marked = usize::from(tests_hold(attrs));
        self.test_depth += marked;
        run(self);
        self.test_depth -= marked;
    }

    fn function(&mut self, attrs: &[syn::Attribute], run: impl FnOnce(&mut Self)) {
        self.below(attrs, |w| {
            w.frames.push(Frame {
                in_test: w.test_depth > 0,
                ..Frame::default()
            });
            run(w);
            let done = w.frames.pop().filter(|f| f.in_test).unwrap_or_default();
            for (path, line) in &done.may_run {
                let itself = std::slice::from_ref(path);
                let stands_for = done.each.get(path).map_or(itself, Vec::as_slice);
                if stands_for.iter().any(|p| done.written.contains(p)) {
                    w.lines.push(*line);
                }
            }
        });
    }
}

impl<'ast> Visit<'ast> for Walk {
    fn visit_item_mod(&mut self, m: &'ast syn::ItemMod) {
        self.below(&m.attrs, |w| syn::visit::visit_item_mod(w, m));
    }

    fn visit_item_impl(&mut self, i: &'ast syn::ItemImpl) {
        self.below(&i.attrs, |w| syn::visit::visit_item_impl(w, i));
    }

    fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
        self.function(&f.attrs, |w| syn::visit::visit_item_fn(w, f));
    }

    fn visit_impl_item_fn(&mut self, f: &'ast syn::ImplItemFn) {
        self.function(&f.attrs, |w| syn::visit::visit_impl_item_fn(w, f));
    }

    fn visit_trait_item_fn(&mut self, f: &'ast syn::TraitItemFn) {
        self.function(&f.attrs, |w| syn::visit::visit_trait_item_fn(w, f));
    }

    fn visit_local(&mut self, l: &'ast syn::Local) {
        if let (syn::Pat::Ident(name), Some(init), Some(f)) = (&l.pat, &l.init, self.frames.last_mut())
            && lets_run(init.expr.to_token_stream(), &f.modes)
        {
            f.modes.insert(name.ident.to_string());
        }
        syn::visit::visit_local(self, l);
    }

    fn visit_expr_for_loop(&mut self, l: &'ast syn::ExprForLoop) {
        let list = match &*l.expr {
            syn::Expr::Reference(r) => &*r.expr,
            other => other,
        };
        if let (syn::Pat::Ident(name), syn::Expr::Array(paths), Some(f)) = (&*l.pat, list, self.frames.last_mut()) {
            let paths = paths.elems.iter().map(path_text);
            f.each.entry(name.ident.to_string()).or_default().extend(paths);
        }
        syn::visit::visit_expr_for_loop(self, l);
    }

    fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
        if let syn::Expr::Path(p) = &*c.func
            && let Some(f) = self.frames.last_mut()
        {
            let names: Vec<String> = p.path.segments.iter().rev().take(2).map(|s| s.ident.to_string()).collect();
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            let place = match names[..] {
                ["write", "fs"] | ["create" | "create_new", "File"] => c.args.first(),
                ["copy", "fs"] => c.args.get(1),
                _ => None,
            };
            f.written.extend(place.map(path_text));
            if names.first() == Some(&"set_permissions")
                && let (Some(path), Some(mode)) = (c.args.first(), c.args.get(1))
                && lets_run(mode.to_token_stream(), &f.modes)
            {
                let line = p.path.segments.last().map_or(1, |s| s.ident.span().start().line);
                f.may_run.push((path_text(path), line));
            }
        }
        syn::visit::visit_expr_call(self, c);
    }
}

/// The lines of `text` where a program that was written in place gets its right to run. `test_file`: the whole file is test code.
///
/// # Errors
/// The text is no Rust.
pub fn scan(text: &str, test_file: bool) -> Result<Vec<usize>, syn::Error> {
    let file = syn::parse_file(text)?;
    let mut w = Walk {
        test_depth: usize::from(test_file || tests_hold(&file.attrs)),
        ..Walk::default()
    };
    w.visit_file(&file);
    w.lines.sort_unstable();
    Ok(w.lines)
}

/// The check.
pub struct C203;

impl Check for C203 {
    fn id(&self) -> &'static str {
        "C203"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "a test writes a program with `paddock_testkit::exe::write_program`, never in place with the right to run afterwards"
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Root
    }

    fn origin(&self) -> super::Origin {
        super::Origin::BornInRust
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                (
                    "crates/a/tests/it/main.rs",
                    "fn a() {\n    std::fs::write(&p, text).unwrap();\n    std::fs::set_permissions(&p, PermissionsExt::from_mode(0o755)).unwrap();\n}\n",
                ),
                // A folder, a file that may not run, and product code.
                (
                    "tools/b/src/lib.rs",
                    "fn c() {\n    fs::write(&p, text);\n    fs::set_permissions(&p, from_mode(0o755));\n}\n#[cfg(test)]\nmod tests {\n    fn d() {\n        fs::write(dir.join(\"x\"), text);\n        fs::set_permissions(&dir, from_mode(0o700));\n        fs::set_permissions(dir.join(\"x\"), from_mode(0o644));\n    }\n}\n",
                ),
            ],
            expect: vec![("crates/a/tests/it/main.rs", 3)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut findings = Vec::new();
        let mut probes = 0;
        let ours = |f: &&String| (f.starts_with("crates/") || f.starts_with("tools/")) && f.ends_with(".rs");
        for f in ctx.files().iter().filter(ours) {
            let not_read = |line: usize, why: &str| {
                let message = format!("the file was not looked at: {why}");
                Finding::error("C203", RULE, f, line, message, "Repair the file.").with_outcome(Outcome::NotMeasured)
            };
            let Some(text) = ctx.read(f) else {
                findings.push(not_read(1, "it can't be read"));
                continue;
            };
            probes += 1;
            if !text.contains("set_permissions") {
                continue;
            }
            match scan(&text, is_test_file(f)) {
                Ok(lines) => findings.extend(lines.into_iter().map(|line| {
                    let message = "this test writes a program in its place and lets it run only afterwards: whoever looks in between finds it half made";
                    Finding::error("C203", RULE, f, line, message, FIX)
                })),
                Err(why) => findings.push(not_read(why.span().start().line, &why.to_string())),
            }
        }
        CheckOutput {
            findings,
            probes,
            completed: true,
            precondition: Precondition {
                met: probes > 0 || ctx.is_in_memory(),
                detail: format!("{probes} Rust files of crates/ and tools/ read"),
            },
        }
    }
}
