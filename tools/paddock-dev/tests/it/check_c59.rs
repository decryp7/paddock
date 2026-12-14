//! C59 (an updater builder says how it installs), ported from the JavaScript host (decision 371): the Rust check against the JavaScript
//! check's answers, on fixture trees (the cases of the retired `c59-updater-installer.test.mjs`) and on this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_sound, tree_of};

const PITCREW: &str =
    "fn updater() -> UpdatesBuilder {\n    UpdatesBuilder::new(APP_NAME)\n        .public_key(option_env!(\"TAURI_UPDATER_PUBKEY\"))\n}\n";
const DEMO: &str = "fn u() -> UpdatesBuilder { UpdatesBuilder::new(APP_NAME).no_install() }\n";

fn dyno() -> String {
    format!(
        "{PITCREW}fn more(b: UpdatesBuilder, app: &AppHandle) -> UpdatesBuilder {{\n    b.installer(Arc::new(paddock_updater::tauri::PluginInstaller::new(app.clone(), key)))\n}}\n"
    )
}

#[test]
fn c59_an_app_that_wires_the_updater_without_an_installer_is_reported_the_rest_pass() {
    let d = tree_of(&[
        ("apps/a/app/src-tauri/src/lib.rs", PITCREW),
        ("apps/b/app/src-tauri/src/lib.rs", &dyno()),
        ("apps/c/app/src-tauri/src/lib.rs", DEMO),
        ("apps/a/app/src-tauri/tests/start.rs", PITCREW),
        ("apps/d/app/src/other.rs", PITCREW),
        ("apps/e/src-tauri/src/lib.rs", "UpdatesBuilder::new(N)\n    . no_install ()"),
        ("apps/f/src-tauri/src/lib.rs", "UpdatesBuilder::new(N)\n    .installer(x)"),
        ("apps/g/src-tauri/src/lib.rs", "fn f() { other_thing(); }"),
    ]);
    hold("c59-wiring", "C59", d.path());
}

#[test]
fn c59_comments_strings_and_test_items_say_nothing_either_way() {
    let d = tree_of(&[
        (
            "apps/a/src-tauri/src/a.rs",
            "// UpdatesBuilder::new(N)\n/* UpdatesBuilder::new(N) */\nlet s = \"UpdatesBuilder::new(N)\";\n",
        ),
        (
            "apps/b/src-tauri/src/b.rs",
            &format!("{PITCREW}// .installer(x)\nlet s = \".no_install(\";\n"),
        ),
        (
            "apps/c/src-tauri/src/c.rs",
            "#[cfg(test)]\nmod t { fn f() { UpdatesBuilder::new(N); } }\n",
        ),
        (
            "apps/d/src-tauri/src/d.rs",
            &format!("{PITCREW}#[cfg(test)]\nmod t {{ fn f() {{ x.no_install(); }} }}\n"),
        ),
    ]);
    hold("c59-masked", "C59", d.path());
}

#[test]
fn live_c59_tree_run_is_sound() {
    live_tree_sound("C59");
}

/// ER-33: a Rust source the check lists but cannot read. The JavaScript check skipped the file (`tree.read` is null); the port reports
/// "not measured".
#[cfg(unix)]
#[test]
fn c59_an_unreadable_source_is_not_measured_where_the_javascript_passed_over_it() {
    crate::ported::blind_unreadable(
        "c59-blind-source",
        "C59",
        &[("apps/a/src-tauri/src/lib.rs", PITCREW)],
        "apps/a/src-tauri/src/lib.rs",
        "JS: tree.read is null, the file is skipped, clean",
    );
}
