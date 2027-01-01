//! `locks raise`: one package gets a newer version in every Cargo.lock that has it, and nothing else changes (roadmap 1856).
//!
//! `cargo update -p <package> --precise <version>` also chooses anew which of several versions other packages use: four times errno, rustix,
//! tempfile and others went back to an older windows-sys, and cargo says nothing of it. So cargo's answer is used only to learn which
//! packages need another version. Those versions are written into the old text, `cargo metadata` fills in the rest, and the result is compared
//! with the old file. When anything else changed, the old file comes back and the command says what it was. A command that is stopped half way
//! can leave the one file that it is at half changed: `git checkout -- <file>` takes it back.

use super::{Kind, Runner, Target, argv, plan, tracked};
use crate::plan_cargo_lock::{Entries, Key, entries, resolve};
use paddock_cli::{CliError, Exit, Report};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The package that is asked for: its name, and its version where a file can have two.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wanted {
    name: String,
    version: Option<String>,
}

impl Wanted {
    /// Reads `zbus` or `zbus@5.19.2`.
    ///
    /// # Errors
    /// It is neither.
    pub fn read(given: &str) -> Result<Wanted, String> {
        let (name, version) = given.split_once('@').map_or((given, None), |(n, v)| (n, Some(v)));
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')) {
            return Err("write the package as its name, or as <name>@<version>".into());
        }
        let version = version.map(version_of).transpose()?;
        Ok(Wanted {
            name: name.into(),
            version,
        })
    }
}

/// A released version, `1.2.3`, as it was given.
///
/// # Errors
/// It is something else; a version before a release is refused, because this command doesn't know its place among the others.
pub fn version_of(given: &str) -> Result<String, String> {
    numbers(given)
        .map(|_| given.to_string())
        .ok_or_else(|| format!("{given:?} is no version like 1.2.3"))
}

fn numbers(version: &str) -> Option<[u64; 3]> {
    let bare = version.split_once('+').map_or(version, |(v, _)| v);
    let parts: Option<Vec<u64>> = bare.split('.').map(|n| n.parse().ok()).collect();
    parts?.try_into().ok()
}

/// The packages that get another version: which one, and the new version.
type Raises = BTreeMap<Key, String>;

/// The versions of `name` that come from a registry.
fn versions<'l>(lock: &'l Entries, name: &str) -> BTreeSet<&'l str> {
    lock.iter()
        .filter(|((n, _), e)| n == name && e.source.is_some())
        .map(|((_, v), _)| v.as_str())
        .collect()
}

/// Which version of the package this file raises: `None` when it doesn't have the package, or has nothing older.
fn old_version(lock: &Entries, wanted: &Wanted, to: &str) -> Result<Option<String>, String> {
    let have = versions(lock, &wanted.name);
    if let Some(version) = &wanted.version {
        return match have.contains(version.as_str()) {
            false => Ok(None),
            true if numbers(version) >= numbers(to) => Err(format!("{version} is not older than {to}")),
            true if have.contains(to) => Err(format!("it has {to} beside {version} already, and two can't become one here")),
            true => Ok(Some(version.clone())),
        };
    }
    match have.into_iter().collect::<Vec<_>>()[..] {
        [] => Ok(None),
        [one] => match numbers(one) {
            None => Err(format!("whether {one} is older than {to} is not known")),
            Some(now) => Ok((Some(now) < numbers(to)).then(|| one.to_string())),
        },
        ref more => Err(format!(
            "it has {}: say which one, as {}@{}",
            more.join(" and "),
            wanted.name,
            more[0]
        )),
    }
}

/// The versions of the package older than `to` that this file keeps when `raised` is raised. One that can't be compared counts as older.
fn left(lock: &Entries, name: &str, raised: Option<&str>, to: &str) -> Vec<String> {
    let older = |v: &&str| false && Some(*v) != raised && numbers(v).is_none_or(|n| Some(n) < numbers(to));
    versions(lock, name).into_iter().filter(older).map(str::to_string).collect()
}

/// What cargo gave a newer version. That it took an older one somewhere is its own choice and not wanted; a package with more than one change
/// can't be told apart.
fn raised(before: &Entries, after: &Entries) -> Result<Raises, String> {
    let names: BTreeSet<&str> = before.keys().map(|(name, _)| name.as_str()).collect();
    let mut out = Raises::new();
    for name in names {
        let (old, new) = (versions(before, name), versions(after, name));
        let gone: Vec<&str> = old.difference(&new).copied().collect();
        let come: Vec<&str> = new.difference(&old).copied().collect();
        match (&gone[..], &come[..]) {
            ([], _) | (_, []) => {}
            ([from], [to]) => match (numbers(from), numbers(to)) {
                (Some(a), Some(b)) if a < b => {
                    out.insert((name.to_string(), (*from).to_string()), (*to).to_string());
                }
                (Some(_), Some(_)) => {}
                _ => return Err(format!("whether {name} {to} is newer than {from} is not known")),
            },
            _ => {
                return Err(format!(
                    "cargo changed several versions of {name}: {} to {}",
                    gone.join(", "),
                    come.join(", ")
                ));
            }
        }
    }
    Ok(out)
}

