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
//! zsh and bash do not agree which letters a variable's name may have. Such a line is judged as each of them reads it, and what either would
//! run is refused; each reading takes the whole line for the same shell.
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
mod no_blind_search;
mod no_foreign_containers;
mod no_foreign_kill;
mod no_hook_bypass;
mod no_loose_cd;
mod no_loose_push;
mod no_loose_scratch_files;
mod no_main_checkout_writes;
mod no_pgrep_wait;
pub mod no_plain_cargo_test;
mod no_protected_config;
mod no_push_harm;
mod no_unbounded_wait;
mod no_worktree_prune;
pub mod push;
pub mod see;
mod starters;
pub mod status;
pub mod walk;

use decision::Denial;
use file::Rules;
use git::Git;
use input::ToolCall;
use lex::{LexError, Script, Simple, Word};
use walk::{Start, Step, walk};

/// Set and not empty: a coding agent started this shell. Claude Code sets it for the shells and hooks it starts, and in no terminal of a
/// person (<https://code.claude.com/docs/en/env-vars>).
pub const AGENT_VAR: &str = "CLAUDE_CODE_CHILD_SESSION";

/// What is asked about: one tool call of an agent.
#[derive(Clone, Copy)]
pub(crate) struct Ask<'a> {
    /// The line of a shell call; `None` for any other tool, and where a program asks about the one call it stands before.
    pub script: Option<&'a Script>,
    /// The commands it starts.
    pub steps: &'a [Step],
    /// The file that a file tool is about to change.
    pub edits: Option<&'a str>,
    /// A subagent asks, not the main session.
    pub sub: bool,
    /// The line runs beside the session, which goes on and does not wait for its end (Claude Code's `Monitor`).
    pub beside: bool,
    /// The machine it runs on.
    pub see: &'a dyn See,
}

impl<'a> Ask<'a> {
    /// Its calls of git, each with its step.
    pub fn gits(&self) -> impl Iterator<Item = (&'a Step, Git<'a>)> + use<'a> {
        let (steps, see) = (self.steps, self.see);
        let git = move |step: &'a Step| Some((step, Git::of(step, see)?));
        steps.iter().filter_map(git)
    }
}

/// A checkout, as a rule asks about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// Its folder.
    pub root: String,
    /// It is the main checkout of the repository whose rules hold, not a linked worktree and not another repository.
    pub main: bool,
    /// It belongs to that repository: the main checkout or a worktree of it.
    pub ours: bool,
}

/// What a rule may ask the machine. The real one is the shell's; a test has its own.
pub trait See {
    /// A variable of the shell that will run the command.
    fn var(&self, name: &str) -> Option<String>;

    /// The checkout that `folder` lies in; `None` outside of one.
    ///
    /// # Errors
    ///
    /// Why it is not known.
    fn checkout(&self, folder: &str) -> Result<Option<Place>, String>;

    /// Whether `path` is a folder now.
    fn is_folder(&self, path: &str) -> bool;

    /// Whether the process `pid` belongs to the agent that asks: it runs, it was started from this session, and it works in the checkout
    /// `root`.
    ///
    /// # Errors
    ///
    /// Which of these is not so, or is not known.
    fn process(&self, pid: u32, root: &str) -> Result<(), String>;

    /// Whether the command runs on macOS, where some programs do other things than elsewhere.
    fn is_macos(&self) -> bool {
        cfg!(target_os = "macos")
    }
}

/// A rule that is code. It says what it saw and why that does harm, in words that fit every project; what to do instead stands in the
/// project's [`file`].
pub(crate) trait Rule {
    /// What the call does wrong, `None` when nothing.
    fn check(&self, ask: &Ask) -> Option<String>;
}

/// The rules of this crate that take the project's own `names`.
const NAMED: &[&str] = &["no-protected-config", "no-loose-scratch-files"];

/// The rule of this crate called `id`, with the project's `names`.
fn built_in(id: &str, names: &[String]) -> Option<Box<dyn Rule>> {
    Some(match id {
        "no-blind-search" => Box::new(no_blind_search::NoBlindSearch),
        "no-force-push" => Box::new(no_push_harm::NoPushHarm(push::Harm::Force)),
        "no-foreign-containers" => Box::new(no_foreign_containers::NoForeignContainers),
        "no-foreign-kill" => Box::new(no_foreign_kill::NoForeignKill),
        "no-hook-bypass" => Box::new(no_hook_bypass::NoHookBypass),
        "no-loose-cd" => Box::new(no_loose_cd::NoLooseCd),
        "no-loose-push" => Box::new(no_loose_push::NoLoosePush),
        "no-loose-scratch-files" => {
            Box::new(no_loose_scratch_files::NoLooseScratchFiles::new(names))
        }
        "no-main-checkout-writes" => Box::new(no_main_checkout_writes::NoMainCheckoutWrites),
        "no-pgrep-wait" => Box::new(no_pgrep_wait::NoPgrepWait),
        "no-plain-cargo-test" => Box::new(no_plain_cargo_test::NoPlainCargoTest),
        "no-protected-config" => Box::new(no_protected_config::NoProtectedConfig::new(names)),
        "no-remote-delete" => Box::new(no_push_harm::NoPushHarm(push::Harm::Delete)),
        "no-unbounded-wait" => Box::new(no_unbounded_wait::NoUnboundedWait),
        "no-worktree-prune" => Box::new(no_worktree_prune::NoWorktreePrune),
        _ => return None,
    })
}

