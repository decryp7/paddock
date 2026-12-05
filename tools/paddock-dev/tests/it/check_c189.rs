//! C189 (an app test that reads a file outside its app declares it in `textAudits`, decision 270): fixture trees, a positive control, the
//! scanner's shapes, the registry and this working tree. Rust only: no JavaScript twin.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::check::{LIVE_STALL, repo_root};
use paddock_dev::check::tree::Tree;
use paddock_dev::check::{RunOptions, registry, run_checks, run_checks_in};
use std::path::Path;

fn options(root: &Path) -> RunOptions {
    RunOptions {
        root: root.to_path_buf(),
        config: paddock_dev::check::config::Config::bare("fixture"),
        scope: None,
        only: Some(vec!["C189".into()]),
        files: None,
        today: "2026-12-05".into(),
        base_ref: Some("origin/main".into()),
        ci: Some(false),
    }
}

fn tree_of(files: &[(&str, &str)]) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    for (rel, text) in files {
        let to = d.path().join(rel);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, text).unwrap();
    }
    d
}

/// The findings of a fixture tree as (file, line), and its error and warning counts.
fn found(files: &[(&str, &str)]) -> (Vec<(String, usize)>, usize, usize) {
    let tree = tree_of(files);
    let r = run_checks(&options(tree.path()), &registry()).unwrap();
    let got = r.findings.iter().map(|f| (f.file.clone(), f.line)).collect();
    (got, r.errors(), r.warnings())
}

