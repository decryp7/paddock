//! `dev hook pre-tool-use` and `dev hooks install` (ADR 0083 §2, ADR 0022, plan RT-4).
//!
//! The engine of the command rules is [`paddock_run::rules`]; here stand this repository's rules (`.agent-commands.toml`) and what
//! puts the hooks in place: [`install`] the program and the shim, [`launcher`] the script launcher. The shim
//! `tools/githooks/claude-pre-tool-use` never goes through the `./dev` wrapper, which costs 150 ms or more per call.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

pub mod install;
pub mod launcher;

use paddock_run::rules::file::Rules;
use paddock_run::rules::see::Machine;
use std::io::{Read, Write};

/// The repository's rules file, embedded.
const EMBEDDED: &str = include_str!("../../../../.agent-commands.toml");

/// `dev hook pre-tool-use`: one tool call on `stdin`, the answer on `out`; the exit code. A rules file that cannot be read refuses every call
/// (Claude Code's exit code 2); a test keeps it readable.
pub fn pre_tool_use(stdin: &mut dyn Read, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    match Rules::parse(EMBEDDED) {
        Ok(_) => paddock_run::rules::hook::pre_tool_use(stdin, out, err, &|_| {
            {
                // No repository is the one whose rules hold: this program is not in use any more, and goes with the old guards.
                let see = Machine::new(Default::default());
                Ok((Rules::parse(EMBEDDED).map_err(|e| e.to_string())?, see))
            }
        }),
        Err(e) => {
            paddock_cli::note(err, &format!("{e}. Nothing runs until .agent-commands.toml is right."));
            2
        }
    }
}
