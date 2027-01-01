//! The `./dev` commands, one module each (user decision 417). A command is a file here (or in a group's
//! folder) that holds its `Args` (a clap `Args` struct whose doc comment is the command's help) and `run`; a folder with a `mod.rs` is a
//! group whose commands are its modules. `build.rs` writes the enum of each group and its `run` from the file names (`cmd_scan`), so
//! adding a command adds a file and edits no list: `cli.rs` parses the line and calls [`Command::run`]. A hand-written `Subcommand`
//! enum in `cli.rs` or here is refused by `tests/it/cmd_registry.rs`.
//!
//! A command answers in one of two ways ([`Flow`]): a report, which `cli.rs` prints as text or JSON and turns into an exit code, or an
//! exit code of its own, for the commands whose output is a contract of their own (a CI step's plain lines and `::error::` annotations,
//! the hook's JSON, the conformance host's report).
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use paddock_cli::{CliError, Report};
use std::io::Write;

/// What a command hands back to `cli.rs`.
pub(crate) enum Flow {
    /// A report or an error, printed as text or JSON and turned into the exit code by `paddock_cli::finish`.
    Report(Result<Report, CliError>),
    /// The command wrote its own output and ended with this exit code.
    Exit(i32),
}

/// What a command may write to and read from the command line.
pub(crate) struct Io<'a> {
    /// Standard output.
    pub(crate) out: &'a mut dyn Write,
    /// Standard error.
    pub(crate) err: &'a mut dyn Write,
    /// `--json` was given.
    pub(crate) json: bool,
    /// The command line as it was typed, without the program: for a command that takes another command's line, whose `--` clap leaves out.
    pub(crate) args: &'a [String],
}

// `Command`, one variant per module of this folder, and `Command::run` are written by build.rs from the file names.
// generated-mods:begin (`./dev check lists` writes these lines from the file names; never edited by hand, ER-40)
mod audit;
mod branches;
mod bundle;
mod check;
mod ci;
mod completion;
mod conformance;
mod coverage_gate;
mod coverage_profiles;
mod debrief;
mod deps;
mod disk;
mod gates;
mod gen_;
mod health;
mod hooks;
mod land;
mod load;
mod locks;
mod merge;
mod mutants;
mod new;
mod next;
mod overview;
mod packages;
mod places;
mod plan;
mod port;
mod probe;
mod roadmap;
mod rules;
mod run;
mod runs;
mod sccache;
mod self_;
mod setup;
mod start_check;
mod svg_drift;
mod throttle;
mod wait;
mod worktree;
// generated-mods:end
include!(concat!(env!("OUT_DIR"), "/cmd_registry.rs"));
