//! C188: a `NOT MEASURED` print in Rust test code goes through `paddock_testkit::not_measured` (rule NEW-not-measured, build decision 255,
//! 2026-12-04; ER-33, ER-21, ER-22). nextest has no "not measured" state: a test that prints `NOT MEASURED` and returns early passes, and the
//! gates count it as a pass. Two such tests ran on that path with nobody noticing (the store-worker test after `./dev debrief test-setup`;
//! Debrief's real-browser tests without a pinned browser): only the run time, 0.03 s instead of 1.4 s, gave one away. The one fix is the
//! shared call: `paddock_testkit::not_measured!(reason, next)` prints the line and records the test in the run's not-measured file
//! (`PADDOCK_NOT_MEASURED_FILE`), which the push gate's host-test rows and `ci test-cache run` read, so the row is `not measured`, never passed.
//!
//! Read: every `.rs` file outside `target` and `node_modules`, with comments masked ([`super::lex::rust::mask`]). Only test code counts: a
//! file under a `tests` folder or named `tests.rs`, `*_tests.rs` or `testutil*.rs`, and the `#[cfg(test)]` items of any other file. A finding
//! is a line there whose string literal holds `NOT MEASURED` (upper case, as the kit prints it) and that is, or follows within two lines, a
//! print macro (`println!`, `eprintln!`, `print!`, `eprint!`, `writeln!`, `write!`): the test says it did not measure and does not tell its gate. The
//! kit's own file is the one place that prints the line.
//!
//! Lexical by design: a print through a helper, a lower-case `not measured` and a message built from parts are not seen; a finding is a
//! place to read. **Report-only (warnings, mode report-only; ER-41)** until its first green run on the real tree, recorded in docs/gates.toml
//! (`[[report_only]]` C188). Lists only shrink (ER-46): no baseline, no waiver. Rust host only.

use super::finding::Finding;
use super::lex::rust::{mask, production_lines};
use super::record::Precondition;
use super::{Check, CheckOutput, CheckScope, Control, Ctx, Mode};
use paddock_repo_graph::model::os::is_test_file;

/// The rule field: the rule is `NEW-not-measured` until the train numbers it, so the field is 0 and the message names the rule.
const RULE: u32 = 0;

/// The kit's file: the one place that prints the line.
const MODULE_FILE: &str = "crates/paddock-testkit/src/not_measured.rs";

/// The word a test prints when it did not look (the kit's own line).
const WORD: &str = concat!("NOT ", "MEASURED");

const PRINTS: [&str; 6] = ["println!", "eprintln!", "print!", "eprint!", "writeln!", "write!"];

const FIX: &str = "Rule NEW-not-measured: call `paddock_testkit::not_measured!(reason, next_step)` instead (it prints the line, records the test for its gate and returns): the gate then reports the row `not measured`, never passed (ER-33).";

/// The 1-based lines of test code in `text` that print the not-measured word without the kit. `test_file`: the whole file is test code.
pub fn scan(text: &str, test_file: bool) -> Vec<usize> {
    let masked = mask(text);
    let production = production_lines(text);
    let m: Vec<&str> = masked.split('\n').collect();
    let mut out = Vec::new();
    for (i, ((raw, prod), mline)) in text.split('\n').zip(&production).zip(&m).enumerate() {
        let test_line = test_file || (!mline.trim().is_empty() && prod.trim().is_empty());
        if !test_line || !raw.contains(WORD) || raw.trim_start().starts_with("//") {
            continue;
        }
        let printing = (i.saturating_sub(2)..=i).any(|j| m.get(j).is_some_and(|l| PRINTS.iter().any(|p| l.contains(p))));
        if printing {
            out.push(i + 1);
        }
    }
    out
}

/// The files whose text can hold test code.
fn read(rel: &str) -> bool {
    rel.ends_with(".rs") && rel != MODULE_FILE && !rel.split('/').any(|s| s == "target" || s == "node_modules")
}

/// Whether the whole file is test code.
fn test_file(rel: &str) -> bool {
    is_test_file(rel) || rel.rsplit('/').next().is_some_and(|n| n.starts_with("testutil"))
}

/// The check.
pub struct C188;

impl Check for C188 {
    fn id(&self) -> &'static str {
        "C188"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "a test that prints NOT MEASURED goes through paddock_testkit::not_measured, so its gate never counts it as a pass"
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
        let bare = concat!(
            "#[test]\nfn t() {\n    eprintln!(\"",
            "NOT ",
            "MEASURED: no browser\");\n    return;\n}\n"
        );
        let kit = concat!("#[test]\nfn t() {\n    paddock_testkit::not_measured!(\"no browser\");\n}\n");
        let prose = concat!(
            "#[test]\nfn t() {\n    // prints NOT ",
            "MEASURED when it cannot look\n    let s = \"",
            "NOT ",
            "MEASURED\";\n}\n"
        );
        Control {
            files: vec![
                ("crates/a/tests/it/bare.rs", bare),
                (
                    "crates/b/src/lib.rs",
                    concat!("pub fn real() {\n    eprintln!(\"", "NOT ", "MEASURED: x\");\n}\n"),
                ),
                ("crates/c/tests/it/kit.rs", kit),
                ("crates/d/tests/it/prose.rs", prose),
                (
                    "crates/e/src/lib.rs",
                    concat!(
                        "pub fn f() {}\n#[cfg(test)]\nmod tests {\n    fn t() {\n        println!(\"",
                        "NOT ",
                        "MEASURED\");\n    }\n}\n"
                    ),
                ),
            ],
            expect: vec![("crates/a/tests/it/bare.rs", 3), ("crates/e/src/lib.rs", 5)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut findings = Vec::new();
        let mut probes = 0;
        for f in ctx.files().iter().filter(|f| read(f)) {
            let Some(text) = ctx.read(f) else { continue };
            probes += 1;
            if !text.contains(WORD) {
                continue;
            }
            for line in scan(&text, test_file(f)) {
                findings.push(Finding::warn(
                    "C188",
                    RULE,
                    f,
                    line,
                    "a test prints NOT MEASURED but does not go through `paddock_testkit::not_measured`: nextest counts it as a pass"
                        .to_string(),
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

    fn p(s: &str) -> String {
        s.replace('~', WORD)
    }

    #[test]
    fn a_print_of_the_word_in_a_test_file_is_a_finding_at_its_line() {
        let t = p("fn t() {\n    eprintln!(\"~: no browser\");\n    return;\n}\n");
        assert_eq!(scan(&t, true), vec![2]);
    }

    #[test]
    fn a_literal_on_the_line_after_the_macro_is_still_the_print() {
        let t = p("fn t() {\n    println!(\n        \"~: x\"\n    );\n}\n");
        assert_eq!(scan(&t, true), vec![3]);
    }

    #[test]
    fn production_code_comments_and_plain_strings_are_no_finding() {
        let prod = p("fn real() {\n    eprintln!(\"~: x\");\n}\n");
        assert!(scan(&prod, false).is_empty(), "production code of a file is not test code");
        let words = p("fn t() {\n    // eprintln!(\"~\");\n    let s = \"~\";\n}\n");
        assert!(scan(&words, true).is_empty());
    }

    #[test]
    fn the_cfg_test_items_of_a_production_file_are_test_code() {
        let t = p("fn real() {}\n#[cfg(test)]\nmod tests {\n    fn t() {\n        println!(\"~\");\n    }\n}\n");
        assert_eq!(scan(&t, false), vec![5]);
    }
}
