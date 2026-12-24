// Generated from docs/known-helpers.toml by `generated_known_helpers`. Do not edit: PADDOCK_WRITE_TS=1 cargo test -p paddock-proc --lib generated.
use super::{Args, ClientDef, HelperDef};

#[rustfmt::skip]
pub(super) const KNOWN: &[HelperDef] = &[
    HelperDef {
        id: "compile-cache-server",
        program: "sccache",
        args: Args::None,
        clients: &[
            ClientDef { program: "sccache", args: Args::Some },
        ],
    },
    HelperDef {
        id: "mspdbsrv",
        program: "mspdbsrv",
        args: Args::Any,
        clients: &[
            ClientDef { program: "link", args: Args::Any },
            ClientDef { program: "cl", args: Args::Any },
        ],
    },
];
