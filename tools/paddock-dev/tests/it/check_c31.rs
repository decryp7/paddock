//! C31 (ADR and rule numbers are unique), ported from the JavaScript host (decision 371): the Rust check against the JavaScript check's
//! answers, on fixture trees and on this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_sound, tree_of};

fn rules(lines: &[&str]) -> String {
    format!("# Rules\n\n{}\n", lines.join("\n"))
}

#[test]
fn c31_unique_numbers_pass_and_readme_and_other_folders_are_not_read() {
    let d = tree_of(&[
        ("docs/adr/0001-a.md", "# ADR\n"),
        ("docs/adr/0002-b.md", "# ADR\n"),
        ("docs/adr/README.md", "# ADR\n"),
        ("docs/other/0001-x.md", "x"),
        ("docs/adr/0001-notes/y.txt", "y"),
    ]);
    hold("c31-good", "C31", d.path());
    hold("c31-no-adr", "C31", tree_of(&[("README.md", "x")]).path());
}

#[test]
fn c31_a_shared_number_is_reported_on_every_file_and_7_is_0007() {
    let d = tree_of(&[
        ("docs/adr/0007-queue.md", "# ADR\n"),
        ("docs/adr/0007-notifier.md", "# ADR\n"),
        ("docs/adr/0008-ok.md", "# ADR\n"),
        ("docs/adr/7-b.md", "# ADR\n"),
        ("docs/adr/00012-c.md", "# ADR\n"),
        ("docs/adr/0012-d.md", "# ADR\n"),
    ]);
    hold("c31-shared", "C31", d.path());
}

#[test]
fn c31_rules_a_repeated_number_is_an_error_and_a_placeholder_a_warning() {
    let good = rules(&["1. **A.** x", "2. **B.** y"]);
    hold("c31-rules-good", "C31", tree_of(&[("docs/rules.md", &good)]).path());
    let bad = rules(&[
        "90. **A.** x",
        "91. **B.** y",
        "90. **C.** z",
        "90. **D.** w",
        "NEW-test-hooks. **B.** y",
        "1.**no** x",
    ]);
    hold("c31-rules-bad", "C31", tree_of(&[("docs/rules.md", &bad)]).path());
}

#[test]
fn live_c31_tree_run_is_sound() {
    live_tree_sound("C31");
}
