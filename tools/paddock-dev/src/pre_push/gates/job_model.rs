// Extracted from gates.rs (user decision 417): one file per gate row, so a row changes in one place.
use super::super::skip::{NotHere, SkipReason};
use super::{Facts, Gate, Planned, dev_run, gate, strs};

/// ADR 0123 §7: `./dev ci job-model check`, the member gate's copy of the plan job's step, so a layout change in ci.yml (a job without
/// the rerun gate, a name two legs share) fails before a train and not in its CI run (ER-9, ER-53). Whatever changed (ER-41): the
/// planner's legs and the action files can break it as well as ci.yml. Report-only until its first green run on the real tree is
/// recorded (`ci_job_model::BLOCKING`): the command prints warnings and exits 0, so this row passes.
pub(super) fn job_model(facts: &Facts) -> Planned {
    if !facts.member_gate {
        return Planned::Skip {
            id: "job-model".into(),
            reason: SkipReason::NotHere(NotHere::MemberGateOnly),
        };
    }
    dev_run(
        facts,
        Gate {
            args: strs(&["ci", "job-model", "check"]),
            ..gate(
                "job-model".into(),
                "",
                "",
                &[],
                1,
                "read the warning it printed: ci.yml's job layout broke a convention or two legs render one name (ADR 0123 section 7); fix ci.yml, docs/repo-graph.toml [ci.jobs] or the planner".into(),
            )
        },
    )
}
