use super::*;

#[test]
fn shape_unpushed_train_with_undone_changes_a_merge_and_a_force_push() {
    check_shape(
        "unpushed train",
        &Shape {
            train: 2,
            undone: true,
            merge: true,
            merge_undone: true,
            force: true,
            ..NONE
        },
    );
}

#[test]
fn shape_partly_pushed_train() {
    check_shape(
        "partly pushed train",
        &Shape {
            train: 2,
            pushed: 1,
            ..NONE
        },
    );
}

#[test]
fn shape_wholly_pushed_train_with_a_merge() {
    check_shape(
        "wholly pushed train",
        &Shape {
            train: 2,
            pushed: 2,
            merge: true,
            ..NONE
        },
    );
}

#[test]
fn shape_no_train_with_a_move_out_of_a_workspace_and_a_force_push() {
    check_shape(
        "no train",
        &Shape {
            undone: true,
            force: true,
            rename: true,
            ..NONE
        },
    );
}

#[test]
fn shape_train_on_the_remote_through_a_sibling_with_a_non_ascii_path() {
    check_shape(
        "train via sibling",
        &Shape {
            train: 1,
            sibling: true,
            merge: true,
            non_ascii: true,
            ..NONE
        },
    );
}

/// A file list the caller gave is not measured from the base, so what judges only "what the push adds" (the deny advisories) must
/// run in full; a measured push and a person's run with no list keep the base.
#[test]
fn a_given_file_list_has_no_base_and_a_measured_change_has_one() {
    let r = Repo::new();
    let c1 = r.commit("a");
    r.remote("main", &c1);
    let c2 = r.commit("b");
    let (given, _, _) = super::super::discover(&r.root, &c1, &["apps/pitwall/src/a.rs".to_string()], &[]).unwrap();
    assert_eq!(given.base, None);
    let (measured, _, _) = super::super::discover(&r.root, &c1, &[], &[]).unwrap();
    assert_eq!(measured.base.as_deref(), Some(c1.as_str()));
    let (pushed, _, _) = super::super::discover(&r.root, &c1, &[], std::slice::from_ref(&c2)).unwrap();
    assert_eq!(pushed.base.as_deref(), Some(c1.as_str()));
}

/// The push's own plan reads COMMITTED changes, so it is asked in base mode (a commit range): files mode compares HEAD with the working
/// tree, cannot read a committed workflow or traced script, and answered "everything" for any push that touched one (the class of
/// `fix/overlap-docs-reach`, ER-21). Only a list of files the caller gave, or a person's run with uncommitted files, plans files.
#[test]
fn the_pushs_plan_is_asked_from_its_commit_range_never_from_a_committed_file_list() {
    let r = Repo::new();
    let c1 = r.commit("a");
    r.remote("main", &c1);
    std::fs::create_dir_all(r.root.join(".gitea/workflows")).unwrap();
    let c2 = r.commit(".gitea/workflows/ci.yml");
    let change = |files: &[String], pushed: &[String]| super::super::discover(&r.root, &c1, files, pushed).unwrap().0;
    let range = |req: &crate::plan::Request| (req.files.clone(), req.base.clone(), req.head.clone());

    let pushed = [c2.clone()];
    let req = super::super::plan_request(&r.root, &c1, &[], &pushed, &change(&[], &pushed)).unwrap();
    assert_eq!(range(&req), (vec![], Some(c1.clone()), c2.clone()), "a pushed commit: its range");

    let req = super::super::plan_request(&r.root, &c1, &[], &[], &change(&[], &[])).unwrap();
    assert_eq!(
        range(&req),
        (vec![], Some(c1.clone()), "HEAD".into()),
        "a person's run on a clean tree: the commits since the base"
    );

    // Uncommitted files exist: the working tree is part of the change, so its files are planned (and the committed workflow refused).
    std::fs::write(r.root.join("dirty.txt"), "y\n").unwrap();
    let c = change(&[], &[]);
    let req = super::super::plan_request(&r.root, &c1, &[], &[], &c).unwrap();
    assert_eq!(
        (req.base.clone(), req.files.clone()),
        (None, c.files.clone()),
        "a dirty tree: files"
    );
    assert!(req.files.contains(&"dirty.txt".to_string()));

    let given = vec!["x.rs".to_string()];
    let req = super::super::plan_request(&r.root, &c1, &given, &[], &change(&given, &[])).unwrap();
    assert_eq!((req.base, req.files), (None, given), "a list the caller gave stays files");
}

