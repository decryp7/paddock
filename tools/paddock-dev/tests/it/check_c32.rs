//! C32 (the translation catalogs are current), ported from the JavaScript host (decision 371): the Rust check against the JavaScript
//! check's answers, on fixture trees (a stand-in `paddock-i18n.mjs` that exits as told) and on this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_runs, tree_of};

const BIN: &str = "app/node_modules/@decryp7/paddock-ui/bin/paddock-i18n.mjs";

fn bin(code: i32, out: &str, err: &str) -> String {
    format!("process.stdout.write({out:?});\nprocess.stderr.write({err:?});\nprocess.exit({code});\n")
}

#[test]
fn c32_a_current_build_is_clean_and_no_declaration_or_no_installed_tool_is_a_warning() {
    hold(
        "c32-current",
        "C32",
        tree_of(&[("app/paddock-i18n.json", "{}"), (BIN, &bin(0, "ok", ""))]).path(),
    );
    hold("c32-undeclared", "C32", tree_of(&[("app/package.json", "{}")]).path());
    hold("c32-not-installed", "C32", tree_of(&[("app/paddock-i18n.json", "{}")]).path());
}

#[test]
fn c32_a_failed_check_is_an_error_with_the_first_line_of_its_output() {
    hold(
        "c32-stale",
        "C32",
        tree_of(&[
            ("app/paddock-i18n.json", "{}"),
            (
                BIN,
                &bin(1, "\n  \npaddock-i18n: catalog de.json is out of date\nsecond line\n", "more\n"),
            ),
        ])
        .path(),
    );
    hold(
        "c32-silent",
        "C32",
        tree_of(&[("app/paddock-i18n.json", "{}"), (BIN, &bin(3, "", ""))]).path(),
    );
    hold(
        "c32-stderr",
        "C32",
        tree_of(&[("app/paddock-i18n.json", "{}"), (BIN, &bin(2, "", "boom: it broke\n"))]).path(),
    );
}

#[test]
fn c32_the_config_named_in_paddock_conformance_json_and_the_root_install_are_used() {
    hold(
        "c32-named-config",
        "C32",
        tree_of(&[
            ("paddock.conformance.json", "{\"i18n\": {\"config\": \"tools/i18n.json\"}}\n"),
            ("tools/i18n.json", "{}"),
            (
                "node_modules/@decryp7/paddock-ui/bin/paddock-i18n.mjs",
                &bin(1, "paddock-i18n: nothing built", ""),
            ),
        ])
        .path(),
    );
}

#[test]
fn live_c32_tree_run_completes() {
    live_tree_runs("C32", "", "paddock");
}
