//! Tests of the `bundle-budget` row ([`super::bundle_budget`], user decision 416). The positive control that starts the real checker on an
//! over-budget fixture is `tests/it/bundle_budget.rs` (ER-33).
use super::bundle_budget::{self, BudgetApp, BudgetFacts};
use super::gates::{Facts, Planned, plan_gates};
use super::skip::{SkipReason, Untouched};
use super::tests::{change, facts};
use serde_json::json;
use std::collections::BTreeSet;

fn app(name: &str, windows: &[&str]) -> BudgetApp {
    BudgetApp {
        app: name.into(),
        dir: format!("apps/{name}/app"),
        windows: windows.iter().map(|w| w.to_string()).collect(),
    }
}

fn with(apps: Vec<BudgetApp>) -> Facts {
    let mut f = facts();
    f.budget = BudgetFacts {
        apps: Ok(apps),
        not_ready: None,
    };
    f
}

#[test]
fn an_app_with_a_declared_budget_gets_one_heavy_row_that_builds_then_checks_every_configured_window() {
    let rows = bundle_budget::rows(
        &change(&["apps/debrief/app/src/a.ts"]),
        &with(vec![app("debrief", &["about", "main", "popout"])]),
    );
    let [Planned::Run(g)] = rows.as_slice() else { panic!("{rows:?}") };
    assert_eq!(g.id, "bundle-budget apps/debrief");
    assert_eq!(g.cwd, "apps/debrief/app");
    assert!(g.heavy, "a production build goes through throttle");
    assert_eq!(g.args[1], bundle_budget::BUDGET_SCRIPT);
    assert_eq!(&g.args[3..], ["../../..", "debrief"]);
    let script = bundle_budget::BUDGET_SCRIPT;
    assert!(
        script.contains("ng build --stats-json") && script.contains("window-weight --app"),
        "{script}"
    );
    assert!(
        !script.contains("--max"),
        "no budget number in the row, the file holds them: {script}"
    );
    assert!(g.next.contains("about, main, popout"), "{}", g.next);
}

#[test]
fn an_app_without_a_budget_is_skipped_with_the_reason_and_no_app_is_one_skip() {
    let rows = bundle_budget::rows(&change(&["apps/dyno/app/src/a.ts"]), &with(vec![app("dyno", &[])]));
    assert!(
        matches!(&rows[0], Planned::Skip { id, reason: SkipReason::Untouched(Untouched::BundleBudget) } if id == "bundle-budget apps/dyno")
    );
    assert!(SkipReason::Untouched(Untouched::BundleBudget).text().contains("windowWeight"));
    let none = bundle_budget::rows(&change(&["docs/a.md"]), &with(vec![]));
    assert!(matches!(&none[0], Planned::Skip { id, .. } if id == "bundle-budget"));
}

#[test]
fn the_row_runs_for_an_inactive_app_too() {
    let mut f = with(vec![app("debrief", &["main"])]);
    f.inactive = Ok(BTreeSet::from(["debrief".to_string()]));
    let planned = plan_gates(
        &json!({"apps": ["debrief"], "kinds": {"debrief": ["ui"]}}),
        &change(&["apps/debrief/app/src/a.ts"]),
        &f,
    );
    assert!(
        planned
            .iter()
            .any(|p| matches!(p, Planned::Run(g) if g.id == "bundle-budget apps/debrief")),
        "{planned:?}"
    );
}

#[test]
fn a_build_that_cannot_start_is_not_measured_and_names_the_register_entry() {
    let mut f = with(vec![app("debrief", &["main"])]);
    f.budget.not_ready = Some(("ui/dist/paddock-ui is not built".into(), "ui-dist"));
    let rows = bundle_budget::rows(&change(&["apps/debrief/app/src/a.ts"]), &f);
    let Planned::NotMeasured { next, .. } = &rows[0] else {
        panic!("{rows:?}")
    };
    assert!(next.contains("./dev worktree ready --needs ui-dist"), "{next}");
}

#[test]
fn an_unreadable_budget_file_breaks_the_row() {
    let mut f = facts();
    f.budget.apps = Err("apps/debrief/paddock.conformance.json is not valid JSON".into());
    let rows = bundle_budget::rows(&change(&["apps/debrief/app/src/a.ts"]), &f);
    assert!(matches!(&rows[0], Planned::Broken { id, .. } if id == "bundle-budget"));
}

#[test]
fn the_real_repository_declares_debriefs_windows_and_the_reader_finds_them() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let plan = json!({"apps": ["debrief"], "kinds": {"debrief": ["ui"]}});
    let read = bundle_budget::read(&root, &plan);
    let apps = read.apps.expect("the reader reads the real files");
    assert_eq!(apps.len(), 1, "{apps:?}");
    assert_eq!(apps[0].dir, "apps/debrief/app");
    assert_eq!(apps[0].windows, ["about", "main", "popout"]);
}
