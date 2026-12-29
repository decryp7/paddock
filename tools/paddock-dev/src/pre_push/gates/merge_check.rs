// Extracted from gates.rs (user decision 417): one file per gate row, so a row changes in one place.
use super::super::skip::{SkipReason, Untouched};
use super::{Change, Facts, Gate, Planned, dev_run, gate, strs};

/// The merge-check row (ER-21: a merge check red only at the landing, three times on 2026-12-20): the merge check, without generators, on
/// every merge the pushed range adds that `origin/main` lacks, through the one function `./dev land` shares (`./dev merge check --range`,
/// `merge_check::check_many`). It blocks from day one (ER-41). The same command refuses a merge that loses work because one of
/// its sides had undone it (decision 932), so this row also stands for the former `merged-revert-intake`.
/// A branch with no merge says so (the command prints that nothing was read); a push with no commit of its own is skipped with its
/// reason; `origin/main` unreadable is NOT MEASURED, never a pass (ER-33). A `sync/*` push runs it like every fast row.
pub(super) fn merge_check(change: &Change, facts: &Facts) -> Planned {
    if change.ranges.is_empty() {
        return Planned::Skip {
            id: "merge-check".into(),
            reason: SkipReason::Untouched(Untouched::NoMergeToRead),
        };
    }
    let mut args = strs(&["merge", "check", "--no-generators"]);
    for r in &change.ranges {
        args.extend(["--range".to_string(), r.clone()]);
    }
    dev_run(
        facts,
        Gate {
            args,
            ..gate(
                "merge-check".into(),
                "",
                "",
                &[],
                0,
                "read the `::error::` line it printed and follow its own next step. For `merged-revert-intake` a later commit that undoes the undo is enough. For the other findings a later reason line or restoring commit does not count; make a new branch from the commit before the merge, merge again with the line in the merge message (or keeping what the other side added), merge main again, then cherry-pick your own later commits, push under a new name".into(),
            )
        },
    )
}
