//! Tests of the TypeScript rows ([`super::ts_rows`], user decision 415): which rows a change plans, what each runs, and what the
//! tools' own configs say about the real repository. The positive controls that start the real tools on planted errors are
//! `tests/it/ts_rows.rs` (ER-33).
use super::gates::{Planned, plan_gates};
use super::skip::{SkipReason, Untouched};
use super::tests::{change, facts};
use super::ts_rows::{self, TsFacts, TsProject};
use serde_json::json;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn project(id: &str, dir: &str) -> TsProject {
    TsProject {
        id: id.into(),
        dir: dir.into(),
        tsconfigs: vec!["tsconfig.app.json".into(), "tsconfig.spec.json".into()],
        playwright: vec!["playwright.config.ts".into(), "e2e/screenshots/playwright.config.ts".into()],
    }
}

fn with(projects: Vec<TsProject>) -> super::gates::Facts {
    let mut f = facts();
    f.ts = TsFacts {
        projects: Ok(projects),
        not_ready: None,
    };
    f
}

fn ids(rows: &[Planned]) -> Vec<String> {
    rows.iter()
        .map(|p| match p {
            Planned::Run(g) => format!("run {}", g.id),
            Planned::Skip { id, .. } => format!("skip {id}"),
            Planned::NotMeasured { id, .. } => format!("not measured {id}"),
            Planned::Broken { id, .. } => format!("broken {id}"),
        })
        .collect()
}

#[test]
fn a_change_that_reaches_no_typescript_skips_the_three_rows_with_the_reason() {
    let rows = ts_rows::rows(&change(&["docs/rules.md"]), &with(Vec::new()));
    assert_eq!(ids(&rows), ["skip tsc", "skip eslint", "skip playwright-list"]);
    for r in &rows {
        assert!(
            matches!(
                r,
                Planned::Skip {
                    reason: SkipReason::Untouched(Untouched::TypeScript),
                    ..
                }
            ),
            "{r:?}"
        );
    }
}

#[test]
fn a_reached_project_plans_each_row_through_the_throttle_in_its_own_folder() {
    let f = with(vec![project("apps/dyno", "apps/dyno/app")]);
    let rows = ts_rows::rows(
        &change(&[
            "apps/dyno/app/src/a.ts",
            "apps/dyno/app/src/b.spec.ts",
            "apps/dyno/app/src/c.d.ts",
            "docs/x.md",
        ]),
        &f,
    );
    assert_eq!(
        ids(&rows),
        ["run tsc apps/dyno", "run eslint apps/dyno", "run playwright-list apps/dyno"]
    );
    for r in &rows {
        let Planned::Run(g) = r else { panic!("{r:?}") };
        assert!(g.heavy, "{}: every row goes through throttle (decision 415)", g.id);
        assert_eq!(g.cwd, "apps/dyno/app", "{}", g.id);
    }
    let Planned::Run(tsc) = &rows[0] else { unreachable!() };
    assert_eq!(
        &tsc.args[3..],
        ["../../..", "tsconfig.app.json", "tsconfig.spec.json"],
        "the repository root, then one `tsc --noEmit -p` per build and test tsconfig"
    );
    assert_eq!(tsc.args[1], ts_rows::TSC_SCRIPT);
    let Planned::Run(lint) = &rows[1] else { unreachable!() };
    assert_eq!(lint.program, "npx");
    assert_eq!(
        &lint.args[5..],
        ["src/a.ts", "src/b.spec.ts"],
        "the changed .ts files of the project, relative to it, no declaration file"
    );
    let Planned::Run(list) = &rows[2] else { unreachable!() };
    assert_eq!(&list.args[3..], ["playwright.config.ts", "e2e/screenshots/playwright.config.ts"]);
    assert_eq!(list.args[1], ts_rows::LIST_SCRIPT);
}

#[test]
fn eslint_is_skipped_when_no_typescript_file_of_the_project_changed_but_the_configs_are_still_listed() {
    let f = with(vec![project("ui", "ui")]);
    let rows = ts_rows::rows(&change(&["ui/projects/paddock-e2e/package.json", "apps/dyno/app/src/a.ts"]), &f);
    assert_eq!(ids(&rows), ["run tsc ui", "skip eslint ui", "run playwright-list ui"]);
}

#[test]
fn a_push_reaching_an_inactive_app_plans_its_three_rows() {
    let mut f = with(vec![project("apps/dyno", "apps/dyno/app"), project("ui", "ui")]);
    f.inactive = Ok(BTreeSet::from(["dyno".to_string()]));
    let rows = ts_rows::rows(&change(&["apps/dyno/app/src/a.ts"]), &f);
    let ids = ids(&rows);
    assert_eq!(
        &ids[..3],
        ["run tsc apps/dyno", "run eslint apps/dyno", "run playwright-list apps/dyno"],
        "decision 415, amended: CI runs nothing of an inactive app, so its rows run here"
    );
    assert!(ids[3].starts_with("run tsc ui"), "{ids:?}");
    // Through the whole planner and the row table too, not only the module's own function.
    let planned = plan_gates(
        &json!({"apps": ["dyno"], "kinds": {"dyno": ["ui"]}}),
        &change(&["apps/dyno/app/src/a.ts"]),
        &f,
    );
    for id in ["tsc apps/dyno", "eslint apps/dyno", "playwright-list apps/dyno"] {
        assert!(
            planned.iter().any(|p| matches!(p, Planned::Run(g) if g.id == id)),
            "{id}: {planned:?}"
        );
    }
}

