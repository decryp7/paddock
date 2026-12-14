//! C50 (every app on the shell lets the shell open its start, and tests it), ported from the JavaScript host (decision 371): the Rust
//! check against the JavaScript check's answers on fixture trees (the cases of the retired `c50-shell-start.test.mjs`) and on this
//! working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_runs, tree_of};
use paddock_dev::check::c50::start_problems;

const CARGO: &str = "[dependencies]\npaddock-shell = { path = \"../../../crates/paddock-shell\" }\n";
const TEST: &str = "fn t() { let s = paddock_shell::testing::start(|| composed()); assert!(s.unwrap().main_window); }\n";
const TEST_USE: &str = "use paddock_shell::testing::{Started, start};\nfn t() { assert_eq!(start(|| composed()), Ok(Started { main_window: true, tray: true })); }\n";
const LOG: &str = "fn install_log() { paddock_log::Logging::new(config).install(); }\n";

fn good_lib() -> String {
    format!("pub fn app() {{ shell.launch(launch).add_to(builder) }}\n{LOG}")
}

fn ok(tests: Option<&[&str]>, sources: Option<&[String]>) -> Vec<String> {
    let tests: Vec<String> = tests.unwrap_or(&[TEST]).iter().map(|s| s.to_string()).collect();
    let sources: Vec<String> = sources.map(<[String]>::to_vec).unwrap_or_else(|| vec![good_lib()]);
    start_problems(&tests, &sources)
}

#[test]
fn c50_a_start_test_no_own_start_no_own_tauri_setup_and_a_log_pass() {
    assert!(ok(None, None).is_empty());
    assert!(ok(Some(&[TEST_USE]), None).is_empty());
}

#[test]
fn c50_no_start_test_or_one_that_never_looks_at_the_main_window() {
    assert!(ok(Some(&[]), None)[0].contains("no start test"));
    assert_eq!(
        ok(Some(&["// paddock_shell::testing::start(|| x); main_window"]), None).len(),
        1,
        "a comment is no test"
    );
    assert!(ok(Some(&["fn t() { paddock_shell::testing::start(|| x).unwrap(); }"]), None)[0].contains("main_window"));
}

#[test]
fn c50_the_app_opens_its_own_window_also_through_a_use_import_or_create_main() {
    for src in [
        "fn run() { paddock_window::tauri::start(app, &launch)?; }",
        "use paddock_window::tauri::start;\nfn run() { start(app, &launch)?; }",
        "use paddock_window::tauri::{FixedPrefs, start, Windows};",
        "fn f() { paddock_window::tauri::create_main(app)?; }",
        "use paddock_window::tauri::{create_main as main_window};",
    ] {
        let p = ok(None, Some(&[format!("{src}\n{LOG}")]));
        assert_eq!(p.len(), 1, "{src}");
        assert!(p[0].contains("opens its own main window"), "{src}");
    }
    assert!(
        ok(None, Some(&[format!("fn started() {{ let start = 1; }}\n{LOG}")])).is_empty(),
        "another `start` is fine"
    );
}

#[test]
fn c50_a_tauri_setup_of_its_own_overwrites_the_shell_start() {
    let setup = |src: &str| ok(None, Some(&[format!("{src}\n{LOG}")]));
    let own = "fn run() {\n  let b = tauri::Builder::default()\n    .plugin(x)\n    .setup(|app| Ok(()));\n}";
    assert!(setup(own)[0].contains("setup of its own"));
    let after_add_to = "fn run() {\n  let b = shell.launch(l).add_to(tauri::Builder::default())\n    .setup(|app| Ok(()));\n}";
    assert!(setup(after_add_to)[0].contains("setup of its own"), "after add_to");
    let after_app = "fn run() {\n  let b = app(builder, shell, launch, tray::native());\n  let b = b.setup(|app| Ok(()));\n}";
    assert!(setup(after_app)[0].contains("setup of its own"), "after app()");
    let bound = "fn run() {\n  let b = tauri::Builder::default().plugin(x);\n  let c = b.setup(|app| Ok(()));\n}";
    assert!(setup(bound)[0].contains("setup of its own"), "on a binding of a tauri::Builder");
    let other_fn = "fn run() {\n  let builder = tauri::Builder::default().plugin(x);\n}\nfn shell() {\n  let builder = Builder::new(id);\n  builder.setup(|app| Ok(()))\n}";
    assert!(setup(other_fn).is_empty(), "the same name in another function is another binding");
    let shell_setup = "fn shell() { Builder::new(id).setup(move |app| Ok(())) }\nfn run() { let b = tauri::Builder::default().plugin(x); }";
    assert!(setup(shell_setup).is_empty(), "the shell's setup is fine");
    // JavaScript's look-behinds on the bare `app(`: a longer name, a path or a `fn app(` is no builder.
    assert!(setup("fn run() {\n  let b = my_app(x).setup(|a| Ok(()));\n  let c = x::app(y).setup(|a| Ok(()));\n}").is_empty());
    assert!(setup("pub fn app(b: B) -> B { b.setup(|a| Ok(())) }").is_empty());
}

