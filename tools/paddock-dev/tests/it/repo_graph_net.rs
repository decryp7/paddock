//! The repository model's recorded checks (ADR 0117): the content rules, the generators as nodes of the model and the declared
//! registers' owners. The migration net that set the model beside the rule tables (`--compare`, the train replay, the grade parity)
//! is deleted with the tables (user decision 178, 2026-11-30: one planner).
//!
//! Bless with `PADDOCK_GOLDEN_BLESS=1` (never in CI), review the diff, commit it.

#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::plan::{Request, read_graph};
use paddock_dev::repo_model::build_world;
use paddock_repo_graph::GitHistory;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn repo_root() -> PathBuf {
    crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap())
}

fn golden_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden")
}

/// Compares `got` with the recorded file, or rewrites it when blessing.
fn check_recorded(path: &Path, got: &Value) {
    if crate::golden::bless() {
        crate::golden::record(path, got);
        return;
    }
    let want: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap_or_else(|_| "null".into())).unwrap();
    assert!(
        &want == got,
        "{} changed; review the difference, then run `PADDOCK_GOLDEN_BLESS=1 cargo nextest run -E 'test(repo_graph_net::)'` and commit it:\n{}",
        path.display(),
        serde_json::to_string_pretty(got).unwrap()
    );
}

/// The fixture repository the graph goldens plan: the planner's own fixture (`tests/golden/fixture`) plus the frozen inputs file of
/// `tests/golden/rules/extra`, committed on top. The real tree is never read, so a commit to it re-blesses nothing (ER-46).
pub(crate) fn graph_fixture() -> (tempfile::TempDir, PathBuf) {
    let (keep, root) = crate::golden::fixture_repo();
    copy_extra(&golden_dir().join("rules/extra"), &root.join(""));
    crate::golden::git(&root, &["add", "-A"]);
    crate::golden::git(&root, &["commit", "-q", "-m", "inputs"]);
    (keep, root)
}

fn copy_extra(from: &Path, to: &Path) {
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let target = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            std::fs::create_dir_all(&target).unwrap();
            copy_extra(&e.path(), &target);
        } else {
            std::fs::copy(e.path(), target).unwrap();
        }
    }
}

/// The content rules on texts: what `guards_changed`, `lock_diff` and the attributes extractor answer for each before and after.
#[test]
fn recorded_content_rules() {
    let cases: Vec<(&str, &str, Option<&str>, Option<&str>)> = vec![
        (
            "guards_changed",
            "an ignore is added",
            Some("#[test]\nfn a() {}\n"),
            Some("#[test]\n#[ignore]\nfn a() {}\n"),
        ),
        (
            "guards_changed",
            "an ignore moves to another test",
            Some("#[test]\n#[ignore]\nfn a() {}\n#[test]\nfn b() {}\n"),
            Some("#[test]\nfn a() {}\n#[test]\n#[ignore]\nfn b() {}\n"),
        ),
        (
            "guards_changed",
            "no guard changes",
            Some("#[test]\nfn a() {}\n"),
            Some("#[test]\nfn a() { assert!(true); }\n"),
        ),
        ("guards_changed", "a file is deleted", Some("#[test]\n#[ignore]\nfn a() {}\n"), None),
        ("lock_diff", "a package version changes", Some(LOCK_A), Some(LOCK_B)),
        ("lock_diff", "the lock is unchanged", Some(LOCK_A), Some(LOCK_A)),
        ("lock_diff", "no lock before", None, Some(LOCK_A)),
        (
            "attributes",
            "an eol attribute changes",
            Some("*.sh text eol=lf\n"),
            Some("*.sh text eol=crlf\n"),
        ),
        (
            "attributes",
            "only a merge driver changes",
            Some("*.lock text\n"),
            Some("*.lock text merge=ours\n"),
        ),
        (
            "attributes",
            "only a comment changes",
            Some("# a\n*.sh text eol=lf\n"),
            Some("# b\n*.sh text eol=lf\n"),
        ),
    ];
    let mut rows = Vec::new();
    for (rule, name, before, after) in cases {
        let answer = match rule {
            "guards_changed" => json!(paddock_dev::plan::guards_changed(before, after)),
            "lock_diff" => match paddock_repo_graph::lock_diff(before, after) {
                Ok(w) => json!(w),
                Err(e) => json!({"error": e.to_string()}),
            },
            _ => {
                let x = paddock_repo_graph::model::narrow::content_extractor("attributes").unwrap();
                match x.narrow(before, after) {
                    Ok(n) => json!(format!("{n:?}")),
                    Err(e) => json!({"error": e}),
                }
            }
        };
        rows.push(json!({"rule": rule, "case": name, "answer": answer}));
    }
    // Positive control: the same rule answers differently for a changed and an unchanged text.
    let guards: Vec<&Value> = rows
        .iter()
        .filter(|r| r["rule"] == "guards_changed")
        .map(|r| &r["answer"])
        .collect();
    assert!(
        guards.contains(&&json!(true)) && guards.contains(&&json!(false)),
        "guards_changed sees both"
    );
    check_recorded(&golden_dir().join("rules/content.json"), &Value::Array(rows));
}