/// A push that renames or deletes a file measures it (`Change::moved`, git's `-M` through the shared reader): a pushed range, a working
/// tree with an uncommitted move, and a plain change that only adds or edits say so; a list the caller gave has no base and no answer.
#[test]
fn a_push_says_whether_it_renames_or_deletes_a_file() {
    let r = Repo::new();
    r.commit("a");
    r.commit("keep");
    let base = r.git(&["rev-parse", "HEAD"]).trim().to_string();
    r.remote("main", &base);
    let c2 = r.commit("added");
    assert!(
        !super::super::discover(&r.root, &base, &[], std::slice::from_ref(&c2))
            .unwrap()
            .0
            .moved,
        "an addition moves nothing"
    );
    r.git(&["rm", "-q", "a"]);
    r.git(&["commit", "-q", "-m", "drop"]);
    let c3 = r.git(&["rev-parse", "HEAD"]).trim().to_string();
    assert!(
        super::super::discover(&r.root, &base, &[], std::slice::from_ref(&c3))
            .unwrap()
            .0
            .moved,
        "a deletion in the pushed range"
    );
    assert!(
        super::super::discover(&r.root, &base, &[], &[]).unwrap().0.moved,
        "and in the measured working tree"
    );
    r.git(&["reset", "-q", "--hard", &c2]);
    assert!(!super::super::discover(&r.root, &base, &[], &[]).unwrap().0.moved);
    r.git(&["mv", "keep", "kept"]);
    assert!(
        super::super::discover(&r.root, &base, &[], &[]).unwrap().0.moved,
        "a staged rename that is not committed yet"
    );
    assert!(
        !super::super::discover(&r.root, &base, &["x".to_string()], &[]).unwrap().0.moved,
        "a given list has no base to measure from"
    );
}

/// The moved-path row (C183) runs `./dev check run --only C183` when the push renames or deletes a file and is skipped with its reason
/// when it does not; the row set of a pass record names it.
#[test]
fn the_moved_paths_row_runs_only_when_the_push_moves_or_deletes_a_file() {
    let moved = Change {
        moved: true,
        ..change(&["docs/x.md"])
    };
    let planned = plan_gates(&plan(), &moved, &facts());
    let row = run_gates(&planned)
        .into_iter()
        .find(|g| g.id == "moved-paths")
        .unwrap_or_else(|| panic!("{:?}", ids(&planned)));
    assert_eq!(row.args, ["check", "run", "--only", "C183"]);
    assert!(row.next.contains("C183"), "{}", row.next);
    let planned = plan_gates(&plan(), &change(&["docs/x.md"]), &facts());
    assert!(
        planned.iter().any(
            |p| matches!(p, Planned::Skip { id, reason } if id == "moved-paths" && reason.text().contains("renames and deletes no file"))
        ),
        "{:?}",
        ids(&planned)
    );
    assert!(crate::gate_rows::row_set().contains(&"moved-paths"));
}

