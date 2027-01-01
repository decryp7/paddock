//! The one definition of how the tool merges (user decision 513, ER-22, ER-33): the merge drivers `.gitattributes` names, passed to git
//! explicitly as `-c merge.<name>.driver=...`, and the refusal to merge when an attribute names a driver this table does not know.
//!
//! Git falls back silently to its text merge when a driver named in `.gitattributes` is not configured, so a clone that never ran
//! `./dev hooks install` conflicted on files the drivers merge cleanly (`conformance/paddock.ci.json`, the generated lists). Every merge
//! the tool makes ([`crate::git::Git::merge_probe`] for `git merge-tree`; [`merge_prefix`] for `git merge` in a checkout: `./dev land`,
//! the trials) reads this table, not the clone's configuration.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::git::Git;
use paddock_env::{There, there};
use std::path::Path;

/// One merge driver of `.gitattributes` (`merge=<name>`).
pub struct Driver {
    /// The attribute value.
    pub name: &'static str,
    /// The git configuration key.
    pub key: &'static str,
    /// The `paddock-dev` arguments after the program (git fills `%O %A %B` and `%P`).
    pub args: &'static str,
}

/// Every driver the tool passes: the one list. A name in `.gitattributes` that is neither here nor in [`BUILTIN`] stops the merge.
pub const DRIVERS: [Driver; 3] = [
    Driver {
        name: "lessons",
        key: crate::git::LESSONS_DRIVER_KEY,
        args: "merge lessons-driver %O %A %B",
    },
    Driver {
        name: "append",
        key: crate::git::APPEND_DRIVER_KEY,
        args: "merge append-driver %O %A %B %P",
    },
    Driver {
        name: "lists",
        key: crate::git::LISTS_DRIVER_KEY,
        args: "merge lists-driver %O %A %B %P",
    },
];

/// The merge drivers git has built in; they need no configuration.
pub const BUILTIN: [&str; 3] = ["union", "text", "binary"];

/// `-c merge.<name>.driver=<exe> <args>` for every driver, `exe` quoted for git's shell.
pub fn config_args(exe: &str) -> Vec<String> {
    drivers_args(exe, &DRIVERS.iter().collect::<Vec<_>>())
}

/// The same drivers as variables, for a program that starts git itself.
pub fn config_env(exe: &str) -> Vec<(String, String)> {
    let set = config_args(exe).into_iter().filter(|a| a != "-c");
    crate::git_env::config_env(0, set.filter_map(|a| a.split_once('=').map(|(k, v)| (k.into(), v.into()))))
}

fn drivers_args(exe: &str, drivers: &[&Driver]) -> Vec<String> {
    let quoted = format!("'{}'", exe.replace('\'', "'\\''"));
    drivers
        .iter()
        .flat_map(|d| ["-c".to_string(), format!("{}={quoted} {}", d.key, d.args)])
        .collect()
}

/// The `merge=<name>` values the text of one `.gitattributes` names that `known` does not.
fn unknown_in(text: &str, known: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        for token in line.split_whitespace().skip(1) {
            if let Some(name) = token.strip_prefix("merge=")
                && !known.contains(&name)
                && !out.iter().any(|o| o == name)
            {
                out.push(name.to_string());
            }
        }
    }
    out
}

/// Refuses (one `::error::` line with the next step) when a `.gitattributes` of the checkout at `root` names a merge driver that is not
/// in `drivers` or [`BUILTIN`]. Reads the checkout's files (the ones git merges with); blind spots: `.git/info/attributes`, the global
/// attributes file, and attributes a merged branch adds (the merge reads its own side's `.gitattributes` only after it).
fn check_with(root: &Path, drivers: &[&Driver]) -> Result<(), String> {
    let known: Vec<&str> = drivers.iter().map(|d| d.name).chain(BUILTIN).collect();
    let git = Git::new(root);
    let files = git
        .paths(&["ls-files", "-z", "--", ".gitattributes", ":(glob)**/.gitattributes"])
        .map_err(|e| {
            format!(
                "::error::merge drivers: the attribute files could not be listed: {e}. Next step: run `git status` in {}.",
                root.display()
            )
        })?;
    let mut bad: Vec<(String, Vec<String>)> = Vec::new();
    for file in files {
        let text = match there(std::fs::read_to_string(root.join(&file))) {
            There::Yes(text) => text,
            // Git knows it and this checkout has it no more: git merges without it too.
            There::No => continue,
            There::NotKnown(e) => {
                return Err(format!(
                    "::error::merge drivers: {file} cannot be read, so which drivers it names is not known: {e}. Next step: make it UTF-8 text that this user may read."
                ));
            }
        };
        let unknown = unknown_in(&text, &known);
        if !unknown.is_empty() {
            bad.push((file, unknown));
        }
    }
    if bad.is_empty() {
        return Ok(());
    }
    let what: Vec<String> = bad.iter().map(|(f, n)| format!("{f}: merge={}", n.join(", merge="))).collect();
    Err(format!(
        "::error::merge drivers: {} name(s) a merge driver the tool does not know, so git would fall back to its text merge in silence. Next step: add the driver to DRIVERS in tools/paddock-dev/src/merge_drivers.rs (and to `./dev hooks install`), or use a built-in ({}).",
        what.join("; "),
        BUILTIN.join(", ")
    ))
}