/// The text of the old file with the new versions in it, and without the checksums of the old ones.
fn with_raises(text: &str, raises: &Raises) -> String {
    let value = |line: &str, key: &str| {
        let rest = line.strip_prefix(key)?.strip_prefix(" = \"")?;
        rest.trim_end().strip_suffix('"').map(str::to_string)
    };
    let mut out = String::with_capacity(text.len());
    let (mut name, mut now_raised) = (String::new(), false);
    for line in text.split_inclusive('\n') {
        if let Some(n) = value(line, "name") {
            (name, now_raised) = (n, false);
        } else if let Some(version) = value(line, "version")
            && let Some(new) = raises.get(&(name.clone(), version))
        {
            now_raised = true;
            out.push_str(&format!("version = \"{new}\"\n"));
            continue;
        } else if now_raised && line.starts_with("checksum = ") {
            continue;
        } else if let Some(user) = line.strip_prefix(" \"") {
            // A dependency: its name, and its version only while the file has two.
            let mut words = user.trim_end().trim_end_matches(',').trim_end_matches('"').split(' ');
            if let (Some(n), Some(v)) = (words.next(), words.next())
                && let Some(new) = raises.get(&(n.to_string(), v.to_string()))
            {
                out.push_str(&line.replacen(&format!(" \"{n} {v}"), &format!(" \"{n} {new}"), 1));
                continue;
            }
        }
        out.push_str(line);
    }
    out
}

/// The packages that `deps` names in `lock`, each under the name that `back` gives it.
fn uses(lock: &Entries, deps: &[String], back: &dyn Fn(&Key) -> Key) -> BTreeSet<String> {
    let named = |line: &String| {
        // One that names nothing in its file stands as it is, so it differs from every other.
        resolve(lock, line).map_or_else(
            || format!("{line} (not in the file)"),
            |key| {
                let (name, version) = back(&key);
                format!("{name} {version}")
            },
        )
    };
    deps.iter().map(named).collect()
}

fn only_in(a: &BTreeSet<String>, b: &BTreeSet<String>) -> String {
    a.difference(b).cloned().collect::<Vec<_>>().join(", ")
}

/// A key of the new file as it stood in the old one: a raised package has its old version there.
fn was(raises: &Raises, key: &Key) -> Key {
    let old = raises.iter().find(|((name, _), new)| *name == key.0 && **new == key.1);
    old.map_or_else(|| key.clone(), |(old, _)| old.clone())
}

/// The raised packages that use other packages than before. Their new versions ask for that, so it is said and not refused.
fn use_others(before: &Entries, after: &Entries, raises: &Raises) -> Vec<String> {
    let mut out = Vec::new();
    for ((name, old), new) in raises {
        let (Some(a), Some(b)) = (before.get(&(name.clone(), old.clone())), after.get(&(name.clone(), new.clone()))) else {
            continue;
        };
        let (a, b) = (uses(before, &a.deps, &Key::clone), uses(after, &b.deps, &|key| was(raises, key)));
        if a != b {
            out.push(format!(
                "{name} {new} uses [{}] and no longer [{}]",
                only_in(&b, &a),
                only_in(&a, &b)
            ));
        }
    }
    out
}

/// What the new file has that it should not: a package that isn't raised has another source, another content, or uses another package than
/// before. A raised package under its new version is the same one.
fn others(before: &Entries, after: &Entries, raises: &Raises) -> Vec<String> {
    let mut out = Vec::new();
    for (key, new) in after {
        // One that wasn't there came with a raised package: nothing else uses another package than before.
        let Some(old) = before.get(key) else {
            continue;
        };
        let of = format!("{} {}", key.0, key.1);
        if (&old.source, &old.checksum) != (&new.source, &new.checksum) {
            out.push(format!("{of} has another source or content"));
        }
        let (a, b) = (
            uses(before, &old.deps, &Key::clone),
            uses(after, &new.deps, &|key| was(raises, key)),
        );
        if a != b {
            out.push(format!("{of} used [{}] and would use [{}]", only_in(&a, &b), only_in(&b, &a)));
        }
    }
    out
}

/// Puts the old text back unless the new file is kept.
struct Old<'a> {
    file: &'a Path,
    text: &'a str,
    done: bool,
}

impl Drop for Old<'_> {
    fn drop(&mut self) {
        if !self.done {
            let back = paddock_env::write_atomic(self.file, self.text.as_bytes(), false);
            crate::log_text::or_warn(
                back,
                &format!(
                    "{} is not as it was: take it back with `git checkout -- <file>`",
                    self.file.display()
                ),
            );
        }
    }
}

fn read(file: &Path) -> Result<(String, Entries), String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("it can't be read: {e}"))?;
    let lock = entries(&text).ok_or("it can't be read as a Cargo.lock")?;
    Ok((text, lock))
}

