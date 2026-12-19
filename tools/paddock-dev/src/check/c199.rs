//! C199: a scanner reads the production code of a Rust file through the shared test-item helper, never by cutting the text at a
//! `#[cfg(test)]` or `mod tests` landmark (rule NEW-test-items-by-item; ER-21, ER-22, ER-41). ER-21 class: **a text scanner treated
//! everything after the first `#[cfg(test)]` as test code**, so a `#[cfg(test)] mod tests;` or `use` near the top of a file, or a test
//! helper fn in the middle, hid all production code below it (or, the other way round, judged it as test code). Seen again and again:
//! C45 and C56 (2026-10-30), C71 (27 non-sites), 2026-11-17 `45634372c` (which wrote `without_test_items`), C172 (42 files hidden from a
//! blocking gate), the temp-prefix scan of ci-actions.test.mjs (35 files) and the role-single-reader lint (28 files, 2026-12-19). The one
//! reader is `paddock_dev::check::lex::rust::{without_test_items, production_lines, only_test_items}` and its twin
//! `conformance/src/util/rust-test-items.mjs` (`withoutTestItems`, `productionLines`, `onlyTestItems`); both run one corpus.
//!
//! Read: every `.rs`, `.mjs`, `.cjs`, `.js` and `.ts` file outside `target`, `node_modules` and `docs/`, one line at a time, comment lines
//! left out. A finding is a line that holds both a **cut** (`.split(`, `.split_once(`, `.rsplit_once(`, `.splitn(`, `.rsplit(`, `.find(`, `.rfind(`,
//! `.indexOf(`, `.lastIndexOf(`, `.search(`, `.take_while(`, `.position(`) and a **landmark** (the text `#[cfg(test)]`, `cfg(all(test` or `mod tests`,
//! also written as a regular expression: `#\[cfg\(test\)\]`). The two helpers' own files are not read.
//!
//! **Exceptions** are [`EXCEPTIONS`]: the app self-scans that still cut, each with its reason, for the follow-up branch (they need the
//! fallback crate and `./dev ci rule54`, an inactive-app change). The list only shrinks (ER-41): an entry whose file no longer cuts is itself
//! a finding, so it is deleted with the fix. Lexical by design: a cut over two lines, a landmark built from parts and a cut through a helper
//! named for the landmark (`is_cfg_test`) are not seen; a finding is a place to read. Rust host only.

use super::finding::Finding;
use super::record::Precondition;
use super::{Check, CheckOutput, CheckScope, Control, Ctx, Mode};
use regex::Regex;
use std::sync::LazyLock;

/// The rule field: docs/rules.md rule NEW-test-items-by-item (the number is given when the train lands).
const RULE: u32 = 0;

/// A file that cuts at a landmark today, with the reason it is not moved yet. Only shrinks: the follow-up branch moves each onto the
/// shared helper (the app self-scans cannot call `paddock-dev`; the answer is the shared crate, decision 785).
pub const EXCEPTIONS: [(&str, &str); 11] = [
    (
        "apps/dyno/scripts/check-wording.mjs",
        "app self-scan (decision 785 follow-up): cuts at the first test attribute, hides 12 files",
    ),
    (
        "apps/debrief/crates/debrief-ai/src/removed_phrases.rs",
        "app self-scan (decision 785 follow-up): cuts at the first test attribute, hides 2 files",
    ),
    (
        "apps/dyno/app/src-tauri/src/service_ops.rs",
        "app self-scan (decision 785 follow-up): cuts at the first test attribute, hides quit.rs below it",
    ),
    (
        "apps/pitwall/crates/pitwall-server/tests/it/privacy.rs",
        "app self-scan (decision 785 follow-up): latent, cuts updates.rs",
    ),
    (
        "apps/pitwall/crates/pitwall-server/src/service/mod.rs",
        "app self-scan (decision 785 follow-up): latent, cuts the elevated-path files",
    ),
    (
        "apps/dyno/crates/dyno-agent/src/bench_child.rs",
        "app self-scan (decision 785 follow-up): latent, cuts itself",
    ),
    (
        "apps/debrief/app/src-tauri/tests/it/window_commands.rs",
        "app self-scan (decision 785 follow-up): cuts its own src at the test module",
    ),
    (
        "apps/dyno/crates/dyno-agent/tests/no_real_machine.rs",
        "app self-scan (decision 785 follow-up): `test_part` reads from the first test module on",
    ),
    (
        "conformance/src/checks/C54-background-qos.mjs",
        "private copy of the blanker (docs/known-copies.toml, test-item blanker): moves to withoutTestItems in the next branch, it also sees cfg(all(test, ..)) then",
    ),
    (
        "crates/paddock-repo-graph/src/model/os/tests.rs",
        "private item-by-item blanker in a crate that cannot depend on paddock-dev (docs/known-copies.toml): needs the shared crate of decision 785",
    ),
    (
        "ui/projects/paddock-ui/shell/notify/src/cause-codes.spec.ts",
        "private item-by-item blanker in a UI spec, which cannot import conformance (docs/known-copies.toml): needs the shared crate of decision 785",
    ),
];

/// The files that are the readers: they name the landmarks to read them item by item.
const HELPERS: [&str; 3] = [
    "tools/paddock-dev/src/check/lex/rust.rs",
    "conformance/src/util/rust-test-items.mjs",
    "tools/paddock-dev/src/check/c199.rs",
];

