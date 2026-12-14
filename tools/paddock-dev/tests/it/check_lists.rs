//! The lists that name the Rust host's checks are generated from the checks' own declarations (user decision, 2026-11-28, ER-40): the
//! registry and the test module lines by build.rs (`check::scan`), `conformance.rust` and the README table by `./dev check lists`
//! (`check::lists`). A new check is one file with its declaration; these tests hold that, the stale-list error and the byte-exact
//! round trip of the committed lists.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::check::repo_root;
use paddock_dev::check::lists::{self, CONTRACT, README, TOOLING};
use paddock_dev::check::record::Precondition;
use paddock_dev::check::{self, Check, CheckOutput, CheckScope, Control, Ctx, Mode, Origin, scan};
use std::path::Path;

/// A check that exists only as its declaration: no logic beyond what the trait needs.
struct Declared;

impl Check for Declared {
    fn id(&self) -> &'static str {
        "C999"
    }
    fn rule(&self) -> u32 {
        1
    }
    fn title(&self) -> &'static str {
        "a new | check declared once"
    }
    fn scope(&self) -> CheckScope {
        CheckScope::Root
    }
    fn mode(&self) -> Mode {
        Mode::ReportOnly
    }
    fn origin(&self) -> Origin {
        Origin::BornInRust
    }
    fn control(&self) -> Control {
        Control {
            files: vec![],
            expect: vec![],
        }
    }
    fn run(&self, _: &Ctx) -> CheckOutput {
        CheckOutput {
            findings: vec![],
            probes: 0,
            completed: true,
            precondition: Precondition {
                met: true,
                detail: "x".into(),
            },
        }
    }
}

/// A folder with copies of the committed lists and the JavaScript module names, as `generate` reads them.
fn copy_of_the_lists() -> tempfile::TempDir {
    let root = repo_root();
    let d = tempfile::tempdir().unwrap();
    for p in [CONTRACT, README] {
        let to = d.path().join(p);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::copy(root.join(p), to).unwrap();
    }
    // The allow-list of tooling files: one entry, for a file the copy has (the real entries name files of the whole repository).
    std::fs::write(
        d.path().join(TOOLING),
        "{\n  \"review_by\": \"2026-12-26\",\n  \"allow\": [\n    {\n      \"path\": \"conformance/README.md\",\n      \"site\": \"tooling file\",\n      \"reason\": \"kept\"\n    }\n  ]\n}\n",
    )
    .unwrap();
    let js = d.path().join(lists::JS_CHECKS);
    std::fs::create_dir_all(&js).unwrap();
    for id in lists::js_module_ids(&root).unwrap() {
        std::fs::write(js.join(format!("{id}-x.mjs")), "").unwrap();
    }
    d
}

fn touch(dir: &Path, name: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join(name), "").unwrap();
}

/// A new check file with only its declaration reaches the registry source, the sources list and the test module lines, with no other
/// file edited.
#[test]
fn a_new_check_file_reaches_the_registry_and_the_test_module_lines() {
    let d = tempfile::tempdir().unwrap();
    let (checks, tests) = (d.path().join("src/check"), d.path().join("tests/it"));
    for f in ["c39.rs", "c120.rs", "c53_liveness.rs", "mod.rs", "scan.rs"] {
        touch(&checks, f);
    }
    for f in ["check_c120.rs", "check_engine.rs", "main.rs"] {
        touch(&tests, f);
    }
    let before = scan::registry_source(&checks).unwrap();
    assert!(!before.contains("c999"), "{before}");
    touch(&checks, "c999.rs");
    touch(&tests, "check_c999.rs");
    let after = scan::registry_source(&checks).unwrap();
    assert!(after.contains("pub mod c999;") && after.contains("Box::new(c999::C999)"), "{after}");
    assert!(
        after.contains("(c999::C999.id(), \"tools/paddock-dev/src/check/c999.rs\")"),
        "{after}"
    );
    // Id order, not text order: c39 before c120 before c999; a helper file (c53_liveness.rs) is no check.
    let at = |s: &str| after.find(&format!("Box::new({s}")).unwrap();
    assert!(at("c39::") < at("c120::") && at("c120::") < at("c999::"), "{after}");
    assert!(!after.contains("c53_liveness") && !after.contains("scan"), "{after}");
    let mods = scan::test_mods_source(&tests).unwrap();
    assert!(
        mods.contains("mod check_c120;") && mods.contains("mod check_c999;") && !mods.contains("check_engine"),
        "{mods}"
    );
}

