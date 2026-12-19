// One file per gate row, like its neighbours (user decision 417): the row, the decision it came from and nothing else.
use super::{Facts, Gate, Planned, dev_run, gate, strs};

/// User decision 400: the registrations a module or setting needs (C175 settings declaration, C178 layers.toml, the declaration table's
/// order), read together in seconds and planned before every build, so a layer-rule break (C178 caught one builder's branches three
/// times) fails first. The conformance row still runs the same checks on the whole tree.
pub(super) fn registrations(facts: &Facts) -> Planned {
    dev_run(
        facts,
        Gate {
            args: strs(&["check", "registrations"]),
            ..gate(
                "registrations".into(),
                "",
                "",
                &[],
                0,
                "read the list it printed: each line names the register, the place and the writer (`./dev new module <path>`, `./dev new setting <NAME>`) or the layer move to make".into(),
            )
        },
    )
}