#[test]
fn c50_the_app_installs_paddock_log_itself_or_through_the_shell() {
    assert!(ok(None, Some(&["pub fn app() { shell.add_to(builder) }\n".to_string()]))[0].contains("paddock_log"));
    assert!(
        ok(
            None,
            Some(&["fn run() { let _log = paddock_shell::logging::install(&identity); }\n".to_string()])
        )
        .is_empty()
    );
}

#[test]
fn c50_bad_an_app_on_the_shell_with_the_gaps_and_others_skipped() {
    let d = tree_of(&[
        ("apps/a/app/src-tauri/Cargo.toml", CARGO),
        (
            "apps/a/app/src-tauri/src/lib.rs",
            "fn run() { paddock_window::tauri::start(app, &launch)?; }\n",
        ),
        ("apps/a/app/src-tauri/tests/shell.rs", "fn other() {}\n"),
        ("apps/b/app/src-tauri/Cargo.toml", "[dependencies]\ntauri = \"2\"\n"),
        (
            "apps/b/app/src-tauri/src/lib.rs",
            "fn run() { paddock_window::tauri::start(app, &launch)?; }\n",
        ),
    ]);
    hold("c50-bad", "C50", d.path());
}

#[test]
fn c50_good_once_fixed() {
    let lib = good_lib();
    let d = tree_of(&[
        ("apps/a/app/src-tauri/Cargo.toml", CARGO),
        ("apps/a/app/src-tauri/src/lib.rs", &lib),
        ("apps/a/app/src-tauri/tests/shell.rs", TEST),
    ]);
    hold("c50-good", "C50", d.path());
}

/// The Paddock contract skips C50 (docs/gates.toml `[[not_gated]]`), and this tree has a finding of it, so the root and every app are
/// run with findings allowed.
#[test]
fn live_c50_the_root_and_each_app_run_and_answer_as_the_javascript_did() {
    live_tree_runs("C50", "", "paddock");
    let apps = std::fs::read_dir(crate::check::repo_root().join("apps")).unwrap();
    let mut names: Vec<String> = apps.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    for app in names {
        live_tree_runs("C50", &format!("apps/{app}"), &app);
    }
}

/// ER-33: a source the check lists but cannot read. The JavaScript check read it as empty (here: the start test is gone, an error);
/// the port reports "not measured".
#[cfg(unix)]
#[test]
fn c50_an_unreadable_source_is_not_measured_where_the_javascript_read_it_as_empty() {
    let lib = good_lib();
    let d = crate::ported::tree_of(&[
        ("apps/a/app/src-tauri/Cargo.toml", CARGO),
        ("apps/a/app/src-tauri/src/lib.rs", &lib),
        ("apps/a/app/src-tauri/tests/shell.rs", TEST),
    ]);
    crate::ported::unreadable_or_skip!(d.path(), "apps/a/app/src-tauri/tests/shell.rs");
    crate::ported::blind("c50-blind-source", "C50", d.path());
}

/// C50 runs in the apps line only, as its JavaScript twin did not run in CI at all (docs/gates.toml `[[not_gated]]` C50, user approved
/// 2026-11-23, until Dyno's own window start is fixed, ADR 0029): the port keeps that, and it is not blind there. Run as an app, over
/// the app's own folder, it still finds an app that opens its own main window (positive control, ER-33); the root line does not run it.
#[test]
fn c50_runs_in_the_apps_line_only_and_still_finds_an_app_that_opens_its_own_window() {
    use paddock_dev::check::tree::Tree;
    use paddock_dev::check::{CheckScope, registry, run_checks_in};
    let check = registry().into_iter().find(|c| c.id() == "C50").unwrap();
    assert_eq!(check.scope(), CheckScope::Apps, "C50 stays out of the root conformance line");
    let d = crate::ported::tree_of(&[
        ("app/src-tauri/Cargo.toml", CARGO),
        (
            "app/src-tauri/src/lib.rs",
            "fn run() { paddock_window::tauri::start(app, &launch)?; }\n",
        ),
    ]);
    let tree = Tree::open(d.path());
    let opts = crate::ported::options("C50", d.path(), "dyno");
    let report = run_checks_in(&tree, &opts, &registry()).unwrap().json();
    let own_window = report["findings"].as_array().unwrap().iter().any(|f| {
        f["severity"] == "error"
            && f["file"] == "app/src-tauri/Cargo.toml"
            && f["message"].as_str().unwrap().contains("opens its own main window")
    });
    assert!(own_window, "{report}");
}
