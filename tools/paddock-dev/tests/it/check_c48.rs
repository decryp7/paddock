//! C48 (apps on the shared shell grant their dialog windows paddock-shell:dialog), ported from the JavaScript host (decision 371): the
//! Rust check against the JavaScript check's answers on fixture trees (the cases of the retired `c48-dialog-capability.test.mjs`) and on
//! this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_sound, tree_of};
use paddock_dev::check::c48::{Capability, capability_problems};
use serde_json::json;

fn cap(permissions: serde_json::Value, key: &str, labels: &[&str]) -> String {
    let mut m = serde_json::Map::new();
    m.insert("identifier".into(), json!("dialog"));
    m.insert(key.into(), json!(labels));
    m.insert("permissions".into(), permissions);
    serde_json::Value::Object(m).to_string()
}
const SHELL: &str = "[dependencies]\npaddock-shell = { path = \"../../../crates/paddock-shell\" }\n";

fn probs(permissions: serde_json::Value, workbench: bool, key: &str) -> Vec<String> {
    let text = cap(permissions, key, &["d-*"]);
    capability_problems(
        &[Capability {
            file: "c.json",
            text: &text,
        }],
        workbench,
    )
}

#[test]
fn c48_capability_problems_name_what_is_missing() {
    let full = json!(["core:event:default", "paddock-shell:dialog"]);
    assert!(probs(full.clone(), false, "windows").is_empty());
    assert!(probs(full.clone(), false, "webviews").is_empty());
    assert!(
        probs(
            json!([{"identifier": "core:event:default"}, "paddock-shell:dialog"]),
            false,
            "windows"
        )
        .is_empty()
    );
    let one = probs(json!(["paddock-shell:dialog"]), false, "windows");
    assert_eq!(one.len(), 1);
    assert!(one[0].contains("core:event:default"));
    assert!(probs(full.clone(), true, "windows")[0].contains("paddock-workbench:dialog"));
    let main = cap(full, "windows", &["main"]);
    assert!(
        capability_problems(
            &[Capability {
                file: "c.json",
                text: &main
            }],
            false
        )[0]
        .contains("no capability names")
    );
    assert!(capability_problems(&[Capability { file: "c.json", text: "{" }], false)[0].starts_with("c.json is not valid JSON ("));
    assert_eq!(capability_problems(&[], false).len(), 1);
}

#[test]
fn c48_capability_problems_add_up_the_capabilities_that_name_d() {
    let (a, b, m) = (
        cap(json!(["core:event:default"]), "windows", &["d-*"]),
        cap(json!(["paddock-shell:dialog"]), "webviews", &["d-*"]),
        cap(json!(["paddock-workbench:dialog"]), "windows", &["main"]),
    );
    let texts = [
        Capability { file: "a.json", text: &a },
        Capability { file: "b.json", text: &b },
        Capability {
            file: "main.json",
            text: &m,
        },
    ];
    assert!(capability_problems(&texts, false).is_empty());
    assert_eq!(capability_problems(&texts, true).len(), 1);
}

#[test]
fn c48_bad_no_dialog_capability_an_incomplete_one_a_workbench_app_without_its_own_set() {
    let workbench = format!("{SHELL}paddock-workbench = {{ path = \"../../../crates/paddock-workbench\" }}\n");
    let (def, a, w) = (
        cap(json!(["core:default"]), "windows", &["main"]),
        cap(json!(["core:event:default"]), "windows", &["d-*"]),
        cap(json!(["core:event:default", "paddock-shell:dialog"]), "windows", &["d-*"]),
    );
    let d = tree_of(&[
        ("apps/none/src-tauri/Cargo.toml", SHELL),
        ("apps/none/src-tauri/capabilities/default.json", &def),
        ("apps/nocaps/src-tauri/Cargo.toml", SHELL),
        ("apps/a/src-tauri/Cargo.toml", SHELL),
        ("apps/a/src-tauri/capabilities/dialog.json", &a),
        ("apps/w/src-tauri/Cargo.toml", &workbench),
        ("apps/w/src-tauri/capabilities/dialog.json", &w),
    ]);
    hold("c48-bad", "C48", d.path());
}

#[test]
fn c48_sees_the_shell_dependency_however_cargo_toml_spells_it() {
    let d = tree_of(&[
        (
            "apps/dotted/src-tauri/Cargo.toml",
            "[dependencies]\npaddock-shell.workspace = true\n",
        ),
        (
            "apps/table/src-tauri/Cargo.toml",
            "[target.'cfg(unix)'.dependencies.paddock-shell]\npath = \"../../../crates/paddock-shell\"\n",
        ),
        (
            "apps/renamed/src-tauri/Cargo.toml",
            "[dependencies]\nshell = { path = \"../x\", package = \"paddock-shell\" }\n",
        ),
        (
            "apps/x/src-tauri/Cargo.toml",
            "[package]\nname = \"paddock-shell-demo\"\n[dependencies]\ntauri = \"2\"\n",
        ),
    ]);
    hold("c48-spellings", "C48", d.path());
}

#[test]
fn c48_good_complete_grants_split_over_files_and_apps_not_on_the_shared_shell() {
    let workbench = format!("{SHELL}paddock-workbench = {{ path = \"../../../crates/paddock-workbench\" }}\n");
    let (a, ev, w) = (
        cap(json!(["core:event:default", "paddock-shell:dialog"]), "windows", &["d-*"]),
        cap(json!(["core:event:default"]), "webviews", &["d-*"]),
        cap(json!(["paddock-shell:dialog", "paddock-workbench:dialog"]), "windows", &["d-*"]),
    );
    let d = tree_of(&[
        ("apps/a/src-tauri/Cargo.toml", SHELL),
        ("apps/a/src-tauri/capabilities/dialog.json", &a),
        ("apps/w/src-tauri/Cargo.toml", &workbench),
        ("apps/w/src-tauri/capabilities/ev.json", &ev),
        ("apps/w/src-tauri/capabilities/dialog.json", &w),
        ("apps/own/app/src-tauri/Cargo.toml", "[dependencies]\ntauri = \"2\"\n"),
    ]);
    hold("c48-good", "C48", d.path());
}

#[test]
fn live_c48_tree_run_is_sound() {
    live_tree_sound("C48");
}

/// ER-33: a capability the check lists but cannot read. The JavaScript check read it as empty and reported it as not valid JSON; the
/// port reports "not measured".
#[cfg(unix)]
#[test]
fn c48_an_unreadable_capability_is_not_measured_where_the_javascript_called_it_invalid() {
    let full = cap(json!(["core:event:default", "paddock-shell:dialog"]), "windows", &["d-*"]);
    crate::ported::blind(
        "c48-blind-capability",
        "C48",
        &[
            ("apps/a/src-tauri/Cargo.toml", SHELL),
            ("apps/a/src-tauri/capabilities/dialog.json", &full),
        ],
        "apps/a/src-tauri/capabilities/dialog.json",
        "JS: ctx.read is null, read as '', an error that the capability is not valid JSON",
    );
}
