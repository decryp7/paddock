//! C45 (dialog contracts use the dialog_callable markers, never the hidden constructors), ported from the JavaScript host (decision
//! 371): the Rust check against the JavaScript check's answers on fixture trees (the cases of the retired `c45-dialog-markers.test.mjs`)
//! and on this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_sound, tree_of};
use paddock_dev::check::c45::hidden_constructor_calls;

const PROD: &str =
    "pub static T: &[DialogCallable] = &[DialogCallable::__command(\"app_status\"), DialogCallable::__prefix(\"settings_\")];\n";

fn names(src: &str) -> Vec<String> {
    hidden_constructor_calls(src).into_iter().map(|c| c.name).collect()
}

#[test]
fn c45_finds_production_calls_and_ignores_comments_strings_doctests_and_the_test_module() {
    assert_eq!(names(PROD), ["__command", "__prefix"]);
    assert_eq!(hidden_constructor_calls(&format!("\n\n{PROD}"))[0].line, 3);
    assert!(
        names("// DialogCallable::__command(\"x\")\n/// ```\n/// DialogCallable::__prefix(\"x\")\n/// ```\nfn a() { let s = \"__command(x)\"; }\n")
            .is_empty()
    );
    assert!(names(&format!("fn a() {{}}\n#[cfg(test)]\nmod tests {{\n    fn t() {{ {PROD} }}\n}}\n")).is_empty());
    assert_eq!(names("fn a() { DialogCallable::__command (\"x\"); }\n"), ["__command"]);
}

#[test]
fn c45_a_leading_cfg_test_use_hides_nothing_below_it_and_code_after_a_test_module_still_counts() {
    assert_eq!(hidden_constructor_calls(&format!("#[cfg(test)]\nuse x::y;\n{PROD}")).len(), 2);
    assert_eq!(
        hidden_constructor_calls(&format!("#[cfg(test)]\nmod tests {{ fn t() {{ if a {{ b(); }} }} }}\n{PROD}")).len(),
        2
    );
}

#[test]
fn c45_bad_a_production_call_outside_paddock_commands() {
    let d = tree_of(&[
        ("crates/paddock-dialogs/src/table.rs", PROD),
        ("apps/x/src-tauri/src/dialogs.rs", PROD),
    ]);
    hold("c45-bad", "C45", d.path());
}

#[test]
fn c45_good_paddock_commands_itself_test_modules_test_files_and_doctests() {
    let module = format!("pub fn a() {{}}\n#[cfg(test)]\nmod tests {{\n{PROD}}}\n");
    let d = tree_of(&[
        ("crates/paddock-commands/src/dialog.rs", PROD),
        ("crates/paddock-dialogs/src/registry.rs", &module),
        ("crates/paddock-dialogs/src/tauri/tests.rs", PROD),
        ("crates/paddock-shell/tests/manifest.rs", PROD),
        (
            "crates/paddock-shell/src/lib.rs",
            "//! ```\n//! DialogCallable::__command(\"x\");\n//! ```\n",
        ),
        ("ui/a.ts", "__command(\"x\")"),
    ]);
    hold("c45-good", "C45", d.path());
}

#[test]
fn live_c45_tree_run_is_sound() {
    live_tree_sound("C45");
}

/// ER-33: a source the check lists but cannot read. The JavaScript check skipped it (`!text`) and passed; the port reports "not measured".
#[cfg(unix)]
#[test]
fn c45_an_unreadable_source_is_not_measured_where_the_javascript_passed_over_it() {
    crate::ported::blind(
        "c45-blind-source",
        "C45",
        &[("crates/a/src/lib.rs", PROD)],
        "crates/a/src/lib.rs",
        "JS: ctx.read is null, the file is skipped, clean",
    );
}
