//! C196: the generic tools read no Paddock path (ADR 0022 G.2 and G.8; ER-62, user decision 377). `devkit` (tools/devkit) and the
//! runtime it stands on (crates/paddock-tool) are the part of the tool family any project may install: a string literal in their Rust
//! source that names a Paddock file, folder or app (`paddock.ci.json`, `docs/rules.md`, `apps/`, `tools/paddock-dev`, an app id)
//! is a Paddock assumption in a generic tool; a project's own layout comes from flags or its `devkit.toml`.
//!
//! Read: the `.rs` files under `tools/devkit/` and `crates/paddock-tool/`, parsed with `syn` (ER-42); every string literal that
//! holds a listed path fragment, or a listed app id as a whole word, is one finding at its line. Comments and doc text are not read, so
//! a doc may say why a path is not used. A literal that must name one (a test that proves the tool refuses it) is waived at its line or
//! the line above with `// conformance: paddock-path — <why>`. Lexical by design: a path built from pieces at run time is not seen.
//!
//! **Report-only (warnings, mode report-only; ER-41) until its first green run on the real tree**, recorded here and in
//! docs/gates.toml (`[[report_only]]` C196). No baseline file (ER-46). Rust host only: born in Rust.

use super::finding::Finding;
use super::inline_waiver::{CommentView, Kind};
use super::record::Precondition;
use super::{Check, CheckOutput, CheckScope, Control, Ctx, Mode};
use syn::visit::Visit;

/// The rule field: rule 62 of the engineering rules (tools tied to no development PC) is the nearest; the family's own rule text is
/// docs/rules.md rule 40 (no machine facts in code), the number the layer check uses.
const RULE: u32 = 40;

/// The folders of the generic tools.
const GENERIC: [&str; 2] = ["tools/devkit/", "crates/paddock-tool/"];

/// Path fragments that only Paddock's own layout has.
const PATHS: [&str; 9] = [
    "paddock.ci.json",
    "docs/rules.md",
    "docs/lessons.md",
    "docs/gates.toml",
    "docs/repo-graph.toml",
    "docs/adr/",
    "tools/paddock-dev",
    "apps/",
    "conformance/",
];

/// The app ids of the family, matched as whole words.
const APPS: [&str; 7] = ["debrief", "dyno", "pitcrew", "pitwall", "spotter", "sighter", "pacenotes"];

/// The waiver tag for a literal that must name a Paddock path.
const TAG: &str = "paddock-path";

const FIX: &str = "A generic tool takes the path from a flag, the environment or `devkit.toml`: pass it in and keep the Paddock name in `./dev` (tools/paddock-dev), or waive a literal that proves the tool refuses it with `// conformance: paddock-path — <why>`.";

/// The Paddock fragment a literal names, if any.
pub fn names(literal: &str) -> Option<&'static str> {
    if let Some(p) = PATHS.iter().find(|p| literal.contains(**p)) {
        return Some(p);
    }
    let lower = literal.to_ascii_lowercase();
    APPS.iter().copied().find(|app| {
        lower.match_indices(app).any(|(at, _)| {
            let before = lower[..at].chars().next_back();
            let after = lower[at + app.len()..].chars().next();
            !before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') && !after.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
        })
    })
}

