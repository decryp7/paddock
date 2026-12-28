//! The variables that point git at one repository, folder or index (`git -C <dir>` does not override them).
//!
//! Git runs a hook with `GIT_DIR` set (a linked worktree's own git folder, for `pre-push`). A program the hook starts that runs
//! `git -C <other worktree> ...` would then read the hook's repository, not `<other worktree>`: `./dev check --pre-push` plans the
//! pushed commit in a throw-away worktree, and its `git ls-files` listed the files of the pushing worktree's HEAD (Paddock train 14,
//! 2026-11-17: "ui/projects/paddock-ui/scroll/ng-package.json could not be read"). A git call that names its folder removes these
//! first; so does the environment handed to the gates. They do not restrict the child (ER-47): they only point it somewhere.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use std::collections::HashMap;
use std::process::Command;

/// Names of the variables that select a repository, work tree, index or object store (one list, with the planner's reader).
pub use paddock_repo_graph::GIT_REPO_VARS as REPO_VARS;

/// A `git` child with no repository-selecting variable of ours: the one way paddock-dev starts git (a bare `command("git")` is
/// refused by the source check below, ER-21: the class "a hook's `GIT_DIR` reaches a `git -C <other folder>`" had four instances).
pub fn git() -> Command {
    let mut cmd = paddock_proc::command("git");
    remove_from(&mut cmd);
    cmd.envs(NEVER_WAITS);
    cmd
}

/// What keeps every git of ours from waiting for somebody: no question for a name or a password (nobody would see it, and git says itself
/// what is missing), and the end of a silent server.
///
/// It makes git end a transfer in which not one byte came for five minutes (`paddock_proc::STALL`). A git that waits for a silent server uses no
/// processor time worth the name, so this is what tells it from one that works.
pub const NEVER_WAITS: [(&str, &str); 3] = [
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GIT_HTTP_LOW_SPEED_LIMIT", "1"),
    ("GIT_HTTP_LOW_SPEED_TIME", "300"),
];

/// Settings for a git that another program starts, as `GIT_CONFIG_*` variables. `taken` settings stand in the environment already; these come
/// after them. They hold for this child and what it starts, but git doesn't pass them to the side that serves a local fetch or push.
pub fn config_env(taken: usize, settings: impl IntoIterator<Item = (String, String)>) -> Vec<(String, String)> {
    let mut env = Vec::new();
    let mut n = taken;
    for (key, value) in settings {
        env.push((format!("GIT_CONFIG_KEY_{n}"), key));
        env.push((format!("GIT_CONFIG_VALUE_{n}"), value));
        n += 1;
    }
    env.push(("GIT_CONFIG_COUNT".to_string(), n.to_string()));
    env
}

/// Removes them from one child's environment.
pub fn remove_from(cmd: &mut Command) {
    for v in REPO_VARS {
        cmd.env_remove(v);
    }
}

/// An environment map without them.
pub fn without(env: &HashMap<String, String>) -> HashMap<String, String> {
    env.iter()
        .filter(|(k, _)| !REPO_VARS.contains(&k.to_ascii_uppercase().as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// The lines of `text` that start git directly (`command("git")`, `Command::new("git")`), with their 1-based numbers: what
/// [`git`] is for. `ToolCall::new("git")`, `Exec::run("git", ..)` and a test's `TestCommand::new("git")` are not named here: they strip the
/// variables themselves.
#[cfg(test)]
fn bare_git_lines(text: &str) -> Vec<usize> {
    text.lines()
        .enumerate()
        .filter(|(_, l)| {
            let l = l.trim_start().replace("TestCommand::new(", "");
            !l.starts_with("//") && (l.contains("command(\"git\")") || l.contains("Command::new(\"git\")"))
        })
        .map(|(i, _)| i + 1)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rust_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if paddock_testkit::path::is_dir(&p) {
                rust_files(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }

    /// Positive control: the scan sees a bare start in a sample, ignores a comment and the builder's own call.
    #[test]
    fn the_scan_finds_a_bare_git_start_and_nothing_else() {
        let sample = "let a = command(\"git\");\n// command(\"git\")\nlet b = std::process::Command::new(\"git\");\nlet c = git_env::git();\nlet d = TestCommand::new(\"git\");\n";
        assert_eq!(bare_git_lines(sample), [1, 3]);
    }

    /// Every source file of this tool starts git through [`git`] (the class: a hook's `GIT_DIR` reaching `git -C <folder>`).
    #[test]
    fn no_source_file_starts_git_without_the_builder() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        assert!(files.len() > 50, "the scan read {} files: wrong folder?", files.len());
        let mut bad = Vec::new();
        for f in files.iter().filter(|f| !f.ends_with("git_env.rs")) {
            for n in bare_git_lines(&std::fs::read_to_string(f).unwrap()) {
                bad.push(format!("{}:{n}", f.strip_prefix(&src).unwrap().display()));
            }
        }
        assert!(
            bad.is_empty(),
            "start git with `crate::git_env::git()`, not a bare command: {bad:?}"
        );
    }

    #[test]
    fn the_map_loses_exactly_the_repository_variables() {
        let env: HashMap<String, String> = [("GIT_DIR", "/x"), ("git_index_file", "i"), ("PATH", "/bin"), ("GIT_EDITOR", "true")]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let got = without(&env);
        let mut keys: Vec<_> = got.keys().cloned().collect();
        keys.sort();
        assert_eq!(keys, ["GIT_EDITOR", "PATH"]);
    }

    /// Both ways to start git ask nobody for a password, and end at a silent server after as long as any program may stand still.
    #[test]
    fn every_git_asks_nobody_and_gives_up_a_silent_server() {
        assert_eq!(NEVER_WAITS[2].1, paddock_proc::STALL.as_secs().to_string());
        let none = HashMap::new();
        for cmd in [git(), crate::ci_tool::ToolCall::new("git").command(&none)] {
            for (name, value) in NEVER_WAITS {
                let set = cmd.get_envs().find(|(k, _)| *k == name).and_then(|(_, v)| v);
                assert_eq!(set, Some(std::ffi::OsStr::new(value)), "{name}");
            }
        }
        let other = crate::ci_tool::ToolCall::new("npm").command(&none);
        assert!(!other.get_envs().any(|(k, _)| k == NEVER_WAITS[0].0));
    }

    #[test]
    fn a_command_loses_them_and_keeps_the_rest() {
        let mut cmd = paddock_proc::command("git");
        cmd.env("GIT_DIR", "/x").env("KEEP", "1");
        remove_from(&mut cmd);
        let envs: HashMap<_, _> = cmd
            .get_envs()
            .map(|(k, v)| (k.to_string_lossy().into_owned(), v.is_some()))
            .collect();
        assert!(!envs["GIT_DIR"], "removed");
        assert!(envs["KEEP"]);
    }
}
