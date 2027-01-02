// Extracted from gates.rs (user decision 417): one file per gate row, so a row changes in one place.
use super::super::skip::{SkipReason, Untouched};
use super::{Facts, Gate, Planned, dev_run, gate, strs};
use paddock_ci_config::settings::PADDOCK_BASE_REF;
use serde_json::Value;

/// Conformance's npm install is not usable: the row did not look (exit 6), which is not a finding in the change.
pub(super) fn conformance_not_ready(id: &str, facts: &Facts) -> Option<Planned> {
    facts.conformance_env.as_ref().map(|cause| Planned::NotMeasured {
        id: id.to_string(),
        reason: format!("environment not ready: {cause}"),
        next: "run `npm ci --ignore-scripts -w conformance` in the main checkout, then re-run `./dev check --pre-push`; this is not a finding in your change".into(),
    })
}

/// Where this run is for the approvals ([`paddock_approvals::Stage`]): a developer's push is a branch push, and
/// `./dev land`'s push check and a push to main are the landing. There the base is
/// origin/main and nothing else, because nobody judges after it. The rows that judge approvals (the Rust conformance checks and C100) read it from
/// the environment ([`crate::check::growth_approval::STAGE_ENV`]); a caller that sets nothing (CI) gets landing, the strictest.
pub(super) fn approval_stage_env(facts: &Facts) -> Vec<(String, String)> {
    let stage = facts.approval_stage();
    let mut env = vec![(crate::check::growth_approval::STAGE_ENV.to_string(), stage.name().to_string())];
    if stage == paddock_approvals::Stage::Landing {
        env.push((PADDOCK_BASE_REF.name.to_string(), "origin/main".to_string()));
    }
    env
}

/// The conformance row runs on every push, whatever changed and whatever the plan says (ER-41, user 2026-11-14): its checks read
/// app code, specs and workflows, and a check skipped on the change that brings in its class never sees it. The planner marks
/// conformance on every plan too (`conformance always runs`); this gate does not depend on that.
pub(super) fn conformance(facts: &Facts) -> Planned {
    let id = "conformance".to_string();
    // With every check in the Rust host the row starts no Node. The tests of the package (`conformance-tests`) still do.
    let needs_npm = facts.conformance != Some(Ok(None));
    if needs_npm && let Some(p) = conformance_not_ready(&id, facts) {
        return p;
    }
    match &facts.conformance {
        // The contract was read and is well-formed; the gate runs it through the executor, as CI does (`./dev ci run conformance paddock`),
        // so a flag or field added to the contract reaches the push gate with no change here.
        Some(Ok(_)) => dev_run(facts, Gate {
            args: strs(&["ci", "run", "conformance", "paddock"]),
            env: approval_stage_env(facts),
            ..gate(id, "", "", &[], 0, "fix the finding it printed; the list of checks is the `conformance` field of conformance/paddock.ci.json (CI's \"Paddock itself\" step runs the same)".into())
        }),
        Some(Err(e)) => Planned::Broken { id, cause: e.clone(), next: "fix the `conformance` object in conformance/paddock.ci.json (app, root, only, strict)".into() },
        None => Planned::Broken { id, cause: "the conformance contract was not read".into(), next: "report this: the caller of plan_gates must fill Facts::conformance".into() },
    }
}

/// The conformance package's own tests (`cd conformance && npm test`), run through the executor as CI's conformance job does
/// (`./dev ci run conformance tests`, the `tests` list of conformance/paddock.ci.json). In a developer's push only when the change
/// reaches the conformance project for a reason of its own (the planner's reach, [`crate::plan::reaches_conformance`]: conformance/**,
/// a check's declared input, a workflow); CI's conformance job runs them in every run, because a test there reads the whole tree
/// (lib-usage.test.mjs failed on fix/spotter-release-plan-verdict, 2026-11-14, while its touched-file tests passed). User,
/// 2026-11-24: the row was 154 of the push gate's ~575 row-minutes a day.
///
/// Blocking since its first green run on the real tree (ER-41): `./dev check --pre-push --refs-from-stdin --remote origin` on
/// ci/conformance-every-change, 2026-11-14 (6002697d3: 71.1 s; the hook's run on the push of c84694951: 70.6 s), recorded in
/// docs/benchmarks.md, "Conformance tests in the push gate". A local gate has no CI run id; the benchmark section is its record.
pub(super) fn conformance_tests(plan: &Value, facts: &Facts) -> Planned {
    let id = "conformance-tests";
    if !crate::plan::reaches_conformance(plan) {
        return Planned::Skip {
            id: id.into(),
            reason: SkipReason::Untouched(Untouched::Conformance),
        };
    }
    // The phase `toolTests` compiles paddock-dev's contracts tests: the executor puts this build folder on that line as cargo configuration
    // (never a CARGO_* variable) and the gate runs through heavy (ER-24), compiling through the local sccache.
    let mut env: Vec<(String, String)> = Vec::new();
    if let Some(dir) = super::named_build_dir(facts, "tools/paddock-dev") {
        env.push((crate::ci_run::GATE_TARGET_DIR.into(), dir));
    }
    conformance_not_ready(id, facts).unwrap_or_else(|| {
        dev_run(
            facts,
            Gate {
                args: strs(&["ci", "run", "conformance", "tests", "toolTests"]),
                heavy: true,
                env,
                ..gate(
                    id.into(),
                    "",
                    "",
                    &[],
                    0,
                    "fix the test it names (`cd conformance && npm test`; CI's conformance job runs the same)".into(),
                )
            },
        )
    })
}
