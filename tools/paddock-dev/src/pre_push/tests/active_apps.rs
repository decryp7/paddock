use super::*;
use crate::pre_push::gates::{inactive_label, inactive_reason};
use crate::pre_push::{inactive_apps, inactive_note};

fn off(apps: &[&str]) -> Facts {
    Facts {
        inactive: Ok(apps.iter().map(|a| a.to_string()).collect()),
        ..facts()
    }
}

const FILES: &[&str] = &["crates/paddock-proc/src/lib.rs", "apps/dyno/src/a.rs", "apps/pitwall/src/a.rs"];

fn skipped(planned: &[Planned], id: &str) -> Option<String> {
    planned.iter().find_map(|p| match p {
        Planned::Skip { id: i, reason } if i == id => Some(reason.text()),
        _ => None,
    })
}

#[test]
fn an_inactive_apps_own_rows_are_skipped_and_named_as_inactive() {
    let planned = plan_gates(&plan(), &change(FILES), &off(&["dyno", "pitwall", "debrief"]));
    let ran = ids(&planned);
    for ws in ["apps/dyno", "apps/pitwall"] {
        for kind in crate::gate_rows::inactive_skipped_lint_kinds() {
            let id = format!("{kind} {ws}");
            assert!(!ran.iter().any(|r| r == &id), "{id} ran: {ran:?}");
            let reason = skipped(&planned, &id).unwrap_or_else(|| panic!("{id} is not named: {planned:?}"));
            assert!(reason.starts_with(&inactive_label()), "{id}: {reason}");
        }
        // The lockfile is a generated file: it stays current whether the app is active or not (ER-40).
        assert!(ran.contains(&format!("lockfile {ws}")), "{ran:?}");
    }
    assert_eq!(inactive_label(), "inactive (docs/ci-active-apps.toml)");
    assert_eq!(skipped(&planned, "pitwall-scripts, pitwall-deny"), Some(inactive_reason("pitwall")));
    assert!(!ran.iter().any(|r| r.starts_with("pitwall-")), "{ran:?}");
}

/// Positive control: the same change with the apps active runs their rows (the skip above is the set's, not the plan's).
#[test]
fn an_active_apps_rows_run() {
    let planned = plan_gates(&plan(), &change(FILES), &off(&["debrief", "pitwall"]));
    let ran = ids(&planned);
    for id in ["fmt apps/dyno", "clippy apps/dyno", "clippy-windows apps/dyno"] {
        assert!(ran.contains(&id.to_string()), "{id} did not run: {ran:?}");
    }
    // The inactive Pitwall: its format is left out and named; its host Clippy runs (decision 229).
    assert!(skipped(&planned, "fmt apps/pitwall").is_some_and(|r| r.starts_with(&inactive_label())));
    assert!(ran.contains(&"clippy apps/pitwall".to_string()), "{ran:?}");
}

#[test]
fn the_foundation_rows_and_the_generators_always_run() {
    let files = ["crates/paddock-proc/src/lib.rs", "apps/dyno/crates/dyno-core/src/a.rs"];
    let planned = plan_gates(&plan(), &change(&files), &off(&["dyno", "pitwall", "debrief"]));
    let ran = ids(&planned);
    for id in [
        "fmt crates",
        "clippy crates",
        "clippy-windows crates",
        "clippy-windows crates",
        "conformance",
        "conformance-tests",
        "member-audits",
        "gates-register",
        "dyno-wire-fixtures",
    ] {
        assert!(ran.contains(&id.to_string()), "{id} did not run: {ran:?}");
    }
}

#[test]
fn a_set_that_cannot_be_read_runs_every_row_and_breaks_the_active_apps_row() {
    let f = Facts {
        inactive: Err("docs/ci-active-apps.toml cannot be read".into()),
        ..facts()
    };
    let planned = plan_gates(&plan(), &change(FILES), &f);
    assert!(ids(&planned).contains(&"clippy apps/dyno".to_string()));
    assert!(
        planned
            .iter()
            .any(|p| matches!(p, Planned::Broken { id, .. } if id == "active-apps")),
        "{planned:?}"
    );
    // Positive control: a set that was read has no such row.
    assert!(!format!("{:?}", plan_gates(&plan(), &change(FILES), &facts())).contains("active-apps"));
}

fn tree(active: &str) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("docs")).unwrap();
    std::fs::write(
        d.path().join(crate::active_apps::FILE),
        format!("decided = \"2026-11-24\"\nby = \"user\"\nreason = \"foundation first\"\nactive = {active}\nnext = []\n"),
    )
    .unwrap();
    d
}