/// The merge-check row reads every pushed range in one process (the merge check without generators, which also reads the ranges for
/// reverts brought in, user decision 224), and a push with no commit of its own skips it with the reason (never a silent pass).
#[test]
fn the_merge_check_row_reads_every_pushed_range_and_skips_without_one() {
    let two = Change {
        ranges: vec!["a..b".into(), "c..d".into()],
        ..change(&["docs/x.md"])
    };
    let planned = plan_gates(&plan(), &two, &facts());
    let row = run_gates(&planned)
        .into_iter()
        .find(|g| g.id == "merge-check")
        .unwrap_or_else(|| panic!("{:?}", ids(&planned)));
    assert_eq!(
        row.args,
        ["merge", "check", "--no-generators", "--range", "a..b", "--range", "c..d"]
    );
    let none = Change {
        ranges: vec![],
        ..change(&["docs/x.md"])
    };
    let planned = plan_gates(&plan(), &none, &facts());
    assert!(
        planned
            .iter()
            .any(|p| matches!(p, Planned::Skip { id, reason } if id == "merge-check" && reason.text().contains("no commit of its own"))),
        "{:?}",
        ids(&planned)
    );
    assert!(crate::gate_rows::row_set().contains(&"merge-check"));
    // a `sync/*` push (the scratch shape) runs the fast rows only: this one is among them, and it is decided first
    assert!(!crate::gate_rows::scratch_leaves("merge-check"));
    assert!(crate::gate_rows::is_static_first("merge-check"));
}

/// The unresolved-imports row (landing run 11113, ER-21) runs for a change with no Rust file at all (a spec and a lesson), reads every
/// pushed range, and a push with no commit of its own skips it with the reason.
#[test]
fn the_unresolved_imports_row_runs_for_a_change_without_rust_files() {
    let planned = plan_gates(&plan(), &change(&["apps/debrief/app/src/a.spec.ts", "docs/lessons.md"]), &facts());
    let row = run_gates(&planned)
        .into_iter()
        .find(|g| g.id == "unresolved-imports")
        .unwrap_or_else(|| panic!("{:?}", ids(&planned)));
    assert_eq!(row.args, ["check", "unresolved", "--range", "abc..HEAD"]);
    assert!(row.next.contains("`::error` line names the file"), "{}", row.next);
    let none = Change {
        ranges: vec![],
        ..change(&["docs/x.md"])
    };
    let planned = plan_gates(&plan(), &none, &facts());
    assert!(
        planned.iter().any(
            |p| matches!(p, Planned::Skip { id, reason } if id == "unresolved-imports" && reason.text().contains("no commit of its own"))
        ),
        "{:?}",
        ids(&planned)
    );
    assert!(crate::gate_rows::row_set().contains(&"unresolved-imports"));
}

/// The contracts line of the conformance `tests` phase compiles paddock-dev's tests, so the row hands the executor the build folder
/// (as configuration, through `PADDOCK_GATE_TARGET_DIR`, never a CARGO_* variable) and runs through heavy (ER-24).
#[test]
fn the_conformance_tests_row_passes_the_build_folder_to_the_executor_and_runs_heavy() {
    let unrelated = json!({"conformance": false, "apps": [], "packages": {}});
    let planned = plan_gates(&unrelated, &change(&["docs/x.md"]), &facts());
    let g = run_gates(&planned)
        .into_iter()
        .find(|g| g.id == "conformance-tests")
        .cloned()
        .unwrap_or_else(|| panic!("{planned:?}"));
    assert!(
        g.env.contains(&("PADDOCK_GATE_TARGET_DIR".to_string(), "/t".to_string())),
        "{:?}",
        g.env
    );
    assert!(g.env.iter().all(|(k, _)| !k.starts_with("CARGO_")), "{:?}", g.env);
    assert!(g.heavy);
}