/// A check whose id keeps a leading zero (`C06`) is the file `c06.rs`: its module is `c06` and its struct `C06`, in id order by value
/// (C06 before C39), and its test module `check_c06`. Read as a number it became `mod c6;`, a file that does not exist.
#[test]
fn a_zero_padded_check_file_keeps_its_name() {
    let d = tempfile::tempdir().unwrap();
    let (checks, tests) = (d.path().join("src/check"), d.path().join("tests/it"));
    for f in ["c39.rs", "c06.rs", "c120.rs"] {
        touch(&checks, f);
    }
    touch(&tests, "check_c06.rs");
    let reg = scan::registry_source(&checks).unwrap();
    assert!(
        reg.contains("pub mod c06;") && reg.contains("Box::new(c06::C06)") && !reg.contains("c6;"),
        "{reg}"
    );
    let at = |s: &str| reg.find(&format!("Box::new({s}")).unwrap();
    assert!(at("c06::") < at("c39::") && at("c39::") < at("c120::"), "{reg}");
    assert!(scan::test_mods_source(&tests).unwrap().contains("mod check_c06;"));
}

/// The same new check reaches the two committed lists through `generate` once it is in the registry; a check with a JavaScript module
/// is not in `conformance.rust`.
#[test]
fn a_new_check_declaration_reaches_conformance_rust_and_the_readme_table() {
    let d = copy_of_the_lists();
    let mut registry = check::registry();
    registry.push(Box::new(Declared));
    let out = lists::generate(d.path(), &registry).unwrap();
    let contract: serde_json::Value = serde_json::from_str(&out[0].1).unwrap();
    let rust: Vec<&str> = contract["conformance"]["rust"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(rust.last(), Some(&"C999"), "{rust:?}");
    // The examples are picked from the lists at run time, never typed (user decision 396): a check that the JavaScript host runs
    // (`conformance.only`, with its module) and one of the registry with no module.
    let js = lists::js_module_ids(&repo_root()).unwrap();
    let only: Vec<String> = serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(repo_root().join(CONTRACT)).unwrap())
        .unwrap()["conformance"]["only"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect();
    let with_module = only
        .iter()
        .find(|id| js.contains(id.as_str()))
        .expect("a check of conformance.only with a JavaScript module");
    assert!(
        !rust.contains(&with_module.as_str()),
        "{with_module} has a JavaScript module: {rust:?}"
    );
    let without = registry
        .iter()
        .map(|c| c.id())
        .find(|id| !js.contains(*id))
        .expect("a registry check with no JavaScript module");
    assert!(rust.contains(&without), "{without} has no JavaScript module: {rust:?}");
    let row = out[1]
        .1
        .lines()
        .find(|l| l.starts_with("| C999 |"))
        .expect("a README row for the new check");
    assert_eq!(
        row,
        "| C999 | a new \\| check declared once | root | report-only | all | born in Rust |"
    );
}

/// The committed lists are what the generator writes, byte for byte (the JSON round trip keeps the file's own formatting), so
/// `./dev gen check` is quiet on a clean tree.
#[test]
fn the_committed_lists_are_what_the_generator_writes() {
    let root = repo_root();
    for (path, want) in lists::generate(&root, &check::registry()).unwrap() {
        let have = std::fs::read_to_string(root.join(path)).unwrap();
        assert!(
            have == want,
            "{path} is stale: run `./dev check lists`; {:?}",
            lists::line_diff(&have, &want)
        );
    }
}

/// Positive control (ER-33): `--check` goes red on a stale README and on a stale contract, names the file, and writing makes it quiet.
#[test]
fn check_flags_a_stale_list_and_regenerating_fixes_it() {
    let d = copy_of_the_lists();
    let root = Some(d.path().to_path_buf());
    assert!(
        lists::command(root.clone(), true).is_ok(),
        "the copy of the committed lists is current"
    );
    let readme = d.path().join(README);
    let text = std::fs::read_to_string(&readme).unwrap();
    std::fs::write(&readme, text.replace("| C183 |", "| C18X |")).unwrap();
    let contract = d.path().join(CONTRACT);
    let text = std::fs::read_to_string(&contract).unwrap();
    std::fs::write(&contract, text.replace("\"C183\"", "\"C18X\"")).unwrap();
    let err = lists::command(root.clone(), true).expect_err("a stale list must fail --check");
    let said = err.text();
    assert!(
        said.contains(README) && said.contains(CONTRACT) && said.contains("./dev check lists"),
        "{said}"
    );
    assert!(
        std::fs::read_to_string(&readme).unwrap().contains("| C18X |"),
        "--check changes nothing"
    );
    lists::command_with(root.clone(), false, false).unwrap();
    assert!(std::fs::read_to_string(&readme).unwrap().contains("| C183 |"));
    assert!(lists::command(root, true).is_ok(), "after writing, the lists are current");
}

/// Writing is refused in a CI run, whatever the environment the test inherited (the input is passed in, ER-47), and refuses before it
/// touches a file.
#[test]
fn writing_is_refused_in_ci_and_changes_nothing() {
    let d = copy_of_the_lists();
    let readme = d.path().join(README);
    let text = std::fs::read_to_string(&readme).unwrap().replace("| C183 |", "| C18X |");
    std::fs::write(&readme, &text).unwrap();
    let err = lists::command_with(Some(d.path().to_path_buf()), false, true).expect_err("CI must refuse a rewrite");
    assert!(err.text().contains("CI=true") && err.text().contains("--check"), "{}", err.text());
    assert_eq!(std::fs::read_to_string(&readme).unwrap(), text);
    assert!(
        lists::command_with(Some(d.path().to_path_buf()), true, true).is_err(),
        "--check still runs in CI, and finds the stale row"
    );
}

/// Missing markers or a contract without `conformance` are errors that name the file, never a silent pass.
#[test]
fn a_list_that_cannot_be_written_is_an_error_naming_the_file() {
    let e = lists::readme_text("no markers here\n", &[]).unwrap_err();
    assert!(e.contains(README) && e.contains("rust-checks:begin"), "{e}");
    let e = lists::contract_text("{\"x\": 1}", &["C1"], &Default::default()).unwrap_err();
    assert!(e.contains(CONTRACT) && e.contains("conformance"), "{e}");
}

/// Every check declares its origin once: a check with a JavaScript module is `Ported`, and one without is `BornInRust` or has recorded
/// JavaScript answers (the parity test in `check_engine.rs`); here, only that nothing is both.
#[test]
fn no_check_is_born_in_rust_and_has_a_javascript_module() {
    let js = lists::js_module_ids(&repo_root()).unwrap();
    for c in check::registry() {
        assert!(
            !(c.origin() == Origin::BornInRust && js.contains(c.id())),
            "{} has a JavaScript module, so it was not born in Rust: drop `fn origin` from its impl",
            c.id()
        );
    }
}

/// What a retired check leaves behind is written by `./dev check lists` and by nothing else (user decision 404, ER-40): the entry of
/// the tooling allow-list for its file, its id in `conformance.skip`, its id in `conformance.strict`. A check that still runs keeps its
/// entries, and the list never gains one.
#[test]
fn a_retired_check_leaves_no_entry_in_the_tooling_list_skip_or_strict() {
    let d = copy_of_the_lists();
    // The checks that must stay are picked from the lists at run time, never typed (user decision 396): a check that only the Rust host
    // runs, and an entry of `conformance.skip` that the generator keeps.
    let kept = {
        let out: std::collections::BTreeMap<_, _> = lists::generate(d.path(), &check::registry()).unwrap().into_iter().collect();
        let c: serde_json::Value = serde_json::from_str(&out[CONTRACT]).unwrap();
        let rust_id = c["conformance"]["rust"][0].as_str().unwrap().to_string();
        let skip_id = c["conformance"]["skip"].as_object().unwrap().keys().next().unwrap().clone();
        (rust_id, skip_id)
    };
    let (rust_id, skip_id) = kept;
    let tooling = d.path().join(TOOLING);
    let mut t: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&tooling).unwrap()).unwrap();
    t["allow"].as_array_mut().unwrap().push(serde_json::json!({
        "path": "conformance/src/checks/C998-gone.mjs", "site": "tooling file", "reason": "retired"
    }));
    std::fs::write(&tooling, serde_json::to_string_pretty(&t).unwrap() + "\n").unwrap();
    let contract = d.path().join(CONTRACT);
    let mut c: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&contract).unwrap()).unwrap();
    c["conformance"]["skip"]["C998"] = serde_json::json!("see docs/gates.toml [[not_gated]] C998");
    c["conformance"]["strict"] = serde_json::json!(["C997", rust_id]);
    std::fs::write(&contract, serde_json::to_string_pretty(&c).unwrap() + "\n").unwrap();
    let out: std::collections::BTreeMap<_, _> = lists::generate(d.path(), &check::registry()).unwrap().into_iter().collect();
    let tooling: serde_json::Value = serde_json::from_str(&out[TOOLING]).unwrap();
    let paths: Vec<&str> = tooling["allow"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["path"].as_str().unwrap())
        .collect();
    assert_eq!(
        paths,
        ["conformance/README.md"],
        "the entry of a file that is gone is dropped, the other stays"
    );
    let contract: serde_json::Value = serde_json::from_str(&out[CONTRACT]).unwrap();
    let skip = contract["conformance"]["skip"].as_object().unwrap();
    assert!(!skip.contains_key("C998") && skip.contains_key(&skip_id), "{skip:?}");
    assert_eq!(
        contract["conformance"]["strict"],
        serde_json::json!([rust_id]),
        "a strict id no host runs is dropped, a Rust check stays"
    );
}

