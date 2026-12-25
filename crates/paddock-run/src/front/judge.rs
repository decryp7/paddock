//! Whether a coding agent may start this command: the command rules of the repository it is typed in ([`crate::rules`]).
//!
//! Only an agent is judged. A person, a repository without rules and a fault of ours let the command run: the front must never stop what
//! somebody types because something in it is broken. The agent's own hook, which only an agent's call reaches, refuses in those cases.

use crate::rules::copy::{self, Checkout};
use crate::rules::decision::Denial;
use crate::rules::see::Machine;
use std::ffi::OsString;
use std::path::Path;

pub use crate::rules::AGENT_VAR;
/// Set by a developer tool for what it starts itself: the agent's command was that tool, and it has been judged.
pub const JUDGED_VAR: &str = "DEVKIT_RULES_JUDGED";

/// The refusal of `tool args`, started in `folder` with the environment `get`; `None`: it runs.
///
/// # Errors
///
/// Why nobody could judge it; it runs then too.
pub fn judge(
    tool: &str,
    args: &[OsString],
    folder: &Path,
    get: &dyn Fn(&str) -> Option<String>,
) -> Result<Option<Denial>, String> {
    if get(AGENT_VAR).is_none() || get(JUDGED_VAR).is_some() {
        return Ok(None);
    }
    let asked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let Some(checkout) = Checkout::of(folder)? else {
            return Ok(None);
        };
        let Some(now) = copy::read(&checkout.copy())? else {
            return Ok(None);
        };
        let text = |word: &OsString| word.to_string_lossy().into_owned();
        let words = std::iter::once(tool.to_string()).chain(args.iter().map(text));
        let folder = folder.to_str();
        let see = Machine::new(checkout.common);
        Ok(crate::rules::decide_call(words, folder, &now.rules, &see))
    }));
    asked.unwrap_or_else(|_| Err("the command rules failed on this command".into()))
}

/// What an agent reads when nobody could judge its `tool`, which runs all the same.
pub fn unjudged(tool: &str, why: &str) -> String {
    format!(
        "run: no command rule judged this `{tool}`: {why}. It runs. Next: `run rules status` shows what is missing."
    )
}

/// What an agent reads when `tool` was refused: the rule and the next step, then what did and did not run.
pub fn refusal(tool: &str, denial: &Denial) -> String {
    format!(
        "run: refused by the command rule `{}`: {}\nrun: `{tool}` did not start; what stood before it in the same line or script did. This \
         shell was started by a coding agent. If you are a person, use a normal terminal, not `!`.",
        denial.rule, denial.reason
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A checkout with `copy` in force.
    fn checkout(copy: &str) -> (tempfile::TempDir, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().to_path_buf();
        std::fs::create_dir_all(dir.join(".git/devkit")).unwrap();
        std::fs::write(dir.join(".git/devkit/agent-commands.toml"), copy).unwrap();
        (t, dir)
    }

    const RULES: &str = "# In force. Written from commit abc of x\n[[rule]]\nid='no-plain-cargo-test'\nkind='built-in'\ninstead='how'\n";

    fn ask(dir: &Path, words: &[&str], env: &[(&str, &str)]) -> Result<Option<String>, String> {
        let get = |k: &str| env.iter().find(|e| e.0 == k).map(|e| e.1.to_string());
        let args: Vec<OsString> = words[1..].iter().map(OsString::from).collect();
        judge(words[0], &args, dir, &get).map(|d| d.map(|d| d.rule))
    }

    #[test]
    fn an_agent_is_refused_and_nobody_else() {
        let (_t, dir) = checkout(RULES);
        let agent = (AGENT_VAR, "1");
        let refused = Ok(Some("no-plain-cargo-test".to_string()));
        assert_eq!(ask(&dir, &["cargo", "test"], &[agent]), refused);
        assert_eq!(
            ask(&dir, &["npx", "--yes", "cargo", "test"], &[agent]),
            refused
        );
        assert_eq!(ask(&dir, &["cargo", "build"], &[agent]), Ok(None));
        assert_eq!(ask(&dir, &["cargo", "test"], &[]), Ok(None), "a person");
        assert_eq!(
            ask(&dir, &["cargo", "test"], &[agent, (JUDGED_VAR, "1")]),
            Ok(None)
        );
    }

    #[test]
    fn without_rules_that_can_be_read_the_command_runs() {
        let agent = [(AGENT_VAR, "1")];
        let none = tempfile::tempdir().unwrap();
        assert_eq!(ask(none.path(), &["cargo", "test"], &agent), Ok(None));
        let (_t, dir) = checkout("damaged");
        assert!(ask(&dir, &["cargo", "test"], &agent).is_err());
        assert!(
            ask(Path::new(""), &["cargo", "test"], &agent).is_err(),
            "a working folder that is gone"
        );
    }
}
