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
    assert_eq!(skipped(&planned, "pitwall-deny"), Some(inactive_reason("pitwall")));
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
    // The inactive Pitwall beside it is left out and named.
    for id in ["fmt apps/pitwall", "clippy apps/pitwall", "clippy-windows apps/pitwall"] {
        assert!(
            skipped(&planned, id).is_some_and(|r| r.starts_with(&inactive_label())),
            "{id}: {planned:?}"
        );
        assert!(!ran.contains(&id.to_string()), "{id} ran: {ran:?}");
    }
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

/// Roadmap 2060: during development only the app in work is built. A push that changes waiting apps starts no Clippy of theirs, for this
/// system or for Windows, and names each one as inactive. Positive control: `--all-apps` (an empty set) runs them, as heavy rows with
/// `-D warnings` that stop the push when red.
#[test]
fn no_clippy_of_a_waiting_app_runs_and_all_apps_runs_them() {
    let waiting = plan_gates(&plan(), &change(FILES), &off(&["dyno", "pitwall", "debrief"]));
    let every = plan_gates(&plan(), &change(FILES), &off(&[]));
    for ws in ["apps/dyno", "apps/pitwall"] {
        for kind in ["clippy", "clippy-windows"] {
            let id = format!("{kind} {ws}");
            assert!(!ids(&waiting).contains(&id), "{id} ran: {waiting:?}");
            assert!(
                skipped(&waiting, &id).is_some_and(|r| r.starts_with(&inactive_label())),
                "{id} is not named: {waiting:?}"
            );
            let g = *run_gates(&every)
                .iter()
                .find(|g| g.id == id)
                .unwrap_or_else(|| panic!("--all-apps does not run {id}: {every:?}"));
            assert!(g.heavy && g.args.windows(3).any(|w| w == ["--", "-D", "warnings"]), "{g:?}");
            assert_eq!(
                g.args.iter().any(|a| a == "x86_64-pc-windows-msvc"),
                kind == "clippy-windows",
                "{:?}",
                g.args
            );
            let fail = vec![id.clone()];
            let rows = run_all(&every, &Fake { fail, ..Fake::default() });
            assert_eq!(rows.iter().filter(|(_, r)| r.kind() == Kind::Failed).count(), 1, "{id}: {rows:?}");
        }
    }
    let g = run_gates(&every).into_iter().find(|g| g.id == "clippy-windows apps/dyno").unwrap();
    assert_eq!(g.need, Need::Tool("cargo-xwin".into()));
}

#[test]
fn the_summary_counts_inactive_rows_apart_and_never_as_passed() {
    let planned = plan_gates(&plan(), &change(FILES), &off(&["dyno", "pitwall", "debrief"]));
    let rows = run_all(&planned, &Fake::default());
    let n = rows.iter().filter(|(_, r)| r.reason().starts_with(&inactive_label())).count();
    // Format, both Clippys and the host tests of apps/dyno and apps/pitwall, and Pitwall's deny.
    assert_eq!(n, 9, "{rows:?}");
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
