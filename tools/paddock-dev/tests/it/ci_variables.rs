//! The variables that `ci.yml` has to pass to a job or a step, because the tool asks for them there (roadmap 2031). A test that sets such a
//! variable by hand shows only what the tool does with it, and not that a run of CI has it.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::workflow_steps::workflows;
use paddock_dev::check::util::workflows::passed;

/// The step of the job `plan` that works out what a run does. Its texts are the ones that the others have to have.
const PLANS: (&str, Option<&str>) = ("plan", Some("Affected projects"));

const RECORDS: Option<&str> = Some("Record test results (test cache)");

/// Who else asks for a variable.
const ASKS: [(&str, &str, Option<&str>); 6] = [
    ("PLAN_RELEASE", "plan", Some("Test cache plan")),
    ("PLAN_FULL_OS", "plan", Some("Test cache plan")),
    ("PLAN_RELEASE", "test-cache-shadow", Some("Test cache lookup (the plan job's own)")),
    ("PLAN_FULL_OS", "test-cache-shadow", Some("Test cache lookup (the plan job's own)")),
    ("PLAN_SINCE_RUN", "paddock-dev", RECORDS),
    ("PLAN_SINCE_RUN", "crate", RECORDS),
];

fn ci() -> String {
    let found = workflows().into_iter().find(|(name, _)| name == "ci.yml");
    found.expect("ci.yml is there").1
}

/// Who asks for a variable and doesn't get it with the text of the job `plan`.
fn without(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (name, job, step) in ASKS {
        let want = passed(text, PLANS.0, PLANS.1, name).unwrap();
        assert!(want.is_some(), "the job `plan` itself has no {name}");
        let got = passed(text, job, step, name).unwrap();
        if got != want {
            out.push(format!("{job}, {step:?}: {name} is {got:?}"));
        }
    }
    out
}

#[test]
fn who_asks_for_a_variable_of_the_plan_gets_it_with_the_same_text() {
    let real = ci();
    assert_eq!(without(&real), Vec::<String>::new());
    // The control: only the step that plans has them.
    let mut kept = std::collections::BTreeSet::new();
    let planning = real.find("- name: Affected projects").unwrap();
    let mut at = 0;
    let bare: String = real
        .split_inclusive('\n')
        .filter(|line| {
            let here = at;
            at += line.len();
            let name = ["PLAN_RELEASE:", "PLAN_FULL_OS:", "PLAN_SINCE_RUN:"]
                .into_iter()
                .find(|n| line.trim_start().starts_with(n));
            name.is_none_or(|n| here > planning && kept.insert(n))
        })
        .collect();
    assert_eq!(without(&bare).len(), ASKS.len());
}
