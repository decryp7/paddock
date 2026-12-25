//! The one definition of how the tool merges (user decision 513, ER-22, ER-33): the merge drivers `.gitattributes` names, passed to git
//! explicitly as `-c merge.<name>.driver=...`, and the refusal to merge when an attribute names a driver this table does not know.
//!
//! Git falls back silently to its text merge when a driver named in `.gitattributes` is not configured, so a clone that never ran
//! `./dev hooks install` conflicted on files the drivers merge cleanly (`conformance/paddock.ci.json`, the generated lists). Every merge
//! the tool makes ([`crate::git::merge_tree_args`] for `git merge-tree`; [`merge_prefix`] for `git merge` in a checkout: `ready-check`,
//! `merge member`, `merge reland`, the queue) reads this table, not the clone's configuration.

use crate::git::Git;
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
    let pairs: Vec<(String, String)> = set.filter_map(|a| a.split_once('=').map(|(k, v)| (k.into(), v.into()))).collect();
    let mut env = vec![("GIT_CONFIG_COUNT".to_string(), pairs.len().to_string())];
    for (n, (key, value)) in pairs.into_iter().enumerate() {
        env.push((format!("GIT_CONFIG_KEY_{n}"), key));
        env.push((format!("GIT_CONFIG_VALUE_{n}"), value));
    }
    env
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
        let text = std::fs::read_to_string(root.join(&file)).unwrap_or_default();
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

/// The test merge of `sha` into the checkout at `root` (`git merge --no-commit --no-ff`; what `ready-check` runs in its lane) with the
/// drivers passed explicitly, `identity` being the `-c` pairs for the merge commit. An unknown driver is an error and nothing is merged.
pub fn merge_no_commit(git: &Git, root: &Path, exe: Option<&str>, identity: &[&str], sha: &str) -> Result<crate::git::Out, String> {
    let prefix = merge_prefix(root, exe)?;
    let mut args: Vec<&str> = identity.iter().copied().chain(prefix.iter().map(String::as_str)).collect();
    args.extend(["merge", "--no-commit", "--no-ff", sha]);
    git.output(&args).map_err(|e| e.to_string())
}

/// The files `git merge` says it resolved from a recorded resolution (`rerere.enabled`; "Resolved '<path>' using previous resolution.")
/// in git's output. With `rerere.autoupdate=false` (what `./dev hooks install` sets) the file is changed but not staged and the merge
/// still stops, so a tool that reports a conflict names these files: a replayed resolution is looked at, never committed in silence.
pub fn replayed_resolutions(git_output: &str) -> Vec<String> {
    git_output
        .lines()
        .filter_map(|l| l.trim().strip_prefix("Resolved '")?.strip_suffix("' using previous resolution."))
        .map(String::from)
        .collect()
}

/// The sentence a conflict report adds when git replayed recorded resolutions, empty when none.
pub fn replayed_note(git_output: &str) -> String {
    let files = replayed_resolutions(git_output);
    if files.is_empty() {
        return String::new();
    }
    format!(
        " git (rerere) replayed a recorded resolution in {}: it is in the file but not staged and not committed. Look at each file, then `git add` it.",
        files.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replayed_resolutions_are_named_from_gits_lines() {
        let out = "Auto-merging a\nResolved 'docs/x.toml' using previous resolution.\nResolved 'b c' using previous resolution.\nCONFLICT (content): Merge conflict in a\n";
        assert_eq!(replayed_resolutions(out), ["docs/x.toml", "b c"]);
        assert!(replayed_note(out).contains("docs/x.toml, b c"));
        assert_eq!(replayed_note("CONFLICT (content): Merge conflict in a\n"), "");
    }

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
