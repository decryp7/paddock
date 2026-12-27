//! C203 (a test writes a program with `write_program`, roadmap 1821): what it finds and what it leaves alone, its place in the lists, and
//! this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::check::{LIVE_STALL, repo_root};
use paddock_dev::check::c203::scan;
use paddock_dev::check::tree::Tree;
use paddock_dev::check::{RunOptions, registry, run_checks_in};

const WRITTEN: &str = "    std::fs::write(&p, text).unwrap();\n";
const MAY_RUN: &str = "    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();\n";

fn in_a_test(body: &str) -> Vec<usize> {
    scan(&format!("fn t() {{\n{body}}}\n"), true).unwrap()
}

#[test]
fn c203_finds_each_way_to_write_a_program_in_its_place() {
    let bound = "    let mode = Permissions::from_mode(0o755);\n    fs::set_permissions(&p, mode).unwrap();\n";
    let looped = "    for x in [&p, &q] {\n        fs::set_permissions(x, from_mode(0o700)).unwrap();\n    }\n";
    for (body, line) in [
        (format!("{WRITTEN}{MAY_RUN}"), 3),
        (format!("    fs::copy(&from, &p).unwrap();\n{MAY_RUN}"), 3),
        (format!("    let f = std::fs::File::create(&p).unwrap();\n{MAY_RUN}"), 3),
        (format!("{WRITTEN}{bound}"), 4),
        (format!("{WRITTEN}{looped}"), 4),
        (
            "    fs::write(d.join(\"x\"), t);\n    fs::set_permissions(d.join(\"x\"), from_mode(0o111));\n".into(),
            3,
        ),
    ] {
        assert_eq!(in_a_test(&body), [line], "{body}");
    }
}

#[test]
fn c203_leaves_folders_plain_files_and_product_code_alone() {
    let readable = MAY_RUN.replace("0o755", "0o644");
    let written_from = format!("    fs::copy(&p, &there).unwrap();\n{MAY_RUN}");
    for body in [MAY_RUN, &format!("{WRITTEN}{readable}"), &written_from] {
        assert!(in_a_test(body).is_empty(), "{body}");
    }
    let both = format!("{WRITTEN}{MAY_RUN}");
    assert!(scan(&format!("fn f() {{\n{both}}}\n"), false).unwrap().is_empty(), "product code");
    assert_eq!(
        scan(&format!("#[test]\nfn f() {{\n{both}}}\n"), false).unwrap(),
        [4],
        "a test beside it"
    );
    assert!(scan("fn (", true).is_err(), "what can't be read is not taken for clean");
}

/// Without its entry in the contract, no job of CI would run it.
#[test]
fn c203_is_registered_and_listed() {
    assert!(registry().iter().any(|c| c.id() == "C203"), "C203 is not in the registry");
    let ci = std::fs::read_to_string(repo_root().join("conformance/paddock.ci.json")).unwrap();
    let v: serde_json::Value = serde_json::from_str(&ci).unwrap();
    assert!(
        v["conformance"]["rust"].to_string().contains("C203"),
        "C203 is not in conformance.rust"
    );
}

#[test]
fn live_c203_every_program_of_a_test_appears_whole() {
    let root = repo_root();
    let options = RunOptions {
        root: root.clone(),
        config: paddock_dev::check::config::Config::bare("paddock"),
        scope: None,
        only: Some(vec!["C203".into()]),
        files: None,
        today: "2026-12-27".into(),
        base_ref: Some("origin/main".into()),
        ci: Some(false),
        main_run: false,
    };
    let r = paddock_testkit::guarded("C203 over the live tree", LIVE_STALL, move |progress| {
        let tree = Tree::open(&root).with_progress(move || progress.tick());
        run_checks_in(&tree, &options, &registry()).unwrap()
    });
    assert_eq!((r.errors(), r.warnings()), (0, 0), "{:?}", r.findings);
    let record = &r.runs.iter().find(|x| x.record.check == "C203").expect("a run record").record;
    assert!(record.control, "the control found its planted place");
}