#[test]
fn tools_that_are_not_installed_are_not_measured_and_name_the_register_entry() {
    let mut f = with(vec![project("ui", "ui")]);
    f.ts.not_ready = Some("node_modules/.bin has no tsc".into());
    let rows = ts_rows::rows(&change(&["ui/a.ts"]), &f);
    assert_eq!(
        ids(&rows),
        ["not measured tsc ui", "not measured eslint ui", "not measured playwright-list ui"]
    );
    let Planned::NotMeasured { next, .. } = &rows[0] else {
        unreachable!()
    };
    assert!(next.contains("./dev worktree ready --needs node-modules"), "{next}");
}

#[test]
fn projects_that_cannot_be_read_break_the_rows_and_a_project_without_tsconfigs_breaks_its_tsc_row() {
    let mut f = facts();
    f.ts = TsFacts {
        projects: Err("apps/dyno/app/angular.json is not valid JSON".into()),
        not_ready: None,
    };
    let rows = ts_rows::rows(&change(&["ui/a.ts"]), &f);
    assert_eq!(ids(&rows), ["broken tsc", "broken eslint", "broken playwright-list"]);
    let mut empty = project("ui", "ui");
    empty.tsconfigs.clear();
    let rows = ts_rows::rows(&change(&["ui/a.ts"]), &with(vec![empty]));
    assert_eq!(ids(&rows)[0], "broken tsc ui");
}

#[test]
fn the_planner_plans_the_rows_and_the_row_table_knows_them() {
    let f = with(vec![project("ui", "ui")]);
    let plan = json!({"apps": [], "packages": {}, "ui": true});
    let planned = plan_gates(&plan, &change(&["ui/a.ts"]), &f);
    for id in ["tsc ui", "eslint ui", "playwright-list ui"] {
        assert!(
            planned.iter().any(|p| matches!(p, Planned::Run(g) if g.id == id)),
            "{id}: {:?}",
            ids(&planned)
        );
        assert!(crate::gate_rows::kind_of(id).is_some(), "{id} has no entry in gate_rows::ROWS");
    }
    assert!(
        !super::gates::NOT_RUN.iter().any(|(what, _)| what.contains("eslint, tsc")),
        "the register no longer lists the touched TypeScript as a CI-only check"
    );
}

#[test]
fn tsconfigs_are_the_build_and_test_targets_of_the_angular_json_in_options_and_configurations() {
    let angular = json!({"projects": {
        "a": {"architect": {
            "build": {"options": {"tsConfig": "tsconfig.app.json"}, "configurations": {"production": {"tsConfig": "tsconfig.prod.json"}, "dev": {}}},
            "test": {"options": {"tsConfig": "tsconfig.spec.json"}},
            "lint": {"options": {"tsConfig": "never.json"}}}},
        "b": {"architect": {"build": {"options": {"tsConfig": "tsconfig.app.json"}}}}}});
    assert_eq!(
        ts_rows::tsconfigs_of(&angular),
        ["tsconfig.app.json", "tsconfig.prod.json", "tsconfig.spec.json"]
    );
    assert!(ts_rows::tsconfigs_of(&json!({})).is_empty());
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the repository")
        .to_path_buf()
}

/// The real repository: every Angular workspace the plan can reach has tsconfigs that exist, and the tracked Playwright configs are found.
/// Live read through the one reader, as the push does (ER-42).
#[test]
fn the_real_angular_workspaces_give_tsconfigs_and_playwright_configs() {
    let root = repo();
    let tracked = [
        "ui/playwright.config.ts",
        "apps/dyno/app/playwright.config.ts",
        "apps/dyno/app/e2e/screenshots/playwright.config.ts",
        "apps/dyno/app/node_modules/x/playwright.config.ts",
    ]
    .map(String::from);
    let plan = json!({"ui": true, "apps": ["dyno"], "kinds": {"dyno": ["rust", "ui"]}});
    let facts = ts_rows::read(&root, &plan, &tracked);
    let projects = facts.projects.expect("the real angular.json files read");
    let ids: Vec<&str> = projects.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, ["ui", "apps/dyno"]);
    for p in &projects {
        assert!(!p.tsconfigs.is_empty(), "{}", p.id);
        for t in &p.tsconfigs {
            assert!(root.join(&p.dir).join(t).exists(), "{}: {t}", p.id);
        }
    }
    assert_eq!(projects[0].playwright, ["playwright.config.ts"]);
    assert_eq!(
        projects[1].playwright,
        ["e2e/screenshots/playwright.config.ts", "playwright.config.ts"]
    );
    assert!(projects[1].tsconfigs.iter().any(|t| t == "tsconfig.app.json"));
}

#[test]
fn an_angular_json_that_names_a_missing_tsconfig_is_an_error_not_a_skip() {
    let dir = tempfile::tempdir().expect("temp dir");
    let app = dir.path().join("apps/x/app");
    std::fs::create_dir_all(&app).expect("mkdir");
    std::fs::write(dir.path().join("apps/x/paddock.ci.json"), "{}").expect("contract");
    std::fs::write(
        app.join("angular.json"),
        r#"{"projects":{"x":{"architect":{"build":{"options":{"tsConfig":"gone.json"}}}}}}"#,
    )
    .expect("angular");
    let plan = json!({"apps": ["x"], "kinds": {"x": ["ui"]}});
    let err = ts_rows::read(dir.path(), &plan, &[]).projects.expect_err("a missing tsconfig");
    assert!(err.contains("gone.json"), "{err}");
}