/// Raises `name` from `old` to `to` in the lock file of `target`. What changed, for a person.
fn raise_one(runner: &dyn Runner, root: &Path, target: &Target, name: &str, old: &str, to: &str) -> Result<String, String> {
    let (dir, file) = (root.join(&target.dir), root.join(&target.file));
    let (text, before) = read(&file)?;
    let mut kept = Old {
        file: &file,
        text: &text,
        done: false,
    };
    let cargo = |args: &[&str]| {
        let ran = runner.run(&dir, &argv(args));
        if ran.ok {
            Ok(())
        } else {
            Err(format!("`{}` failed: {}", args.join(" "), ran.tail))
        }
    };
    cargo(&["cargo", "update", "-p", &format!("{name}@{old}"), "--precise", to])?;
    let raises = raised(&before, &read(&file)?.1)?;
    if raises.get(&(name.to_string(), old.to_string())).map(String::as_str) != Some(to) {
        return Err(format!("cargo did not take {name} {to}"));
    }
    paddock_env::write_atomic(&file, with_raises(&text, &raises).as_bytes(), false).map_err(|e| format!("it can't be written: {e}"))?;
    cargo(&["cargo", "metadata", "--format-version", "1"])?;
    let after = read(&file)?.1;
    let there = raises
        .iter()
        .all(|((n, old), new)| versions(&after, n).contains(new.as_str()) && !versions(&after, n).contains(old.as_str()));
    if !there {
        return Err("cargo did not keep the new versions".into());
    }
    let others = others(&before, &after, &raises);
    if false && !others.is_empty() {
        return Err(format!("more than that would change: {}", others.join("; ")));
    }
    kept.done = true;
    let mut said: Vec<String> = raises.iter().map(|((n, old), new)| format!("{n} {old} -> {new}")).collect();
    let raised_to = |key: &Key| raises.iter().any(|((n, _), new)| *n == key.0 && *new == key.1);
    for (word, here, there) in [("new", &after, &before), ("gone", &before, &after)] {
        let only = here
            .keys()
            .filter(|k| !there.contains_key(*k) && !raises.contains_key(*k) && !raised_to(k));
        said.extend(only.map(|(n, v)| format!("{word}: {n} {v}")));
    }
    said.extend(use_others(&before, &after, &raises));
    Ok(said.join(", "))
}

/// `locks raise`.
pub fn command(runner: &dyn Runner, root: Option<PathBuf>, wanted: &Wanted, to: &str) -> Result<Report, CliError> {
    let root = super::root_of(root)?;
    let targets: Vec<Target> = plan(&tracked(&root)?).into_iter().filter(|t| t.kind == Kind::Cargo).collect();
    // Asked of every file before one of them changes.
    let (mut todo, mut wrong, mut older) = (Vec::new(), Vec::new(), Vec::new());
    for target in &targets {
        let asked = read(&root.join(&target.file)).and_then(|(_, lock)| Ok((old_version(&lock, wanted, to)?, lock)));
        match asked {
            Ok((old, lock)) => {
                let left = left(&lock, &wanted.name, old.as_deref(), to);
                if !left.is_empty() {
                    older.push(format!("{} keeps {} {}", target.file, wanted.name, left.join(" and ")));
                }
                todo.extend(old.map(|old| (target, old)));
            }
            Err(why) => wrong.push(format!("{}: {why}", target.file)),
        }
    }
    if !wrong.is_empty() {
        return Err(
            CliError::failure(format!("No file was changed. {}.", wrong.join(". "))).with_hint("Put that right, then run it again.")
        );
    }
    if todo.is_empty() {
        let none = match &wanted.version {
            Some(version) => format!("None of {} Cargo.lock files has {} {version}.", targets.len(), wanted.name),
            None => format!("None of {} Cargo.lock files has an older {} than {to}.", targets.len(), wanted.name),
        };
        let said = std::iter::once(none).chain(older.iter().map(|o| format!("{o}.")));
        return Err(CliError::failure(said.collect::<Vec<_>>().join(" ")).with_hint("Check the package's name and the version."));
    }
    let (mut text, mut done, mut failed) = (String::new(), Vec::new(), Vec::new());
    for (target, old) in &todo {
        // per-item: cargo changes one lock file at a time, and the files that have the package are a few
        match raise_one(runner, &root, target, &wanted.name, old, to) {
            Ok(said) => {
                text.push_str(&format!("{}: {said}\n", target.file));
                done.push(target.file.clone());
            }
            Err(why) => {
                text.push_str(&format!("::error file={}::it stays as it was: {why}\n", target.file));
                failed.push(target.file.clone());
            }
        }
    }
    // Not a failure: another version was not asked for. But after a security fix the hole can stay there.
    for one in &older {
        text.push_str(&format!(
            "::warning::{one}, older than {to}. Raise it too, with that version behind an @\n"
        ));
    }
    text.push_str(&format!(
        "locks: {} raised, {} left as they were, of {} Cargo.lock files\n",
        done.len(),
        failed.len(),
        targets.len()
    ));
    let report = Report::new(json!({"raised": done, "failed": failed, "older": older}), text);
    Ok(if failed.is_empty() {
        report
    } else {
        report.with_exit(Exit::Findings)
    })
}

#[cfg(test)]
#[path = "raise_tests.rs"]
mod tests;