/// Rule 50 for the member gate: `./dev merge check --gates` plans the rows from the first parent's diff (`--base <merge>^1`), so a
/// docs-only member plans no per-workspace test, Clippy or fmt row. The only test-time rows left are the two repository-wide
/// ones the user put on every change (ER-41, 2026-11-14 and 2026-11-17): `conformance-tests` and `member-audits`. They are the
/// named exceptions; a third one would fail this test.
#[test]
fn a_docs_only_change_plans_no_per_workspace_test_clippy_or_fmt_row_in_the_member_gate() {
    let docs = ids(&plan_gates(&plan(), &change(&["docs/adr/0999-x.md"]), &facts()));
    let heavy_words = ["test", "nextest", "doctest", "clippy", "fmt", "vitest", "playwright"];
    let found: Vec<&str> = docs
        .iter()
        .map(String::as_str)
        .filter(|id| heavy_words.iter().any(|w| id.contains(w)))
        .collect();
    assert_eq!(found, ["conformance-tests"], "test-time rows of a docs-only change: {docs:?}");
    assert!(docs.iter().any(|id| id == "member-audits"), "{docs:?}");
    // The positive control (ER-33): the same probe sees the rows a code change plans.
    let code = ids(&plan_gates(&plan(), &change(&["crates/paddock-proc/src/lib.rs"]), &facts()));
    assert!(
        code.iter().any(|id| id.contains("clippy")) && code.iter().any(|id| id.starts_with("fmt")),
        "{code:?}"
    );
}

/// Decision 837 of 2026-12-21: a change under `.gitea/` is a change of the dev tool's tests (they read the workflows and actions, input
/// `ci-files-planner`), so the dev tool's test row is planned for it, though no file of the workspace changed. A note beside it is not code,
/// and a plan without the workspace plans nothing for it.
#[test]
fn a_change_under_gitea_plans_the_dev_tools_test_row() {
    let mut with = plan();
    with["packages"]["tools/paddock-dev"] = json!(["paddock-dev"]);
    let tests = |plan: &serde_json::Value, files: &[&str]| -> bool {
        ids(&plan_gates(plan, &change(files), &facts()))
            .iter()
            .any(|id| id == "tests tools/paddock-dev")
    };
    assert!(tests(&with, &[".gitea/workflows/ci.yml"]));
    assert!(tests(&with, &[".gitea/actions/job-record/action.yml"]));
    assert!(
        tests(&with, &["apps/debrief/paddock.ci.json"]),
        "an app's CI contract is a declared input that reaches the tool, outside .gitea/"
    );
    assert!(
        !tests(&with, &[".gitea/ISSUE_TEMPLATE/bug.yml"]),
        "a file under .gitea/ that no declared input reaches the tool with plans nothing"
    );
    assert!(!tests(&with, &[".gitea/actions/README.md"]), "a note is not code");
    assert!(
        !tests(&with, &["crates/paddock-proc/src/lib.rs"]),
        "a change elsewhere does not plan it"
    );
    assert!(
        !tests(&plan(), &[".gitea/workflows/ci.yml"]),
        "no dev tool workspace in the plan, no row"
    );
}

/// Fail closed (ER-33): when the declared inputs of `docs/repo-graph.toml` cannot be read, whether a changed file reaches the dev tool is
/// unknown, so the row is planned for any code change of a plan that has the workspace, an app-only one included. With the declarations
/// readable the same app-only change plans nothing for the tool.
#[test]
fn unreadable_declared_inputs_plan_the_dev_tools_row_for_an_app_only_change() {
    let mut with = plan();
    with["packages"]["tools/paddock-dev"] = json!(["paddock-dev"]);
    let tests = |facts: &Facts| -> bool {
        ids(&plan_gates(&with, &change(&["apps/x/app/src/main.rs"]), facts))
            .iter()
            .any(|id| id == "tests tools/paddock-dev")
    };
    let mut unreadable = facts();
    unreadable.repo_inputs = Err("docs/repo-graph.toml cannot be read".into());
    assert!(tests(&unreadable), "unknown reach: the row is planned");
    assert!(
        !tests(&facts()),
        "control: with the declarations readable an app-only change plans no dev tool row"
    );
}

