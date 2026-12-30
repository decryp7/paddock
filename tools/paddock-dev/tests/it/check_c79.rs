//! C79 (binaries that start supervised children call the orphan guardian), ported from the JavaScript host (decision 371): the Rust check
//! against the JavaScript check's answers, on the cases of the JavaScript test and on this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
#[cfg(unix)]
use crate::ported::{blind, unreadable_or_skip};
use crate::ported::{hold, live_tree_sound, tree_of};
use paddock_dev::check::c79::{
    ADOPTING, MainState, bin_paths, calls_first, dev_only, guarded_mains, judge, lock_graph, main_state, reaches,
};
use paddock_dev::check::finding::Severity;
use std::collections::{BTreeSet, HashMap};

const LOCK: &str = r#"version = 4

[[package]]
name = "app"
version = "0.1.0"
dependencies = [
 "mid",
 "serde 1.0.0",
]

[[package]]
name = "mid"
version = "0.1.0"
dependencies = [
 "paddock-proc",
]

[[package]]
name = "paddock-proc"
version = "0.1.0"

[[package]]
name = "plain"
version = "0.1.0"
"#;

const HOOK: &str = "fn main() {\n    paddock_proc::guardian::run_if_requested();\n}\n";
const BARE: &str = "fn main() {}\n";
const TOKIO: &str =
    "#[tokio::main]\nasync fn main() -> anyhow::Result<()> {\n    paddock_proc::guardian::run_if_requested();\n    Ok(())\n}\n";
const APP: &str = "[package]\nname = \"app\"\n";

fn mains_of(files: &[(&str, &str)]) -> Vec<(String, bool, bool)> {
    let names: Vec<String> = files.iter().map(|(p, _)| p.to_string()).collect();
    let read = |p: &str| files.iter().find(|(f, _)| *f == p).map(|(_, t)| t.to_string());
    guarded_mains(&names, &read)
        .into_iter()
        .map(|m| (m.file, m.hooked, m.wrapped))
        .collect()
}

#[test]
fn c79_finds_the_mains_that_reach_paddock_proc_hooked_or_not() {
    let files = [
        ("w/Cargo.lock", LOCK),
        ("w/app/Cargo.toml", APP),
        ("w/app/src/main.rs", HOOK),
        ("w/app/src/bin/tool.rs", BARE),
        ("w/app/src/bin/two/main.rs", BARE),
        ("w/app/tests/it/main.rs", BARE),
        ("w/plain/Cargo.toml", "[package]\nname = \"plain\"\n"),
        ("w/plain/src/main.rs", BARE),
    ];
    assert_eq!(
        mains_of(&files),
        [
            ("w/app/src/main.rs".to_string(), true, false),
            ("w/app/src/bin/tool.rs".to_string(), false, false),
            ("w/app/src/bin/two/main.rs".to_string(), false, false),
        ]
    );
    hold("c79-mains", "C79", tree_of(&files).path());
}

#[test]
fn c79_a_missing_hook_is_an_error_a_wrapped_main_has_its_own_message_and_a_tree_with_none_is_quiet() {
    // The package stands in `b/`: a bare `src/main.rs` would match an entry of the real ADOPTING by its end.
    hold(
        "c79-missing",
        "C79",
        tree_of(&[
            ("Cargo.lock", LOCK),
            ("b/Cargo.toml", APP),
            ("b/src/main.rs", BARE),
            ("b/src/bin/listed.rs", BARE),
            ("b/src/bin/done.rs", HOOK),
        ])
        .path(),
    );
    hold(
        "c79-wrapped",
        "C79",
        tree_of(&[("Cargo.lock", LOCK), ("b/Cargo.toml", APP), ("b/src/main.rs", TOKIO)]).path(),
    );
    hold("c79-nothing", "C79", tree_of(&[("a.txt", "x")]).path());
}

#[test]
fn c79_the_adopting_list_warns_for_a_listed_main_and_errors_for_one_that_already_calls() {
    let files: Vec<(&str, &str)> = vec![
        ("Cargo.lock", LOCK),
        ("Cargo.toml", APP),
        ("src/main.rs", BARE),
        ("src/bin/listed.rs", BARE),
        ("src/bin/done.rs", HOOK),
    ];
    let names: Vec<String> = files.iter().map(|(p, _)| p.to_string()).collect();
    let read = |p: &str| files.iter().find(|(f, _)| *f == p).map(|(_, t)| t.to_string());
    let adopting = [("src/bin/listed.rs", "adopts later"), ("src/bin/done.rs", "adopts later")];
    let (f, mains) = judge(&names, &read, &adopting);
    assert_eq!(mains, 3);
    let by: Vec<(String, Severity)> = f.iter().map(|x| (x.file.clone(), x.severity)).collect();
    assert_eq!(
        by,
        [
            ("src/main.rs".to_string(), Severity::Error),
            ("src/bin/listed.rs".to_string(), Severity::Warn),
            ("src/bin/done.rs".to_string(), Severity::Error),
        ]
    );
    // A listed path from an app folder matches by its end (paths are relative to the checked root).
    let only_main = [("Cargo.lock", LOCK), ("Cargo.toml", APP), ("src/main.rs", BARE)];
    let names: Vec<String> = only_main.iter().map(|(p, _)| p.to_string()).collect();
    let read = |p: &str| only_main.iter().find(|(f, _)| *f == p).map(|(_, t)| t.to_string());
    let (f, _) = judge(&names, &read, &[("apps/x/src/main.rs", "adopts later")]);
    assert_eq!(f.iter().map(|x| x.severity).collect::<Vec<_>>(), [Severity::Warn]);
}

