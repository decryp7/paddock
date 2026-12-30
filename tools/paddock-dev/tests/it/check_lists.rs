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
    // The module files whose `generated-mods` regions `check lists` keeps (tools/paddock-dev/src and tests/it/main.rs).
    fn copy_rs(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap().flatten() {
            let (p, t) = (e.path(), to.join(e.file_name()));
            if paddock_testkit::path::is_dir(&p) {
                copy_rs(&p, &t);
            } else if p.extension().is_some_and(|x| x == "rs") {
                std::fs::copy(&p, &t).unwrap();
            }
        }
    }
    let dev = Path::new("tools/paddock-dev");
    copy_rs(&root.join(dev).join("src"), &d.path().join(dev).join("src"));
    copy_rs(&root.join(dev).join("tests/it"), &d.path().join(dev).join("tests/it"));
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
    assert!(
        !before.contains("pub mod c"),
        "the mod lines are committed in src/check/mod.rs, not generated: {before}"
    );
    assert!(
        scan::mod_lines(&checks).unwrap().contains("pub mod c999;"),
        "a new check file is a new mod line"
    );
    assert!(after.contains("Box::new(c999::C999)"), "{after}");
    assert!(
        after.contains("(c999::C999.id(), \"tools/paddock-dev/src/check/c999.rs\")"),
        "{after}"
    );
    // Id order, not text order: c39 before c120 before c999; a helper file (c53_liveness.rs) is no check.
    let at = |s: &str| after.find(&format!("Box::new({s}")).unwrap();
    assert!(at("c39::") < at("c120::") && at("c120::") < at("c999::"), "{after}");
    assert!(!after.contains("c53_liveness") && !after.contains("scan"), "{after}");
    let mods = paddock_dev::cmd_scan::mods_source(&tests, "", &["main"]).unwrap();
    assert!(
        mods.contains("mod check_c120;") && mods.contains("mod check_c999;") && !mods.contains("mod main;"),
        "{mods}"
    );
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
    assert!(!rust.contains(&"C07"), "C07 has a JavaScript module: {rust:?}");
    assert!(rust.contains(&"C39"), "C39 has no JavaScript module: {rust:?}");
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
    let tooling = d.path().join(TOOLING);
    let mut t: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&tooling).unwrap()).unwrap();
    t["allow"].as_array_mut().unwrap().push(serde_json::json!({
        "path": "conformance/src/checks/C998-gone.mjs", "site": "tooling file", "reason": "retired"
    }));
    std::fs::write(&tooling, serde_json::to_string_pretty(&t).unwrap() + "\n").unwrap();
    let contract = d.path().join(CONTRACT);
    let mut c: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&contract).unwrap()).unwrap();
    c["conformance"]["skip"]["C998"] = serde_json::json!("see docs/gates.toml [[not_gated]] C998");
    c["conformance"]["strict"] = serde_json::json!(["C997", "C39"]);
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
    assert!(!skip.contains_key("C998") && skip.contains_key("C07"), "{skip:?}");
    assert_eq!(
        contract["conformance"]["strict"],
        serde_json::json!(["C39"]),
        "a strict id no host runs is dropped, a Rust check stays"
    );
}

/// An id in `conformance.skip` stays skipped when its check moves to this host: the entry stays with its reason, and the id is in neither
/// list of what runs.
#[test]
fn a_skipped_check_that_only_this_host_has_stays_skipped() {
    let js = std::collections::BTreeSet::from(["C07".to_string()]);
    let text = r#"{"conformance": {"skip": {"C07": "a", "C99": "its own job", "C998": "gone"}, "rust": [], "strict": ["C99", "C39"]}}"#;
    let out: serde_json::Value = serde_json::from_str(&lists::contract_text(text, &["C39", "C99"], &js).unwrap()).unwrap();
    assert_eq!(
        out["conformance"],
        serde_json::json!({"skip": {"C07": "a", "C99": "its own job"}, "rust": ["C39"], "strict": ["C39"]})
    );
    // A `skip` in another form is refused: read as "nothing is skipped", it would put every skipped check into `rust`.
    for odd in [r#"["C99"]"#, r#""C99""#, r#"{"C99": true}"#] {
        let text = format!(r#"{{"conformance": {{"skip": {odd}}}}}"#);
        let why = lists::contract_text(&text, &["C99"], &js).unwrap_err();
        assert!(why.contains("conformance/paddock.ci.json: `conformance.skip`"), "{odd}: {why}");
    }
}

/// The day the JavaScript host goes, its folder goes with it. A folder that is missing while the contract still names its checks is a fault.
#[test]
fn without_the_javascript_checks_the_lists_are_written_only_when_the_contract_names_none() {
    let d = copy_of_the_lists();
    let contract = d.path().join(CONTRACT);
    let asks = |only: serde_json::Value| {
        let mut json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&contract).unwrap()).unwrap();
        json["conformance"]["only"] = only;
        std::fs::write(&contract, json.to_string()).unwrap();
    };
    std::fs::remove_dir_all(d.path().join(lists::JS_CHECKS)).unwrap();
    asks(serde_json::json!(["C104"]));
    let said = lists::generate(d.path(), &check::registry()).unwrap_err();
    assert!(
        said.contains("conformance/src/checks is not there") && said.contains("still names checks of it"),
        "{said}"
    );
    asks(serde_json::json!([]));
    let out = lists::generate(d.path(), &check::registry()).unwrap();
    let written: serde_json::Value = serde_json::from_str(&out[0].1).unwrap();
    let rust: Vec<&str> = written["conformance"]["rust"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(
        rust.contains(&"C202") && !rust.contains(&"C99"),
        "C99 stays with its own step: {rust:?}"
    );
    // What can't be listed is not an empty folder. (On Windows a file in a folder's place can read as "not found".)
    #[cfg(unix)]
    {
        std::fs::write(d.path().join(lists::JS_CHECKS), "a file").unwrap();
        let said = lists::generate(d.path(), &check::registry()).unwrap_err();
        assert!(said.contains("cannot read conformance/src/checks"), "{said}");
    }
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

/// "Delete the check" (the five per-check tests that read the reservation folder by its path said it for five checks): every check of the
/// registry has a reservation file, read once through the accessor of the folder `check new-id --reserve` writes. Positive control: an id
/// nobody reserved is not found.
#[test]
fn every_registered_check_has_a_reservation_file() {
    let names = paddock_dev::check_ids::reserved_file_names(&repo_root()).unwrap();
    let missing: Vec<&str> = check::registry()
        .iter()
        .map(|c| c.id())
        // Reservation files exist from C121 on (the older ids were taken before `check new-id --reserve`).
        .filter(|id| id.trim_start_matches('C').parse::<u32>().is_ok_and(|n| n >= 121))
        .filter(|id| {
            !names
                .iter()
                .any(|n| n.starts_with(&format!("{id}-")) || n.starts_with(&format!("{id}.")))
        })
        .collect();
    assert!(missing.is_empty(), "no reservation file in conformance/reserved for: {missing:?}");
    assert!(
        !names.iter().any(|n| n.starts_with("C9999-")),
        "the control: an id nobody reserved has no file"
    );
}
