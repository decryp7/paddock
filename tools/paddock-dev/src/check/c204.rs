//! C204: git's words for a question that can end in "no" stand only in `git_ask` (roadmap 1817). ER-21 class: **a question that failed is
//! read as a "no"**. Git says no with exit 1 and every fault with another exit, and 75 places read both the same way: a commit that could
//! not be read was "not merged", a setting that could not be read "not set".
//!
//! Git's merge of two commits (`merge-tree`, whose no is a conflict) has an owner of its own, `Git::merge_probe` in `git.rs` (roadmap 1319). Three
//! places started it themselves, and each time one of them missed what the others had: the attributes, the merge drivers, the folder for their files.
//!
//! Read: every `.rs` file of `tools/paddock-dev/src` but `git_ask.rs`, parsed with `syn`, without test code. A finding is the start of a
//! command, written as an array, a `vec!` or `.arg(..)`, in a macro's arguments too:
//!
//! - `merge-base`, `symbolic-ref` or `check-ignore`, and outside `git.rs` `merge-tree`;
//! - `rev-parse` with `--verify` or `--is-shallow-repository`, `config` with a `--get..`, and `cat-file` with `-e`.
//!
//! Options with a value before the command (`-C <dir>`, `-c <setting>`, `--attr-source <tree>`, `--git-dir <dir>`) are passed over, and `.arg(..).arg(..)` is read as one command.
//!
//! **Not seen, by design:** `.arg(..)` in a macro whose arguments are no list of expressions (`matches!` with a guard, `json!`; an array there is
//! seen); a command behind another option of git; a command put together from variables, or with its option in another array or behind an `.args(..)`; other
//! commands whose failure is dropped, such as `config --list`, `config <key>` or `rev-parse <name>` (C202 sees the forms that drop it, in the
//! modules of the tool that are held; elsewhere a review looks); other crates: `crates/paddock-run` asks one such question of its own, because it is below this tool.
//!
//! One in, one out (PRINCIPLES): `Git::succeeds` and the product's use of `git_text`, which read each failure as a no, went with it.
//! **Errors, blocking from day one** (ER-41), with no list of exceptions. Rust host only.

use super::finding::Finding;
use super::record::Precondition;
use super::util::test_code::only_tests;
use super::{Check, CheckOutput, CheckScope, Control, Ctx};
use paddock_repo_graph::model::os::is_test_file;
use proc_macro2::{Delimiter, TokenStream, TokenTree};
use syn::parse::Parser;
use syn::punctuated::Punctuated;
use syn::visit::Visit;

/// The rule field: no numbered rule of docs/rules.md.
const RULE: u32 = 0;

const SRC: &str = "tools/paddock-dev/src/";
/// The one owner of the questions.
const OWNER: &str = "tools/paddock-dev/src/git_ask.rs";

/// The one owner of git's merge of two commits.
const MERGE_OWNER: &str = "tools/paddock-dev/src/git.rs";
const MERGE: &str = "merge-tree";

const OWN_MERGE: &str =
    "this starts git's merge of two commits itself, without the attributes, the merge drivers and the folder for their files";
const OWN_WORDS: &str = "this asks git a question that can end in \"no\" with words of its own, so a git that failed can be read as a no";
const MERGE_FIX: &str =
    "Call `Git::merge_probe` (`undoes` or `undo_on` for an undo) and ask its `clean`. What is missing there is added there.";
const FIX: &str = "Ask with the reader that has this question (`Git::commit_id`, `is_ancestor`, `merge_base`, `setting`, `branch`, `ignores`), or hand the question of `crate::git_ask` to the runner of this place. A new question is a function there.";

fn literal(e: &syn::Expr) -> Option<(String, usize)> {
    match e {
        syn::Expr::Lit(l) => match &l.lit {
            syn::Lit::Str(s) => Some((s.value(), s.span().start().line)),
            _ => None,
        },
        syn::Expr::Reference(r) => literal(&r.expr),
        syn::Expr::Paren(p) => literal(&p.expr),
        // `"-C".to_string()`, `"-C".into()`
        syn::Expr::MethodCall(c) if c.args.is_empty() => literal(&c.receiver),
        _ => None,
    }
}

/// Whether the command `first` with the words `rest` is a question that can end in "no".
fn is_question(first: &str, rest: &[Option<(String, usize)>]) -> bool {
    let with = |such: &dyn Fn(&str) -> bool| rest.iter().flatten().any(|(word, _)| such(word));
    match first {
        "merge-base" | "symbolic-ref" | "check-ignore" | MERGE => true,
        "rev-parse" => with(&|w| matches!(w, "--verify" | "--is-shallow-repository")),
        "config" => with(&|w| w.starts_with("--get")),
        "cat-file" => with(&|w| w == "-e"),
        _ => false,
    }
}

#[derive(Default)]
struct Walk {
    /// Each start of a question: its line, and its command.
    found: Vec<(usize, String)>,
}