#[test]
fn c79_adopting_names_only_rust_files_with_a_reason() {
    for (file, why) in ADOPTING {
        assert!(file.ends_with(".rs"), "{file}");
        assert!(why.len() > 5, "{file}");
    }
}

#[test]
fn c79_reads_a_cargo_lock_graph_and_follows_it_to_paddock_proc() {
    let g = lock_graph(LOCK);
    assert_eq!(g["app"], ["mid", "serde"]);
    let none = HashMap::new();
    let reach = |n: &str| reaches(&g, n, "paddock-proc", &mut BTreeSet::new(), &none);
    assert!(reach("app") && reach("mid"));
    assert!(!reach("plain") && !reach("serde"));
}

#[test]
fn c79_wants_the_call_as_the_first_statement_of_main_comments_and_strings_aside() {
    assert!(calls_first(HOOK));
    assert!(calls_first(
        "fn main() -> anyhow::Result<()> {\n    // first\n    /* the guard */ paddock_proc::guardian::run_if_requested();\n    Ok(())\n}\n"
    ));
    assert!(
        !calls_first("fn main() {\n    // paddock_proc::guardian::run_if_requested();\n}\n"),
        "a commented-out call"
    );
    assert!(
        !calls_first("fn main() {\n    let s = \"paddock_proc::guardian::run_if_requested();\";\n}\n"),
        "a string"
    );
    assert!(
        !calls_first("fn main() {\n    start_app();\n    paddock_proc::guardian::run_if_requested();\n}\n"),
        "not first"
    );
    assert!(
        !calls_first("fn helper() {\n    paddock_proc::guardian::run_if_requested();\n}\n"),
        "not in main"
    );
}

#[test]
fn c79_also_checks_the_mains_a_manifest_names_with_bin_path_and_skips_a_no_main_target() {
    assert_eq!(
        bin_paths(
            "[package]\nname = \"app\"\n\n[[bin]]\nname = \"x\"\npath = \"tools/x.rs\"\n\n[[bin]]\nname = \"y\"\n\n[dependencies]\npath = \"no\"\n"
        ),
        ["tools/x.rs"]
    );
    let files = [
        ("Cargo.lock", LOCK),
        (
            "Cargo.toml",
            "[package]\nname = \"app\"\n\n[[bin]]\nname = \"x\"\npath = \"tools/x.rs\"\n",
        ),
        ("tools/x.rs", BARE),
        (
            "fuzz/Cargo.toml",
            "[package]\nname = \"app\"\n\n[[bin]]\nname = \"f\"\npath = \"fuzz_targets/f.rs\"\n",
        ),
        (
            "fuzz/fuzz_targets/f.rs",
            "#![no_main]\nlibfuzzer_sys::fuzz_target!(|d: &[u8]| {});\n",
        ),
    ];
    assert_eq!(mains_of(&files), [("tools/x.rs".to_string(), false, false)]);
    hold("c79-bin-path", "C79", tree_of(&files).path());
}

#[test]
fn c79_refuses_an_async_or_attribute_wrapped_main_with_its_own_state() {
    assert_eq!(main_state(TOKIO), MainState::Wrapped);
    assert_eq!(main_state("#[async_std::main]\nasync fn main() {}\n"), MainState::Wrapped);
    assert_eq!(main_state("#[actix_web::main]\npub async fn main() {}\n"), MainState::Wrapped);
    assert_eq!(main_state("async fn main() {}\n"), MainState::Wrapped);
    assert_eq!(
        main_state("// #[tokio::main] once\nfn main() {\n    paddock_proc::guardian::run_if_requested();\n}\n"),
        MainState::Hooked
    );
}

const BENCH_LOCK_TAIL: &str = r#"
[[package]]
name = "bench"
version = "0.1.0"
dependencies = [
 "kit",
 "plain",
]

[[package]]
name = "kit"
version = "0.1.0"
dependencies = [
 "paddock-proc",
]
"#;