/// One changed line in each app's AGENTS.md cost 20 minutes of Clippy (train bw): documentation next to code cannot change what Clippy or
/// rustfmt say, as the test rows already knew (`touched_workspaces`), so the lint rows read the same "own" workspaces. The controls: an
/// app `.rs` change plans the app's Clippy, fmt and Windows Clippy, and a doc beside a `.rs` change does not hide it.
#[test]
fn a_documentation_change_in_an_app_plans_no_clippy_or_fmt_row_and_a_rust_change_does() {
    let lint = |files: &[&str]| -> Vec<String> {
        ids(&plan_gates(&plan(), &change(files), &facts()))
            .into_iter()
            .filter(|id| id.starts_with("clippy") || id.starts_with("fmt"))
            .collect()
    };
    let docs = lint(&[
        "apps/dyno/AGENTS.md",
        "apps/pitwall/AGENTS.md",
        "crates/README.md",
        "apps/dyno/docs/x.txt",
    ]);
    assert!(docs.is_empty(), "documentation plans a lint row: {docs:?}");
    let code = lint(&["apps/dyno/app/src-tauri/src/lib.rs"]);
    for row in ["clippy apps/dyno", "clippy-windows apps/dyno", "fmt apps/dyno"] {
        assert!(code.iter().any(|id| id == row), "{row} missing: {code:?}");
    }
    // Narrow (review P2-5): a CHANGELOG, a notices file or a .txt can be read by code, so each still plans the rows.
    for f in [
        "apps/dyno/CHANGELOG.md",
        "apps/dyno/THIRD_PARTY_NOTICES.md",
        "apps/dyno/app/notes.txt",
    ] {
        assert!(lint(&[f]).iter().any(|id| id == "clippy apps/dyno"), "{f} must plan the lint rows");
    }
    let both = lint(&["apps/dyno/AGENTS.md", "apps/dyno/app/src-tauri/src/lib.rs"]);
    assert!(both.iter().any(|id| id == "clippy apps/dyno"), "{both:?}");
}

#[test]
fn the_conformance_tests_run_in_a_push_only_when_the_change_reaches_conformance_and_always_in_the_member_gate() {
    let always = json!({"conformance": true, "apps": [], "packages": {}, "why": {"conformance": [crate::plan::CONFORMANCE_ALWAYS]}});
    let change = change(&["apps/dyno/src/a.rs"]);
    let push = Facts {
        member_gate: false,
        ..facts()
    };
    let skipped = plan_gates(&always, &change, &push);
    assert!(!ids(&skipped).contains(&"conformance-tests".to_string()), "{skipped:?}");
    assert!(
        skipped
            .iter()
            .any(|p| matches!(p, Planned::Skip { id, .. } if id == "conformance-tests")),
        "the row says why it did not run: {skipped:?}"
    );
    // The conformance row itself still runs on every push (ER-41).
    assert!(ids(&skipped).contains(&"conformance".to_string()));
    // Positive controls: a change the planner says reaches conformance runs them; the member gate runs them whatever changed; a plan
    // without `why` (not made with explain) runs them too (fail closed).
    let reached = json!({"conformance": true, "apps": [], "packages": {},
        "why": {"conformance": ["conformance/src/checks/C79-orphan-guard-hooks.mjs", crate::plan::CONFORMANCE_ALWAYS]}});
    assert!(ids(&plan_gates(&reached, &change, &push)).contains(&"conformance-tests".to_string()));
    assert!(
        ids(&plan_gates(&always, &change, &facts())).contains(&"conformance-tests".to_string()),
        "the member gate"
    );
    assert!(ids(&plan_gates(&plan(), &change, &push)).contains(&"conformance-tests".to_string()));
}

/// The approvals' stage (user decision 2026-11-27): a developer's push judges a missing approval as a warning, the member gate as an
/// error. The rows that judge approvals (the Rust conformance checks and C100) get it from the environment.
#[test]
fn the_rows_that_judge_approvals_carry_the_stage_of_the_run() {
    let stage_of = |member_gate: bool, landing: bool, id: &str| {
        let f = Facts {
            member_gate,
            landing,
            ..facts()
        };
        let planned = plan_gates(
            &json!({"conformance": false, "apps": [], "packages": {}}),
            &change(&["docs/x.md"]),
            &f,
        );
        let row = run_gates(&planned)
            .into_iter()
            .find(|g| g.id == id)
            .cloned()
            .unwrap_or_else(|| panic!("{id} is not run: {planned:?}"));
        row.env
            .iter()
            .find(|(k, _)| k == crate::check::growth_approval::STAGE_ENV)
            .map(|(_, v)| v.clone())
    };
    for id in ["conformance", "gates-register"] {
        assert_eq!(stage_of(false, false, id).as_deref(), Some("branch-push"), "{id}: a push");
        assert_eq!(stage_of(true, false, id).as_deref(), Some("member-gate"), "{id}: the member gate");
        assert_eq!(
            stage_of(false, true, id).as_deref(),
            Some("landing"),
            "{id}: the push check of a landing"
        );
    }
}

