//! Command rules: what a coding agent's command is refused for, and what it does instead.
//!
//! The engine is generic: it reads a command, asks every rule and gives one answer. The rules a project adds are data ([`file`]).
//!
//! A command the [`lex`] cannot read (an unclosed quote, over 1 MiB, or more `((` scanning than its work limit) is not allowed
//! blindly: every rule runs its text pattern on the raw text first ([`Rule::legacy`]). A command that nests shell text more than 16
//! levels deep or has more than 10,000 nested pieces is refused (rule `command-too-complex`): no ordinary command does.
//!
//! # What it does not see (the engine reads commands, it is not a shell)
//!
//! What runs is built at run time: variables and `$IFS` that make up a command (`X=-f; git push $X`, `git${IFS}push`), aliases and
//! functions defined in the same line and called there, `git -c alias.x=...` that expands to a push, an interpreter
//! (`python3 -c 'os.system(...)'`), and look-alike characters (`gіt`). `oracle_tests::RESIDUAL` lists them, so that a change that starts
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
mod oracle_tests;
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
    /// The old shell hook's text patterns, run on the raw command when it could not be read (an unclosed quote, a limit): the
    /// hook then keeps the decisions the shell hooks gave instead of failing open on text they would have refused.
    fn legacy(&self, _text: &str) -> Option<Denial> {
        None
    }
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

/// The refusal of `text` by the rules' text patterns, for text that could not be read as commands.
fn refuse_text(text: &str, project: &[DataRule]) -> Option<Denial> {
    first(project, |r| r.legacy(text))
}

/// What deciding one tool call gave.
#[derive(Debug)]
pub struct Outcome {
    /// The refusal, if a rule refused.
    pub denial: Option<Denial>,
    /// Why the command could not be read, when it could not: the rules then ran their text patterns on it.
    pub unread: Option<lex::LexError>,
}

/// Decides one tool call: the first rule that refuses wins. A command the lexer cannot read (an unclosed quote, a limit) gets the
/// rules' text patterns before it is allowed.
pub fn decide(call: &ToolCall, project: &[DataRule]) -> Outcome {
    let command = match (call.tool_name.as_str(), call.command.as_deref()) {
        ("Bash", Some(cmd)) => cmd,
        _ => {
            return Outcome {
                denial: first(project, |r| r.check(call, None)),
                unread: None,
            };
        }
    };
    match lex::Script::parse(command) {
        Ok(script) => Outcome {
            denial: first(project, |r| r.check(call, Some(&script))),
            unread: None,
        },
        // No ordinary command nests more than 16 levels or has 10,000 substitutions: refuse it.
        Err(why @ (lex::LexError::TooDeep | lex::LexError::TooMany)) => Outcome {
            denial: Some(Denial {
                rule: "command-too-complex",
                reason: format!(
                    "Blocked: this command nests shell text too deeply or too often ({why}); no ordinary command does. Split it into \
                     separate steps."
                ),
            }),
            unread: Some(why),
        },
        // An unclosed quote or a size limit: the text patterns decide.
        Err(why) => Outcome {
            denial: refuse_text(command, project),
            unread: Some(why),
        },
    }
}
