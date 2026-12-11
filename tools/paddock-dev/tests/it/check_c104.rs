//! C104 (relative links in rules and docs resolve), ported from the JavaScript host (decision 371): the Rust check against the JavaScript
//! check's answers, on fixture trees and on this working tree, and the growth of its baseline against a merge base.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{git, hold, live_tree_sound, options, rust_answer};
use paddock_dev::check::finding::BaseFinding;
use paddock_dev::check::{registry, run_checks};
use std::path::{Path, PathBuf};

const CLI: &str = "enum Command {\n    Check,\n    #[command(name = \"ci\")]\n    Pipeline,\n    WorktreeAdd,\n}\n";

/// A scratch folder holding the repository as `repo/` and, when `rules` is given, the playbook's RULES.md beside it.
fn world(files: &[(&str, &str)], rules: Option<&str>) -> (tempfile::TempDir, PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let repo = d.path().join("repo");
    for (rel, text) in files {
        let to = repo.join(rel);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, text).unwrap();
    }
    if let Some(text) = rules {
        std::fs::create_dir_all(d.path().join("engineering-playbook/skills/x")).unwrap();
        std::fs::write(d.path().join("engineering-playbook/skills/x/SKILL.md"), "x").unwrap();
        std::fs::create_dir_all(repo.parent().unwrap()).unwrap();
        std::fs::write(d.path().join("engineering-playbook/RULES.md"), text).unwrap();
    }
    std::fs::create_dir_all(&repo).unwrap();
    (d, repo)
}

#[test]
fn c104_links_and_named_mechanisms_that_exist_pass() {
    let (_d, repo) = world(
        &[
            (
                "docs/rules.md",
                "# Rules\n\nSee [plan](plan.md), [adr](adr/0001-x.md#top), [app](../apps/a/README.md?x=1), [web](https://h/x), [here](#a), [spaced](a%20b.md).\n\n```\n[fenced](nothing.md)\n```\n\nCode `[span](nothing.md)`. Run `./dev check` and `./dev ci x` and `./dev worktree-add`; C42 exists; `scripts/run.sh` too.\n",
            ),
            ("docs/plan.md", "# Plan\n"),
            ("docs/a b.md", "x"),
            ("docs/adr/0001-x.md", "# ADR\n"),
            ("apps/a/README.md", "x"),
            ("AGENTS.md", "Read [rules](docs/rules.md).\n"),
            ("scripts/run.sh", "echo\n"),
            ("tools/paddock-dev/src/cli.rs", CLI),
            ("conformance/src/checks/C42-x.mjs", "export default {};\n"),
            ("conformance/paddock.ci.json", r#"{"conformance": {"rust": ["C900", "not-an-id"]}}"#),
        ],
        None,
    );
    hold("c104-good", "C104", &repo);
}

#[test]
fn c104_dead_links_dead_mentions_a_planned_clause_the_baseline_and_a_second_repository() {
    let (_d, repo) = world(
        &[
            (
                "docs/rules.md",
                "# Rules\n\n[dead](gone.md) and [also](../../outside.md) and [kept](old.md) and [Case](PLAN.md).\n\nRun `./dev nothing` and `./dev later` (planned), also `scripts/none.sh` and C777, then C778 (planned).\n\nListed: `./dev listed` and `.claude/hooks/missing.py`.\n",
            ),
            ("docs/plan.md", "# Plan\n"),
            ("docs/deep/x.md", "[up](../plan.md) [bad](../nope.md)\n"),
            (
                "AGENTS.md",
                "Run `./dev check` and `./dev missing-too`. Also `scripts/rules-script.sh`.\n",
            ),
            ("tools/paddock-dev/src/cli.rs", CLI),
            ("conformance/src/checks/C42-x.mjs", "export default {};\n"),
            (
                "conformance/baselines/C104.json",
                r#"{"links": [{"file": "docs/rules.md", "target": "old.md"}, {"file": "docs/rules.md", "target": "healed.md"}], "mentions": [{"file": "docs/rules.md", "target": "./dev listed"}, {"file": "RULES.md", "target": "./dev kept"}]}"#,
            ),
        ],
        Some(
            "See [skill](skills/x/SKILL.md), [gone](skills/none.md), [out](../x.md) and `scripts/rules-script.sh`, `./dev nothing-here`.\n",
        ),
    );
    hold("c104-bad", "C104", &repo);
}

#[test]
fn c104_a_folder_without_docs_rules_is_not_checked() {
    let (_d, repo) = world(&[("docs/other.md", "[dead](gone.md)\n")], None);
    hold("c104-not-root", "C104", &repo);
}

#[test]
fn c104_a_baseline_that_is_not_json_is_check_broken() {
    let (_d, repo) = world(&[("docs/rules.md", "x\n"), ("conformance/baselines/C104.json", "{ nope")], None);
    let r = rust_answer("C104", &repo, "fixture");
    assert_eq!(r["errors"], 1, "{r}");
    let broken = r["findings"].as_array().unwrap().iter().find(|f| f["severity"] == "error").unwrap();
    assert!(
        broken["message"]
            .as_str()
            .unwrap()
            .starts_with("check broken: the baseline is not JSON"),
        "{r}"
    );
    assert_eq!(broken["unwaivable"], true, "{r}");
}

#[cfg(unix)]
#[test]
fn c104_a_doc_that_cannot_be_read_is_not_measured_not_skipped() {
    use std::os::unix::fs::PermissionsExt;
    let (_d, repo) = world(&[("docs/rules.md", "x\n"), ("docs/locked.md", "[dead](gone.md)\n")], None);
    let locked = repo.join("docs/locked.md");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let unreadable = std::fs::read_to_string(&locked).is_err();
    let r = rust_answer("C104", &repo, "fixture");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o644)).unwrap();
    if !unreadable {
        return; // running with rights that read it anyway: nothing to observe
    }
    assert!(r["errors"].as_u64().unwrap() >= 1, "{r}");
    assert!(
        r["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["message"].as_str().unwrap().contains("locked.md")),
        "{r}"
    );
}

