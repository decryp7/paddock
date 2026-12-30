// Extracted from gates.rs (user decision 417): one file per gate row, so a row changes in one place.
use super::super::skip::{SkipReason, Untouched};
use super::{Change, Facts, Gate, Planned, dev_run, gate, strs};

/// The messages of the pushed commits by the rules that the hook `commit-msg` asks of each one ([`crate::check::commit_lint`]).
pub(super) fn commit_lint(change: &Change, facts: &Facts) -> Vec<Planned> {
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
            let next = "reword the commit it names (a Conventional Commit subject of at most 100 characters; no trailers the rules forbid)";
            dev_run(
                facts,
                Gate {
                    args: strs(&["conformance", "commit-lint", "--range", range]),
                    ..gate(id, "", "", &[], 0, next.into())
                },
            )
        })
        .collect()
}
