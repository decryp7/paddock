// One file per gate row, like its neighbours (user decision 417): the row, the reason for it and nothing else.
use super::super::skip::{NotHere, SkipReason, Untouched};
use super::{Change, Facts, Gate, Planned, dev_run, gate, strs};

/// Rule 135, "reader first, data second": main's tool reads the pushed commit too, so that a new key it doesn't know is no surprise at the
/// end of `./dev land` (roadmap 1910: `nightly_demos` on 22 December 2026, and a CI job that a review found in time). It only warns
/// ([`crate::gate_rows::RowKind::only_warns`]). `gates check` isn't asked: at a landing the branch's own tool answers that.
pub(super) fn main_reads(change: &Change, facts: &Facts) -> Planned {
    let skip = |reason| Planned::Skip {
        id: "main-reads".into(),
        reason,
    };
    if facts.landing {
        return skip(SkipReason::NotHere(NotHere::MainJudges));
    }
    let Some(range) = change.ranges.first() else {
        return skip(SkipReason::Untouched(Untouched::OwnCommits));
    };
    if facts.is_mains_tool {
        return skip(SkipReason::NotHere(NotHere::MainsToolRuns));
    }
    dev_run(
        facts,
        Gate {
            args: strs(&["check", "main-reads", "--range", range]),
            ..gate(
                "main-reads".into(),
                "",
                "",
                &[],
                0,
                "do what its warning says; it stops no push".into(),
            )
        },
    )
}