/// The 1-based lines of the string literals in one file's text that name a Paddock fragment, with the fragment. A file that does not
/// parse has none.
pub fn scan(text: &str) -> Vec<(usize, &'static str)> {
    struct Lits(Vec<(usize, &'static str)>);
    impl<'ast> Visit<'ast> for Lits {
        // A doc comment is a `#[doc = "..."]` attribute: prose, not a path the tool uses.
        fn visit_attribute(&mut self, _: &'ast syn::Attribute) {}

        fn visit_lit_str(&mut self, l: &'ast syn::LitStr) {
            if let Some(hit) = names(&l.value()) {
                self.0.push((l.span().start().line, hit));
            }
        }
    }
    let Ok(file) = syn::parse_file(text) else { return Vec::new() };
    let mut lits = Lits(Vec::new());
    lits.visit_file(&file);
    lits.0.sort_unstable();
    lits.0
}

/// The files to read.
fn read(rel: &str) -> bool {
    rel.ends_with(".rs") && GENERIC.iter().any(|g| rel.starts_with(g)) && !rel.split('/').any(|s| s == "target" || s == "node_modules")
}

/// The check.
pub struct C196;

impl Check for C196 {
    fn id(&self) -> &'static str {
        "C196"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "a generic tool (devkit, paddock-tool) names no Paddock path or app in its sources"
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
                // Red: a config name (3), a folder (4) and an app id as a word (5).
                (
                    "tools/devkit/src/lib.rs",
                    "fn f() {\n    let _ = 1;\n    let _a = \"paddock.ci.json\";\n    let _b = \"apps/debrief/app\";\n    let _c = \"the pitwall tool\";\n}\n",
                ),
                // Green: a comment, a word that only contains an app id, a waived literal and a file outside the generic folders.
                (
                    "crates/paddock-tool/src/lib.rs",
                    "// reads paddock.ci.json never\nfn g() {\n    let _a = \"dynos\";\n    // conformance: paddock-path — a test proving the refusal\n    let _b = \"docs/rules.md\";\n}\n",
                ),
                ("tools/paddock-dev/src/lib.rs", "fn h() {\n    let _a = \"paddock.ci.json\";\n}\n"),
            ],
            expect: vec![
                ("tools/devkit/src/lib.rs", 3),
                ("tools/devkit/src/lib.rs", 4),
                ("tools/devkit/src/lib.rs", 5),
            ],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut findings = Vec::new();
        let mut probes = 0;
        for f in ctx.files().iter().filter(|f| read(f)) {
            let Some(text) = ctx.read(f) else { continue };
            probes += 1;
            let hits = scan(&text);
            if hits.is_empty() {
                continue;
            }
            let view = CommentView::of(&text, Kind::Rust);
            for (line, fragment) in hits {
                let site = || {
                    Finding::warn(
                        "C196",
                        RULE,
                        f,
                        line,
                        format!("a string literal names `{fragment}`, a Paddock path or app, in a generic tool"),
                        FIX,
                    )
                };
                findings.push(view.waiver(line, TAG).apply(site(), || {
                    Finding::warn(
                        "C196",
                        RULE,
                        f,
                        line,
                        "`conformance: paddock-path` without a reason after the dash",
                        FIX,
                    )
                }));
            }
        }
        CheckOutput {
            findings,
            probes,
            completed: true,
            precondition: Precondition {
                met: probes > 0 || ctx.is_in_memory(),
                detail: format!("{probes} Rust files of the generic tools read"),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_or_an_app_word_in_a_literal_is_a_site_at_its_line() {
        let t = "fn f() {\n    let _ = \"x/paddock.ci.json\";\n    let _ = \"the Pitwall tool\";\n    let _ = \"apps/\";\n}\n";
        assert_eq!(scan(t), vec![(2, "paddock.ci.json"), (3, "pitwall"), (4, "apps/")]);
    }

    #[test]
    fn a_word_that_only_contains_an_app_id_a_comment_and_a_doc_are_not_sites() {
        let t = "/// reads paddock.ci.json never\nfn f() {\n    // apps/debrief\n    let _ = \"dynos and spotters\";\n    let _ = \"my_dyno_x\";\n}\n";
        assert!(scan(t).is_empty(), "{:?}", scan(t));
    }

    #[test]
    fn a_file_that_does_not_parse_has_no_sites() {
        assert!(scan("fn f( { \"apps/\"").is_empty());
    }

    #[test]
    fn only_the_generic_folders_are_read() {
        assert!(read("tools/devkit/src/lib.rs") && read("crates/paddock-tool/tests/it/x.rs"));
        assert!(!read("tools/paddock-dev/src/lib.rs") && !read("tools/devkit/target/debug/a.rs") && !read("tools/devkit/README.md"));
    }
}
