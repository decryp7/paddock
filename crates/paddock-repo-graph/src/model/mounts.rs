//! Which module a Rust file is. Its place in the folders says it, unless a line `#[path = ".."] mod tests;` brings it in:
//! `next/folder_tests.rs` then holds `next::folder::tests::..`. A name made from the file name alone selects no test, and 39 tests
//! never ran on Windows because of it (roadmap 1917).
//!
//! [`Mounts`] is the one place that follows such lines, for the placement of the tests ([`super::os`]) and for whoever names a test by its
//! file. Pure: the texts come in, and a [`RustLex`] reads the lines in them.
//!
//! Not followed: a module that a file brought in this way takes from beside itself. It is named by where it lies, and so is a file that
//! two such lines bring in. One that a plain `mod` line brings in too has the name of the line with the `path`. A test of paddock-dev looks each of its tests up under the module that is given here, and is red for such a one.

use super::os::{FOLDER_MODULE, RUST, RustLex, SRC, TESTS};
use crate::join_normalized;
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

/// One `mod name;` with a `path`, as it is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathMod {
    /// The value of `path`.
    pub path: String,
    /// The inline modules around the line.
    pub inside: Vec<String>,
    /// The module that it declares.
    pub name: String,
}

/// What a text says of the files that it brings in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PathMods {
    /// The lines that say which module a file is.
    pub mods: Vec<PathMod>,
    /// How many others there are: in a macro or in the body of a function, where nobody can follow them.
    pub hidden: usize,
}

/// The pattern that finds a text with such a line, in the words that `git grep -E` and this crate's `regex` both know. A text without it
/// needs no parse.
pub const PATH_LINE: &str = "path *= *(r#*)?\"[^\"]*\\.rs\"";

/// What to do about a line that nobody can follow.
const NEXT: &str = "Bring the file in by a `mod` line of its own, outside macros and functions";

static HAS_PATH_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(PATH_LINE).unwrap_or_else(|e| panic!("bad built-in pattern {PATH_LINE}: {e}"))
});

/// The files that a `#[path]` brings in, each with the places that do so.
#[derive(Debug, Default)]
pub struct Mounts {
    by_file: BTreeMap<String, Vec<Mount>>,
    /// The folders that such a file is the module of, each with that file.
    folders: BTreeMap<String, String>,
    /// The files that bring in others, nobody knows where, each with the reason.
    unknown: BTreeMap<String, String>,
}

/// One such place.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Mount {
    /// The file that holds the `mod` line.
    by: String,
    /// The modules from that file down to the one that the line declares.
    modules: Vec<String>,
}

/// A file, and the modules from there down to the one that was asked for.
pub type Below = (String, Vec<String>);

impl Mounts {
    /// Those of `files` (path from the repository's root, text). A file that can't be followed as a whole is in [`Mounts::unknown`].
    pub fn read<'t>(
        files: impl IntoIterator<Item = (&'t str, &'t str)>,
        lex: &dyn RustLex,
    ) -> Mounts {
        let mut all = Mounts::default();
        for (file, text) in files {
            if HAS_PATH_LINE.is_match(text) {
                all.add(file, lex.path_mods(text));
            }
        }
        all
    }

    fn add(&mut self, by: &str, said: Result<PathMods, String>) {
        let said = said.unwrap_or_else(|why| {
            self.unknown.insert(by.to_string(), why);
            PathMods::default()
        });
        if said.hidden > 0 {
            let why = "it has a `#[path]` in a macro or in the body of a function";
            let why = format!("{why}. {NEXT}");
            self.unknown.insert(by.to_string(), why);
        }
        let (dir, name) = by.rsplit_once('/').unwrap_or(("", by));
        let stem = name.trim_end_matches(RUST);
        for m in said.mods {
            // For a line in an inline module the path counts from the folder that these modules have.
            let own =
                (!m.inside.is_empty() && !matches!(stem, "mod" | "lib" | "main")).then_some(stem);
            let folder: Vec<&str> = own
                .into_iter()
                .chain(m.inside.iter().map(String::as_str))
                .chain([m.path.as_str()])
                .collect();
            if let Some(target) = join_normalized(dir, &folder.join("/")) {
                let inner = target.trim_end_matches(RUST);
                if let Some(folder) = inner.strip_suffix(FOLDER_MODULE) {
                    self.folders.insert(folder.to_string(), target.clone());
                }
                let by = by.to_string();
                let modules = [m.inside, vec![m.name]].concat();
                self.by_file
                    .entry(target)
                    .or_default()
                    .push(Mount { by, modules });
            }
        }
    }

    /// The one place that brings `file` in.
    fn only(&self, file: &str) -> Option<&Mount> {
        self.by_file
            .get(file)
            .filter(|all| all.len() == 1)
            .and_then(|all| all.first())
    }

    /// The file above `path` that a `#[path]` names, and the modules from there down to `path`.
    fn above(&self, path: &str) -> Option<(&str, Vec<String>)> {
        // A folder whose `mod.rs` is brought in takes its files with it.
        let with_its_folder = |(at, _): (usize, &str)| {
            let mount = self.only(self.folders.get(&path[..at])?)?;
            let rest = path[at..].trim_end_matches(RUST);
            let rest = rest.trim_end_matches(FOLDER_MODULE);
            let rest = rest
                .split('/')
                .filter(|m| !m.is_empty())
                .map(str::to_string);
            Some((mount, mount.modules.iter().cloned().chain(rest).collect()))
        };
        let itself = self.only(path).map(|m| (m, m.modules.clone()));
        itself
            .or_else(|| path.match_indices('/').rev().find_map(with_its_folder))
            .map(|(m, modules)| (m.by.as_str(), modules))
    }

    /// The files that `path` may be named from, the best first: the one that nobody brings in, then the ones below it, last `path` itself. The
    /// first whose own module is known gives the name: that module, and behind it the modules that stand here.
    ///
    /// # Errors
    ///
    /// The lines lead back to `path`.
    pub fn origins(&self, path: &str) -> Result<Vec<Below>, String> {
        let mut all: Vec<Below> = vec![(path.to_string(), Vec::new())];
        let mut seen = BTreeSet::from([path.to_string()]);
        let mut at = path.to_string();
        while let Some((by, modules)) = self.above(&at) {
            if !seen.insert(by.to_string()) {
                return Err(format!("{path}: its `#[path]` lines lead back to {by}"));
            }
            let below = all.last().map(|(_, m)| m.clone()).unwrap_or_default();
            all.push((by.to_string(), [modules, below].concat()));
            at = by.to_string();
        }
        all.reverse();
        Ok(all)
    }

    /// Every file that a line brings in.
    pub fn files(&self) -> impl Iterator<Item = &str> {
        self.by_file.keys().map(String::as_str)
    }

    /// The files that bring in others, nobody knows where, each with the reason.
    pub fn unknown(&self) -> impl Iterator<Item = (&str, &str)> {
        self.unknown
            .iter()
            .map(|(file, why)| (file.as_str(), why.as_str()))
    }

    /// Each line that brings `path` itself in: the file that holds it, and the modules from there down.
    pub fn lines_of(&self, path: &str) -> impl Iterator<Item = (&str, &[String])> {
        let all = self.by_file.get(path).into_iter().flatten();
        all.map(|m| (m.by.as_str(), m.modules.as_slice()))
    }

    /// The files that bring `path` in, itself or as part of a folder.
    pub fn holders(&self, path: &str) -> Vec<&str> {
        let folders = path.match_indices('/').rev();
        let of_folder = |(at, _): (usize, &str)| self.folders.get(&path[..at]);
        let lines = std::iter::once(path)
            .chain(folders.filter_map(of_folder).map(String::as_str))
            .find_map(|file| self.by_file.get(file));
        lines.into_iter().flatten().map(|m| m.by.as_str()).collect()
    }
}