// ---- the overlap-tests row of `merge sync-member` (ER-21: green alone, broken with main) ----

/// Member and main both changed package X: the sync tip plans the host tests of X, narrowed to it, through the test cache.
#[test]
fn a_package_both_sides_changed_plans_its_overlap_tests_narrowed_to_it() {
    let planned = plan_gates(
        &plan(),
        &change(&["crates/paddock-proc/src/lib.rs"]),
        &with_overlap(overlap_of("crates", &["paddock-proc"])),
    );
    let rows = overlap_rows(&planned);
    assert_eq!(rows.len(), 1, "{:?}", ids(&planned));
    let Planned::Run(g) = rows[0] else {
        panic!("not a run: {:?}", ids(&planned))
    };
    assert_eq!(g.id, "overlap-tests crates");
    assert!(
        g.args.windows(2).any(|w| w == ["--filter", "package(=paddock-proc)"]),
        "{:?}",
        g.args
    );
    assert!(g.args.contains(&"test-cache".to_string()) && g.heavy, "{:?}", g.args);
}

/// The sides touched disjoint packages: the row is skipped with that reason, never planned to run and never silent.
#[test]
fn disjoint_packages_skip_the_overlap_tests_with_the_reason() {
    let planned = plan_gates(
        &plan(),
        &change(&["crates/paddock-proc/src/lib.rs"]),
        &with_overlap(super::super::overlap::Overlap::Packages(Default::default())),
    );
    assert!(
        matches!(overlap_rows(&planned).as_slice(), [Planned::Skip { id, reason }] if id == "overlap-tests" && reason.text().contains("disjoint")),
        "{:?}",
        ids(&planned)
    );
}

/// Positive control (ER-33): an overlap that could not be computed is `not measured`, never a skip that reads as a pass.
#[test]
fn an_overlap_that_cannot_be_told_is_not_measured_never_a_skip() {
    let planned = plan_gates(
        &plan(),
        &change(&["crates/paddock-proc/src/lib.rs"]),
        &with_overlap(super::super::overlap::Overlap::Unknown("x".into())),
    );
    assert!(
        matches!(overlap_rows(&planned).as_slice(), [Planned::NotMeasured { id, .. }] if id == "overlap-tests"),
        "{:?}",
        ids(&planned)
    );
}

/// A developer's push does not ask for it: a skip naming `merge sync-member`, and it runs without `--member-gate`.
#[test]
fn a_push_skips_the_overlap_tests_and_the_row_needs_no_member_gate() {
    let planned = plan_gates(&plan(), &change(&["crates/paddock-proc/src/lib.rs"]), &facts());
    assert!(matches!(overlap_rows(&planned).as_slice(), [Planned::Skip { reason, .. }] if reason.text().contains("sync-member")));
    let f = Facts {
        member_gate: false,
        ..with_overlap(overlap_of("crates", &["paddock-proc"]))
    };
    let planned = plan_gates(&plan(), &change(&["crates/paddock-proc/src/lib.rs"]), &f);
    assert!(
        matches!(overlap_rows(&planned).as_slice(), [Planned::Run(_)]),
        "{:?}",
        ids(&planned)
    );
}