const LOCK_A: &str = r#"{"lockfileVersion":3,"packages":{"":{"workspaces":["ui"]},"ui":{"name":"ui","version":"1.0.0"},"node_modules/left-pad":{"version":"1.0.0"}}}"#;
const LOCK_B: &str = r#"{"lockfileVersion":3,"packages":{"":{"workspaces":["ui"]},"ui":{"name":"ui","version":"1.0.0"},"node_modules/left-pad":{"version":"1.1.0"}}}"#;

/// WP-7: the registry's generators as nodes of the model. The two entries that name `reads` are due through the graph, and the
/// control takes the edge away.
mod generators {
    use super::*;
    use paddock_dev::generators::{graph, registry::Registry};

    fn registry(root: &Path) -> Registry {
        paddock_dev::generators::load(root).unwrap()
    }

    #[test]
    fn graph_a_script_a_generator_reads_makes_it_due_through_the_graph_and_the_control_removes_the_edge() {
        let root = repo_root();
        let history = GitHistory::new(&root, Duration::from_secs(60));
        let graph_ = read_graph(&root, &history).unwrap();
        let mut world = build_world(&root, &history, &graph_, None).unwrap();
        let reg = registry(&root);
        let missing = graph::with_generators(&mut world, &reg);
        assert!(
            missing.is_empty(),
            "every `reads` of docs/generators.toml names a node the model has: {missing:?}"
        );
        let ids = |changed: &[&str], reg: &Registry, world: &paddock_dev::repo_model::World| -> Vec<String> {
            let changed: Vec<String> = changed.iter().map(|s| s.to_string()).collect();
            graph::due(world, reg, &changed).into_iter().map(|d| d.id).collect()
        };
        // scripts/notices.sh and ci.yml are no longer typed in any `paths`: the graph alone makes these due
        let notices = ids(&["scripts/notices.sh"], &reg, &world);
        for app in ["debrief", "dyno", "pitwall"] {
            assert!(notices.contains(&format!("notices-{app}")), "{notices:?}");
        }
        assert!(ids(&[".gitea/workflows/ci.yml"], &reg, &world).contains(&"ci-run-golden".to_string()));
        // control: with the `reads` taken out of the declarations the same change marks none of them
        let mut bare = registry(&root);
        for g in &mut bare.generators {
            g.reads.clear();
        }
        let mut world2 = build_world(&root, &history, &graph_, None).unwrap();
        graph::with_generators(&mut world2, &bare);
        let after = ids(&["scripts/notices.sh"], &bare, &world2);
        assert!(
            after.iter().all(|i| !i.starts_with("notices-")),
            "control: no reads, not due: {after:?}"
        );
        assert!(!ids(&[".gitea/workflows/ci.yml"], &bare, &world2).contains(&"ci-run-golden".to_string()));
    }

