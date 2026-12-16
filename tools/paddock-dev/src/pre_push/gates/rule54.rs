// Extracted from gates.rs (user decision 417): one file per gate row, so a row changes in one place.
use super::super::skip::{NotHere, SkipReason, Untouched};
use super::{Facts, Planned, Rule54Fact};

/// The rule54 row (user decision 340, 2026-12-09; ER-21, third instance): a branch that reaches a release app through a shared crate or an
/// inactive app's build inputs and holds no green apps-on trial of its head says `rule54: needed (<apps>)` with the command that makes
/// it, NOT MEASURED and never a pass (ER-33). The member gate (`merge check --gates`) is what refuses the member; this is the early
/// notice, in a developer's push and in `merge ready-check`, so the trial is made before the train and not after it (the paddock-proc fix,
/// `fix/ci-nextest-not-measured` and `feat/setup-tests-seam-accounts` arrived without one). A push cannot hold the trial of its own
/// pushed head, so the push gate does not stop on it ([`crate::gate_rows::RowKind::advisory_at_push`]).
pub(super) fn rule54(facts: &Facts) -> Planned {
    use crate::merge_check::member_rule54::Reach;
    let id = "rule54".to_string();
    match &facts.rule54 {
        Rule54Fact::NotAsked => Planned::Skip {
            id,
            reason: SkipReason::NotHere(NotHere::Rule54Elsewhere),
        },
        Rule54Fact::Read(Err(why)) => Planned::NotMeasured {
            id,
            reason: format!("rule54: not measured ({why})"),
            next: "run `./dev plan origin/main --explain` and `./dev ci trial-verdict --help`; this is not a finding in your change".into(),
        },
        Rule54Fact::Read(Ok(Reach::NotApplicable)) => Planned::Skip {
            id,
            reason: SkipReason::Untouched(Untouched::ReleaseReach),
        },
        Rule54Fact::Read(Ok(Reach::Held(run))) => Planned::Skip {
            id,
            reason: SkipReason::Held(format!(
                "a green trial of this head with the apps it reaches switched on is held{} (decision 306)",
                run.map_or(String::new(), |r| format!(", run {r}"))
            )),
        },
        Rule54Fact::Read(Ok(Reach::Needed { apps, why, next } | Reach::Unstarted { apps, why, next })) => Planned::NotMeasured {
            id,
            reason: Reach::needed_line(apps, why),
            next: next.clone(),
        },
        Rule54Fact::Read(Ok(Reach::Running { run, apps })) => Planned::NotMeasured {
            id,
            reason: Reach::needed_line(
                apps,
                &format!(
                    "its apps-on trial is still running{}",
                    run.map_or(String::new(), |r| format!(" (run {r})"))
                ),
            ),
            next: "wait for it (`./dev wait --ci-run <id> --max <duration>`), then run this again; a running trial is not a pass".into(),
        },
    }
}
