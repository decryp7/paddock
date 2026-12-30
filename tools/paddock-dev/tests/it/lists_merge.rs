//! The generated check lists take the `lists` merge driver (`merge=lists`, `./dev merge lists-driver`; user decision 404, ER-40).
//!
//! Two branches that each retire a check change neighbouring lines of the same lists, which git reports as a conflict although there is
//! nothing to decide. The control shows the plain merge conflicting; with the driver the merge of the two retirements is the list without
//! either check. That the real `.gitattributes` names the driver is judged in `merge_attributes.rs`; the scratch repository is a copy of a
//! template built once per machine (rule 102).
// windows-twin: none: git runs the driver through `sh` with a Unix path of the binary (as append_merge.rs)
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use paddock_testkit::TestCommand;
use paddock_testkit::git_fixture::{copy_tree, lf_only, template_with};
use std::path::{Path, PathBuf};
use std::process::Output;

const TOOLING: &str = "conformance/tooling-files.json";
const CONTRACT: &str = "conformance/paddock.ci.json";
const INDEX: &str = "conformance/src/checks/index.mjs";
const README: &str = "conformance/README.md";

fn git(cwd: &Path, args: &[&str]) -> Output {
    TestCommand::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap()
}

fn ok(cwd: &Path, args: &[&str]) {
    let out = git(cwd, args);
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

/// The three checks C1, C2, C3 as the lists name them; `without` leaves one out (a branch that retired it).
fn files(without: Option<&str>) -> Vec<(&'static str, String)> {
    let keep = |id: &str| without != Some(id);
    let ids: Vec<&str> = ["C1", "C2", "C3"].into_iter().filter(|i| keep(i)).collect();
    let allow: Vec<serde_json::Value> = ids
        .iter()
        .map(|i| serde_json::json!({"path": format!("conformance/src/checks/{i}-x.mjs"), "site": "tooling file", "reason": "baseline"}))
        .collect();
    let skip: serde_json::Map<String, serde_json::Value> =
        ids.iter().map(|i| (i.to_string(), serde_json::json!("see gates.toml"))).collect();
    let tooling = serde_json::to_string_pretty(&serde_json::json!({"allow": allow})).unwrap() + "\n";
    let contract = serde_json::to_string_pretty(&serde_json::json!({"conformance": {"skip": skip, "strict": ids}})).unwrap() + "\n";
    let imports: String = ids.iter().map(|i| format!("import {i} from './{i}-x.mjs';\n")).collect();
    let index = format!("{imports}export const checks = [{}];\n", ids.join(", "));
    let rows: String = ids.iter().map(|i| format!("| {i} | title | root | gate | all |\n")).collect();
    let readme =
        format!("# Conformance\n\nProse.\n\n<!-- checks:begin (generated; do not edit) -->\n{rows}<!-- checks:end -->\n\nMore prose.\n");
    vec![(TOOLING, tooling), (CONTRACT, contract), (INDEX, index), (README, readme)]
}

fn write(root: &Path, files: &[(&str, String)]) {
    for (path, text) in files {
        let to = root.join(path);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, text).unwrap();
    }
}

/// `main` with all three checks, branches `a` (retired C1) and `b` (retired C3), one commit each; built once per machine.
fn template_for(attribute: &str) -> PathBuf {
    template_with(
        &format!("lists-merge-{attribute}"),
        include_str!("lists_merge.rs"),
        &[attribute],
        |build, _ready, inputs| {
            let [attribute] = inputs else { unreachable!() };
            git(build, &["init", "-q", "-b", "main"]);
            lf_only(build);
            write(build, &files(None));
            let attrs: String = [TOOLING, CONTRACT, INDEX, README]
                .iter()
                .map(|p| format!("/{p} merge={attribute}\n"))
                .collect();
            std::fs::write(build.join(".gitattributes"), attrs).unwrap();
            ok(build, &["add", "-A"]);
            ok(build, &["commit", "-q", "-m", "base"]);
            for (branch, gone) in [("a", "C1"), ("b", "C3")] {
                ok(build, &["checkout", "-q", "-b", branch, "main"]);
                write(build, &files(Some(gone)));
                ok(build, &["commit", "-q", "-am", branch]);
            }
            ok(build, &["checkout", "-q", "main"]);
        },
    )
}