/// [`check_with`] against [`DRIVERS`].
pub fn check_attributes(root: &Path) -> Result<(), String> {
    check_with(root, &DRIVERS.iter().collect::<Vec<_>>())
}

/// What goes between `git` and `merge` in a checkout at `root`: the checked drivers as `-c` pairs. `exe` is the tool's own program
/// ([`crate::git::driver_exe`]); `None` (a test program) passes none, and git conflicts loud on a file with a driver. An unknown driver in
/// the attributes is an error and nothing is merged.
pub fn merge_prefix(root: &Path, exe: Option<&str>) -> Result<Vec<String>, String> {
    check_attributes(root)?;
    Ok(exe.map(config_args).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input_hash::{Exec, Real};

    /// Real inputs (ER-33): the repository's own `.gitattributes` passes, and hiding any driver it uses turns the check red.
    #[test]
    fn hiding_a_driver_the_real_attributes_use_is_refused() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
        assert_eq!(check_attributes(root), Ok(()));
        let used = std::fs::read_to_string(root.join(".gitattributes")).unwrap();
        for hidden in &DRIVERS {
            let rest: Vec<&Driver> = DRIVERS.iter().filter(|d| d.name != hidden.name).collect();
            let got = check_with(root, &rest);
            if used.contains(&format!("merge={}", hidden.name)) {
                let e = got.expect_err(hidden.name);
                assert!(
                    e.starts_with("::error::") && e.contains(hidden.name) && e.contains("Next step"),
                    "{e}"
                );
            }
        }
        assert!(
            DRIVERS.iter().all(|d| used.contains(&format!("merge={}", d.name))),
            "a driver of the table no attribute uses"
        );
    }

    /// An attributes file that is no UTF-8 may name any driver: it is not one that names none.
    #[test]
    fn attributes_that_cannot_be_read_are_refused() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join(".gitattributes");
        std::fs::write(&file, "/a merge=lists\n").unwrap();
        for args in [&["init", "-q"][..], &["add", "-A"]] {
            Real.run("git", args, d.path(), None).unwrap();
        }
        assert_eq!(check_attributes(d.path()), Ok(()));
        std::fs::write(&file, b"/a merge=\xff\n").unwrap();
        let why = check_attributes(d.path()).unwrap_err();
        assert!(why.contains(".gitattributes cannot be read") && why.contains("Next step"), "{why}");
    }

    #[test]
    fn names_are_read_from_attribute_lines_only() {
        let text = "# merge=comment\n/a merge=lists\n/b -text merge=union\n/c merge=other\n/d merge=other merge=mine\n";
        assert_eq!(unknown_in(text, &["lists", "union"]), ["other", "mine"]);
    }

    #[test]
    fn every_driver_is_passed_once_with_its_key() {
        let args = config_args("/x y/dev");
        assert_eq!(args.len(), DRIVERS.len() * 2);
        for d in &DRIVERS {
            assert_eq!(
                args.iter().filter(|a| a.starts_with(&format!("{}='/x y/dev' ", d.key))).count(),
                1,
                "{}",
                d.name
            );
        }
    }

    #[test]
    fn the_keys_are_merge_name_driver() {
        for d in &DRIVERS {
            assert_eq!(d.key, format!("merge.{}.driver", d.name));
        }
    }
}