/// Train ad: the overlap named `crates/paddock-ipc/fuzz` (both the member and main changed it), a cargo-fuzz workspace with no nextest `ci`
/// profile, and nextest stopped with "profile `ci` not found". The overlap uses the workspace set of `tests <ws>`: a fuzz workspace is
/// never a target, and the other workspaces of the same overlap still are.
#[test]
fn a_fuzz_workspace_in_both_changes_is_never_an_overlap_target() {
    let by_ws = std::collections::BTreeMap::from([
        ("crates/paddock-ipc/fuzz".to_string(), named("paddock-ipc-fuzz")),
        ("crates".to_string(), named("paddock-ipc")),
    ]);
    let o = super::super::overlap::Overlap::Packages(by_ws);
    let planned = plan_gates(&plan(), &change(&["crates/paddock-ipc/src/lib.rs"]), &with_overlap(o));
    let ids: Vec<&str> = overlap_rows(&planned).iter().map(|p| id_of(p)).collect();
    assert_eq!(ids, ["overlap-tests crates"], "{ids:?}");
    // Only a fuzz workspace in common: nothing the gate tests, so a skip with the reason, never a run.
    let only = super::super::overlap::Overlap::Packages(std::collections::BTreeMap::from([(
        "crates/paddock-ipc/fuzz".to_string(),
        named("paddock-ipc-fuzz"),
    )]));
    let planned = plan_gates(&plan(), &change(&["crates/paddock-ipc/src/lib.rs"]), &with_overlap(only));
    assert!(
        matches!(overlap_rows(&planned).as_slice(), [Planned::Skip { id, .. }] if id == "overlap-tests"),
        "{:?}",
        ids
    );
}

/// The graph plans `"packages": {}` for a change to a crate's test files only (it narrows by test target), and the push gate used to
/// read "no Cargo workspace" and skip the format, Clippy and lockfile rows (found in train ap). The plan now names the reached test
/// targets' packages (`graph.<project>.targetPackages`) and `plan::reached_workspaces` reads them (ER-21). ER-33's control: a plan with
/// neither still reaches no workspace.
#[test]
fn a_crates_test_file_only_change_plans_the_fmt_and_clippy_rows_of_its_workspace() {
    let files = ["crates/paddock-git/tests/it/reader.rs"];
    let bare = json!({"conformance": true, "crates": true, "apps": [], "packages": {},
                      "graph": {"crates": {"narrow": {"phases": ["fmt"]}}}});
    let blind = plan_gates(&bare, &change(&files), &facts());
    assert!(
        !ids(&blind).iter().any(|i| i == "fmt crates"),
        "control: a plan that names no package reaches no workspace: {:?}",
        ids(&blind)
    );
    let plan = json!({"conformance": true, "crates": true, "apps": [], "packages": {},
                      "graph": {"crates": {"narrow": {"phases": ["fmt"]}, "targetPackages": {"crates": ["paddock-git"]}}}});
    let got = ids(&plan_gates(&plan, &change(&files), &facts()));
    for row in ["fmt crates", "clippy crates", "lockfile crates"] {
        assert!(got.iter().any(|i| i == row), "{row} missing: {got:?}");
    }
}

