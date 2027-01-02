// One file per gate row, like its neighbours (user decision 417): the row, the decision it came from and nothing else.
use super::super::skip::{SkipReason, Untouched};
use super::{Change, Facts, Gate, Planned, dev_run, gate, strs};
use serde_json::Value;

/// Roadmap 703: the commits of the push searched for secrets as CI's gitleaks job does. A value that a branch pushed stays in its history,
/// so the only cheap moment is before the push; three trials of one branch were red for made-up test values.
/// The files that it changed too, whole (roadmap 2170): a landing stopped at a made-up key whose head and end came with two commits. Only those,
/// because all files took 5 to 11 s on a busy Mac, and CI reads them all.
pub(super) fn secrets(change: &Change, facts: &Facts) -> Vec<Planned> {
    if change.ranges.is_empty() {
        return vec![Planned::Skip {
            id: "secrets".into(),
            reason: SkipReason::Untouched(Untouched::OwnCommits),
        }];
    }
    let one = change.ranges.len() == 1;
    let row = |range: &String| {
        let id = if one { "secrets".to_string() } else { format!("secrets {range}") };
        let next =
            "a real secret: do not push, tell the owner; a test value: build it from parts and make the commit again on a new branch";
        dev_run(
            facts,
            Gate {
                args: strs(&["check", "secrets", "--changed-files", "--range", range]),
                ..gate(id, "", "", &[], 0, next.into())
            },
        )
    };
    change.ranges.iter().map(row).collect()
}

/// Roadmap 703: conformance C99 (no shipped process uses the macOS Keychain) where the plan reaches it, as the step of CI's `quick` job. The
/// list of the `conformance` row leaves it out, because it asks cargo.
pub(super) fn keychain(plan: &Value, facts: &Facts) -> Planned {
    let id = "keychain";
    if plan["c99"] != true {
        return Planned::Skip {
            id: id.into(),
            reason: SkipReason::Untouched(Untouched::Keychain),
        };
    }
    let line = ["conformance", "--app", "paddock", "--root", ".", "--only", "C99"];
    let next = "fix the finding of C99 it printed (ADR 0057, section 3)";
    super::dev_run(
        facts,
        Gate {
            // Its cargo calls compile nothing.
            env: vec![("RUSTC_WRAPPER".into(), String::new())],
            ..gate(id.into(), "", "", &line, 0, next.into())
        },
    )
}