const TEST_READ: &str = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn reads_shared() {\n        let _ = include_str!(\"../../../../../crates/z/src/z.rs\");\n    }\n}\n";
const CRATE: (&str, &str) = ("apps/a/crates/c/Cargo.toml", "");
const LIB: &str = "apps/a/crates/c/src/lib.rs";

/// The failing shape: Pitwall's test reads `crates/..` text and nothing declares it. Report-only: a warning, never an error.
#[test]
fn c189_flags_an_undeclared_outside_read_and_the_declaration_clears_it() {
    let (got, errors, warnings) = found(&[CRATE, (LIB, TEST_READ)]);
    assert_eq!(got, vec![(LIB.to_string(), 5)]);
    assert_eq!((errors, warnings), (0, 1));
    // The declaration removed is the red above; the declaration back is green (a glob covers it).
    let contract = "{\"textAudits\": [{\"package\": \"c\", \"test\": \"tests::reads_shared\", \"reads\": [\"crates/z/**/*.rs\"]}]}";
    let (got, _, _) = found(&[CRATE, (LIB, TEST_READ), ("apps/a/paddock.ci.json", contract)]);
    assert!(got.is_empty(), "{got:?}");
}

/// A declaration that names a test no function has is a finding at the contract: a stale entry never reads as covered.
#[test]
fn c189_flags_a_declaration_of_a_test_that_does_not_exist() {
    let contract = "{\"textAudits\": [{\"package\": \"c\", \"test\": \"tests::gone\", \"reads\": [\"crates/z/**/*.rs\"]}]}";
    let (got, _, _) = found(&[CRATE, (LIB, TEST_READ), ("apps/a/paddock.ci.json", contract)]);
    assert_eq!(got, vec![("apps/a/paddock.ci.json".to_string(), 1)]);
}

/// A malformed `textAudits` is a finding, not "no declaration".
#[test]
fn c189_reports_a_malformed_declaration() {
    let (got, _, _) = found(&[
        CRATE,
        (LIB, "pub fn f() {}\n"),
        ("apps/a/paddock.ci.json", "{\"textAudits\": [{\"test\": \"t\"}]}"),
    ]);
    assert_eq!(got, vec![("apps/a/paddock.ci.json".to_string(), 1)]);
}

/// Production code, a read inside the app and a read by a foundation crate's test are not findings.
#[test]
fn c189_does_not_read_production_code_or_the_apps_own_files() {
    let prod = "pub const L: &str = include_str!(\"../../../../../LICENSE\");\n#[cfg(test)]\nmod t {\n    #[test]\n    fn own() { let _ = include_str!(\"../Cargo.toml\"); }\n}\n";
    let (got, _, _) = found(&[CRATE, (LIB, prod)]);
    assert!(got.is_empty(), "{got:?}");
    // A foundation crate's test is not an app's (the graph keeps the foundation active), so a crate file beside an app file is not read.
    let (got, _, _) = found(&[CRATE, (LIB, prod), ("crates/c/Cargo.toml", ""), ("crates/c/src/lib.rs", TEST_READ)]);
    assert!(got.is_empty(), "only apps are read: {got:?}");
}

/// The positive control (ER-33): the host ran the check over its planted tree and it saw the planted sites.
#[test]
fn c189_control_sees_a_builder() {
    let tree = tree_of(&[CRATE, (LIB, "pub fn f() {}\n")]);
    let r = run_checks(&options(tree.path()), &registry()).unwrap();
    let record = &r.runs.iter().find(|x| x.record.check == "C189").expect("a run record").record;
    assert!(record.control, "the control found its planted sites");
}

/// "Delete the check": it is in the registry, reserved, and listed in the conformance contract; removing it fails here.
#[test]
fn c189_is_registered_reserved_and_listed() {
    assert!(registry().iter().any(|c| c.id() == "C189"), "C189 is not in the registry");
    let root = repo_root();
    assert!(
        std::fs::read_dir(root.join("conformance/reserved")).unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("C189-"))
    );
    let ci = std::fs::read_to_string(root.join("conformance/paddock.ci.json")).unwrap();
    let v: serde_json::Value = serde_json::from_str(&ci).unwrap();
    assert!(
        v["conformance"]["rust"].to_string().contains("C189"),
        "C189 is not in conformance.rust"
    );
}

/// This working tree: the check runs over every app and blocks nothing (report-only). It must report no undeclared read: the real list
/// of tests that read outside their app is declared in the contracts (ER-33: a list that cannot be seen is not a pass).
#[test]
fn live_c189_the_real_tree_declares_every_outside_read() {
    let root = repo_root();
    let r = paddock_testkit::guarded("the Rust C189 over the live tree", LIVE_STALL, {
        let root = root.clone();
        move |progress| {
            let tree = Tree::open(&root).with_progress(move || progress.tick());
            run_checks_in(&tree, &options(&root), &registry()).unwrap()
        }
    });
    for f in &r.findings {
        println!("C189 {}:{}: {}", f.file, f.line, f.message);
    }
    assert_eq!(r.errors(), 0, "report-only: {:?}", r.findings);
    assert_eq!(r.warnings(), 0, "every outside read is declared: {:?}", r.findings);
}

/// The scanner on single files.
mod scan_shapes {
    use paddock_dev::check::c189::scan;

    fn got(text: &str) -> Vec<(usize, String)> {
        scan(text, "apps/a/crates/c/src/lib.rs", "apps/a/crates/c", false)
            .0
            .into_iter()
            .map(|s| (s.line, s.path))
            .collect()
    }

    #[test]
    fn a_manifest_dir_join_and_a_bare_dotted_literal_resolve_from_the_package() {
        let t = "#[test]\nfn f() {\n    let _ = std::path::Path::new(env!(\"CARGO_MANIFEST_DIR\")).join(\"../../../../a/b.txt\");\n    let _ = std::fs::read_to_string(\"../../../x.toml\");\n}\n";
        assert_eq!(got(t), vec![(3, "a/b.txt".to_string()), (4, "apps/x.toml".to_string())]);
    }

    #[test]
    fn a_literal_without_dots_a_path_inside_the_app_and_a_climb_above_the_root_are_not_reads() {
        assert!(got("#[test]\nfn f() {\n    let _ = std::fs::read(\"tests/fixtures/a.json\");\n}\n").is_empty());
        assert!(got("#[test]\nfn f() {\n    let _ = std::fs::read(\"../../samples/a\");\n}\n").is_empty());
        assert!(got("#[test]\nfn f() {\n    let _ = std::fs::read(\"../../../../../../../x\");\n}\n").is_empty());
    }

    #[test]
    fn a_const_in_a_test_module_is_read_and_a_helper_root_is_a_read_of_the_folder() {
        let t = "#[cfg(test)]\nmod t {\n    const A: &str = include_str!(\"../../../../../crates/p/q.txt\");\n    fn root() -> std::path::PathBuf {\n        std::path::PathBuf::from(env!(\"CARGO_MANIFEST_DIR\")).join(\"../../../..\")\n    }\n}\n";
        assert_eq!(got(t), vec![(3, "crates/p/q.txt".to_string()), (5, String::new())]);
    }

    #[test]
    fn a_literal_that_is_not_a_path_argument_is_not_a_read() {
        // A symlink target in an archive and a list of cases: Spotter's installer test names `../../../..` and is no file read.
        let t = "#[test]\nfn f() {\n    for bad in [\"../../../..\", \"../../../../etc\"] {\n        make(bad);\n    }\n}\n";
        assert!(got(t).is_empty());
    }

    #[test]
    fn a_concat_of_the_manifest_dir_and_a_dotted_piece_is_a_read() {
        let t = "#[test]\nfn f() {\n    let _ = concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/../../../../docs/x.md\");\n}\n";
        assert_eq!(got(t), vec![(3, "docs/x.md".to_string())]);
    }

    #[test]
    fn a_file_that_does_not_parse_has_no_site() {
        assert!(got("fn f( {\n include_str!(").is_empty());
    }
}
