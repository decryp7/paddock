// Extracted from gates.rs (user decision 417): one file per gate row, so a row changes in one place.
use super::super::skip::{SkipReason, Untouched};
use super::{Change, Facts, Gate, Planned, dev_run, gate, strs};

/// The merged-revert-intake row (user decision 224, 2026-12-02; ER-21, train au): a merge in the pushed range that brings in a revert of
/// a merge its own branch held took that work out (a branch merged two fixes, then main, which had reverted them). One `::warning::` per
/// lost merge, from the reader the train merge check uses (`./dev merge intake-reverts`, one process for every pushed range). Whatever
/// changed (ER-41): the class comes from history, not from files. Report-only until its first green run on the real tree is recorded
/// (`merged_intake::REVIEW_BY`, review 2026-12-16): the command exits 0, so this row passes.
pub(super) fn merged_revert_intake(change: &Change, facts: &Facts) -> Planned {
    if change.ranges.is_empty() {
        return Planned::Skip {
            id: "merged-revert-intake".into(),
            reason: SkipReason::Untouched(Untouched::NoMergeToRead),
        };
    }
    let mut args = strs(&["merge", "intake-reverts"]);
    for r in &change.ranges {
        args.extend(["--range".to_string(), r.clone()]);
    }
    dev_run(
        facts,
        Gate {
            args,
            ..gate(
                "merged-revert-intake".into(),
                "",
                "",
                &[],
                0,
                "read the warning it printed: a merge of this push brought in a revert of work this branch had merged; re-merge that branch or `git revert` the revert after the merge".into(),
            )
        },
    )
}
