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
    // a developer's push runs it, and it is decided first
    assert!(!crate::gate_rows::is_slow("merge-check"));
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

/// Rule 50: a docs-only change plans no per-workspace test, Clippy or fmt row. The only test-time rows left are the two repository-wide
/// ones the user put on every change (ER-41, 2026-11-14 and 2026-11-17): `conformance-tests` and `member-audits`. They are the
/// named exceptions; a third one would fail this test.
#[test]
fn a_docs_only_change_plans_no_per_workspace_test_clippy_or_fmt_row() {
    let docs = ids(&plan_gates(&plan(), &change(&["docs/adr/0999-x.md"]), &facts()));
    let heavy_words = ["test", "nextest", "doctest", "clippy", "fmt", "vitest", "playwright"];
    let found: Vec<&str> = docs
        .iter()
        .map(String::as_str)
        .filter(|id| heavy_words.iter().any(|w| id.contains(w)))
        .collect();
    assert_eq!(found, ["conformance-tests"], "test-time rows of a docs-only change: {docs:?}");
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
fn the_conformance_tests_run_in_a_push_only_when_the_change_reaches_conformance() {
    let always = json!({"conformance": true, "apps": [], "packages": {}, "why": {"conformance": [crate::plan::CONFORMANCE_ALWAYS]}});
    let change = change(&["apps/dyno/src/a.rs"]);
    let push = facts();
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
    // Positive controls: a change the planner says reaches conformance runs them; a plan
    // without `why` (not made with explain) runs them too (fail closed).
    let reached = json!({"conformance": true, "apps": [], "packages": {},
        "why": {"conformance": ["conformance/src/checks/C79-orphan-guard-hooks.mjs", crate::plan::CONFORMANCE_ALWAYS]}});
    assert!(ids(&plan_gates(&reached, &change, &push)).contains(&"conformance-tests".to_string()));
    assert!(ids(&plan_gates(&plan(), &change, &push)).contains(&"conformance-tests".to_string()));
}

/// The approvals' stage (user decision 2026-11-27): a developer's push judges a missing approval as a warning, a landing as an
/// error. The rows that judge approvals (the Rust conformance checks and C100) get it from the environment.
#[test]
fn the_rows_that_judge_approvals_carry_the_stage_of_the_run() {
    let stage_of = |landing: bool, id: &str| {
        let f = Facts { landing, ..facts() };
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
        assert_eq!(stage_of(false, id).as_deref(), Some("branch-push"), "{id}: a push");
        assert_eq!(stage_of(true, id).as_deref(), Some("landing"), "{id}: the push check of a landing");
    }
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

/// The main-reads row: this program asks about the pushed range. A push without a commit of its own has nothing to ask about.
#[test]
fn the_main_reads_row_asks_about_the_pushed_range() {
    let planned = plan_gates(&plan(), &change(&["docs/x.md"]), &facts());
    let row = run_gates(&planned).into_iter().find(|g| g.id == "main-reads").unwrap();
    assert_eq!(row.args, ["check", "main-reads", "--range", "abc..HEAD"]);
    assert_eq!(row.program, "/x/dev");
    let none = Change {
        ranges: vec![],
        ..change(&["docs/x.md"])
    };
    let planned = plan_gates(&plan(), &none, &facts());
    assert!(
        planned
            .iter()
            .any(|p| matches!(p, Planned::Skip { id, reason } if id == "main-reads" && reason.text().contains("no commit of its own")))
    );
}

/// Whatever kept the row from an answer: a program that isn't there, a cap, a crash of the runner. It warns with its reason and next step.
#[test]
fn a_main_reads_row_that_never_answered_warns_with_its_reason() {
    let mut planned = plan_gates(&plan(), &change(&["docs/x.md"]), &facts());
    planned.retain(|p| matches!(p, Planned::Run(g) if g.id == "main-reads"));
    assert_eq!(planned.len(), 1);
    let id = || vec!["main-reads".to_string()];
    for fake in [
        Fake {
            unstartable: id(),
            ..Default::default()
        },
        Fake {
            cut_short: id(),
            ..Default::default()
        },
        Fake {
            panics: id(),
            ..Default::default()
        },
    ] {
        let rows = run_all(&planned, &fake);
        assert_eq!(rows[0].1.kind(), Kind::Warned, "{:?}", rows[0]);
        let rep = super::super::render("head", &rows);
        assert_eq!(rep.exit, Exit::Ok, "{}", rep.text);
        let line = rep.text.lines().find(|l| l.starts_with("WARNING       main-reads")).unwrap();
        assert!(line.contains(&rows[0].1.reason()) && line.contains("Next: "), "{line}");
        let (shared, run) = super::super::outcome::fold(&rows, &test_subject());
        assert_eq!(shared.exit(), Exit::Ok);
        assert_eq!(run.json()["status"], "not-measured", "a run of only this row proved nothing");
    }
}
