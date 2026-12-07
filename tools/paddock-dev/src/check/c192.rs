//! C192: a unit test reads only its own fixture, never a live config or register file of the repository (rule
//! NEW-tests-read-own-fixtures, user decision 316, 2026-12-07; ER-21, ER-42). A test that opens `docs/ci-active-apps.toml`,
//! `docs/ci-rule54.toml`, `apps/<app>/paddock.ci.json` or `conformance/*.json` by its real path passes or fails with the state of
//! the tree it runs in, not with the code it tests: the activated trial of run 9891 switched apps on in `ci-active-apps.toml` and four
//! tests that read it failed. A test whose purpose is to check the live tree says so in its function name (it contains `live`).
//!
//! Read: every `.rs` file outside `target` and `node_modules`, parsed with `syn` (ER-42). Test code is a file under a `tests` folder, named
//! `tests.rs`, `*_tests.rs`, `testutil*.rs`, `tests_*.rs`, and the items under `#[cfg(test)]` or `#[test]` of any other file. A finding is a
//! string literal in test code (also inside the tokens of a macro such as `include_str!`) that names a repository config or register
//! file: it contains `docs/` and ends `.toml` or `.json`, contains `conformance/` and ends `.json`, or ends `paddock.ci.json`. Lexical by
//! design: a path built from separate `.join("docs").join("x.toml")` segments is not seen; a finding is a place to read.
//!
//! **Report-only (warnings, mode report-only; ER-41) until its first green run on the real tree**, recorded in docs/gates.toml
//! (`[[report_only]]` C192). Lists only shrink (ER-46): no baseline, no waiver. Rust host only: born in Rust.

use super::finding::Finding;
use super::record::Precondition;
use super::{Check, CheckOutput, CheckScope, Control, Ctx, Mode};
use paddock_repo_graph::model::os::is_test_file;
use syn::visit::Visit;

/// The rule field: docs/rules.md `NEW-tests-read-own-fixtures` (numbered when its train lands).
const RULE: u32 = 42;

const FIX: &str = "Rule NEW-tests-read-own-fixtures: give the test its own fixture (a string const or a file under the test's own folder) instead of the repository's live file. A test that checks the live tree on purpose says `live` in its function name.";

/// Whether a string literal names a repository config or register file.
pub fn is_live_path(v: &str) -> bool {
    let ext = v.ends_with(".toml") || v.ends_with(".json");
    ext && (v.contains("docs/") || v.contains("conformance/")) || v.ends_with("paddock.ci.json")
}

fn cfg_test(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| {
        a.path().is_ident("test")
            || (a.path().is_ident("cfg") && matches!(&a.meta, syn::Meta::List(l) if l.tokens.to_string().contains("test")))
    })
}