const FIX: &str = "Rule NEW-test-items-by-item: read production code through `paddock_dev::check::lex::rust::{without_test_items, production_lines}` (Rust) or `withoutTestItems`/`productionLines` from conformance/src/util/rust-test-items.mjs (JavaScript); they blank test items one by one and keep the code after them.";

/// A cut of a text: a search or a split.
static CUT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\.(?:split|split_once|rsplit_once|splitn|rsplit|find|rfind|indexOf|lastIndexOf|search|take_while|position)\s*\(").unwrap()
});

/// The landmark text, plain or written as a regular expression.
static LANDMARK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"#\\?\[\s*cfg\\?\(\s*test|cfg\\?\(all\\?\(test|\bmod\s+tests\b").unwrap());

/// The 1-based lines of `text` that cut at a landmark.
pub fn scan(text: &str) -> Vec<usize> {
    text.split('\n')
        .enumerate()
        .filter(|(_, l)| {
            let t = l.trim_start();
            !t.starts_with("//") && !t.starts_with('*') && !t.starts_with("/*") && CUT.is_match(l) && LANDMARK.is_match(l)
        })
        .map(|(i, _)| i + 1)
        .collect()
}

/// The files whose text can hold a scanner.
fn read(rel: &str) -> bool {
    let ext = rel.rsplit('.').next().unwrap_or("");
    ["rs", "mjs", "cjs", "js", "ts"].contains(&ext)
        && !HELPERS.contains(&rel)
        && !rel.starts_with("docs/")
        && !rel.split('/').any(|s| s == "target" || s == "node_modules")
}

/// The check.
pub struct C199;

impl Check for C199 {
    fn id(&self) -> &'static str {
        "C199"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "a scanner reads production Rust through the shared test-item helper, never by cutting the text at a #[cfg(test)] landmark"
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Root
    }

    fn mode(&self) -> Mode {
        Mode::Gate
    }

    fn origin(&self) -> super::Origin {
        super::Origin::BornInRust
    }

    fn control(&self) -> Control {
        let rust = concat!("fn scan(t: &str) -> &str {\n    t.split(\"#[cfg(", "test)]\").next().unwrap()\n}\n");
        let js = concat!("const at = text.search(/^#\\[cfg\\(", "test\\)\\]/m);\n");
        let clean =
            "use x::production_lines;\nfn scan(t: &str) -> Vec<String> {\n    production_lines(t)\n}\n// text.find(\"mod tests\")\n";
        Control {
            files: vec![
                ("tools/paddock-dev/src/a.rs", rust),
                ("conformance/src/checks/b.mjs", js),
                ("crates/c/src/lib.rs", clean),
                ("docs/x.rs", rust),
            ],
            expect: vec![("conformance/src/checks/b.mjs", 1), ("tools/paddock-dev/src/a.rs", 2)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut findings = Vec::new();
        let mut probes = 0;
        let mut cutting = std::collections::BTreeSet::new();
        for f in ctx.files().iter().filter(|f| read(f)) {
            let Some(text) = ctx.read(f) else { continue };
            probes += 1;
            let lines = scan(&text);
            if lines.is_empty() {
                continue;
            }
            if EXCEPTIONS.iter().any(|(p, _)| p == f) {
                cutting.insert(f.to_string());
                continue;
            }
            for line in lines {
                findings.push(Finding::error(
                    "C199",
                    RULE,
                    f,
                    line,
                    "cuts Rust source at a `#[cfg(test)]` or `mod tests` landmark: code after a test item is read as test code, or lost"
                        .to_string(),
                    FIX,
                ));
            }
        }
        // The list only shrinks: an entry whose file reads item by item now is deleted. Only a whole-tree run can say so.
        if !ctx.is_in_memory() && probes > 0 {
            for (path, _) in EXCEPTIONS {
                if ctx.files().iter().any(|f| f == path) && !cutting.contains(path) {
                    findings.push(Finding::error(
                        "C199",
                        RULE,
                        path,
                        1,
                        "listed in c199::EXCEPTIONS but no longer cuts at a landmark".to_string(),
                        "Delete its entry from EXCEPTIONS in tools/paddock-dev/src/check/c199.rs: the list only shrinks.",
                    ));
                }
            }
        }
        CheckOutput {
            findings,
            probes,
            completed: true,
            precondition: Precondition {
                met: probes > 0 || ctx.is_in_memory(),
                detail: format!("{probes} source files read"),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cut_at_a_landmark_is_found_in_rust_and_javascript_in_every_spelling() {
        let rust = concat!(
            "let a = t.split(\"#[cfg(",
            "test)]\").next();\nlet b = t.find(\"mod ",
            "tests {\");\nlet c = t.split_once(\"mod tests\");\n"
        );
        assert_eq!(scan(rust), vec![1, 2, 3]);
        let js = concat!(
            "t.indexOf('#[cfg(",
            "test)]');\nt.search(/#\\[cfg\\(",
            "test\\)\\]/m);\nt.search(/#\\[cfg\\(all\\(",
            "test/);\nlines.take_while(|l| !l.contains(\"#[cfg(",
            "test)]\"))\n"
        );
        assert_eq!(scan(js), vec![1, 2, 3, 4]);
    }

    #[test]
    fn a_comment_a_helper_call_and_a_landmark_without_a_cut_are_no_finding() {
        assert!(scan("// t.find(\"mod tests\")\nlet x = production_lines(t);\nlet y = t.contains(\"mod tests\");\n").is_empty());
        assert!(scan("let x = t.split('\\n').collect();\n").is_empty());
    }
}
