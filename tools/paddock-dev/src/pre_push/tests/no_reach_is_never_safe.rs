use super::*;
use crate::pre_push::overlap::Overlap;

/// What a run would print if every planned gate ran and passed: a plan row that is a skip or not measured stays one.
fn table(plan: &serde_json::Value, f: &Facts) -> (String, Exit, Vec<(String, Row)>) {
    let done = Done {
        success: true,
        how: "exit 0".into(),
        tail: String::new(),
        log: None,
        timing: None,
        ending: crate::pre_push::exec::Ending::Exited,
    };
    let rows: Vec<(String, Row)> = plan_gates(plan, &change(&["tools/paddock-dev/src/lib.rs"]), f)
        .into_iter()
        .map(|p| match p {
            Planned::Run(g) => (g.id.clone(), Row::from_run(&g.id, &test_subject(), &done, "", 0.1)),
            Planned::Skip { id, reason } => (id, Row::skipped(reason.clone())),
            Planned::NotMeasured { id, reason, next } => (id, Row::not_measured(reason, next)),
            Planned::Broken { id, cause, next } => (id, Row::broken(cause, next)),
        })
        .collect();
    let r = render("head", &rows);
    (r.text, r.exit, rows)
}

/// The shapes of run: the push, the member gate and `merge sync-member` (the overlap rows asked for).
fn shapes() -> Vec<(&'static str, Facts)> {
    let base = facts();
    let mk = |member_gate: bool, overlap: Overlap| Facts {
        member_gate,
        overlap,
        ..base.clone()
    };
    vec![
        ("push", mk(false, Overlap::NotAsked)),
        ("member gate", mk(true, Overlap::NotAsked)),
        ("sync-member", mk(false, Overlap::Packages(Default::default()))),
        ("sync-member member gate", mk(true, Overlap::Packages(Default::default()))),
    ]
}

/// Covers the call sites in `gates::plan_rows` (no Cargo workspace), `gates::member_tests` and `gates::inactive_windows_unreached`.
#[test]
fn a_plan_with_no_reach_never_prints_safe_to_push_in_any_shape_of_run() {
    let plans = [
        json!({"conformance": false, "apps": []}),
        json!({"conformance": true, "apps": ["dyno"]}),
        json!({"error": "the planner could not read the repository"}),
        json!(null),
    ];
    for (shape, f) in shapes() {
        for plan in &plans {
            let (text, exit, rows) = table(plan, &f);
            assert!(!text.contains("Safe to push"), "{shape}, plan {plan}: {text}");
            assert!(
                rows.iter().any(|(_, r)| r.kind() == Kind::NotMeasured),
                "{shape}, plan {plan}: some row reads not measured: {:?}",
                rows.iter().map(|(i, r)| (i.clone(), r.kind())).collect::<Vec<_>>()
            );
            assert_eq!(exit, Exit::NotMeasured, "{shape}, plan {plan}");
        }
    }
}

/// Covers the call site `gates::plan_rows` (the "no Cargo workspace" row) and `gates::inactive_windows_unreached`: a row decided by
/// the plan's reach is not measured, never a skip, when the plan names none. Before decision 221 the first of them was a skip.
#[test]
fn a_reach_decided_row_is_not_measured_when_the_plan_names_no_reach() {
    let plan = json!({"conformance": true, "apps": ["dyno"]});
    for (shape, f) in shapes() {
        let (_, _, rows) = table(&plan, &f);
        let kind = rows.iter().find(|(id, _)| id == "fmt, clippy, lockfiles").map(|(_, r)| r.kind());
        assert_eq!(kind, Some(Kind::NotMeasured), "{shape}");
    }
}

/// Positive control: the same shapes with a plan that names its reach (one workspace, one package) can print "Safe to push", so
/// the test above sees the difference between a named reach and a missing one.
#[test]
fn a_plan_that_names_its_reach_can_be_safe_to_push() {
    let plan = json!({"conformance": false, "apps": [], "packages": {"tools/paddock-dev": ["paddock-dev"]}});
    let (text, exit, _) = table(
        &plan,
        &Facts {
            member_gate: false,
            ..facts()
        },
    );
    assert!(text.contains("Safe to push") && exit == Exit::Ok, "{text}");
}