/// The 1-based lines of live-path literals in test code of one file's text. `test_file`: the whole file is test code.
pub fn scan(text: &str, test_file: bool) -> Vec<usize> {
    struct Reads {
        out: Vec<usize>,
        test: usize,
        live_fn: usize,
    }
    impl Reads {
        fn lit(&mut self, v: &str, line: usize) {
            if self.test > 0 && self.live_fn == 0 && is_live_path(v) {
                self.out.push(line);
            }
        }
        fn tokens(&mut self, ts: proc_macro2::TokenStream) {
            for t in ts {
                match t {
                    proc_macro2::TokenTree::Group(g) => self.tokens(g.stream()),
                    proc_macro2::TokenTree::Literal(l) => {
                        if let Ok(s) = syn::parse_str::<syn::LitStr>(&l.to_string()) {
                            self.lit(&s.value(), l.span().start().line);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    impl<'ast> Visit<'ast> for Reads {
        fn visit_item_mod(&mut self, m: &'ast syn::ItemMod) {
            let t = cfg_test(&m.attrs);
            self.test += usize::from(t);
            syn::visit::visit_item_mod(self, m);
            self.test -= usize::from(t);
        }
        fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
            let t = cfg_test(&f.attrs);
            let live = f.sig.ident.to_string().contains("live");
            self.test += usize::from(t);
            self.live_fn += usize::from(live);
            syn::visit::visit_item_fn(self, f);
            self.live_fn -= usize::from(live);
            self.test -= usize::from(t);
        }
        fn visit_impl_item_fn(&mut self, f: &'ast syn::ImplItemFn) {
            let live = f.sig.ident.to_string().contains("live");
            self.live_fn += usize::from(live);
            syn::visit::visit_impl_item_fn(self, f);
            self.live_fn -= usize::from(live);
        }
        fn visit_lit_str(&mut self, s: &'ast syn::LitStr) {
            self.lit(&s.value(), s.span().start().line);
        }
        fn visit_macro(&mut self, m: &'ast syn::Macro) {
            self.tokens(m.tokens.clone());
        }
    }
    if !(text.contains("docs/") || text.contains("conformance/") || text.contains("paddock.ci.json")) {
        return Vec::new();
    }
    let Ok(file) = syn::parse_file(text) else { return Vec::new() };
    let mut r = Reads {
        out: Vec::new(),
        test: usize::from(test_file),
        live_fn: 0,
    };
    r.visit_file(&file);
    r.out.sort_unstable();
    r.out.dedup();
    r.out
}

fn read(rel: &str) -> bool {
    rel.ends_with(".rs") && !rel.split('/').any(|s| s == "target" || s == "node_modules")
}

fn test_file(rel: &str) -> bool {
    is_test_file(rel)
        || rel
            .rsplit('/')
            .next()
            .is_some_and(|n| n.starts_with("testutil") || n.starts_with("tests_") || n.ends_with("_tests.rs"))
}

/// The check.
pub struct C192;

impl Check for C192 {
    fn id(&self) -> &'static str {
        "C192"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "a unit test reads its own fixture, never a live config or register file of the repository"
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Root
    }

    fn mode(&self) -> Mode {
        Mode::ReportOnly
    }

    fn origin(&self) -> super::Origin {
        super::Origin::BornInRust
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                (
                    "crates/a/tests/it/live.rs",
                    "#[test]\nfn t() {\n    let _ = std::fs::read_to_string(root.join(\"docs/ci-active-apps.toml\"));\n    let _ = include_str!(\"../../../../docs/ci-rule54.toml\");\n}\n",
                ),
                (
                    "crates/b/src/lib.rs",
                    "pub fn real() {\n    let _ = \"docs/ci-active-apps.toml\";\n}\n#[cfg(test)]\nmod tests {\n    fn t() {\n        let _ = \"apps/x/paddock.ci.json\";\n    }\n    fn the_live_tree_has_a_register() {\n        let _ = \"docs/ci-rule54.toml\";\n    }\n}\n",
                ),
            ],
            expect: vec![
                ("crates/a/tests/it/live.rs", 3),
                ("crates/a/tests/it/live.rs", 4),
                ("crates/b/src/lib.rs", 7),
            ],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut findings = Vec::new();
        let mut probes = 0;
        for f in ctx.files().iter().filter(|f| read(f)) {
            let Some(text) = ctx.read(f) else { continue };
            probes += 1;
            for line in scan(&text, test_file(f)) {
                findings.push(Finding::warn(
                    "C192",
                    RULE,
                    f,
                    line,
                    "a test opens a repository config or register file by its real path: it passes or fails with the live tree, not with the code".to_string(),
                    FIX,
                ));
            }
        }
        CheckOutput {
            findings,
            probes,
            completed: true,
            precondition: Precondition {
                met: probes > 0 || ctx.is_in_memory(),
                detail: format!("{probes} Rust files read"),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_live_path_in_a_test_file_is_a_site_at_its_line() {
        let t =
            "fn t() {\n    let _ = read(\"docs/ci-active-apps.toml\");\n    let _ = include_str!(\"../../apps/x/paddock.ci.json\");\n}\n";
        assert_eq!(scan(t, true), vec![2, 3]);
    }

    #[test]
    fn production_code_a_live_named_test_and_other_files_are_not_sites() {
        let prod = "fn real() {\n    let _ = \"docs/ci-active-apps.toml\";\n}\n";
        assert!(scan(prod, false).is_empty());
        let live = "fn the_live_register_is_valid() {\n    let _ = \"docs/ci-rule54.toml\";\n}\n";
        assert!(scan(live, true).is_empty());
        assert!(scan("fn t() { let _ = \"docs/readme.md\"; let _ = \"x/y.toml\"; }\n", true).is_empty());
    }

    #[test]
    fn paths_are_recognised_by_shape() {
        for v in [
            "docs/ci-rule54.toml",
            "conformance/paddock.ci.json",
            "../../apps/dyno/paddock.ci.json",
            "docs/gates.toml",
        ] {
            assert!(is_live_path(v), "{v}");
        }
        for v in ["docs/x.md", "tests/fixtures/a.toml", "conformance/bin/x.mjs"] {
            assert!(!is_live_path(v), "{v}");
        }
    }
}
