// Extracted from gates.rs (user decision 417): one file per gate row, so a row changes in one place.
use super::super::skip::{SkipReason, Untouched};
use super::{Change, Facts, Gate, Planned, dev_run, gate, strs};

/// The shared-crate dependency guard (`./dev locks guard`): the workspace hack, the resolved features of the watched crates and every
/// lockfile agree with the manifests. A dependency added to a shared crate changed all three twice (`toml`, then `oxc` and `syn` in
/// paddock-repo-graph), found only in CI each time. Runs when a manifest, a lockfile, the hack config or its pins file changed (the
/// files that can bring in its class, ER-41); a push of other files skips it with the reason. Report-only until its first green run on
/// the real tree (`locks_guard::MODE`, where its first green run is recorded): the guard prints warnings and exits 0, so this row passes.
pub(super) fn locks_guard(change: &Change, facts: &Facts) -> Planned {
    let reaches = |f: &str| {
        let name = f.rsplit('/').next().unwrap_or(f);
        name == "Cargo.toml" || name == "Cargo.lock" || name == "hakari.toml" || f == crate::locks_guard::PINS_FILE
    };
    if !change.files.iter().any(|f| reaches(f)) {
        return Planned::Skip {
            id: "locks-guard".into(),
            reason: SkipReason::Untouched(Untouched::Manifests),
        };
    }
    dev_run(
        facts,
        Gate {
            args: strs(&["locks", "guard"]),
            ..gate(
                "locks-guard".into(),
                "",
                "",
                &[],
                1,
                "read the warning it printed: a dependency added to a shared crate changed the workspace hack, a watched crate's features or a lockfile; regenerate with `./dev locks sync` and `./dev locks guard --write` and commit them with the change".into(),
            )
        },
    )
}
