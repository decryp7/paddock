//! Where a file stands in the module tree at one commit, for the name of its tests. Which lines bring a file in, and what they make of its name,
//! is the graph's to say ([`paddock_repo_graph::model::mounts`]); this reads the texts from git and adds the workspace and the test program.
//!
//! A module that a file brought in by such a line takes from beside itself is named by where it lies, and so is a file that two places bring in;
//! nextest's list then says that no system built its tests, which is never green. For what may run on the user's Mac that is
//! not enough, because another file can have the name: `clean_up.rs` closes every place that such a line names, with all below it.

use super::new::by_path;
use crate::git::Git;
use crate::os_placement::RustcLex;
use paddock_repo_graph::model::mounts::{self, PATH_LINE};
use std::collections::BTreeSet;

/// The files that a `#[path]` brings in, at one commit, each with the places that do so.
#[derive(Debug, Default)]
pub(super) struct Mounts(mounts::Mounts);

impl Mounts {
    /// Those of the whole tree at `rev`. Of a file with a line that can't be followed a warning says so, and [`Mounts::unknown`] has it.
    pub(super) fn read(git: &Git<'_>, rev: &str) -> Result<Mounts, String> {
        let ask = ["grep", "-z", "-l", "--full-name", "-E", "-e", PATH_LINE, rev, "--", ":(top)*.rs"];
        let listed = String::from_utf8(git.bytes_or_none(&ask)?).map_err(|_| "git grep printed a path that is not UTF-8".to_string())?;
        let mut texts = Vec::new();
        for file in listed.split_terminator('\0') {
            let at_rev = file.strip_prefix(rev).and_then(|f| f.strip_prefix(':'));
            let file = at_rev.ok_or_else(|| format!("git grep printed {file:?}, which names no file of {rev}"))?;
            texts.push((file, git.text_at(rev, file)?.ok_or_else(|| format!("{file} is not in {rev}"))?));
        }
        let all = mounts::Mounts::read(texts.iter().map(|(f, t)| (*f, t.as_str())), &RustcLex);
        for (file, why) in all.unknown() {
            crate::log_text::eline(&format!(
                "::warning::where the files stand that {file} brings in is not known: {why}"
            ));
        }
        Ok(Mounts(all))
    }

    /// Every file that a line brings in.
    pub(super) fn files(&self) -> impl Iterator<Item = &str> {
        self.0.files()
    }

    /// The files that bring in others, nobody knows where.
    pub(super) fn unknown(&self) -> impl Iterator<Item = &str> {
        self.0.unknown().map(|(file, _)| file)
    }

    /// The files that bring `path` in, itself or as part of a folder.
    pub(super) fn holders(&self, path: &str) -> Vec<&str> {
        self.0.holders(path)
    }

    /// Where the tests of `path` run: the workspace's folder, the test binary's id and the file's module path; `None` for a file that is no
    /// unit or integration test source.
    pub(super) fn locate(&self, git: &Git<'_>, rev: &str, path: &str) -> Result<Option<Place>, String> {
        for (file, modules) in self.0.origins(path)? {
            if let Some(at) = by_path(git, rev, &file)? {
                return Ok(Some(below(at, &modules)));
            }
        }
        Ok(None)
    }

    /// Every place that the tests of `path` may have: where the file lies, and each line that brings it in.
    pub(super) fn names(&self, git: &Git<'_>, rev: &str, path: &str) -> Result<BTreeSet<Place>, String> {
        let mut all = BTreeSet::from_iter(by_path(git, rev, path)?);
        all.extend(self.locate(git, rev, path)?);
        for (by, modules) in self.0.lines_of(path) {
            all.extend(self.locate(git, rev, by)?.map(|at| below(at, modules)));
        }
        Ok(all)
    }
}

/// The workspace's folder, the test binary's id and the module path.
pub(super) type Place = (String, String, String);

fn below((ws, binary, module): Place, modules: &[String]) -> Place {
    let above = module.split("::").filter(|m| !m.is_empty());
    let all: Vec<&str> = above.chain(modules.iter().map(String::as_str)).collect();
    (ws, binary, all.join("::"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Files of this tree, as they are: their names were made from the file names, and 67 new tests ran nowhere.
    #[test]
    fn the_real_test_files_that_a_path_brings_in_have_the_names_that_nextest_gives_them() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let git = Git::new(&root);
        let all = Mounts::read(&git, "HEAD").unwrap();
        for (file, module) in [
            ("runs/here_tests.rs", "runs::here::tests"),
            ("runs/page/page_tests.rs", "runs::page::tests"),
            ("runs/page/failure_tests.rs", "runs::page::failure::tests"),
            ("next/switch_tests.rs", "next::switch::tests"),
            // Two that plain `mod` lines bring in.
            ("runs/read_tests.rs", "runs::read_tests"),
            ("ci_runs/run_test/clean_up.rs", "ci_runs::run_test::clean_up"),
        ] {
            let at = all.locate(&git, "HEAD", &format!("tools/paddock-dev/src/{file}")).unwrap();
            let want = ("tools/paddock-dev".into(), "paddock-dev".into(), module.into());
            assert_eq!(at, Some(want), "{file}");
        }
    }
}
