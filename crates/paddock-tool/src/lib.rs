//! `paddock-tool`: the runtime every generic developer tool shares (ADR 0022 G.3 to G.5): the tool contract, the project config,
//! the command registry, masking, timed phases and the one-line CI error.
//!
//! It adds no mechanism where one exists (ER-22): exit codes, errors, JSON reports and flags are `paddock-cli`'s, process starts are
//! `paddock-proc`'s, the log file is `paddock-log`'s and data packs are `paddock-packs`'. This crate wires them under one contract,
//! written in `CONTRACT.md` (the single source).
//!
//! ```text
//! let registry = Registry::new().with(Box::new(MyCommand));
//! let found = registry.resolve("my-command", config.as_ref(), &path_dirs)?;
//! ```

pub mod ci;
pub mod config;
pub mod contract;
pub mod error;
pub mod external;
pub mod logging;
pub mod mask;
pub mod packs;
pub mod phase;
pub mod registry;

pub use config::{Class, CommandSpec, Config};
pub use contract::{CONTRACT, Contract, PluginEnv};
pub use error::ToolError;
pub use mask::Masker;
pub use phase::{PhaseRecord, Phases};
pub use registry::{Origin, Registry, Resolved, ToolCommand};
