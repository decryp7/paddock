// One file per gate row, like its neighbours (user decision 417): the row, the decision it came from and nothing else.
use super::super::skip::{SkipReason, Untouched};
use super::{Change, Facts, Gate, Planned, dev_run, gate, strs};
use serde_json::Value;

/// Roadmap 703: the commits of the push searched for secrets as CI's gitleaks job does. A value that a branch pushed stays in its history,
/// so the only cheap moment is before the push; three trials of one branch were red for made-up test values.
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
                args: strs(&["check", "secrets", "--range", range]),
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
    super::conformance::conformance_not_ready(id, facts).unwrap_or_else(|| {
        let line = [
            "conformance/bin/paddock-conformance.mjs",
            "--app",
            "paddock",
            "--root",
            ".",
            "--only",
            "C99",
        ];
        let next = "fix the finding of C99 it printed (ADR 0057, section 3)";
        Planned::Run(Gate {
            env: vec![("RUSTC_WRAPPER".into(), String::new())],
            ..gate(id.into(), "", "node", &line, 0, next.into())
        })
    })
}