    /// The pre-push `goldens` row asks the registry and the model together (`golden_due_in`): ci.yml is no hand path of the ci-run golden,
    /// the graph's `reads` makes it due, and a documentation change reaches no golden (ER-21).
    #[test]
    fn graph_a_workflow_edit_makes_the_ci_run_golden_due_for_the_push_row_and_a_docs_edit_none() {
        let root = repo_root();
        let history = GitHistory::new(&root, Duration::from_secs(60));
        let graph_ = read_graph(&root, &history).unwrap();
        let due = |file: &str| paddock_dev::generators::golden_due_in(&root, &history, &graph_, &[file.to_string()]).unwrap();
        assert!(due(".gitea/workflows/ci.yml").contains(&"ci-run-golden".to_string()));
        assert!(due("docs/x.md").is_empty(), "{:?}", due("docs/x.md"));
    }

    #[test]
    fn graph_every_file_the_hand_lists_named_before_the_move_still_marks_its_generator() {
        // The two paths WP-7 moved out of `paths` into `reads` (docs/generators.toml history: scripts/notices.sh in the three notices
        // entries, .gitea/workflows/ci.yml in the ci-run golden): the net for the migration of the hand lists.
        let root = repo_root();
        let history = GitHistory::new(&root, Duration::from_secs(60));
        let graph_ = read_graph(&root, &history).unwrap();
        let mut world = build_world(&root, &history, &graph_, None).unwrap();
        let reg = registry(&root);
        graph::with_generators(&mut world, &reg);
        let moved = [
            ("notices-debrief", "scripts/notices.sh"),
            ("notices-dyno", "scripts/notices.sh"),
            ("notices-pitwall", "scripts/notices.sh"),
            ("ci-run-golden", ".gitea/workflows/ci.yml"),
        ];
        for (id, file) in moved {
            let due = graph::due(&world, &reg, &[file.to_string()]);
            assert!(due.iter().any(|d| d.id == id), "{id} must stay due for {file}: {due:?}");
        }
    }

    #[test]
    fn graph_a_merge_is_stale_for_the_generators_both_sides_reach() {
        let root = repo_root();
        let history = GitHistory::new(&root, Duration::from_secs(60));
        let graph_ = read_graph(&root, &history).unwrap();
        let mut world = build_world(&root, &history, &graph_, None).unwrap();
        let reg = registry(&root);
        graph::with_generators(&mut world, &reg);
        // The train 20 shape (instance 1 of ADR 0116): two members each changed a job of ci.yml, and the ci-run golden text-merged.
        let a = vec![".gitea/workflows/ci.yml".to_string()];
        let b = vec![".gitea/workflows/ci.yml".to_string(), "docs/lessons.md".to_string()];
        let stale = graph::stale_after_merge(&world, &reg, &a, &b);
        assert!(stale.iter().any(|d| d.id == "ci-run-golden"), "{stale:?}");
        // control: one side only is not stale (its own regeneration holds)
        let one = graph::stale_after_merge(&world, &reg, &a, &["docs/lessons.md".to_string()]);
        assert!(one.iter().all(|d| d.id != "ci-run-golden"), "{one:?}");
    }
}

/// Every register of the real tree (`docs/*.toml`) has an owner, a named input of docs/repo-graph.toml: an unowned file makes every
/// plan that changes it answer everything (fail closed), so a new register is declared with the change that adds it (a merge of
/// feat/shared-crate-dep-guard brought docs/shared-crate-features.toml without one). The positive control: the registers exist.
#[test]
fn graph_every_register_under_docs_is_owned() {
    use paddock_repo_graph::History;
    let root = repo_root();
    let history = GitHistory::new(&root, Duration::from_secs(120));
    let graph = read_graph(&root, &history).unwrap();
    let files: Vec<String> = history
        .tracked_files()
        .unwrap()
        .into_iter()
        .filter(|f| f.strip_prefix("docs/").is_some_and(|r| !r.contains('/') && r.ends_with(".toml")))
        .collect();
    assert!(files.len() >= 10, "the registers: {files:?}");
    let req = Request {
        files,
        all: false,
        explain: true,
        root: None,
        base: None,
        head: "HEAD".into(),
    };
    let (_, reached) = paddock_dev::repo_model::reach_for(&root, &history, &req, &graph).unwrap();
    assert!(
        reached.unowned.is_empty(),
        "unowned (declare them in docs/repo-graph.toml): {:?}",
        reached.unowned
    );
}
