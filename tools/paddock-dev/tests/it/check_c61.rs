//! C61 (the app loads the family Material bridge and has no Material theme of its own; report-only), ported from the JavaScript host
//! (decision 371): the Rust check against the JavaScript check's answers on fixture trees (the cases of the retired
//! `c61-material-bridge.test.mjs`) and on this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_sound, tree_of};
use paddock_dev::check::c61::{own_theme, style_entries};

fn ng(styles: serde_json::Value) -> String {
    serde_json::json!({"projects": {"app": {"architect": {"build": {"options": {"styles": styles}}}}}}).to_string()
}

#[test]
fn c61_reads_the_style_entries_and_recognises_an_own_theme() {
    assert_eq!(
        style_entries(&ng(serde_json::json!(["a.css", {"input": "b.scss"}]))),
        Some(vec!["a.css".to_string(), "b.scss".to_string()])
    );
    assert_eq!(style_entries("not json"), None);
    assert!(own_theme(
        "@use '@angular/material' as mat;\nhtml { @include mat.theme((density: -2)); }"
    ));
    assert!(own_theme("html { @include mat.all-component-themes($t); }"));
    assert!(own_theme("$x: mat.theme( (color: x) );"));
    assert!(!own_theme("a { color: red; }"));
}

#[test]
fn c61_warns_for_an_app_without_the_bridge_and_for_an_own_theme() {
    let a = ng(serde_json::json!(["src/styles.scss"]));
    let d = tree_of(&[
        ("app/angular.json", &a),
        ("app/src/styles.scss", "html { @include mat.theme((density: 0)); }\n"),
    ]);
    hold("c61-bad", "C61", d.path());
}

#[test]
fn c61_passes_a_clean_app_and_an_app_without_angular_json() {
    let a = ng(serde_json::json!([
        "../../../ui/dist/paddock-ui/css/paddock.css",
        "../../../ui/dist/paddock-ui/css/material.css",
        "src/styles.scss"
    ]));
    hold(
        "c61-clean",
        "C61",
        tree_of(&[("app/angular.json", &a), ("app/src/styles.scss", "a { color: red; }\n")]).path(),
    );
    // No angular.json (a demo, an app without a UI folder): nothing to check.
    hold("c61-no-ui", "C61", tree_of(&[("a.txt", "x")]).path());
}

#[test]
fn live_c61_tree_run_is_sound() {
    live_tree_sound("C61");
}

/// ER-33: a stylesheet the check lists but cannot read. The JavaScript check read it as empty and passed; the port reports "not measured".
#[cfg(unix)]
#[test]
fn c61_an_unreadable_stylesheet_is_not_measured_where_the_javascript_passed_over_it() {
    let a = ng(serde_json::json!(["../../../ui/dist/paddock-ui/css/material.css"]));
    crate::ported::blind(
        "c61-blind-source",
        "C61",
        &[
            ("app/angular.json", &a),
            ("app/src/theme.scss", "html { @include mat.theme((density: 0)); }\n"),
        ],
        "app/src/theme.scss",
        "JS: ctx.read is null, read as '', no theme, clean",
    );
}
