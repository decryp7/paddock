// Extracted from gates.rs (user decision 417): one file per gate row, so a row changes in one place.
use super::super::skip::{SkipReason, Untouched};
use super::{Change, Facts, Gate, Planned, approval_stage_env, dev_run, gate, strs};

/// The moved-path row (C183, user decision 2026-11-28): a push that renames or deletes a file runs the one check that finds the path
/// registers still naming it, in seconds, before the full conformance run would (ER-9, ER-53: only a full conformance run caught it,
/// twice in the paddock-dev split, one gate round each). Report-only until its first green run (ER-41): the check prints warnings and
/// the row passes. The row is `./dev check run --only C183`; the same check also runs in the conformance row on every push.
pub(super) fn moved_paths(change: &Change, facts: &Facts) -> Planned {
    if !change.moved {
        return Planned::Skip {
            id: "moved-paths".into(),
            reason: SkipReason::Untouched(Untouched::Renames),
        };
    }
    dev_run(
        facts,
        Gate {
            args: strs(&["check", "run", "--only", "C183"]),
            env: approval_stage_env(facts),
            ..gate(
                "moved-paths".into(),
                "",
                "",
                &[],
                0,
                "a path register still names a file this push renamed or deleted: the warning names the register line and `moved to <new path>` or `deleted`; edit that line (C183, docs/gates.toml)".into(),
            )
        },
    )
}