// A binary links its normal dependencies, never its dev-dependencies: paddock-bench reached paddock-proc only through its dev-dependency.
#[test]
fn c79_a_package_that_reaches_paddock_proc_only_through_a_dev_dependency_has_no_main_to_guard() {
    let lock = format!("{LOCK}{BENCH_LOCK_TAIL}");
    let dev_manifest = "[package]\nname = \"bench\"\n\n[dependencies]\nplain = \"0.1\"\n\n[dev-dependencies]\nkit = { workspace = true }\n";
    assert_eq!(dev_only(dev_manifest).into_iter().collect::<Vec<_>>(), ["kit"]);
    assert!(mains_of(&[("Cargo.lock", &lock), ("b/Cargo.toml", dev_manifest), ("b/src/main.rs", BARE)]).is_empty());
    hold(
        "c79-dev-only",
        "C79",
        tree_of(&[("Cargo.lock", &lock), ("b/Cargo.toml", dev_manifest), ("b/src/main.rs", BARE)]).path(),
    );
    // The same crate as a normal dependency (also when it is a dev-dependency too, or a target-specific one) still counts.
    for (n, normal) in [
        "[dependencies]\nkit = \"0.1\"\n\n[dev-dependencies]\nkit = { workspace = true }\n",
        "[target.'cfg(unix)'.dependencies]\nkit.workspace = true\n",
    ]
    .into_iter()
    .enumerate()
    {
        let m = format!("[package]\nname = \"bench\"\n\n{normal}");
        assert!(dev_only(&m).is_empty(), "{normal}");
        assert_eq!(
            mains_of(&[("Cargo.lock", &lock), ("b/Cargo.toml", &m), ("b/src/main.rs", BARE)]).len(),
            1,
            "{normal}"
        );
        hold(
            &format!("c79-normal-dep-{n}"),
            "C79",
            tree_of(&[("Cargo.lock", &lock), ("b/Cargo.toml", &m), ("b/src/main.rs", BARE)]).path(),
        );
    }
    // A target-specific dev-dependency is dev-only as well.
    assert_eq!(
        dev_only("[package]\nname = \"bench\"\n[target.'cfg(unix)'.dev-dependencies]\nkit = \"0.1\"\n")
            .into_iter()
            .collect::<Vec<_>>(),
        ["kit"]
    );
}

// The lock lists a workspace member's dev-dependencies with its normal ones, so a member the binary does depend on can reach
// paddock-proc through its own dev-dependency: that path is not linked either.
#[test]
fn c79_a_dependency_that_reaches_paddock_proc_only_through_its_own_dev_dependency_does_not_make_a_main_reach_it() {
    let lock = format!(
        "{LOCK}\n[[package]]\nname = \"bench\"\nversion = \"0.1.0\"\ndependencies = [\n \"lib\",\n]\n\n[[package]]\nname = \"lib\"\nversion = \"0.1.0\"\ndependencies = [\n \"kit\",\n]\n\n[[package]]\nname = \"kit\"\nversion = \"0.1.0\"\ndependencies = [\n \"paddock-proc\",\n]\n"
    );
    let bench = "[package]\nname = \"bench\"\n[dependencies]\nlib = { path = \"../lib\" }\n";
    let dev_lib = "[package]\nname = \"lib\"\n[dev-dependencies]\nkit = { path = \"../kit\" }\n";
    let files = [
        ("Cargo.lock", lock.as_str()),
        ("bench/Cargo.toml", bench),
        ("bench/src/main.rs", BARE),
        ("lib/Cargo.toml", dev_lib),
    ];
    assert!(mains_of(&files).is_empty());
    hold("c79-member-dev-only", "C79", tree_of(&files).path());
    let normal_lib = "[package]\nname = \"lib\"\n[dependencies]\nkit = { path = \"../kit\" }\n";
    let files = [
        ("Cargo.lock", lock.as_str()),
        ("bench/Cargo.toml", bench),
        ("bench/src/main.rs", BARE),
        ("lib/Cargo.toml", normal_lib),
    ];
    assert_eq!(mains_of(&files).len(), 1, "a normal dependency still counts");
    hold("c79-member-normal", "C79", tree_of(&files).path());
}

// ER-33: a lock, manifest or main that is listed but cannot be read is `not measured`: the JavaScript check read it as empty (no graph, no
// package), skipped the main and passed. Recorded in recorded/<case>.json.
#[cfg(unix)]
fn blind_case(case: &str, path: &str) {
    let d = tree_of(&[("Cargo.lock", LOCK), ("Cargo.toml", APP), ("src/main.rs", BARE)]);
    unreadable_or_skip!(d.path(), path);
    blind(case, "C79", d.path());
}

#[cfg(unix)]
#[test]
fn c79_an_unreadable_lock_is_not_measured_not_a_main_that_reaches_nothing() {
    blind_case("c79-blind-unreadable-lock", "Cargo.lock");
}

#[cfg(unix)]
#[test]
fn c79_an_unreadable_manifest_is_not_measured_not_a_main_without_a_package() {
    blind_case("c79-blind-unreadable-manifest", "Cargo.toml");
}

#[cfg(unix)]
#[test]
fn c79_an_unreadable_main_is_not_measured_not_an_unhooked_one() {
    blind_case("c79-blind-unreadable-main", "src/main.rs");
}

#[test]
fn live_c79_tree_run_is_sound() {
    live_tree_sound("C79");
}
