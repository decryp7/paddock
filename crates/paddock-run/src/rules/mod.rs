//! Command rules: what a coding agent's command is refused for, and what it does instead.
//!
//! The engine is generic: it reads a command, asks every rule and gives one answer. The rules a project adds are data ([`file`]).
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
//! [`input`] parses an agent's tool call, [`lex`] reads a command line, one file per coded rule stands behind the [`Rule`] trait (a new
//! rule is a new file and one line in [`coded`]), [`decision`] is the answer and [`hook`] the program an agent's hook starts.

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

#[cfg(test)]
mod samples;

use decision::Denial;
use file::DataRule;
use input::ToolCall;
use lex::Script;

/// One guard rule.
pub trait Rule {
    /// The id logged on a refusal and used by tests.
    fn id(&self) -> &'static str;
    /// Decides the call. `script` is the parsed command of a Bash call, `None` for any other tool.
    fn check(&self, call: &ToolCall, script: Option<&Script>) -> Option<Denial>;
}

/// The rules that are code, in the order they are asked.
fn coded() -> [Box<dyn Rule>; 6] {
    [
        Box::new(no_pgrep_wait::NoPgrepWait),
        Box::new(no_force_push::NoForcePush),
        Box::new(no_unbounded_wait::NoUnboundedWait),
        Box::new(no_unscoped_cleanup::NoUnscopedCleanup),
        Box::new(no_kill_by_name::NoKillByName),
        Box::new(no_plain_cargo_test::NoPlainCargoTest),
    ]
}

/// The answer of the first rule that `ask` gets one from: the coded rules, then the project's.
fn first<T>(project: &[DataRule], mut ask: impl FnMut(&dyn Rule) -> Option<T>) -> Option<T> {
    coded()
        .iter()
        .find_map(|r| ask(r.as_ref()))
        .or_else(|| project.iter().find_map(|r| ask(r)))
}

/// The id of the refusal of a command that could not be read.
pub const UNREADABLE: &str = "unreadable-command";

/// Decides one tool call: the first rule that refuses wins.
pub fn decide(call: &ToolCall, project: &[DataRule]) -> Option<Denial> {
    let command = match (call.tool_name.as_str(), call.command.as_deref()) {
        ("Bash", Some(cmd)) => cmd,
        _ => return first(project, |r| r.check(call, None)),
    };
    match lex::Script::parse(command) {
        Ok(script) => first(project, |r| r.check(call, Some(&script))),
        Err(why) => Some(Denial {
            rule: UNREADABLE,
            reason: format!(
                "This command could not be read ({why}), so no rule could judge it. Check its quotes and brackets. If they are right, \
                 split it, or write it into a file and run the file."
            ),
        }),
    }
}
