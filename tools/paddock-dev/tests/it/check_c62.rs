//! C62 (every limit row has a case, limit-shaped constants are in a registry), ported from the JavaScript host (decision 371): the Rust
//! check against the JavaScript check's answers, on fixture trees and on this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_runs, tree_of};

const REGISTRY: &str = "pub const MAX_ENTRIES: usize = 10;\nconst A: LimitRow = LimitRow::stop(\"arch.entries\", 10);\nconst B: LimitRow = LimitRow {\n    id: LimitId::new(\"arch.depth\"),\n    n: 3,\n};\nconst C: LimitRow = row(\"view.nodes\", 5);\nconst MAX_LOOSE: usize = 3;\nconst MAX_NAME: usize = 8;\nconst READ_TIMEOUT: u64 = 5;\npub const OTHER_CAP: u64 = 5;\npub const SOME_BUDGET: u64 = 5;\npub const A_LIMIT: u64 = 5;\nconst LIMIT_X: u64 = 1;\n";

#[test]
fn c62_a_row_with_no_case_and_loose_constants_are_warnings_once_per_crate() {
    let d = tree_of(&[
        ("crates/arch/src/lib.rs", REGISTRY),
        (
            "crates/arch/tests/limits.rs",
            "limit_cases! {\n    entries: \"arch.entries\" => stop(got = 11, limit = 10),\n    cut: \"x.y\" => cut(got = 1),\n}\nlimit_case!(stop, REG, \"arch.depth\", 4);\nconst MAX_IN_TEST: usize = 1;\nconst T: LimitRow = LimitRow::stop(\"fixture.row\", 1);\n",
        ),
    ]);
    hold("c62-rows", "C62", d.path());
}

#[test]
fn c62_waivers_skips_test_items_and_other_paths_are_not_read() {
    let d = tree_of(&[
        (
            "crates/w/src/lib.rs",
            "const A: LimitRow = LimitRow::stop(\"w.one\", 1);\nconst MAX_NAME: usize = 8;\nconst MAX_ELSE: usize = 8;\n#[cfg(test)]\nmod tests {\n    const T: LimitRow = LimitRow::stop(\"w.test_row\", 1);\n    fn f() { let s = \"}\"; }\n}\nconst B: LimitRow = LimitRow::stop(\"w.two\", 2);\n",
        ),
        ("crates/skipped/src/lib.rs", "const A: LimitRow = LimitRow::stop(\"s.one\", 1);\n"),
        ("crates/w/fuzz/src/lib.rs", "const A: LimitRow = LimitRow::stop(\"f.one\", 1);\n"),
        ("crates/w/target/src/lib.rs", "const A: LimitRow = LimitRow::stop(\"t.one\", 1);\n"),
        (
            "crates/w/src/tests.rs",
            "const A: LimitRow = LimitRow::stop(\"w.in_tests_rs\", 1);\n",
        ),
        (
            "apps/x/app/src-tauri/src/lib.rs",
            "const A: LimitRow = LimitRow::stop(\"app.one\", 1);\n",
        ),
        ("loose.rs", "const A: LimitRow = LimitRow::stop(\"loose.one\", 1);\n"),
        (
            "paddock.conformance.json",
            "{\"limitSkip\": [\"skipped\"], \"limitWaivers\": [\"MAX_NAME\"]}\n",
        ),
    ]);
    hold("c62-skips", "C62", d.path());
    hold("c62-none", "C62", tree_of(&[("crates/a/src/lib.rs", "pub fn x() {}\n")]).path());
}

#[test]
fn live_c62_tree_run_completes() {
    live_tree_runs("C62", "", "paddock");
}