/// The id of the refusal of a command that could not be read.
pub const UNREADABLE: &str = "unreadable-command";

/// Decides one tool call: the first rule of the project's file that refuses wins.
pub fn decide(call: &ToolCall, rules: &Rules, see: &dyn See) -> Option<Denial> {
    let said = |(rule, reason)| Denial { rule, reason };
    let sub = call.agent_id.is_some();
    let command = match (call.tool_name.as_str(), call.command.as_deref()) {
        ("Bash" | "Monitor", Some(cmd)) => cmd,
        _ => {
            let ask = Ask {
                script: None,
                steps: &[],
                edits: call
                    .file_path
                    .as_deref()
                    .filter(|_| input::FILE_TOOLS.contains(&call.tool_name.as_str())),
                sub,
                beside: false,
                see,
            };
            return rules.first(&ask).map(said);
        }
    };
    match read(command, call.cwd.as_deref(), rules.starters(), see) {
        Ok(readings) => readings
            .iter()
            .find_map(|(script, steps)| {
                rules.first(&Ask {
                    script: Some(script),
                    steps,
                    edits: None,
                    sub,
                    beside: call.tool_name == "Monitor",
                    see,
                })
            })
            .map(said),
        Err(why) => Some(unreadable(&why)),
    }
}

/// The refusal of a command that could not be read.
fn unreadable(why: &LexError) -> Denial {
    Denial {
        rule: UNREADABLE.into(),
        reason: format!(
            "This command could not be read ({why}), so no rule could judge it. {}",
            why.next_step()
        ),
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
    if let Some(option) = line.unknown_option(rules.starters()) {
        return Some(unreadable(&LexError::Option(option)));
    }
    let step = Step {
        words: line.program(rules.starters()).to_vec(),
        folder: folder.map(str::to_string),
        ..Step::default()
    };
    let said = rules.first(&Ask {
        script: None,
        steps: &[step],
        edits: None,
        // The front does not know which of the two asks; a program that it stands for has no rule that would.
        sub: true,
        beside: false,
        see,
    });
    said.map(|(rule, reason)| Denial { rule, reason })
}

/// A line as the rules see it, once for each way the shells read it ([`Script::readings`]).
fn read(
    line: &str,
    folder: Option<&str>,
    starters: &[String],
    see: &dyn See,
) -> Result<Vec<(Script, Vec<Step>)>, LexError> {
    let start = Start {
        folder,
        starters,
        var: &|name| see.var(name),
    };
    let followed = |script: Script| walk(&script, &start).map(|steps| (script, steps));
    Script::readings(line)?.into_iter().map(followed).collect()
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

        fn checkout(&self, _: &str) -> Result<Option<Place>, String> {
            Err("it cannot be read".into())
        }

        fn is_folder(&self, _: &str) -> bool {
            false
        }

        fn process(&self, _: u32, _: &str) -> Result<(), String> {
            Err("it cannot be read".into())
        }

        fn is_macos(&self) -> bool {
            true
        }
    }

    /// A line that every shell reads the same way.
    pub fn read_once(
        line: &str,
        folder: Option<&str>,
        starters: &[String],
        see: &dyn See,
    ) -> (Script, Vec<Step>) {
        let mut readings = read(line, folder, starters, see).unwrap();
        assert_eq!(readings.len(), 1, "the shells differ: {line:?}");
        readings.remove(0)
    }

    /// What `question` says to `line`, typed in `/w`.
    pub fn asked<T>(line: &str, starters: &[String], question: impl FnOnce(&Ask) -> T) -> T {
        let (script, steps) = read_once(line, Some("/w"), starters, &Nothing);
        question(&Ask {
            script: Some(&script),
            steps: &steps,
            edits: None,
            sub: true,
            beside: false,
            see: &Nothing,
        })
    }

    /// What `rule` says to `line`.
    pub fn verdict(rule: &dyn Rule, line: &str) -> Option<String> {
        asked(line, &["*/dev".into()], |ask| rule.check(ask))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The front refuses what the hook refuses: a call that does not show what it starts.
    #[test]
    fn a_call_with_an_option_nobody_knows_is_not_judged_and_not_allowed() {
        let ask = |line: &str| {
            let words = line.split(' ').map(str::to_string);
            decide_call(words, Some("/w"), &Rules::default(), &try_out::Nothing)
        };
        let denial = ask("npx --frob playwright install").unwrap();
        assert_eq!(denial.rule, UNREADABLE);
        assert!(denial.reason.contains("--frob"), "{}", denial.reason);
        assert!(ask("npx --yes playwright --version").is_none());
    }
}
