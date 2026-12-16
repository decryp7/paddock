// Extracted from gates.rs (user decision 417): one file per gate row, so a row changes in one place.
use super::super::skip::{SkipReason, Untouched};
use super::{Facts, Gate, Planned, dev_run, gate, slot_child, strs};

/// The golden row, widened (ER-21: three times in two days a change altered what a generated golden records and only a CI trial went red;
/// decision 228, 2026-12-03: the yank train regenerated 20 Cargo.lock files, THIRD_PARTY_NOTICES went stale and neither the push nor the
/// member gate ran `gen check`): `./dev gen check --only <ids>` for the entries of `docs/generators.toml` the change reaches
/// ([`Facts::goldens`]): lockfiles, notices, catalogues and goldens, only those the change touches, each by its declared inputs. A golden
/// prints the exact bless command from its `regenerate` line, a stale generated file its regenerate command. A change that reaches none
/// skips the row with the reason. The row keeps its id `goldens` (one mechanism, ER-22; the member gate's `sync-member` runs the same
/// row). Whatever changed (ER-41): the inputs are declared next to the generator, not guessed here. Blocking from the start: `gen check` is
/// CI's own check. Measured in docs/benchmarks.md, "Golden row in the push gate".
pub(super) fn goldens(facts: &Facts) -> Planned {
    match &facts.goldens {
        Err(why) => Planned::NotMeasured {
            id: "goldens".into(),
            reason: format!("which generators the change reaches could not be told: {why}"),
            next: "run `./dev gen check --all` (it runs every generator and golden), or fix the cause above; this is not a finding in your change".into(),
        },
        Ok(ids) if ids.is_empty() => Planned::Skip {
            id: "goldens".into(),
            reason: SkipReason::Untouched(Untouched::Goldens),
        },
        Ok(ids) => dev_run(
            facts,
            slot_child(
                facts,
                Gate {
                    args: strs(&["gen", "check", "--only", &ids.join(",")]),
                    ..gate(
                        "goldens".into(),
                        "",
                        "",
                        &[],
                        3,
                        format!(
                            "a generated file or golden is stale: the line above names it and its regenerate or bless command (the `regenerate` of {} in docs/generators.toml); run it on your machine, review the diff and commit it with the change",
                            ids.join(", ")
                        ),
                    )
                },
            ),
        ),
    }
}