#[test]
fn the_set_is_read_through_its_accessor_and_all_apps_runs_every_app() {
    let apps: BTreeSet<String> = ["dyno", "pitwall"].map(String::from).into();
    let d = tree("[\"dyno\"]");
    assert_eq!(inactive_apps(d.path(), &apps, false).unwrap(), ["pitwall".to_string()].into());
    assert!(
        inactive_apps(d.path(), &apps, true).unwrap().is_empty(),
        "--all-apps leaves no app out"
    );
    let planned = plan_gates(
        &plan(),
        &change(FILES),
        &Facts {
            inactive: inactive_apps(d.path(), &apps, true),
            ..facts()
        },
    );
    assert!(
        ids(&planned).contains(&"clippy apps/pitwall".to_string()),
        "--all-apps runs an inactive app's rows"
    );
    assert!(
        inactive_note(&Ok(BTreeSet::new()), true, &Default::default())
            .unwrap()
            .contains("--all-apps")
    );
    let note = inactive_note(
        &inactive_apps(d.path(), &apps, false),
        false,
        &[("pitwall".to_string(), json!({"cargo": ["app"]}))].into(),
    )
    .unwrap();
    assert!(
        note.contains("not passes (tested: pitwall by the weekly run;") && !note.contains("nightly"),
        "{note}"
    );
    // A typo or an unreadable file is an error, never "no app" or "every app".
    assert!(inactive_apps(tree("[\"dyon\"]").path(), &apps, false).unwrap_err().contains("dyon"));
    assert!(inactive_apps(tempfile::tempdir().unwrap().path(), &apps, false).is_err());
}

/// Decision 218 (2026-12-02): an inactive app that opted in with `windowsClippy` gets its Windows Clippy (cargo xwin, `-D warnings`)
/// in the push and the member gate, as a heavy row beside the others, while its format and host Clippy stay left out. Fails when the
/// row is skipped for an inactive app.
#[test]
fn an_inactive_apps_windows_clippy_runs_when_the_push_reaches_the_app() {
    let planned = plan_gates(&plan(), &change(FILES), &off(&["dyno", "pitwall", "debrief"]));
    for ws in ["apps/dyno", "apps/pitwall"] {
        let g = *run_gates(&planned)
            .iter()
            .find(|g| g.id == format!("clippy-windows {ws}"))
            .unwrap_or_else(|| panic!("clippy-windows {ws} is not planned for an inactive app: {planned:?}"));
        assert!(g.heavy, "a heavy row (through the slot and sccache): {g:?}");
        assert_eq!(g.need, Need::Tool("cargo-xwin".into()));
        assert_eq!(&g.args[..3], ["xwin", "clippy", "--config"], "{:?}", g.args);
        assert!(g.args.windows(3).any(|w| w == ["--", "-D", "warnings"]), "{:?}", g.args);
        assert!(g.args.iter().any(|a| a == "x86_64-pc-windows-msvc"), "{:?}", g.args);
        // The format row stays left out and named (the host Clippy runs too since decision 229).
        assert!(skipped(&planned, &format!("fmt {ws}")).is_some_and(|r| r.starts_with(&inactive_label())));
    }
    // A failing Windows lint of an inactive app fails the push: the row is a blocker, not an advisory.
    let rows = run_all(
        &planned,
        &Fake {
            fail: vec!["clippy-windows apps/dyno".into()],
            ..Fake::default()
        },
    );
    assert_eq!(rows.iter().filter(|(_, r)| r.kind() == Kind::Failed).count(), 1, "{rows:?}");
    // The row is part of the fast set the train runs first, and of the sync-member rows.
    assert!(!crate::gate_rows::is_slow("clippy-windows apps/dyno"));
    assert!(crate::gate_rows::sync_selectors().contains(&"clippy-windows"));
}

/// Decision 229 (2026-12-03), after decision 218: an inactive app the push reaches also gets the normal host-target Clippy
/// (`-D warnings`, as an active app's `clippy` row), a heavy row beside the others, while only its format stays left out. Fails when
/// the row is skipped for an inactive app, runs without `-D warnings`, or an unreached inactive app gets one.
#[test]
fn an_inactive_apps_host_clippy_runs_when_the_push_reaches_the_app() {
    let planned = plan_gates(&plan(), &change(FILES), &off(&["dyno", "pitwall", "debrief"]));
    for ws in ["apps/dyno", "apps/pitwall"] {
        let g = *run_gates(&planned)
            .iter()
            .find(|g| g.id == format!("clippy {ws}"))
            .unwrap_or_else(|| panic!("clippy {ws} is not planned for an inactive app: {planned:?}"));
        assert!(g.heavy, "a heavy row (through the slot and sccache): {g:?}");
        assert_eq!(g.program, "cargo");
        assert_eq!(g.args[0], "clippy", "{:?}", g.args);
        assert!(g.args.windows(3).any(|w| w == ["--", "-D", "warnings"]), "{:?}", g.args);
        assert!(
            !g.args.iter().any(|a| a == "x86_64-pc-windows-msvc"),
            "the host target, not Windows: {:?}",
            g.args
        );
        assert!(skipped(&planned, &format!("fmt {ws}")).is_some_and(|r| r.starts_with(&inactive_label())));
    }
    // A failing host Clippy of an inactive app fails the push.
    let rows = run_all(
        &planned,
        &Fake {
            fail: vec!["clippy apps/dyno".into()],
            ..Fake::default()
        },
    );
    assert_eq!(rows.iter().filter(|(_, r)| r.kind() == Kind::Failed).count(), 1, "{rows:?}");
    // Positive control: a push that reaches no inactive app plans no host Clippy for it.
    let only_crates = change(&["crates/paddock-proc/src/lib.rs"]);
    let crates_only = json!({"conformance": true, "apps": [], "packages": {"crates": ["paddock-proc"]}});
    let planned = plan_gates(&crates_only, &only_crates, &off(&["dyno", "pitwall", "debrief"]));
    assert!(!ids(&planned).iter().any(|i| i.starts_with("clippy apps/")), "{:?}", ids(&planned));
}

