//! C56 (the build commit and date are read under build-env's names), ported from the JavaScript host (decision 371): the Rust check
//! against the JavaScript check's answers, on fixture trees (the cases of the retired `c56-build-env-names.test.mjs`) and on this tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_sound, tree_of};

const GOOD: &str = "let b = x\n    .build_info(option_env!(\"PADDOCK_BUILD_COMMIT\"), option_env!(\"PADDOCK_BUILD_DATE\"));\n";
const DYNO: &str = "fn a() {}\nlet b = x\n    .build_info(option_env!(\"DYNO_COMMIT\"), option_env!(\"DYNO_BUILT\"));\n";
const INFO_BAD: &str = "fn a() {}\nAppInfo::new(\n  ID,\n  NAME,\n  V,\n  option_env!(\"SHELL_DEMO_COMMIT\").unwrap_or(\"\"),\n)";

#[test]
fn c56_the_shared_names_tests_and_non_callers_pass() {
    let d = tree_of(&[
        ("apps/b/app/src-tauri/src/lib.rs", GOOD),
        ("apps/c/app/src-tauri/src/lib.rs", "fn run() {}\n"),
        ("apps/d/app/src-tauri/tests/it.rs", DYNO),
        ("apps/f/app/src/other.rs", DYNO),
        (
            "apps/g/app/src-tauri/src/lib.rs",
            "b.build_info(\n option_env!(\"PADDOCK_BUILD_COMMIT\"),\n option_env!(\"PADDOCK_BUILD_DATE\"),\n)\nAppInfo::new(ID, NAME, V, option_env!(\"PADDOCK_BUILD_COMMIT\").unwrap_or(\"\"))\n",
        ),
    ]);
    hold("c56-good", "C56", d.path());
}

#[test]
fn c56_other_swapped_or_missing_names_are_reported_with_their_line() {
    let d = tree_of(&[
        ("apps/a/app/src-tauri/src/lib.rs", DYNO),
        ("apps/e/src-tauri/src/lib.rs", INFO_BAD),
        (
            "apps/h/src-tauri/src/lib.rs",
            "b.build_info(option_env!(\"PADDOCK_BUILD_DATE\"), option_env!(\"PADDOCK_BUILD_COMMIT\"))\nb.build_info(None, None)\nAppInfo::new(\"a\", \"A\", \"1\", \"\")\nAppInfo::new(ID, N, V, option_env!(\"PADDOCK_BUILD_COMMIT\").or(option_env!(\"PADDOCK_BUILD_COMMIT\")))\n",
        ),
    ]);
    hold("c56-bad", "C56", d.path());
}

#[test]
fn c56_comments_strings_and_test_items_are_not_looked_at() {
    let d = tree_of(&[
        (
            "apps/a/src-tauri/src/a.rs",
            "// .build_info(option_env!(\"X\"), option_env!(\"Y\"))\n/* .build_info(option_env!(\"X\"), option_env!(\"Y\")) */\nlet s = \"// .build_info(a)\";\n",
        ),
        (
            "apps/b/src-tauri/src/b.rs",
            &format!("{GOOD}#[cfg(test)]\nmod t {{ fn f() {{ x.build_info(None, None); }} }}\n"),
        ),
        ("apps/c/src-tauri/src/c.rs", &format!("#[cfg(test)]\nuse x::y;\n{DYNO}")),
        (
            "apps/d/src-tauri/src/d.rs",
            &format!("{GOOD}#[cfg(test)]\nmod t {{ fn f() {{ if a {{ x.build_info(None, None); }} }} }}\n"),
        ),
        (
            "apps/e/src-tauri/src/e.rs",
            "let s = \"é😀\"; x.build_info(None, None);\nlet t = \"é😀\"; AppInfo::new(a)\n",
        ),
    ]);
    hold("c56-masked", "C56", d.path());
}

#[test]
fn live_c56_tree_run_is_sound() {
    live_tree_sound("C56");
}

/// ER-33: a Rust source the check lists but cannot read. The JavaScript check's `tree.read` returns null on any read error and the check
/// skips the file, so it passed over it; the port reports "not measured".
#[cfg(unix)]
#[test]
fn c56_an_unreadable_source_is_not_measured_where_the_javascript_passed_over_it() {
    crate::ported::blind_unreadable(
        "c56-blind-source",
        "C56",
        &[("apps/a/src-tauri/src/lib.rs", "fn f() { AppInfo::new(a, b, c); }\n")],
        "apps/a/src-tauri/src/lib.rs",
        "JS: tree.read is null, the file is skipped, clean",
    );
}
