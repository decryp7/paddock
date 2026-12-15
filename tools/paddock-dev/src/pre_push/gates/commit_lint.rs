// Extracted from gates.rs (user decision 417): one file per gate row, so a row changes in one place.
use super::super::skip::{SkipReason, Untouched};
use super::{Change, Planned, gate};

pub(super) fn commit_lint(change: &Change) -> Vec<Planned> {
    if change.ranges.is_empty() {
        return vec![Planned::Skip {
            id: "commit-lint".into(),
            reason: SkipReason::Untouched(Untouched::OwnCommits),
        }];
    }
    change
        .ranges
        .iter()
        .map(|range| {
            let id = if change.ranges.len() == 1 {
                "commit-lint".to_string()
            } else {
                format!("commit-lint {range}")
            };
            Planned::Run(gate(
                id,
                "",
                "node",
                &["conformance/bin/paddock-conformance.mjs", "commit-lint", "--range", range],
                0,
                "reword the commit it names (a Conventional Commit subject of at most 100 characters; no trailers the rules forbid)".into(),
            ))
        })
        .collect()
}
