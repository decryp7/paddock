//! no-hook-bypass: a commit or push that goes round the hooks of git.
//!
//! It is `--no-verify` (`commit -n`), a switch of the hook runner in the environment, or any other configuration for this one call
//! (`-c`, `--config-env`, `--exec-path`, `GIT_CONFIG_*`, another `HOME`): each can point git at other hooks, so none is told from the next.
//! Only `-c user.*` passes: a name and an address switch nothing off.

use crate::rules::git::Git;
use crate::rules::lex::Word;
use crate::rules::walk::Step;
use crate::rules::{Ask, Rule};

/// Refuses a git call that skips the hooks.
pub struct NoHookBypass;

/// The commands that run hooks, or whose result a hook would have judged.
const HOOKED: &[&str] = &[
    "commit",
    "push",
    "merge",
    "cherry-pick",
    "rebase",
    "am",
    "revert",
];
const OPTIONS: &[&str] = &["-c", "--config-env", "--exec-path", "--git-dir"];
const VARIABLES: &[&str] = &[
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_SYSTEM",
    "GIT_CONFIG_NOSYSTEM",
    "GIT_CONFIG_COUNT",
    "GIT_CONFIG_PARAMETERS",
    "HOME",
    "XDG_CONFIG_HOME",
    "GIT_DIR",
    "GIT_EXEC_PATH",
];

impl Rule for NoHookBypass {
    fn check(&self, ask: &Ask) -> Option<String> {
        let (git, how) = ask.gits().find_map(|(step, git)| {
            let how = bypass(step, &git).filter(|_| HOOKED.contains(&git.command))?;
            Some((git, how))
        })?;
        Some(format!(
            "`git {}` with {how} can run without git's hooks, and they must pass.",
            git.command
        ))
    }
}

fn bypass(step: &Step, git: &Git) -> Option<String> {
    let who = |o: &(&str, &str)| o.0 == "-c" && o.1.to_ascii_lowercase().starts_with("user.");
    let option = git
        .options
        .iter()
        .find(|o| OPTIONS.contains(&o.0) && !who(o));
    if let Some((name, _)) = option {
        return Some(format!("`{name}`"));
    }
    let off = |name: &str, value: &Word| match name {
        "LEFTHOOK_EXCLUDE" => true,
        "LEFTHOOK" | "HUSKY" => matches!(value.text.as_str(), "0" | "false"),
        _ => {
            VARIABLES.contains(&name)
                || name.starts_with("GIT_CONFIG_KEY_")
                || name.starts_with("GIT_CONFIG_VALUE_")
        }
    };
    if let Some((name, _)) = step.env.iter().find(|(name, value)| off(name, value)) {
        return Some(format!("the variable `{name}`"));
    }
    let long = |t: &str| t.len() >= "--no-veri".len() && "--no-verify".starts_with(t);
    let skips = git
        .texts()
        .take_while(|t| *t != "--")
        .any(|t| long(t) || (git.command == "commit" && short_n(t)));
    skips.then(|| "`--no-verify`".into())
}

/// `-n` among the short flags of a commit (`-nm`, `-anm`). What follows a flag with a value is that value.
fn short_n(t: &str) -> bool {
    let flags = t
        .strip_prefix('-')
        .filter(|f| !f.starts_with('-'))
        .unwrap_or("");
    flags
        .chars()
        .take_while(|c| !"mFCctSu".contains(*c))
        .any(|c| c == 'n')
}
