//! no-protected-config: `git config` writes a setting that every worktree of the repository shares and depends on.
//!
//! `core.hooksPath` always, since it switches the hooks off; and the keys the project names (`names = ["myproject.*"]`). Looking is free:
//! what is refused is a call with a value, a writing option or `--edit`. In another repository, a test's own for example, the settings are not
//! these.

use crate::rules::file::glob;
use crate::rules::{Ask, Rule};

/// Refuses a write to the settings it names.
pub struct NoProtectedConfig {
    names: Vec<String>,
}

impl NoProtectedConfig {
    /// `names` are the project's keys, `*` for any text.
    pub fn new(names: &[String]) -> NoProtectedConfig {
        let own = ["core.hookspath".to_string()];
        let names = own
            .into_iter()
            .chain(names.iter().map(|n| n.to_ascii_lowercase()));
        NoProtectedConfig {
            names: names.collect(),
        }
    }

    fn protects(&self, key: &str) -> bool {
        let key = key.to_ascii_lowercase();
        // A whole section goes with its name alone.
        self.names
            .iter()
            .any(|n| glob(n, &key) || glob(n, &format!("{key}.")))
    }
}

const COMMANDS: &[&str] = &[
    "get",
    "list",
    "set",
    "unset",
    "rename-section",
    "remove-section",
    "edit",
];
const WRITING: &[&str] = &[
    "--unset",
    "--unset-all",
    "--add",
    "--replace-all",
    "--rename-section",
    "--remove-section",
];
const LOOKING: &[&str] = &[
    "--get",
    "--get-all",
    "--get-regexp",
    "--get-urlmatch",
    "--list",
    "-l",
];
const VALUED: &[&str] = &[
    "--file",
    "-f",
    "--blob",
    "--type",
    "-t",
    "--default",
    "--comment",
    "--value",
    "--url",
];

impl Rule for NoProtectedConfig {
    fn check(&self, ask: &Ask) -> Option<String> {
        let writes = ask.gits().any(|(_, git)| {
            let args: Vec<&str> = git.texts().collect();
            let elsewhere = || {
                let everywhere = args.iter().any(|a| matches!(*a, "--global" | "--system"));
                let place = git.folder.as_deref().map(|f| ask.see.checkout(f));
                // conformance: dropped-error — a folder nobody could look at counts as this repository, and is refused
                !everywhere && matches!(place, Some(Ok(Some(place))) if !place.ours)
            };
            git.command == "config" && self.written(&args) && !elsewhere()
        });
        writes.then(|| "This changes a git setting that all worktrees of the repository share and that decides which hooks or folders are used.".into())
    }
}

impl NoProtectedConfig {
    fn written(&self, args: &[&str]) -> bool {
        let mut plain = Vec::new();
        let mut words = args.iter();
        while let Some(word) = words.next() {
            if VALUED.contains(word) {
                words.next();
            } else if !word.starts_with('-') {
                plain.push(*word);
            }
        }
        let command = plain.first().copied().filter(|w| COMMANDS.contains(w));
        let keys = &plain[usize::from(command.is_some())..];
        let has = |options: &[&str]| args.iter().any(|a| options.contains(a));
        // An editor can write anything.
        if command == Some("edit") || has(&["--edit", "-e"]) {
            return true;
        }
        keys.first().is_some_and(|key| self.protects(key))
            && match command {
                Some("get" | "list") => false,
                Some(_) => true,
                None => has(WRITING) || (!has(LOOKING) && keys.len() > 1),
            }
    }
}