/// Merges `a` then `b` into main in a private copy: whether the second merge was clean, and the repository.
fn merged(attribute: &str, driver: bool) -> (bool, tempfile::TempDir) {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("repo");
    copy_tree(&template_for(attribute), &root);
    if driver {
        // The driver is per clone configuration (`./dev hooks install` sets it); the binary is the one under test.
        ok(
            &root,
            &[
                "config",
                "merge.lists.driver",
                &format!("{} merge lists-driver %O %A %B %P", crate::dev_bin::PATH),
            ],
        );
    }
    ok(&root, &["merge", "-q", "--no-edit", "a"]);
    let second = git(&root, &["merge", "-q", "--no-edit", "b"]);
    (second.status.success(), scratch)
}

fn read(scratch: &tempfile::TempDir, path: &str) -> String {
    std::fs::read_to_string(scratch.path().join("repo").join(path)).unwrap()
}

#[test]
fn control_without_the_driver_two_retirements_conflict() {
    let (clean, scratch) = merged("control", false);
    assert!(!clean, "a missing driver must not merge silently");
    // The one-line `checks = [..]` of the generated index is where both retirements touch the same line.
    assert!(read(&scratch, INDEX).contains("<<<<<<<"));
}

#[test]
fn two_branches_that_each_retire_a_check_give_the_list_without_both() {
    let (clean, scratch) = merged("lists", true);
    assert!(clean, "the merge conflicted: {}", read(&scratch, TOOLING));
    let tooling: serde_json::Value = serde_json::from_str(&read(&scratch, TOOLING)).unwrap();
    let paths: Vec<&str> = tooling["allow"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, ["conformance/src/checks/C2-x.mjs"]);
    let contract: serde_json::Value = serde_json::from_str(&read(&scratch, CONTRACT)).unwrap();
    assert_eq!(contract["conformance"]["skip"], serde_json::json!({"C2": "see gates.toml"}));
    assert_eq!(contract["conformance"]["strict"], serde_json::json!(["C2"]));
    // The generated text takes ours inside its region: no markers are left, and `./dev check lists` writes the rest.
    for path in [INDEX, README] {
        let text = read(&scratch, path);
        assert!(!text.contains("<<<<<<<") && !text.contains(">>>>>>>"), "{path}: {text}");
    }
    assert!(read(&scratch, README).contains("Prose.") && read(&scratch, README).contains("More prose."));
}

/// Git hands a driver its own output, so a note on it stands in the answer of `git merge-tree`, before the tree's name (roadmap 1706: main's
/// merge check then could not read a merge that was right).
#[test]
fn what_the_driver_says_is_not_in_the_answer_of_merge_tree() {
    let scratch = tempfile::tempdir().unwrap();
    copy_tree(&template_for("lists"), scratch.path());
    let command = format!("'{}' merge lists-driver %O %A %B %P", env!("CARGO_BIN_EXE_paddock-dev"));
    let out = git(
        scratch.path(),
        &[
            "-c",
            &format!("merge.lists.driver={command}"),
            "merge-tree",
            "--write-tree",
            "--no-messages",
            "a",
            "b",
        ],
    );
    let (answer, said) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{said}");
    let tree = answer.trim_end();
    assert!(
        tree.len() >= 40 && tree.chars().all(|c| c.is_ascii_hexdigit()),
        "only the tree's name: {answer:?}"
    );
    assert!(
        said.contains("took ours; run `./dev check lists`"),
        "the note is said beside it: {said:?}"
    );
}
