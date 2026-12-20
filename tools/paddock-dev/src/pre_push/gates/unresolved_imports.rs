// One file per gate row, like its neighbours (user decision 417): the row, the decision it came from and nothing else.
use super::super::skip::{SkipReason, Untouched};
use super::{Change, Facts, Gate, Planned, dev_run, gate, strs};

/// ER-21 class (landing run 11113, cc0675f344): a spec with a computed `import()` is an unresolved reference of the planner's model, the
/// plan widens to everything, and four `tree::graph_` tests of paddock-dev failed on the landing, though the push of a change with no Rust file
/// runs none of them. The row is `./dev check unresolved --range <base>..<head>`: it reads the planner's own model at the merge base and at
/// the tip, in seconds and with no compile, and a reference only the tip has is red. One row per pushed range; one the base already has never
/// blocks. An unreadable side is not measured (exit 6), never a pass.
pub(super) fn unresolved_imports(change: &Change, facts: &Facts) -> Vec<Planned> {
    if change.ranges.is_empty() {
        return vec![Planned::Skip {
            id: "unresolved-imports".into(),
            reason: SkipReason::Untouched(Untouched::OwnCommits),
        }];
    }
    change
        .ranges
        .iter()
        .map(|range| {
            let id = if change.ranges.len() == 1 {
                "unresolved-imports".to_string()
            } else {
                format!("unresolved-imports {range}")
            };
            dev_run(
                facts,
                Gate {
                    args: strs(&["check", "unresolved", "--range", range]),
                    ..gate(
                        id,
                        "",
                        "",
                        &[],
                        0,
                        "write a literal import, or declare what it loads (`graph.reads` in the project's paddock.ci.json); a computed import() makes the plan run everything (ADR 0117 §4)".into(),
                    )
                },
            )
        })
        .collect()
}