/// Positive control (ER-33): a hand edit of a derived list is flagged by `--check` (`./dev gen check`), names the file and the command,
/// and changes nothing; writing restores it.
#[test]
fn a_hand_edit_of_the_tooling_list_is_flagged() {
    let d = copy_of_the_lists();
    let root = Some(d.path().to_path_buf());
    assert!(lists::command(root.clone(), true).is_ok(), "the copy is current");
    let tooling = d.path().join(TOOLING);
    let mut t: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&tooling).unwrap()).unwrap();
    t["allow"].as_array_mut().unwrap().push(serde_json::json!({
        "path": "conformance/src/checks/C998-gone.mjs", "site": "tooling file", "reason": "left by hand"
    }));
    let edited = serde_json::to_string_pretty(&t).unwrap() + "\n";
    std::fs::write(&tooling, &edited).unwrap();
    let said = lists::command(root.clone(), true)
        .expect_err("a hand-edited list must fail --check")
        .text();
    assert!(said.contains(TOOLING) && said.contains("./dev check lists"), "{said}");
    assert_eq!(std::fs::read_to_string(&tooling).unwrap(), edited, "--check changes nothing");
    lists::command_with(root.clone(), false, false).unwrap();
    assert!(!std::fs::read_to_string(&tooling).unwrap().contains("C998-gone"));
    assert!(lists::command(root, true).is_ok());
}
