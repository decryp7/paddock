//! Command rules: what a coding agent's command is refused for, and what it does instead.
//!
//! The engine is generic: it reads a command, asks every rule and gives one answer. Which rules hold in a project, and what each says to
//! do instead, stands in the project's own [`file`]; without one no rule holds.
//!
//! A command the [`lex`] cannot read is refused with the way out: an unclosed quote, over 1 MiB, shell text nested more than 16 levels deep.
//! No ordinary command is among them: of 48,143 recorded ones it read every one.
//!
//! # What it does not see (the engine reads commands, it is not a shell)
//!
//! What runs is built at run time: variables and `$IFS` that make up a command (`X=-f; git push $X`, `git${IFS}push`), aliases and
//! functions defined in the same line and called there, `git -c alias.x=...` that expands to a push, an interpreter
//! (`python3 -c 'os.system(...)'`), and look-alike characters (`gіt`). The table of samples has them, so that a change that starts
//! refusing one is a decision. Quoting, line continuations, `$(...)`, backticks, `bash -c` and `eval` (after any wrapper word), and
//! heredoc bodies are read.
//!
//! # Structure
//!
//! [`input`] parses an agent's tool call, [`lex`] reads a command line, one file per coded rule stands behind the `Rule` trait (a new
//! rule is a new file and one line in `built_in`), [`copy`] is the file in force, [`decision`] is the answer and [`hook`] the program an agent's hook starts.

pub mod copy;
pub mod decision;
pub mod file;
pub mod hook;
pub mod input;
pub mod lex;
pub mod loops;
mod no_force_push;
mod no_kill_by_name;
mod no_pgrep_wait;
pub mod no_plain_cargo_test;
mod no_unbounded_wait;
mod no_unscoped_cleanup;

use decision::Denial;
use file::Rules;
use input::ToolCall;
use lex::Script;

/// What is asked about: one tool call of an agent.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Ask<'a> {
    /// The commands of a shell call; `None` for any other tool.
    pub script: Option<&'a Script>,
}

/// A rule that is code. It says what it saw and why that does harm, in words that fit every project; what to do instead stands in the
/// project's [`file`].
pub(crate) trait Rule {
    /// What the call does wrong, `None` when nothing.
    fn check(&self, ask: &Ask) -> Option<String>;
}

/// The rule of this crate called `id`.
fn built_in(id: &str) -> Option<Box<dyn Rule>> {
    Some(match id {
        "no-force-push" => Box::new(no_force_push::NoForcePush),
        "no-kill-by-name" => Box::new(no_kill_by_name::NoKillByName),
        "no-pgrep-wait" => Box::new(no_pgrep_wait::NoPgrepWait),
        "no-plain-cargo-test" => Box::new(no_plain_cargo_test::NoPlainCargoTest),
        "no-unbounded-wait" => Box::new(no_unbounded_wait::NoUnboundedWait),
        "no-unscoped-cleanup" => Box::new(no_unscoped_cleanup::NoUnscopedCleanup),
        _ => return None,
    })
}

/// The id of the refusal of a command that could not be read.
pub const UNREADABLE: &str = "unreadable-command";

/// Decides one tool call: the first rule of the project's file that refuses wins.
pub fn decide(call: &ToolCall, rules: &Rules) -> Option<Denial> {
    let said = |(rule, reason)| Denial { rule, reason };
    let command = match (call.tool_name.as_str(), call.command.as_deref()) {
        ("Bash", Some(cmd)) => cmd,
        _ => return rules.first(&Ask::default()).map(said),
    };
    match Script::parse(command) {
        Ok(script) => rules
            .first(&Ask {
                script: Some(&script),
            })
            .map(said),
        Err(why) => Some(Denial {
            rule: UNREADABLE.into(),
            reason: format!(
                "This command could not be read ({why}), so no rule could judge it. Check its quotes and brackets. If they are right, \
                 split it, or write it into a file and run the file."
            ),
        }),
    }
}
