//! C31 (ADR and rule numbers are unique), ported from the JavaScript host (decision 371): the Rust check against the JavaScript check's
//! answers, on fixture trees and on this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_sound, options, tree_of};
use paddock_dev::check::{registry, run_checks};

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
fn c31_a_citation_of_a_placeholder_is_fine_and_one_of_a_hand_numbered_rule_is_an_error() {
    let placeholder = rules(&["1. **A.** x", "NEW-test-hooks. **B.** y"]);
    let numbered = rules(&["1. **A.** x", "2. **B.** y"]);
    let cited = [
        ("AGENTS.md", "See rule NEW-test-hooks.\n"),
        (
            "crates/x/src/lib.rs",
            "//! rule NEW-test-hooks\n//! Rules  new-Test-Hooks and RULE NEW-a-b-\n",
        ),
    ];
    let other = [
        ("docs/x.md", "ADR NEW-owned-records and rule NEW-<slug>, see rule NEW-gone.\n"),
        ("conformance/test/x.test.mjs", "rule NEW-gone\n"),
        ("crates/x/tests/a.rs", "rule NEW-gone\n"),
        ("crates/x/src/tests.rs", "rule NEW-gone\n"),
        ("crates/x/src/a.py", "rule NEW-gone\n"),
    ];
    let with = |r: &str| {
        let mut files: Vec<(&str, &str)> = vec![("docs/rules.md", r)];
        files.extend(cited);
        files.extend(other);
        tree_of(&files)
    };
    hold("c31-citations-open", "C31", with(&placeholder).path());
    hold("c31-citations-hand-numbered", "C31", with(&numbered).path());
}

#[test]
fn live_c31_tree_run_is_sound() {
    live_tree_sound("C31");
}

/// A `NEW-` placeholder is a warning on a branch and an error on the main role's run (the caller passes the role it read with
/// `ci_runs::role`); a numbered tree is clean on both.
#[test]
fn c31_a_placeholder_blocks_the_main_role_and_only_warns_elsewhere() {
    let placeholder = rules(&["1. **A.** x", "NEW-test-hooks. **B.** y"]);
    let d = tree_of(&[("docs/rules.md", &placeholder)]);
    let run = |main_run: bool| {
        let mut o = options("C31", d.path(), "fixture");
        o.main_run = main_run;
        run_checks(&o, &registry()).unwrap().json()
    };
    let (branch, main) = (run(false), run(true));
    assert_eq!(
        (branch["errors"].as_u64(), branch["warnings"].as_u64()),
        (Some(0), Some(1)),
        "{branch}"
    );
    assert_eq!((main["errors"].as_u64(), main["warnings"].as_u64()), (Some(1), Some(0)), "{main}");
    let numbered = rules(&["1. **A.** x", "2. **B.** y"]);
    let d = tree_of(&[("docs/rules.md", &numbered)]);
    let mut o = options("C31", d.path(), "fixture");
    o.main_run = true;
    assert_eq!(run_checks(&o, &registry()).unwrap().json()["errors"].as_u64(), Some(0));
}
