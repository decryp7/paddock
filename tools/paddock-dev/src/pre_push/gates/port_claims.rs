// One file per gate row, like its neighbours (user decision 417): the row, the decision it came from and nothing else.
use super::super::skip::{SkipReason, Untouched};
use super::{Change, Facts, Gate, Planned, dev_run, gate, strs};

/// Decision 402: a push that deletes a JavaScript or shell tooling file needs a claim on origin for it (`./dev port guard`). One row
/// per pushed range; nothing deleted is a pass with no network use. An unreadable origin is not measured (the command exits 6).
pub(super) fn port_claims(change: &Change, facts: &Facts) -> Vec<Planned> {
    if change.ranges.is_empty() {
        return vec![Planned::Skip {
            id: "port-claims".into(),
            reason: SkipReason::Untouched(Untouched::OwnCommits),
        }];
    }
    change
        .ranges
        .iter()
        .map(|range| {
            let id = if change.ranges.len() == 1 {
                "port-claims".to_string()
            } else {
                format!("port-claims {range}")
            };
            dev_run(
                facts,
                Gate {
                    args: strs(&["port", "guard", "--range", range]),
                    ..gate(
                        id,
                        "",
                        "",
                        &[],
                        0,
                        "claim the port first: `./dev port claim <check id or file>` (one builder ports one file), then push again".into(),
                    )
                },
            )
        })
        .collect()
}