/// The rule54 row (user decision 340, 2026-12-09; ER-21, third instance): a branch that reaches a release app through a shared crate or an
/// inactive app and holds no green apps-on trial of its head says `rule54: needed (<apps>)` NOT MEASURED, with the command that makes the
/// trial. Every state of what was read plans exactly one `rule54` entry, so deleting the row fails here (ER-33).
#[test]
fn the_rule54_row_says_needed_not_measured_for_a_branch_without_its_apps_on_trial_and_is_never_dropped() {
    use crate::merge_check::member_rule54::Reach;
    let plan_row = |r: Rule54Fact| -> Vec<Planned> {
        let f = Facts { rule54: r, ..facts() };
        plan_gates(&plan(), &change(&["crates/paddock-proc/src/lib.rs"]), &f)
            .into_iter()
            .filter(|p| match p {
                Planned::Run(g) => g.id == "rule54",
                Planned::Skip { id, .. } | Planned::NotMeasured { id, .. } | Planned::Broken { id, .. } => id == "rule54",
            })
            .collect()
    };
    let needed = Reach::Needed {
        apps: vec!["dyno".into(), "pitwall".into()],
        why: "no trial of this head ran with them switched on".into(),
        next: crate::merge_check::member_rule54::trial_command("feat/x", &["dyno".into(), "pitwall".into()]),
    };
    for fact in [
        Rule54Fact::NotAsked,
        Rule54Fact::Read(Err("planner down".into())),
        Rule54Fact::Read(Ok(Reach::NotApplicable)),
        Rule54Fact::Read(Ok(Reach::Held(Some(7)))),
        Rule54Fact::Read(Ok(needed.clone())),
    ] {
        assert_eq!(plan_row(fact.clone()).len(), 1, "exactly one rule54 entry for {fact:?}");
    }
    match plan_row(Rule54Fact::Read(Ok(needed))).as_slice() {
        [Planned::NotMeasured { reason, next, .. }] => {
            assert!(reason.starts_with("rule54: needed (dyno, pitwall)"), "{reason}");
            assert!(next.contains("--trial feat/x --onto origin/main --activate dyno,pitwall"), "{next}");
        }
        other => panic!("{other:?}"),
    }
    // Everything else is a skip with a closed reason that is not a pass, except what could not be read: not measured.
    let code = |r: Rule54Fact| match plan_row(r).as_slice() {
        [Planned::Skip { reason, .. }] => reason.code().to_string(),
        [Planned::NotMeasured { .. }] => "not measured".to_string(),
        other => panic!("{other:?}"),
    };
    assert_eq!(code(Rule54Fact::NotAsked), "not-here");
    assert_eq!(code(Rule54Fact::Read(Ok(Reach::NotApplicable))), "untouched");
    assert_eq!(code(Rule54Fact::Read(Ok(Reach::Held(None)))), "held");
    assert_eq!(code(Rule54Fact::Read(Err("planner down".into()))), "not measured");
    assert!(crate::gate_rows::row_set().contains(&"rule54") && crate::gate_rows::advisory_at_push("rule54"));
    assert!(!crate::gate_rows::advisory_at_push("goldens"), "only the rule54 row is advisory");
}

/// A developer's push reports the rule54 row and goes on (a push cannot hold the trial of its own pushed head): the row is still not
/// proven, shown with its next step, and never a pass; every other not-measured row still stops the push.
#[test]
fn an_unmet_rule54_row_is_reported_but_does_not_stop_a_push_while_any_other_not_measured_row_does() {
    let rule54 = || Row::not_measured("rule54: needed (dyno)", "run ./dev ci dispatch ci.yml --trial b --activate dyno");
    let other = || Row::not_measured("which generators the change reaches could not be told", "run gen check");
    let mut rows = vec![("rule54".to_string(), rule54())];
    super::super::excuse_advisory(&mut rows);
    assert_eq!(rows[0].1.kind(), Kind::Accepted, "excused by the table, never passed");
    assert_ne!(rows[0].1.kind(), Kind::Passed);
    let report = render("h", &rows);
    assert_eq!(report.exit, Exit::Ok, "{}", report.text);
    assert!(
        report.text.contains("rule54: needed (dyno)") && report.text.contains("does not stop the push"),
        "{}",
        report.text
    );
    assert!(
        report.text.contains("run ./dev ci dispatch"),
        "the next step is shown: {}",
        report.text
    );
    // positive control: the same not-measured outcome in any other row (or beside it) stops the push
    let mut rows = vec![("rule54".to_string(), rule54()), ("goldens".to_string(), other())];
    super::super::excuse_advisory(&mut rows);
    assert_eq!(rows[1].1.kind(), Kind::NotMeasured);
    assert_eq!(render("h", &rows).exit, Exit::NotMeasured);
    // and the person's override is not what excused it: nothing is logged for the table's own rule
    assert_eq!(rows[0].1.excused_by.as_deref(), Some(super::super::ADVISORY));
}
