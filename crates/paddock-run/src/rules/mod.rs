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
//! What an interpreter does (`python3 -c 'os.system(...)'`), an alias of git itself (`git -c alias.x=...`), a changed `IFS`, and look-alike
//! characters (`gіt`). The table of samples has them, so that a change that starts refusing one is a decision. Quoting, line
//! continuations, `$(...)`, backticks, `bash -c` and `eval` (after any wrapper word), heredoc bodies, and variables and aliases that the
//! line sets are read.
//!
//! # Structure
//!
//! [`input`] parses an agent's tool call, [`lex`] reads a command line and [`walk`] follows it, one file per coded rule stands behind the `Rule` trait (a new
//! rule is a new file and one line in `built_in`), [`copy`] is the file in force, [`decision`] is the answer and [`hook`] the program an agent's hook starts.

pub mod copy;
pub mod decision;
pub mod file;
mod git;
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
pub mod see;
pub mod status;
pub mod walk;

use decision::Denial;
use file::Rules;
use input::ToolCall;
use lex::{LexError, Script, Simple, Word};
use walk::{Start, Step, walk};

/// What is asked about: one tool call of an agent.
#[derive(Clone, Copy)]
pub(crate) struct Ask<'a> {
    /// The line of a shell call; `None` for any other tool, and where a program asks about the one call it stands before.
    pub script: Option<&'a Script>,
    /// The commands it starts.
    pub steps: &'a [Step],
    /// The machine it runs on.
    pub see: &'a dyn See,
}

/// What a rule may ask the machine. The real one is the shell's; a test has its own.
pub trait See {
    /// A variable of the shell that will run the command.
    fn var(&self, name: &str) -> Option<String>;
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
pub fn decide(call: &ToolCall, rules: &Rules, see: &dyn See) -> Option<Denial> {
    let said = |(rule, reason)| Denial { rule, reason };
    let command = match (call.tool_name.as_str(), call.command.as_deref()) {
        ("Bash", Some(cmd)) => cmd,
        _ => {
            let ask = Ask {
                script: None,
                steps: &[],
                see,
            };
            return rules.first(&ask).map(said);
        }
    };
    match read(command, call.cwd.as_deref(), rules.starters(), see) {
        Ok((script, steps)) => rules
            .first(&Ask {
                script: Some(&script),
                steps: &steps,
                see,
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

/// Decides one command that a program is about to start, by its words as they are: nothing is filled in any more.
pub fn decide_call(
    words: impl Iterator<Item = String>,
    folder: Option<&str>,
    rules: &Rules,
    see: &dyn See,
) -> Option<Denial> {
    let line = Simple {
        words: words.map(Word::from).collect(),
        ..Simple::default()
    };
    let step = Step {
        words: line.program(rules.starters()).to_vec(),
        folder: folder.map(str::to_string),
        ..Step::default()
    };
    let said = rules.first(&Ask {
        script: None,
        steps: &[step],
        see,
    });
    said.map(|(rule, reason)| Denial { rule, reason })
}

/// A line as the rules see it.
fn read(
    line: &str,
    folder: Option<&str>,
    starters: &[String],
    see: &dyn See,
) -> Result<(Script, Vec<Step>), LexError> {
    let script = Script::parse(line)?;
    let start = Start {
        folder,
        starters,
        var: &|name| see.var(name),
    };
    let steps = walk(&script, &start)?;
    Ok((script, steps))
}

#[cfg(test)]
pub(crate) mod try_out {
    use super::*;

    /// A machine that knows nothing.
    pub struct Nothing;

    impl See for Nothing {
        fn var(&self, _: &str) -> Option<String> {
            None
        }
    }

    /// What `question` says to `line`, typed in `/w`.
    pub fn asked<T>(line: &str, starters: &[String], question: impl FnOnce(&Ask) -> T) -> T {
        let (script, steps) = read(line, Some("/w"), starters, &Nothing).unwrap();
        question(&Ask {
            script: Some(&script),
            steps: &steps,
            see: &Nothing,
        })
    }

    /// What `rule` says to `line`.
    pub fn verdict(rule: &dyn Rule, line: &str) -> Option<String> {
        asked(line, &["*/dev".into()], |ask| rule.check(ask))
    }
}
