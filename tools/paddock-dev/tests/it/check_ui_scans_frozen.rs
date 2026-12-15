//! The real-tree golden of the 11 UI-scan checks (C33, C43, C45, C48, C50, C51, C61, C136, C137, C138, C156; WP-14 of the Rust tooling
//! plan), ported from the JavaScript host (decision 371): `tests/fixtures/check/ui-scans-tree.json` holds the files of this repository
//! those checks read (each file once, by repository path) and, for the root and each app as its own tree, the answer the JavaScript host
//! gave over them at the port's base (d08b5a8a9). It was made by `tests/fixtures/check/harvest/freeze-ui-scans.mjs`, which also proved
//! each run's frozen answer equal to the answer over the real tree. It never changes with the repository, so comparing with it cannot fail
//! for a later change; the live tree is held to be sound by each check's own `live_` test. C33, C51 and C61 were retired on main
//! (4c18ea5c1, decisions 371, 378 and 379: skip-listed, never run), so their ids, findings and counts were taken out of every run when
//! this branch merged main; each check's findings are its own, so the other eight answers are unchanged. Their files stay in the tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::shared_part;
use crate::recorded::normal;
use paddock_dev::check::{RunOptions, registry, run_checks};
use serde_json::Value;

#[test]
fn the_frozen_real_tree_of_the_ui_scans_answers_as_the_javascript_host_did() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/check/ui-scans-tree.json");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let files = v["files"].as_array().unwrap();
    let runs = v["runs"].as_array().unwrap();
    assert!(files.len() > 100, "the frozen tree has its files");
    assert_eq!(runs.len(), 10, "the root and the nine apps");
    let mut findings = 0;
    for run in runs {
        let root = run["root"].as_str().unwrap();
        let prefix = if root.is_empty() { String::new() } else { format!("{root}/") };
        let tree = tempfile::tempdir().unwrap();
        for f in files {
            let Some(rel) = f[0].as_str().unwrap().strip_prefix(&prefix) else {
                continue;
            };
            let to = tree.path().join(rel);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::write(to, f[1].as_str().unwrap()).unwrap();
        }
        let app = run["app"].as_str().unwrap();
        let only: Vec<String> = run["only"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap().to_string())
            .collect();
        let opts = RunOptions {
            root: tree.path().to_path_buf(),
            config: paddock_dev::check::config::Config::load(tree.path(), Some(app)).unwrap(),
            scope: None,
            only: Some(only),
            files: None,
            today: "2026-12-11".into(),
            base_ref: Some("origin/main".into()),
            ci: Some(false),
        };
        let got = normal(&shared_part(&run_checks(&opts, &registry()).unwrap().json()));
        let mut want = normal(&shared_part(&run["js"]));
        if app == "paddock" {
            drop_apps_check(&mut want, "C50");
        }
        assert_eq!(
            got["findings"], want["findings"],
            "{} as {app}: the Rust checks differ from the JavaScript answer",
            root
        );
        assert_eq!(got, want, "{} as {app}", root);
        findings += want["findings"].as_array().unwrap().len();
    }
    assert!(findings > 0, "the golden holds the real findings ({findings})");
}

/// C50 has scope `apps` (decision: C50 not gated, user approved 2026-11-23): Paddock's own root run leaves it out, where the JavaScript
/// host's frozen root answer ran it and found Dyno's window start. The root answer keeps the check's id in its list (the run names it, the engine leaves it out) and loses its findings and their counts;
/// the nine app runs keep it.
fn drop_apps_check(answer: &mut Value, id: &str) {
    let findings = answer["findings"].as_array_mut().unwrap();
    let (gone, kept): (Vec<Value>, Vec<Value>) = findings.drain(..).partition(|f| f["check"] == id);
    *findings = kept;
    for f in gone {
        let key = if f["severity"] == "error" { "errors" } else { "warnings" };
        answer[key] = (answer[key].as_u64().unwrap() - 1).into();
    }
}