/// An app that opted in but is not reached by the push skips the row with its reason; a plan that lists no reach is not measured
/// (ER-33). An app that did not opt in keeps the contract's skip reason.
#[test]
fn an_inactive_app_the_push_does_not_reach_skips_the_windows_row_and_an_unplanned_reach_is_not_measured() {
    let only_crates = change(&["crates/paddock-proc/src/lib.rs"]);
    let crates_only = json!({"conformance": true, "apps": [], "packages": {"crates": ["paddock-proc"]}});
    let planned = plan_gates(&crates_only, &only_crates, &off(&["dyno", "pitwall", "debrief"]));
    for ws in ["apps/dyno", "apps/pitwall"] {
        let id = format!("clippy-windows {ws}");
        let reason = skipped(&planned, &id).unwrap_or_else(|| panic!("{id} not named: {planned:?}"));
        assert!(reason.contains("does not reach"), "{reason}");
        assert!(!reason.starts_with(&inactive_label()), "not the inactive label: {reason}");
        assert!(!ids(&planned).contains(&id));
    }
    // No per-workspace package list: unknown reach, never a pass.
    let unlisted = json!({"conformance": true, "apps": ["dyno"]});
    let planned = plan_gates(&unlisted, &only_crates, &off(&["dyno", "pitwall", "debrief"]));
    let nm = planned
        .iter()
        .filter(|p| matches!(p, Planned::NotMeasured { id, .. } if id.starts_with("clippy-windows apps/")))
        .count();
    assert_eq!(nm, 2, "{planned:?}");
    // Positive control: an active app's unreached row is not named by this path (its own rows are planned as before).
    let active = plan_gates(&crates_only, &only_crates, &off(&["debrief"]));
    assert!(skipped(&active, "clippy-windows apps/dyno").is_none(), "{active:?}");
    // An app with no windowsClippy keeps the contract's reason when it is reached.
    let mut f = off(&["dyno", "pitwall", "debrief"]);
    f.windows_clippy.remove("apps/dyno");
    let planned = plan_gates(&plan(), &change(FILES), &f);
    assert!(
        skipped(&planned, "clippy-windows apps/dyno").is_some_and(|r| r.contains("windowsClippy")),
        "{planned:?}"
    );
}

#[test]
fn the_summary_counts_inactive_rows_apart_and_never_as_passed() {
    let planned = plan_gates(&plan(), &change(FILES), &off(&["dyno", "pitwall", "debrief"]));
    let rows = run_all(&planned, &Fake::default());
    let n = rows.iter().filter(|(_, r)| r.reason().starts_with(&inactive_label())).count();
    // fmt of apps/dyno and apps/pitwall (their host and Windows Clippy run, decisions 229 and 218), Pitwall's scripts and deny, and the
    // member gate's host tests of both.
    assert_eq!(n, 5, "{rows:?}");
    let report = render("h", &rows);
    let last = report.text.lines().find(|l| l.starts_with("pre-push: ")).unwrap_or_default();
    assert!(last.contains(&format!(", {n} inactive (not checked")), "{last}");
    assert_eq!(report.data["inactive"], json!(n));
    let passed = rows.iter().filter(|(_, r)| r.kind() == Kind::Passed).count();
    assert_eq!(report.data["passed"], json!(passed));
    for row in report.data["gates"].as_array().unwrap() {
        if row["id"] == "fmt apps/dyno" {
            assert_eq!(row["verdict"], "inactive");
        }
    }
    assert!(report.text.contains("inactive      fmt apps/dyno"), "{}", report.text);
    // A run of nothing but inactive rows proved nothing: its outcome is not a pass (ADR 0089).
    let only: Vec<(String, Row)> = rows
        .into_iter()
        .filter(|(_, r)| r.reason().starts_with(&inactive_label()))
        .collect();
    let (_, run) = super::super::outcome::fold(&only, &test_subject());
    assert!(!super::super::outcome::leaves_record(&run, &only), "{run:?}");
    // Positive control: with every app active nothing is counted inactive.
    let all = run_all(&plan_gates(&plan(), &change(FILES), &facts()), &Fake::default());
    assert_eq!(render("h", &all).data["inactive"], json!(0));
}