/// A repository whose `main` has the baseline `base` and whose `topic` commit has `now`.
fn growth_repo(base: &str, now: &str) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    let put = |rel: &str, text: &str| {
        let to = d.path().join(rel);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, text).unwrap();
    };
    put("docs/rules.md", "[dead](gone.md) [dead2](gone2.md)\n");
    put("conformance/baselines/C104.json", base);
    git(d.path(), &["init", "-q", "-b", "main"]);
    git(d.path(), &["add", "."]);
    git(d.path(), &["commit", "-q", "-m", "base"]);
    git(d.path(), &["checkout", "-q", "-b", "topic"]);
    put("conformance/baselines/C104.json", now);
    git(d.path(), &["commit", "-q", "-a", "-m", "topic"]);
    d
}

fn run_on(root: &Path) -> Vec<paddock_dev::check::finding::Finding> {
    let mut o = options("C104", root, "fixture");
    o.base_ref = Some("main".into());
    run_checks(&o, &registry()).unwrap().findings
}

fn errors(f: Vec<paddock_dev::check::finding::Finding>) -> Vec<paddock_dev::check::finding::Finding> {
    f.into_iter()
        .filter(|x| x.severity == paddock_dev::check::finding::Severity::Error)
        .collect()
}

const ONE: &str = r#"{"links": [{"file": "docs/rules.md", "target": "gone.md"}], "mentions": []}"#;
const TWO: &str =
    r#"{"links": [{"file": "docs/rules.md", "target": "gone.md"}, {"file": "docs/rules.md", "target": "gone2.md"}], "mentions": []}"#;

#[test]
fn c104_an_entry_the_merge_base_lacks_is_growth_and_a_removed_one_is_not() {
    let grown = growth_repo(ONE, TWO);
    let f = errors(run_on(grown.path()));
    assert_eq!(f.len(), 1, "{f:?}");
    assert_eq!(f[0].base, Some(BaseFinding::Growth), "{f:?}");
    assert!(
        f[0].message
            .starts_with("the baseline grew: `gone2.md` in docs/rules.md is not in the baseline at the merge base"),
        "{}",
        f[0].message
    );
    let shrunk = growth_repo(TWO, ONE);
    let f = errors(run_on(shrunk.path()));
    // The removed entry's link is dead and no longer listed: it is a fresh dead link, not growth.
    assert!(f.iter().all(|x| x.base.is_none()), "{f:?}");
}

#[test]
fn c104_a_target_that_is_in_the_commit_but_not_checked_out_is_not_measured_not_dead() {
    let d = tempfile::tempdir().unwrap();
    let put = |rel: &str, text: &str| {
        let to = d.path().join(rel);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, text).unwrap();
    };
    put("docs/rules.md", "[far](../apps/a/doc.md) [dead](gone.md) Run `scripts/far.sh`.\n");
    put("apps/a/doc.md", "x");
    put("scripts/far.sh", "x");
    git(d.path(), &["init", "-q", "-b", "main"]);
    git(d.path(), &["add", "."]);
    git(d.path(), &["commit", "-q", "-m", "all"]);
    // A sparse checkout: two tracked paths are not on disk.
    git(d.path(), &["config", "core.sparseCheckout", "true"]);
    std::fs::remove_dir_all(d.path().join("apps")).unwrap();
    std::fs::remove_dir_all(d.path().join("scripts")).unwrap();
    let r = rust_answer("C104", d.path(), "fixture");
    let msgs: Vec<String> = r["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["message"].as_str().unwrap().to_string())
        .collect();
    // The dead one is still found; the two the checkout left out are not dead, and the run says so (not measured, not checked out).
    assert!(msgs.iter().any(|m| m.contains("`gone.md` does not exist")), "{msgs:?}");
    assert!(
        !msgs.iter().any(|m| m.contains("../apps/a/doc.md") && m.contains("does not exist")),
        "{msgs:?}"
    );
    assert!(
        msgs.iter()
            .any(|m| m.contains("apps/a/doc.md is in this commit but not checked out here")),
        "{msgs:?}"
    );
}

#[test]
fn live_c104_tree_run_is_sound() {
    live_tree_sound("C104");
}