/// The modules of one crate: of its `src/` and of the test program `tests/it/`.
pub struct CrateModules<'a> {
    dir: &'a str,
    mounts: Mounts,
}

impl<'a> CrateModules<'a> {
    /// Those of the crate in the folder `dir`, from its files (path from the repository's root, text). Others may be among them.
    ///
    /// # Errors
    ///
    /// A file and why nobody can say which modules it brings in: tests would drop out of what is asked by module.
    pub fn read<'t>(
        dir: &'a str,
        files: impl IntoIterator<Item = (&'t str, &'t str)>,
        lex: &dyn RustLex,
    ) -> Result<CrateModules<'a>, (String, String)> {
        let of_it = |f: &str| {
            f.strip_prefix(dir)
                .is_some_and(|r| r.starts_with('/') && r.ends_with(RUST))
        };
        let mounts = Mounts::read(files.into_iter().filter(|(f, _)| of_it(f)), lex);
        if let Some((file, why)) = mounts.unknown().next() {
            return Err((file.to_string(), why.to_string()));
        }
        Ok(CrateModules { dir, mounts })
    }

    /// The module that `file` is, as the names of its tests begin (`ci_host::kept_clone`); `None` for a crate's root and for a file outside
    /// `src/` and `tests/it/`.
    ///
    /// # Errors
    ///
    /// Its `#[path]` lines lead back to it.
    pub fn of(&self, file: &str) -> Result<Option<String>, String> {
        let origins = self.mounts.origins(file)?;
        let named = origins.iter().find_map(|(at, modules)| {
            let above = by_place(at, self.dir)?;
            let all = above
                .iter()
                .copied()
                .chain(modules.iter().map(String::as_str));
            Some(all.collect::<Vec<_>>().join("::"))
        });
        Ok(named.filter(|m| !m.is_empty()))
    }
}

/// The module path that the place of `file` gives it: `src/ci_host/kept_clone.rs` is `ci_host::kept_clone`, `src/x/mod.rs` and
/// `tests/it/x/mod.rs` are `x`, and a root is empty. `None` for a file of neither folder.
fn by_place<'f>(file: &'f str, dir: &str) -> Option<Vec<&'f str>> {
    let rest = file.strip_prefix(dir)?;
    let (inner, root) = match rest.strip_prefix(TESTS) {
        Some(inner) => (inner, &["main"][..]),
        None => (rest.strip_prefix(SRC)?, &["lib", "main"][..]),
    };
    let inner = inner.strip_suffix(RUST)?;
    if root.contains(&inner) {
        return Some(Vec::new());
    }
    Some(
        inner
            .strip_suffix(FOLDER_MODULE)
            .unwrap_or(inner)
            .split('/')
            .collect(),
    )
}

#[cfg(test)]
mod tests;
