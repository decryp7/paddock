//! C34 (sidecars implement --self-test and CI starts them from the bundle), ported from the JavaScript host (decision 371): the Rust
//! check against the JavaScript check's answers, on the cases of the JavaScript test and on this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
#[cfg(unix)]
use crate::ported::{blind_at, unreadable_or_skip};
use crate::ported::{hold, live_tree_sound, tree_of};

const CONF: &str = "app/src-tauri/tauri.conf.json";
const CONF_SVC: &str = r#"{"productName":"Demo","version":"1.0.0","bundle":{"externalBin":["binaries/svc"]}}"#;
const DECLARED: &str = r#"{"app":"demo","sidecars":[{"name":"svc","args":["--self-test"]}]}"#;
const NONE_DECLARED: &str = r#"{"app":"demo","sidecars":[]}"#;
const SVC_TOML: &str = "[package]\nname = \"svc\"\n";

#[test]
fn c34_declared_and_the_crate_handles_the_flag_either_way_passes() {
    let handle = "fn main() { if let Some(c) = paddock_proc::self_test::handle(\"svc\", \"1\", &[]) { std::process::exit(c) } }";
    hold(
        "c34-handle",
        "C34",
        tree_of(&[
            (CONF, CONF_SVC),
            ("paddock.conformance.json", DECLARED),
            ("crates/svc/Cargo.toml", SVC_TOML),
            ("crates/svc/src/main.rs", handle),
        ])
        .path(),
    );
    let own = "fn main() { if args.first() == Some(\"--self-test\") {} }";
    hold(
        "c34-own-flag",
        "C34",
        tree_of(&[
            (CONF, CONF_SVC),
            ("paddock.conformance.json", DECLARED),
            ("crates/svc/Cargo.toml", SVC_TOML),
            ("crates/svc/src/main.rs", own),
        ])
        .path(),
    );
}

#[test]
fn c34_not_declared_for_ci_and_not_implemented_are_errors() {
    hold(
        "c34-not-declared",
        "C34",
        tree_of(&[
            (CONF, CONF_SVC),
            ("paddock.conformance.json", NONE_DECLARED),
            ("crates/svc/Cargo.toml", SVC_TOML),
            ("crates/svc/src/main.rs", "fn main() { self_test() }"),
        ])
        .path(),
    );
    hold(
        "c34-not-implemented",
        "C34",
        tree_of(&[
            (CONF, CONF_SVC),
            ("paddock.conformance.json", DECLARED),
            ("crates/svc/Cargo.toml", SVC_TOML),
            ("crates/svc/src/main.rs", "fn main() { run() }"),
        ])
        .path(),
    );
}

#[test]
fn c34_a_bin_table_is_found_a_missing_crate_warns_and_no_sidecars_is_fine() {
    let bin = "[package]\nname = \"worker-crate\"\n[[bin]]\nname = \"svc\"\npath = \"src/main.rs\"\n";
    hold(
        "c34-bin-table",
        "C34",
        tree_of(&[
            (CONF, CONF_SVC),
            ("paddock.conformance.json", DECLARED),
            ("crates/worker/Cargo.toml", bin),
            ("crates/worker/src/main.rs", "fn main() { self_test::handle() }"),
        ])
        .path(),
    );
    hold(
        "c34-missing-crate",
        "C34",
        tree_of(&[(CONF, CONF_SVC), ("paddock.conformance.json", DECLARED)]).path(),
    );
    hold("c34-no-sidecars", "C34", tree_of(&[(CONF, r#"{"version":"1.0.0"}"#)]).path());
}

// ER-33: a config that is not JSON, or a manifest or source that cannot be read, is `not measured`: the JavaScript check took the config for
// one without sidecars (a pass) and an unreadable source for one without the flag. Recorded in recorded/<case>.json.
#[cfg(unix)]
#[test]
fn c34_a_tauri_config_that_is_not_json_is_not_measured_not_a_config_without_sidecars() {
    let d = tree_of(&[(CONF, "{ nope"), ("paddock.conformance.json", DECLARED)]);
    blind_at("c34-blind-config-not-json", "C34", d.path());
}

#[cfg(unix)]
#[test]
fn c34_an_unreadable_source_is_not_measured_not_a_missing_flag() {
    let d = tree_of(&[
        (CONF, CONF_SVC),
        ("paddock.conformance.json", DECLARED),
        ("crates/svc/Cargo.toml", SVC_TOML),
        ("crates/svc/src/main.rs", "fn main() { self_test() }"),
    ]);
    unreadable_or_skip!(d.path(), "crates/svc/src/main.rs");
    blind_at("c34-blind-unreadable-source", "C34", d.path());
}

#[cfg(unix)]
#[test]
fn c34_an_unreadable_crate_manifest_is_not_measured_not_a_missing_crate() {
    let d = tree_of(&[
        (CONF, CONF_SVC),
        ("paddock.conformance.json", DECLARED),
        ("crates/svc/Cargo.toml", SVC_TOML),
        ("crates/svc/src/main.rs", "fn main() { self_test() }"),
    ]);
    unreadable_or_skip!(d.path(), "crates/svc/Cargo.toml");
    blind_at("c34-blind-unreadable-manifest", "C34", d.path());
}

#[test]
fn live_c34_tree_run_is_sound() {
    live_tree_sound("C34");
}