impl Walk {
    fn words<'a>(&mut self, words: impl Iterator<Item = &'a syn::Expr>) {
        let words: Vec<_> = words.map(literal).collect();
        let mut from = 0;
        while let Some(Some((option, _))) = words.get(from)
            && matches!(option.as_str(), "-C" | "-c" | "--attr-source" | "--git-dir")
        {
            from += 2;
        }
        if let Some(Some((first, line))) = words.get(from)
            && is_question(first, &words[from + 1..])
        {
            self.found.push((*line, first.clone()));
        }
    }

    /// A macro's arguments: a list of expressions, else what stands in each of its brackets (`matches!` with a guard, `json!`). `array`: the
    /// list itself may be a command.
    fn arguments(&mut self, tokens: TokenStream, array: bool) {
        let list = Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated.parse2(tokens.clone());
        // conformance: dropped-error — what is no list of expressions is read bracket by bracket
        let Ok(parts) = list else {
            // A bracket behind a name or another group is an index, `t["base"]`; behind a word of the language it is a list, `in ["base"]`.
            let mut indexes = false;
            for token in tokens {
                indexes = match token {
                    TokenTree::Group(g) => {
                        self.arguments(g.stream(), g.delimiter() == Delimiter::Bracket && !indexes);
                        g.delimiter() != Delimiter::Brace
                    }
                    TokenTree::Ident(name) => syn::parse2::<syn::Ident>(TokenTree::Ident(name).into()).is_ok(),
                    TokenTree::Punct(_) | TokenTree::Literal(_) => false,
                };
            }
            return;
        };
        if array {
            self.words(parts.iter());
        }
        for part in &parts {
            self.visit_expr(part);
        }
    }
}

impl<'ast> Visit<'ast> for Walk {
    fn visit_item_mod(&mut self, m: &'ast syn::ItemMod) {
        if !only_tests(&m.attrs) {
            syn::visit::visit_item_mod(self, m);
        }
    }

    fn visit_item_impl(&mut self, i: &'ast syn::ItemImpl) {
        if !only_tests(&i.attrs) {
            syn::visit::visit_item_impl(self, i);
        }
    }

    fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
        if !only_tests(&f.attrs) {
            syn::visit::visit_item_fn(self, f);
        }
    }

    fn visit_impl_item_fn(&mut self, f: &'ast syn::ImplItemFn) {
        if !only_tests(&f.attrs) {
            syn::visit::visit_impl_item_fn(self, f);
        }
    }

    fn visit_expr_array(&mut self, a: &'ast syn::ExprArray) {
        self.words(a.elems.iter());
        syn::visit::visit_expr_array(self, a);
    }

    fn visit_expr_method_call(&mut self, c: &'ast syn::ExprMethodCall) {
        if c.method != "arg" {
            return syn::visit::visit_expr_method_call(self, c);
        }
        let mut chain: Vec<&syn::Expr> = c.args.iter().collect();
        let mut start = &*c.receiver;
        while let syn::Expr::MethodCall(before) = start
            && before.method == "arg"
        {
            chain.extend(&before.args);
            start = &before.receiver;
        }
        self.words(chain.iter().rev().copied());
        for part in chain.into_iter().chain([start]) {
            self.visit_expr(part);
        }
    }

    fn visit_macro(&mut self, m: &'ast syn::Macro) {
        self.arguments(m.tokens.clone(), m.path.is_ident("vec"));
    }
}

/// The lines of `text` where such a question starts.
///
/// # Errors
/// The text is no Rust.
pub fn scan(text: &str) -> Result<Vec<usize>, syn::Error> {
    Ok(questions(text)?.into_iter().map(|(line, _)| line).collect())
}

fn questions(text: &str) -> Result<Vec<(usize, String)>, syn::Error> {
    let file = syn::parse_file(text)?;
    let mut w = Walk::default();
    if !only_tests(&file.attrs) {
        w.visit_file(&file);
    }
    w.found.sort_unstable();
    Ok(w.found)
}

/// The check.
pub struct C204;

impl Check for C204 {
    fn id(&self) -> &'static str {
        "C204"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "a question to git that can end in \"no\" is asked through `git_ask`, where a failure is an error and never a no, and a merge of two commits through `Git::merge_probe`"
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
                    "tools/paddock-dev/src/a.rs",
                    "fn a() {\n    let merged = git(&[\"merge-base\", \"--is-ancestor\", a, b]).is_ok();\n}\n",
                ),
                // The owner, a test, and a command whose every failure is an error.
                (OWNER, "fn b() {\n    run(&[\"merge-base\", a, b]);\n}\n"),
                (
                    "tools/paddock-dev/src/c.rs",
                    "fn c() {\n    git(&[\"rev-parse\", \"HEAD\"]);\n}\n#[cfg(test)]\nmod tests {\n    fn d() {\n        git(&[\"merge-base\", a, b]);\n    }\n}\n",
                ),
                (
                    "tools/paddock-dev/src/d.rs",
                    "fn d() {\n    git(&[\"merge-tree\", \"--write-tree\", a, b]);\n}\n",
                ),
            ],
            expect: vec![("tools/paddock-dev/src/a.rs", 2), ("tools/paddock-dev/src/d.rs", 2)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut findings = Vec::new();
        let mut probes = 0;
        let mut owner = false;
        let ours = |f: &&String| f.starts_with(SRC) && f.ends_with(".rs") && !is_test_file(f);
        for f in ctx.files().iter().filter(ours) {
            if f == OWNER {
                owner = true;
                continue;
            }
            let Some(text) = ctx.read(f) else {
                findings.push(Finding::not_looked_at("C204", RULE, f, 1, "it can't be read"));
                continue;
            };
            probes += 1;
            match questions(&text) {
                Ok(found) => {
                    let found = found.into_iter().filter(|(_, what)| what != MERGE || f != MERGE_OWNER);
                    findings.extend(found.map(|(line, what)| {
                        let (message, fix) = if what == MERGE { (OWN_MERGE, MERGE_FIX) } else { (OWN_WORDS, FIX) };
                        Finding::error("C204", RULE, f, line, message, fix)
                    }));
                }
                Err(why) => findings.push(Finding::no_rust("C204", RULE, f, &why)),
            }
        }
        CheckOutput {
            findings,
            probes,
            completed: true,
            precondition: Precondition {
                met: (owner && probes > 0) || ctx.is_in_memory(),
                detail: format!("{probes} Rust files of {SRC} read; {OWNER} found: {owner}"),
            },
        }
    }
}
